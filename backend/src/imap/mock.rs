use super::*;
use std::sync::Mutex;

use crate::error::ConnectError;

/// One `store_keywords` call: (folder, uids, keywords, add).
pub type KeywordStore = (String, Vec<u32>, Vec<String>, bool);

/// One `append_dated` call: (folder, message, flags, INTERNALDATE).
pub type DatedAppend = (String, Vec<u8>, Vec<String>, Option<String>);

/// A mock IMAP client that returns pre-loaded data.
///
/// Uses interior mutability (`Mutex`) so it can be shared behind `&self`.
/// Build it up with the `.with_*()` builder methods, then pass it wherever
/// an `&dyn ImapClient` is needed.
pub struct MockImapClient {
    folders: Mutex<Vec<ImapFolder>>,
    headers: Mutex<Vec<ImapMessageHeader>>,
    bodies: Mutex<Vec<ImapMessageBody>>,
    folder_status: Mutex<Option<FolderStatus>>,
    folder_status_ext: Mutex<Option<FolderStatusExtended>>,
    should_fail: Mutex<Option<ImapError>>,
    pub appended: Mutex<Vec<(String, Vec<u8>)>>,
    /// Message-IDs on the "server" per folder, for `find_uids_by_message_id`.
    server_message_ids: Mutex<Vec<(String, String)>>,
    /// Every `append_dated`: (folder, message, flags, INTERNALDATE).
    pub appended_dated: Mutex<Vec<DatedAppend>>,
    next_uid: Mutex<u32>,
    /// UIDs whose BODYSTRUCTURE "fails to parse": `fetch_headers` errors if
    /// the requested set contains any of them, `fetch_headers_basic` doesn't.
    unparseable_uids: Mutex<Vec<u32>>,
    /// Folders whose PERMANENTFLAGS allow no new keywords.
    keywordless_folders: Mutex<Vec<String>>,
    /// Folders that cannot be opened here (a name the server refuses).
    unopenable_folders: Mutex<Vec<String>>,
    /// The next this many LISTs fail (a cached session the server closed).
    pub list_failures: Mutex<u32>,
    /// Every `store_keywords` call that stored: (folder, uids, keywords, add).
    pub keyword_stores: Mutex<Vec<KeywordStore>>,
    /// Keywords on the "server": (folder, lowercase keyword) -> UIDs. Kept
    /// up to date by `store_keywords`; `search_keyword` reads it.
    server_keywords: Mutex<std::collections::HashMap<(String, String), std::collections::BTreeSet<u32>>>,
    /// What a move reports as COPYUID: (source UID, destination UID) pairs.
    copyuid: Mutex<Vec<(u32, u32)>>,
    /// What `find_uid_by_message_id` finds.
    message_id_uid: Mutex<Option<u32>>,
    /// How often `find_uid_by_message_id` was called.
    pub message_id_searches: Mutex<u32>,
    /// What `search_text` finds, and how often it was asked.
    search_hits: Mutex<Vec<(String, u32)>>,
    pub text_searches: Mutex<u32>,
    /// Folders that do not exist yet: `append_dated` into them fails until
    /// `create_folder` makes them.
    missing_folders: Mutex<Vec<String>>,
    /// Every folder `create_folder` made.
    pub created_folders: Mutex<Vec<String>>,
    /// Every `fetch_body` call: (folder, uid).
    pub body_fetches: Mutex<Vec<(String, u32)>>,
    /// Every folder `mark_all_read` marked, in order.
    pub marked_all_read: Mutex<Vec<String>>,
    /// `append_import` of a message containing one of these refuses it.
    refused_appends: Mutex<Vec<String>>,
    /// The login of every call, for checks of which server a password goes to.
    pub logins: Mutex<Vec<ImapCredentials>>,
    /// `append_import` gives no APPENDUID (a server without UIDPLUS).
    no_appenduid: Mutex<bool>,
    /// A small stateful mailbox (see [`MockImapClient::with_mailbox`]):
    /// folder -> UID -> flags. While set, folders, flags, keyword searches,
    /// moves and folder deletes work on it.
    mailboxes: Mutex<Option<Mailboxes>>,
    /// Storing keywords on a set with one of these UIDs fails (NO).
    failing_store_uids: Mutex<std::collections::HashSet<u32>>,
    /// Moves that still work before the connection "drops" (then every move
    /// fails until this is set again).
    moves_left: Mutex<Option<usize>>,
    /// Every move on the stateful mailbox: (from, uids, to).
    pub moves: Mutex<Vec<(String, Vec<u32>, String)>>,
    /// Every folder deleted on the stateful mailbox.
    pub deleted_folders: Mutex<Vec<String>>,
    /// Sources `fetch_raw_bytes` returns: (folder, UID) -> RFC 822 bytes.
    /// While any are set, a message not among them is not found.
    raw_messages: Mutex<std::collections::HashMap<(String, u32), Vec<u8>>>,
    /// Every `fetch_raw_bytes` call: (folder, uid).
    pub raw_fetches: Mutex<Vec<(String, u32)>>,
    /// Every `add_flags_bulk` / `remove_flags_bulk` that went through:
    /// (folder, uids, flags, add).
    pub flag_changes: Mutex<Vec<KeywordStore>>,
    /// UIDVALIDITY per folder for `folder_status_extended` (else 1).
    uid_validities: Mutex<std::collections::HashMap<String, u32>>,
    /// Moves on the stateful mailbox copy the messages but then fail, as a
    /// server without MOVE whose STORE or EXPUNGE fails after the COPY.
    copy_then_fail: Mutex<bool>,
    /// Dates of messages on the stateful mailbox for `expire_before`:
    /// (folder, UID) -> (INTERNALDATE, save date). A message without one
    /// is never older than any day.
    mail_dates: Mutex<std::collections::HashMap<(String, u32), MailDates>>,
    /// The server keeps save dates (SAVEDATE).
    savedate: Mutex<bool>,
    /// The server has UIDPLUS (true unless turned off).
    uidplus: Mutex<bool>,
    /// Every `expire_before`: (folder, day, remove).
    pub expire_calls: Mutex<Vec<(String, chrono::NaiveDate, bool)>>,
}

/// A message's INTERNALDATE and the day it was saved in its folder (None:
/// the server does not know).
pub type MailDates = (chrono::NaiveDate, Option<chrono::NaiveDate>);

/// The stateful mailbox: folder -> UID -> flags.
pub type Mailboxes = std::collections::BTreeMap<String, std::collections::BTreeMap<u32, Vec<String>>>;

impl MockImapClient {
    /// Create a new empty mock.
    pub fn new() -> Self {
        Self {
            folders: Mutex::new(Vec::new()),
            headers: Mutex::new(Vec::new()),
            bodies: Mutex::new(Vec::new()),
            folder_status: Mutex::new(None),
            folder_status_ext: Mutex::new(None),
            should_fail: Mutex::new(None),
            appended: Mutex::new(Vec::new()),
            appended_dated: Mutex::new(Vec::new()),
            server_message_ids: Mutex::new(Vec::new()),
            next_uid: Mutex::new(1),
            unparseable_uids: Mutex::new(Vec::new()),
            keywordless_folders: Mutex::new(Vec::new()),
            unopenable_folders: Mutex::new(Vec::new()),
            list_failures: Mutex::new(0),
            keyword_stores: Mutex::new(Vec::new()),
            server_keywords: Mutex::new(std::collections::HashMap::new()),
            copyuid: Mutex::new(Vec::new()),
            message_id_uid: Mutex::new(None),
            message_id_searches: Mutex::new(0),
            search_hits: Mutex::new(Vec::new()),
            text_searches: Mutex::new(0),
            missing_folders: Mutex::new(Vec::new()),
            created_folders: Mutex::new(Vec::new()),
            body_fetches: Mutex::new(Vec::new()),
            marked_all_read: Mutex::new(Vec::new()),
            refused_appends: Mutex::new(Vec::new()),
            logins: Mutex::new(Vec::new()),
            no_appenduid: Mutex::new(false),
            mailboxes: Mutex::new(None),
            failing_store_uids: Mutex::new(std::collections::HashSet::new()),
            moves_left: Mutex::new(None),
            moves: Mutex::new(Vec::new()),
            deleted_folders: Mutex::new(Vec::new()),
            raw_messages: Mutex::new(std::collections::HashMap::new()),
            raw_fetches: Mutex::new(Vec::new()),
            flag_changes: Mutex::new(Vec::new()),
            uid_validities: Mutex::new(std::collections::HashMap::new()),
            copy_then_fail: Mutex::new(false),
            mail_dates: Mutex::new(std::collections::HashMap::new()),
            savedate: Mutex::new(false),
            uidplus: Mutex::new(true),
            expire_calls: Mutex::new(Vec::new()),
        }
    }

    /// The folder's UIDVALIDITY as `folder_status_extended` reports it.
    pub fn set_uid_validity(&self, folder: &str, value: u32) {
        self.uid_validities.lock().unwrap().insert(folder.to_string(), value);
    }

    /// Moves copy the messages, then fail without removing them (see
    /// `copy_then_fail`).
    pub fn copy_then_fail_moves(&self, on: bool) {
        *self.copy_then_fail.lock().unwrap() = on;
    }

    /// The source `fetch_raw_bytes` returns for these messages (others are
    /// then not found).
    pub fn with_raw_messages(self, messages: Vec<(&str, u32, Vec<u8>)>) -> Self {
        let mut map = self.raw_messages.lock().unwrap();
        for (folder, uid, raw) in messages {
            map.insert((folder.to_string(), uid), raw);
        }
        drop(map);
        self
    }

    /// Work on a stateful mailbox: these folders with `count` messages each
    /// (UIDs 1..=count, flags `\Seen`).
    fn note_login(&self, creds: &ImapCredentials) {
        self.logins.lock().unwrap().push(creds.clone());
    }

    pub fn with_mailbox(self, folders: &[(&str, u32)]) -> Self {
        let mut boxes = Mailboxes::new();
        for (name, count) in folders {
            boxes.insert(name.to_string(), (1..=*count).map(|uid| (uid, vec!["\\Seen".to_string()])).collect());
        }
        *self.mailboxes.lock().unwrap() = Some(boxes);
        self
    }

    /// A message in the stateful mailbox (which must be set), with its
    /// INTERNALDATE and, where the server keeps one, the day it was saved.
    pub fn put_dated(&self, folder: &str, uid: u32, flags: &[&str], internal: chrono::NaiveDate, saved: Option<chrono::NaiveDate>) {
        self.mailboxes
            .lock()
            .unwrap()
            .as_mut()
            .expect("with_mailbox first")
            .entry(folder.to_string())
            .or_default()
            .insert(uid, flags.iter().map(|f| f.to_string()).collect());
        self.mail_dates.lock().unwrap().insert((folder.to_string(), uid), (internal, saved));
    }

    /// Whether the server keeps save dates (SAVEDATE; off by default).
    pub fn set_savedate(&self, on: bool) {
        *self.savedate.lock().unwrap() = on;
    }

    /// Whether the server has UIDPLUS (on by default).
    pub fn set_uidplus(&self, on: bool) {
        *self.uidplus.lock().unwrap() = on;
    }

    /// The stateful mailbox as it is now.
    pub fn mailbox(&self) -> Mailboxes {
        self.mailboxes.lock().unwrap().clone().unwrap_or_default()
    }

    /// Storing keywords on any of these UIDs fails.
    pub fn fail_store_for(&self, uids: &[u32]) {
        self.failing_store_uids.lock().unwrap().extend(uids);
    }

    /// Let `n` more moves work, then fail them (`None`: no limit).
    pub fn moves_until_failure(&self, n: Option<usize>) {
        *self.moves_left.lock().unwrap() = n;
    }

    /// `append_import` refuses messages containing `marker` (NO, for good).
    pub fn refuse_appends_containing(&self, marker: &str) {
        self.refused_appends.lock().unwrap().push(marker.to_string());
    }

    /// `append_import` answers without APPENDUID.
    pub fn without_appenduid(self) -> Self {
        *self.no_appenduid.lock().unwrap() = true;
        self
    }

    /// The `fetch_body` calls so far: (folder, uid).
    pub fn fetch_body_calls(&self) -> Vec<(String, u32)> {
        self.body_fetches.lock().unwrap().clone()
    }

    /// A folder that does not exist until it is created.
    pub fn with_missing_folder(self, folder: &str) -> Self {
        self.missing_folders.lock().unwrap().push(folder.to_string());
        self
    }

    /// Messages in `folder` that carry `keyword` on the server (whether or
    /// not Rav has them cached).
    pub fn with_server_keyword(self, folder: &str, keyword: &str, uids: impl IntoIterator<Item = u32>) -> Self {
        self.server_keywords
            .lock()
            .unwrap()
            .entry((folder.to_string(), keyword.to_ascii_lowercase()))
            .or_default()
            .extend(uids);
        self
    }

    /// A message with this Message-ID is in `folder` on the server.
    pub fn with_server_message_id(self, folder: &str, message_id: &str) -> Self {
        self.server_message_ids.lock().unwrap().push((folder.to_string(), message_id.to_string()));
        self
    }

    /// A message now on the "server": `find_uids_by_message_id` finds its
    /// Message-ID in `folder` (as UID 1) and `fetch_headers_basic` returns
    /// `header` (give it UID 1).
    pub fn add_server_message(&self, folder: &str, header: ImapMessageHeader) {
        if let Some(id) = &header.message_id {
            self.server_message_ids.lock().unwrap().push((folder.to_string(), id.clone()));
        }
        self.headers.lock().unwrap().push(header);
    }

    /// The messages of `folder` with this Message-ID are gone from the "server".
    pub fn remove_server_message(&self, folder: &str, message_id: &str) {
        self.server_message_ids.lock().unwrap().retain(|(f, m)| !(f == folder && m == message_id));
    }

    /// Pre-load folders that `list_folders` will return.
    pub fn with_folders(self, folders: Vec<ImapFolder>) -> Self {
        *self.folders.lock().unwrap() = folders;
        self
    }

    /// Pre-load message headers that `fetch_headers` will return.
    pub fn with_headers(self, headers: Vec<ImapMessageHeader>) -> Self {
        *self.headers.lock().unwrap() = headers;
        self
    }

    /// Pre-load a folder status that `folder_status` will return.
    #[allow(dead_code)]
    pub fn with_folder_status(self, status: FolderStatus) -> Self {
        *self.folder_status.lock().unwrap() = Some(status);
        self
    }

    /// Pre-load an extended folder status that `folder_status_extended` will return.
    #[allow(dead_code)]
    pub fn with_folder_status_extended(self, status: FolderStatusExtended) -> Self {
        *self.folder_status_ext.lock().unwrap() = Some(status);
        self
    }

    /// What the server's full-text search (`search_text`) finds.
    pub fn with_search_hits(self, hits: Vec<(String, u32)>) -> Self {
        *self.search_hits.lock().unwrap() = hits;
        self
    }

    /// Pre-load message bodies that `fetch_body` will match against by UID.
    pub fn with_bodies(self, bodies: Vec<ImapMessageBody>) -> Self {
        *self.bodies.lock().unwrap() = bodies;
        self
    }

    /// Make `fetch_headers` fail for any UID set containing one of these.
    pub fn with_unparseable_uids(self, uids: Vec<u32>) -> Self {
        *self.unparseable_uids.lock().unwrap() = uids;
        self
    }

    /// Folders where `store_keywords` refuses to add keywords.
    pub fn with_unopenable_folders(self, folders: &[&str]) -> Self {
        *self.unopenable_folders.lock().unwrap() = folders.iter().map(|f| f.to_string()).collect();
        self
    }

    pub fn with_keywordless_folders(self, folders: &[&str]) -> Self {
        *self.keywordless_folders.lock().unwrap() = folders.iter().map(|f| f.to_string()).collect();
        self
    }

    /// Moves report these (source, destination) UIDs, as a UIDPLUS server does.
    pub fn with_copyuid(self, pairs: Vec<(u32, u32)>) -> Self {
        *self.copyuid.lock().unwrap() = pairs;
        self
    }

    /// `find_uid_by_message_id` finds this UID.
    pub fn with_message_id_uid(self, uid: u32) -> Self {
        *self.message_id_uid.lock().unwrap() = Some(uid);
        self
    }

    /// Make every subsequent call return this error.
    pub fn with_error(self, error: ImapError) -> Self {
        *self.should_fail.lock().unwrap() = Some(error);
        self
    }

    /// From now on fail every call with this error (`None`: work again).
    pub fn fail_with(&self, error: Option<ImapError>) {
        *self.should_fail.lock().unwrap() = error;
    }
}

/// Whether `uid` is in an IMAP UID set such as `"1:5,9,20:*"`.
fn uid_set_contains(uid_set: &str, uid: u32) -> bool {
    uid_set.split(',').any(|part| match part.split_once(':') {
        Some((lo, hi)) => {
            let lo: u32 = lo.parse().unwrap_or(u32::MAX);
            let hi: u32 = if hi == "*" { u32::MAX } else { hi.parse().unwrap_or(0) };
            (lo.min(hi)..=lo.max(hi)).contains(&uid)
        }
        None => part == "*" || part.parse::<u32>().ok() == Some(uid),
    })
}

/// Helper to clone an `ImapError` for the mock (the real errors are not
/// `Clone`, so we reconstruct them).
fn clone_error(err: &ImapError) -> ImapError {
    match err {
        ImapError::ConnectionFailed(msg) => ImapError::ConnectionFailed(msg.clone()),
        ImapError::AuthenticationFailed => ImapError::AuthenticationFailed,
        ImapError::FolderNotFound(name) => ImapError::FolderNotFound(name.clone()),
        ImapError::MessageNotFound { uid, folder } => ImapError::MessageNotFound {
            uid: *uid,
            folder: folder.clone(),
        },
        ImapError::ProtocolError(msg) => ImapError::ProtocolError(msg.clone()),
    }
}

#[async_trait]
impl ImapClient for MockImapClient {
    async fn search_text(
        &self,
        creds: &ImapCredentials,
        folders: &[String],
        _words: &[String],
        _per_folder: usize,
    ) -> Result<Vec<(String, u32)>, ImapError> {
        self.note_login(creds);
        *self.text_searches.lock().unwrap() += 1;
        Ok(self.search_hits.lock().unwrap().iter().filter(|(f, _)| folders.contains(f)).cloned().collect())
    }

    async fn list_folders(
        &self,
        creds: &ImapCredentials,
    ) -> Result<Vec<ImapFolder>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        {
            let mut n = self.list_failures.lock().unwrap();
            if *n > 0 {
                *n -= 1;
                return Err(ImapError::ConnectionFailed(ConnectError::Unreachable));
            }
        }
        if let Some(boxes) = self.mailboxes.lock().unwrap().as_ref() {
            let preset = self.folders.lock().unwrap();
            return Ok(boxes
                .keys()
                .map(|name| ImapFolder {
                    name: name.clone(),
                    delimiter: Some("/".into()),
                    attributes: preset.iter().find(|f| &f.name == name).map(|f| f.attributes.clone()).unwrap_or_default(),
                })
                .collect());
        }
        Ok(self.folders.lock().unwrap().clone())
    }

    async fn folder_status(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
    ) -> Result<FolderStatus, ImapError> {
        self.note_login(creds);
        {
            let fail = self.should_fail.lock().unwrap();
            if let Some(ref err) = *fail {
                return Err(clone_error(err));
            }
        }
        {
            let status = self.folder_status.lock().unwrap();
            if let Some(ref s) = *status {
                return Ok(s.clone());
            }
        }
        // Derive from headers (separate lock scope).
        let headers = self.headers.lock().unwrap();
        let exists = headers.len() as u32;
        let uid_next = headers.iter().map(|h| h.uid).max().unwrap_or(0) + 1;
        Ok(FolderStatus {
            uid_validity: 1,
            exists,
            uid_next,
        })
    }

    async fn fetch_headers(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        uid_range: &str,
    ) -> Result<Vec<ImapMessageHeader>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if self.unparseable_uids.lock().unwrap().iter().any(|uid| uid_set_contains(uid_range, *uid)) {
            return Err(ImapError::ConnectionFailed(ConnectError::Unreachable));
        }
        Ok(self.headers.lock().unwrap().iter().filter(|h| uid_set_contains(uid_range, h.uid)).cloned().collect())
    }

    async fn fetch_headers_basic(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        uid_range: &str,
    ) -> Result<Vec<ImapMessageHeader>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(self
            .headers
            .lock()
            .unwrap()
            .iter()
            .filter(|h| uid_set_contains(uid_range, h.uid))
            .map(|h| ImapMessageHeader { has_attachments: false, ..h.clone() })
            .collect())
    }

    async fn fetch_body(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        uid: u32,
    ) -> Result<ImapMessageBody, ImapError> {
        self.note_login(creds);
        self.body_fetches.lock().unwrap().push((_folder.to_string(), uid));
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        let bodies = self.bodies.lock().unwrap();
        bodies
            .iter()
            .find(|b| b.uid == uid)
            .cloned()
            .ok_or_else(|| ImapError::MessageNotFound {
                uid,
                folder: _folder.to_string(),
            })
    }

    async fn add_flags(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        _uid: u32,
        _flags: &[&str],
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(())
    }

    async fn remove_flags(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        _uid: u32,
        _flags: &[&str],
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(())
    }

    async fn set_flags(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        _uid: u32,
        _flags: &[&str],
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(())
    }

    async fn move_message(
        &self,
        creds: &ImapCredentials,
        _from_folder: &str,
        uid: u32,
        _to_folder: &str,
    ) -> Result<Option<u32>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(crate::imap::copyuid::lookup(&self.copyuid.lock().unwrap(), uid))
    }

    async fn find_uid_by_message_id(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        _message_id: &str,
    ) -> Result<Option<u32>, ImapError> {
        self.note_login(creds);
        *self.message_id_searches.lock().unwrap() += 1;
        Ok(*self.message_id_uid.lock().unwrap())
    }

    async fn expunge_message(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        _uid: u32,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(())
    }

    async fn add_flags_bulk(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        uids: &[u32],
        flags: &[&str],
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        self.flag_changes.lock().unwrap().push((folder.to_string(), uids.to_vec(), flags.iter().map(|f| f.to_string()).collect(), true));
        Ok(())
    }

    async fn remove_flags_bulk(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        uids: &[u32],
        flags: &[&str],
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        self.flag_changes.lock().unwrap().push((folder.to_string(), uids.to_vec(), flags.iter().map(|f| f.to_string()).collect(), false));
        Ok(())
    }

    async fn store_keywords(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        uids: &[u32],
        keywords: &[&str],
        add: bool,
    ) -> Result<bool, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if add && self.keywordless_folders.lock().unwrap().iter().any(|f| f == folder) {
            return Ok(false);
        }
        if uids.iter().any(|u| self.failing_store_uids.lock().unwrap().contains(u)) {
            return Err(ImapError::ProtocolError("NO [LIMIT] Too many keywords".into()));
        }
        if let Some(boxes) = self.mailboxes.lock().unwrap().as_mut() {
            let mbox = boxes.get_mut(folder).ok_or_else(|| ImapError::FolderNotFound(folder.to_string()))?;
            for uid in uids {
                if let Some(flags) = mbox.get_mut(uid) {
                    for kw in keywords {
                        flags.retain(|f| !f.eq_ignore_ascii_case(kw));
                        if add {
                            flags.push(kw.to_string());
                        }
                    }
                }
            }
        }
        self.keyword_stores.lock().unwrap().push((
            folder.to_string(),
            uids.to_vec(),
            keywords.iter().map(|k| k.to_string()).collect(),
            add,
        ));
        let mut server = self.server_keywords.lock().unwrap();
        for kw in keywords {
            let set = server.entry((folder.to_string(), kw.to_ascii_lowercase())).or_default();
            for uid in uids {
                if add {
                    set.insert(*uid);
                } else {
                    set.remove(uid);
                }
            }
        }
        Ok(true)
    }

    async fn search_keyword(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        keyword: &str,
    ) -> Result<Vec<u32>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if let Some(boxes) = self.mailboxes.lock().unwrap().as_ref() {
            let mbox = boxes.get(folder).ok_or_else(|| ImapError::FolderNotFound(folder.to_string()))?;
            return Ok(mbox.iter().filter(|(_, f)| f.iter().any(|f| f.eq_ignore_ascii_case(keyword))).map(|(u, _)| *u).collect());
        }
        Ok(self
            .server_keywords
            .lock()
            .unwrap()
            .get(&(folder.to_string(), keyword.to_ascii_lowercase()))
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default())
    }

    async fn move_message_bulk(
        &self,
        creds: &ImapCredentials,
        from_folder: &str,
        uids: &[u32],
        to_folder: &str,
    ) -> Result<Vec<(u32, u32)>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if let Some(boxes) = self.mailboxes.lock().unwrap().as_mut() {
            if let Some(left) = self.moves_left.lock().unwrap().as_mut() {
                if *left == 0 {
                    return Err(ImapError::ConnectionFailed(ConnectError::Unreachable));
                }
                *left -= 1;
            }
            if !boxes.contains_key(to_folder) {
                return Err(ImapError::FolderNotFound(to_folder.to_string()));
            }
            let src = boxes.get_mut(from_folder).ok_or_else(|| ImapError::FolderNotFound(from_folder.to_string()))?;
            if *self.copy_then_fail.lock().unwrap() {
                let copied: Vec<Vec<String>> = uids.iter().filter_map(|u| src.get(u).cloned()).collect();
                let dest = boxes.get_mut(to_folder).expect("checked");
                let first = dest.keys().max().copied().unwrap_or(0) + 1;
                for (next, flags) in (first..).zip(copied) {
                    dest.insert(next, flags);
                }
                self.moves.lock().unwrap().push((from_folder.to_string(), uids.to_vec(), to_folder.to_string()));
                return Err(crate::imap::client::copied_not_removed(to_folder, "NO STORE failed"));
            }
            let taken: Vec<(u32, Vec<String>)> = uids.iter().filter_map(|u| src.remove(u).map(|f| (*u, f))).collect();
            let dest = boxes.get_mut(to_folder).expect("checked");
            let first = dest.keys().max().copied().unwrap_or(0) + 1;
            let mut pairs = Vec::new();
            for (next, (uid, flags)) in (first..).zip(taken) {
                dest.insert(next, flags);
                pairs.push((uid, next));
            }
            self.moves.lock().unwrap().push((from_folder.to_string(), uids.to_vec(), to_folder.to_string()));
            return Ok(pairs);
        }
        Ok(self.copyuid.lock().unwrap().iter().copied().filter(|(s, _)| uids.contains(s)).collect())
    }

    async fn expunge_message_bulk(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        uids: &[u32],
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if let Some(mbox) = self.mailboxes.lock().unwrap().as_mut().and_then(|b| b.get_mut(folder)) {
            mbox.retain(|uid, _| !uids.contains(uid));
        }
        Ok(())
    }

    async fn expire_before(&self, creds: &ImapCredentials, folder: &str, before: chrono::NaiveDate, remove: bool) -> Result<Expiry, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        self.expire_calls.lock().unwrap().push((folder.to_string(), before, remove));
        let by_save_date = *self.savedate.lock().unwrap();
        let uidplus = *self.uidplus.lock().unwrap();
        let dates = self.mail_dates.lock().unwrap();
        let mut boxes = self.mailboxes.lock().unwrap();
        let Some(mbox) = boxes.as_mut().and_then(|b| b.get_mut(folder)) else {
            return Err(ImapError::FolderNotFound(folder.to_string()));
        };
        let old = |uid: &u32| match dates.get(&(folder.to_string(), *uid)) {
            Some((internal, saved)) => (if by_save_date { saved.unwrap_or(*internal) } else { *internal }) < before,
            None => false,
        };
        let uids: Vec<u32> = mbox.keys().copied().filter(old).collect();
        if remove && !uids.is_empty() {
            if !uidplus && mbox.iter().any(|(uid, flags)| !uids.contains(uid) && flags.iter().any(|f| f == "\\Deleted")) {
                return Err(ImapError::ProtocolError(EXPIRE_UNSAFE.to_string()));
            }
            mbox.retain(|uid, _| !uids.contains(uid));
        }
        Ok(Expiry { uids, by_save_date })
    }

    async fn expunge_through(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        last_uid: u32,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if let Some(mbox) = self.mailboxes.lock().unwrap().as_mut().and_then(|b| b.get_mut(folder)) {
            mbox.retain(|uid, _| *uid > last_uid);
        }
        Ok(())
    }

    async fn append_message(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        message_bytes: &[u8],
        _flags: &[&str],
        message_id: Option<&str>,
    ) -> Result<Option<u32>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        self.appended
            .lock()
            .unwrap()
            .push((folder.to_string(), message_bytes.to_vec()));
        let uid = if message_id.is_some() {
            let mut next = self.next_uid.lock().unwrap();
            let uid = *next;
            *next += 1;
            Some(uid)
        } else {
            None
        };
        Ok(uid)
    }

    async fn append_located(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        message_bytes: &[u8],
        _flags: &[&str],
    ) -> Result<Option<(u32, u32)>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        self.appended.lock().unwrap().push((folder.to_string(), message_bytes.to_vec()));
        let mut next = self.next_uid.lock().unwrap();
        let uid = *next;
        *next += 1;
        let validity = self.uid_validities.lock().unwrap().get(folder).copied().unwrap_or(1);
        Ok(Some((validity, uid)))
    }

    async fn find_uids_by_message_id(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        message_id: &str,
    ) -> Result<Vec<u32>, ImapError> {
        self.note_login(creds);
        let found = self.server_message_ids.lock().unwrap().iter().any(|(f, m)| f == folder && m == message_id);
        Ok(if found { vec![1] } else { vec![] })
    }

    async fn append_dated(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        message_bytes: &[u8],
        flags: &[&str],
        date: Option<&str>,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if self.missing_folders.lock().unwrap().iter().any(|f| f == folder) {
            return Err(ImapError::ProtocolError("NO [TRYCREATE] Mailbox does not exist".into()));
        }
        self.appended_dated.lock().unwrap().push((
            folder.to_string(),
            message_bytes.to_vec(),
            flags.iter().map(|f| f.to_string()).collect(),
            date.map(str::to_string),
        ));
        Ok(())
    }

    async fn append_import(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        message_bytes: &[u8],
        flags: &[&str],
        date: Option<&str>,
    ) -> Result<Option<u32>, ImapError> {
        self.note_login(creds);
        if self.refused_appends.lock().unwrap().iter().any(|m| message_bytes.windows(m.len()).any(|w| w == m.as_bytes())) {
            return Err(ImapError::ProtocolError("NO Message refused".into()));
        }
        self.append_dated(creds, folder, message_bytes, flags, date).await?;
        if *self.no_appenduid.lock().unwrap() {
            return Ok(None);
        }
        let mut next = self.next_uid.lock().unwrap();
        let uid = *next;
        *next += 1;
        Ok(Some(uid))
    }

    async fn permanent_flags(&self, creds: &ImapCredentials, folder: &str) -> Result<Vec<String>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if self.unopenable_folders.lock().unwrap().iter().any(|f| f == folder) {
            return Err(ImapError::ProtocolError("NO Mailbox name not allowed".into()));
        }
        let keywordless = self.keywordless_folders.lock().unwrap().iter().any(|f| f == folder);
        Ok(if keywordless { vec!["\\Seen".into(), "\\Flagged".into()] } else { vec!["\\Seen".into(), "\\*".into()] })
    }

    async fn find_uids_by_header(&self, creds: &ImapCredentials, folder: &str, name: &str, value: &str) -> Result<Vec<u32>, ImapError> {
        self.note_login(creds);
        let line = format!("{name}: {value}\r\n");
        let found = self
            .appended_dated
            .lock()
            .unwrap()
            .iter()
            .any(|(f, m, _, _)| f == folder && m.windows(line.len()).any(|w| w == line.as_bytes()));
        Ok(if found { vec![1] } else { vec![] })
    }

    async fn create_folder(
        &self,
        creds: &ImapCredentials,
        folder_name: &str,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        self.missing_folders.lock().unwrap().retain(|f| f != folder_name);
        self.created_folders.lock().unwrap().push(folder_name.to_string());
        if let Some(boxes) = self.mailboxes.lock().unwrap().as_mut() {
            boxes.entry(folder_name.to_string()).or_default();
        }
        Ok(())
    }

    async fn rename_folder(
        &self,
        creds: &ImapCredentials,
        _from: &str,
        _to: &str,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(())
    }

    async fn delete_folder(
        &self,
        creds: &ImapCredentials,
        folder_name: &str,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if let Some(boxes) = self.mailboxes.lock().unwrap().as_mut() {
            boxes.remove(folder_name).ok_or_else(|| ImapError::FolderNotFound(folder_name.to_string()))?;
            self.deleted_folders.lock().unwrap().push(folder_name.to_string());
        }
        Ok(())
    }

    async fn subscribe_folder(
        &self,
        creds: &ImapCredentials,
        _folder_name: &str,
        _subscribe: bool,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(())
    }

    async fn fetch_uids_and_flags(
        &self,
        creds: &ImapCredentials,
        folder: &str,
    ) -> Result<Vec<(u32, Vec<String>)>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        if let Some(boxes) = self.mailboxes.lock().unwrap().as_ref() {
            let mbox = boxes.get(folder).ok_or_else(|| ImapError::FolderNotFound(folder.to_string()))?;
            return Ok(mbox.iter().map(|(u, f)| (*u, f.clone())).collect());
        }
        let headers = self.headers.lock().unwrap();
        Ok(headers.iter().map(|h| (h.uid, h.flags.clone())).collect())
    }

    async fn folder_status_extended(
        &self,
        creds: &ImapCredentials,
        folder: &str,
    ) -> Result<FolderStatusExtended, ImapError> {
        self.note_login(creds);
        {
            let fail = self.should_fail.lock().unwrap();
            if let Some(ref err) = *fail {
                return Err(clone_error(err));
            }
        }
        let mut status = match self.folder_status_ext.lock().unwrap().clone() {
            Some(s) => s,
            None => {
                // Derive from headers.
                let headers = self.headers.lock().unwrap();
                let exists = headers.len() as u32;
                let uid_next = headers.iter().map(|h| h.uid).max().unwrap_or(0) + 1;
                FolderStatusExtended { uid_validity: 1, exists, uid_next, unseen: 0, highest_modseq: 0 }
            }
        };
        if let Some(mbox) = self.mailboxes.lock().unwrap().as_ref().and_then(|b| b.get(folder)) {
            status.exists = mbox.len() as u32;
            status.uid_next = mbox.keys().max().copied().unwrap_or(0) + 1;
        }
        if let Some(v) = self.uid_validities.lock().unwrap().get(folder) {
            status.uid_validity = *v;
        }
        Ok(status)
    }

    async fn fetch_changed_flags(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
        _since_modseq: u64,
    ) -> Result<(Vec<(u32, Vec<String>)>, u64), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        // In mock, return all headers as "changed" with modseq 0.
        let headers = self.headers.lock().unwrap();
        let items: Vec<(u32, Vec<String>)> = headers.iter().map(|h| (h.uid, h.flags.clone())).collect();
        Ok((items, 0))
    }

    async fn get_quota(
        &self,
        creds: &ImapCredentials,
    ) -> Result<Option<MailboxQuota>, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(None)
    }

    async fn fetch_folder_size(
        &self,
        creds: &ImapCredentials,
        _folder: &str,
    ) -> Result<u64, ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        Ok(0)
    }

    async fn mark_all_read(
        &self,
        creds: &ImapCredentials,
        folder: &str,
    ) -> Result<(), ImapError> {
        self.note_login(creds);
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        self.marked_all_read.lock().unwrap().push(folder.to_string());
        Ok(())
    }

    async fn fetch_raw_bytes(
        &self,
        creds: &ImapCredentials,
        folder: &str,
        uid: u32,
    ) -> Result<Vec<u8>, ImapError> {
        self.note_login(creds);
        self.raw_fetches.lock().unwrap().push((folder.to_string(), uid));
        if let Some(ref err) = *self.should_fail.lock().unwrap() {
            return Err(clone_error(err));
        }
        let raw = self.raw_messages.lock().unwrap();
        if !raw.is_empty() {
            return raw.get(&(folder.to_string(), uid)).cloned().ok_or(ImapError::MessageNotFound { folder: folder.to_string(), uid });
        }
        Ok(b"From: test@example.com\r\nSubject: Test\r\n\r\nBody".to_vec())
    }
}

// -----------------------------------------------------------------------
// Tests
// -----------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Convenience helper to build dummy credentials for tests.
    fn test_creds() -> ImapCredentials {
        ImapCredentials {
            host: "imap.example.com".to_string(),
            port: 993,
            tls: true,
            email: "user@example.com".to_string(),
            password: crate::test_support::FAKE_PASSWORD.to_string(),
        }
    }

    #[tokio::test]
    async fn mock_list_folders_returns_preloaded_data() {
        let mock = MockImapClient::new().with_folders(vec![
            ImapFolder {
                name: "INBOX".to_string(),
                delimiter: Some("/".to_string()),
                attributes: vec!["\\HasNoChildren".to_string()],
            },
            ImapFolder {
                name: "Sent".to_string(),
                delimiter: Some("/".to_string()),
                attributes: vec![],
            },
        ]);

        let folders = mock.list_folders(&test_creds()).await.unwrap();
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].name, "INBOX");
        assert_eq!(folders[1].name, "Sent");
    }

    #[tokio::test]
    async fn mock_fetch_headers_returns_preloaded_data() {
        let mock = MockImapClient::new().with_headers(vec![ImapMessageHeader {
            uid: 42,
            subject: Some("Hello".to_string()),
            from: vec![EmailAddress {
                name: Some("Alice".to_string()),
                address: "alice@example.com".to_string(),
            }],
            to: vec![EmailAddress {
                name: None,
                address: "bob@example.com".to_string(),
            }],
            date: Some("Mon, 1 Jan 2024 00:00:00 +0000".to_string()),
            date_epoch: 1704067200,
            flags: vec!["\\Seen".to_string()],
            has_attachments: false,
            size: 1024,
            message_id: None,
            in_reply_to: None,
            references: None,
            cc: vec![],
            reaction: None,
            fetched_from: None,
            delivered_to: vec![], arrived: None,
        }]);

        let headers = mock
            .fetch_headers(&test_creds(), "INBOX", "1:*")
            .await
            .unwrap();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].uid, 42);
        assert_eq!(headers[0].subject.as_deref(), Some("Hello"));
    }

    #[tokio::test]
    async fn mock_fetch_body_returns_matching_uid() {
        let mock = MockImapClient::new().with_bodies(vec![
            ImapMessageBody {
                uid: 1,
                text_plain: Some("First message".to_string()),
                text_html: None,
                attachments: vec![],
                raw_headers: String::new(),
                pgp_status: None,
            },
            ImapMessageBody {
                uid: 2,
                text_plain: None,
                text_html: Some("<p>Second</p>".to_string()),
                attachments: vec![ImapAttachment {
                    filename: Some("doc.pdf".to_string()),
                    content_type: "application/pdf".to_string(),
                    size: 1024,
                    data: vec![0u8; 1024],
                    content_id: None,
                }],
                raw_headers: String::new(),
                pgp_status: None,
            },
        ]);

        let body = mock.fetch_body(&test_creds(), "INBOX", 2).await.unwrap();
        assert_eq!(body.uid, 2);
        assert!(body.text_html.is_some());
        assert_eq!(body.attachments.len(), 1);
        assert_eq!(body.attachments[0].filename.as_deref(), Some("doc.pdf"));
    }

    #[tokio::test]
    async fn mock_fetch_body_returns_not_found_for_missing_uid() {
        let mock = MockImapClient::new().with_bodies(vec![ImapMessageBody {
            uid: 1,
            text_plain: Some("only message".to_string()),
            text_html: None,
            attachments: vec![],
            raw_headers: String::new(),
            pgp_status: None,
        }]);

        let err = mock
            .fetch_body(&test_creds(), "INBOX", 999)
            .await
            .unwrap_err();
        match err {
            ImapError::MessageNotFound { uid, folder } => {
                assert_eq!(uid, 999);
                assert_eq!(folder, "INBOX");
            }
            other => panic!("Expected MessageNotFound, got: {other}"),
        }
    }

    #[tokio::test]
    async fn mock_with_error_overrides_all_methods() {
        let mock = MockImapClient::new()
            .with_folders(vec![ImapFolder {
                name: "INBOX".to_string(),
                delimiter: None,
                attributes: vec![],
            }])
            .with_error(ImapError::AuthenticationFailed);

        let err = mock.list_folders(&test_creds()).await.unwrap_err();
        assert!(matches!(err, ImapError::AuthenticationFailed));

        let err = mock
            .fetch_headers(&test_creds(), "INBOX", "1:*")
            .await
            .unwrap_err();
        assert!(matches!(err, ImapError::AuthenticationFailed));

        let err = mock
            .set_flags(&test_creds(), "INBOX", 1, &["\\Seen"])
            .await
            .unwrap_err();
        assert!(matches!(err, ImapError::AuthenticationFailed));

        let err = mock
            .move_message(&test_creds(), "INBOX", 1, "Trash")
            .await
            .unwrap_err();
        assert!(matches!(err, ImapError::AuthenticationFailed));

        let err = mock
            .expunge_message(&test_creds(), "INBOX", 1)
            .await
            .unwrap_err();
        assert!(matches!(err, ImapError::AuthenticationFailed));
    }

    #[tokio::test]
    async fn mock_set_flags_succeeds_without_error() {
        let mock = MockImapClient::new();
        let result = mock
            .set_flags(&test_creds(), "INBOX", 1, &["\\Seen", "\\Flagged"])
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn mock_move_message_succeeds_without_error() {
        let mock = MockImapClient::new();
        let result = mock
            .move_message(&test_creds(), "INBOX", 1, "Archive")
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn mock_expunge_message_succeeds_without_error() {
        let mock = MockImapClient::new();
        let result = mock.expunge_message(&test_creds(), "Trash", 5).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn real_imap_client_connection_fails_with_bad_host() {
        let client = RealImapClient::new(std::sync::Arc::new(crate::mail_transport::MailTransport {
            imap_connector: async_native_tls::TlsConnector::new(),
            imap_connect_host: "127.0.0.1".to_string(),
            smtp_connect_host: "127.0.0.1".to_string(),
            smtp_tls_params: None,
            imap_host: Some("imap.example.com".to_string()),
            smtp_host: None,
        }));
        let creds = test_creds();

        let err = client.list_folders(&creds).await.unwrap_err();
        // With a fake host the connection should fail.
        assert!(
            matches!(err, ImapError::ConnectionFailed(_)),
            "Expected ConnectionFailed, got: {err}"
        );
    }

    #[tokio::test]
    async fn imap_error_display_formats_correctly() {
        let cases: Vec<(ImapError, &str)> = vec![
            (
                ImapError::ConnectionFailed(ConnectError::Timeout),
                "Connection timed out - the server did not respond",
            ),
            (ImapError::AuthenticationFailed, "Authentication failed"),
            (
                ImapError::FolderNotFound("Drafts".to_string()),
                "Folder not found: Drafts",
            ),
            (
                ImapError::MessageNotFound {
                    uid: 7,
                    folder: "INBOX".to_string(),
                },
                "Message UID 7 not found in folder INBOX",
            ),
            (
                ImapError::ProtocolError("unexpected EOF".to_string()),
                "Protocol error: unexpected EOF",
            ),
        ];

        for (err, expected) in cases {
            assert_eq!(err.to_string(), expected);
        }
    }

    #[tokio::test]
    async fn email_address_serializes_and_deserializes() {
        let addr = EmailAddress {
            name: Some("Test User".to_string()),
            address: "test@example.com".to_string(),
        };

        let json = serde_json::to_string(&addr).unwrap();
        let deserialized: EmailAddress = serde_json::from_str(&json).unwrap();
        assert_eq!(addr, deserialized);
    }

    #[tokio::test]
    async fn mock_append_message_succeeds() {
        let mock = MockImapClient::new();
        let result = mock
            .append_message(&test_creds(), "Sent", b"From: test\r\n\r\nBody", &["\\Seen"], None)
            .await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), None);
    }

    #[tokio::test]
    async fn mock_append_captures_data() {
        let mock = MockImapClient::new();
        mock.append_message(&test_creds(), "Sent", b"test message", &["\\Seen"], None)
            .await
            .unwrap();
        let appended = mock.appended.lock().unwrap();
        assert_eq!(appended.len(), 1);
        assert_eq!(appended[0].0, "Sent");
        assert_eq!(appended[0].1, b"test message");
    }

    #[tokio::test]
    async fn mock_append_returns_uid_when_message_id_given() {
        let mock = MockImapClient::new();
        let uid = mock
            .append_message(&test_creds(), "Drafts", b"From: test\r\n\r\nBody", &["\\Draft"], Some("<abc@draft>"))
            .await
            .unwrap();
        assert_eq!(uid, Some(1));
        let uid2 = mock
            .append_message(&test_creds(), "Drafts", b"From: test\r\n\r\nBody", &["\\Draft"], Some("<abc@draft>"))
            .await
            .unwrap();
        assert_eq!(uid2, Some(2));
    }

    #[tokio::test]
    async fn mock_empty_returns_empty_collections() {
        let mock = MockImapClient::new();
        let creds = test_creds();

        let folders = mock.list_folders(&creds).await.unwrap();
        assert!(folders.is_empty());

        let headers = mock.fetch_headers(&creds, "INBOX", "1:*").await.unwrap();
        assert!(headers.is_empty());
    }

    #[tokio::test]
    async fn mock_create_folder_succeeds() {
        let mock = MockImapClient::new();
        let result = mock.create_folder(&test_creds(), "NewFolder").await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn mock_rename_folder_succeeds() {
        let mock = MockImapClient::new();
        let result = mock
            .rename_folder(&test_creds(), "OldName", "NewName")
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn mock_delete_folder_succeeds() {
        let mock = MockImapClient::new();
        let result = mock.delete_folder(&test_creds(), "OldFolder").await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn mock_subscribe_folder_succeeds() {
        let mock = MockImapClient::new();
        let result = mock
            .subscribe_folder(&test_creds(), "SomeFolder", true)
            .await;
        assert!(result.is_ok());

        let result = mock
            .subscribe_folder(&test_creds(), "SomeFolder", false)
            .await;
        assert!(result.is_ok());
    }

    // -------------------------------------------------------------------
    // Integration tests (run manually against a real IMAP server)
    // -------------------------------------------------------------------
    //
    //   cargo test --manifest-path backend/Cargo.toml real_imap -- --ignored
    //
    // Required env vars:
    //   TEST_IMAP_HOST     (e.g. "imap.gmail.com")
    //   TEST_IMAP_PORT     (e.g. "993")
    //   TEST_IMAP_EMAIL    (e.g. "you@gmail.com")
    //   TEST_IMAP_PASSWORD (e.g. "app-password")
    //   TEST_IMAP_TLS      (e.g. "true")

    fn real_creds() -> Option<ImapCredentials> {
        let host = std::env::var("TEST_IMAP_HOST").ok()?;
        let port: u16 = std::env::var("TEST_IMAP_PORT")
            .ok()?
            .parse()
            .ok()?;
        let email = std::env::var("TEST_IMAP_EMAIL").ok()?;
        let password = std::env::var("TEST_IMAP_PASSWORD").ok()?;
        let tls = std::env::var("TEST_IMAP_TLS")
            .unwrap_or_else(|_| "true".to_string())
            .parse()
            .unwrap_or(true);
        Some(ImapCredentials {
            host,
            port,
            tls,
            email,
            password,
        })
    }

    #[tokio::test]
    #[ignore] // Run manually: cargo test real_imap_list_folders -- --ignored
    async fn real_imap_list_folders() {
        let creds = real_creds().expect("TEST_IMAP_* env vars required");
        let client = RealImapClient::new(std::sync::Arc::new(crate::mail_transport::MailTransport {
            imap_connector: async_native_tls::TlsConnector::new(),
            imap_connect_host: "127.0.0.1".to_string(),
            smtp_connect_host: "127.0.0.1".to_string(),
            smtp_tls_params: None,
            imap_host: None,
            smtp_host: None,
        }));
        let folders = client.list_folders(&creds).await.unwrap();
        assert!(!folders.is_empty(), "expected at least one folder");
        let names: Vec<_> = folders.iter().map(|f| f.name.as_str()).collect();
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case("INBOX")),
            "expected INBOX in folder list, got: {names:?}"
        );
    }

    #[tokio::test]
    #[ignore] // Run manually: cargo test real_imap_fetch_headers -- --ignored
    async fn real_imap_fetch_headers() {
        let creds = real_creds().expect("TEST_IMAP_* env vars required");
        let client = RealImapClient::new(std::sync::Arc::new(crate::mail_transport::MailTransport {
            imap_connector: async_native_tls::TlsConnector::new(),
            imap_connect_host: "127.0.0.1".to_string(),
            smtp_connect_host: "127.0.0.1".to_string(),
            smtp_tls_params: None,
            imap_host: None,
            smtp_host: None,
        }));
        let headers = client
            .fetch_headers(&creds, "INBOX", "1:5")
            .await
            .unwrap();
        // The mailbox might be empty, so we just check it doesn't error.
        for h in &headers {
            assert!(h.uid > 0);
        }
    }

    #[tokio::test]
    #[ignore] // Run manually: cargo test real_imap_fetch_body -- --ignored
    async fn real_imap_fetch_body() {
        let creds = real_creds().expect("TEST_IMAP_* env vars required");
        let client = RealImapClient::new(std::sync::Arc::new(crate::mail_transport::MailTransport {
            imap_connector: async_native_tls::TlsConnector::new(),
            imap_connect_host: "127.0.0.1".to_string(),
            smtp_connect_host: "127.0.0.1".to_string(),
            smtp_tls_params: None,
            imap_host: None,
            smtp_host: None,
        }));

        // First fetch headers to find a UID.
        let headers = client
            .fetch_headers(&creds, "INBOX", "1:1")
            .await
            .unwrap();
        if let Some(h) = headers.first() {
            let body = client.fetch_body(&creds, "INBOX", h.uid).await.unwrap();
            assert_eq!(body.uid, h.uid);
        }
    }
}
