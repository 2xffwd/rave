//! The chat search index: one Tantivy index per user next to the mail index
//! (`DATA_DIR/<user>/tantivy-chat/`), holding the decrypted text of their
//! chat messages and the text of files posted in chats (see
//! `crate::matrix::index`, which fills it).
//!
//! A sibling index rather than a document kind in the mail index: Tantivy
//! cannot add fields to an index, so new chat fields in the mail schema
//! would recreate every user's mail index and rebuild it from the cache
//! (hours for a large mailbox), also for users without chat. Apart, chat
//! can be dropped as a whole when the user disconnects (a directory), and
//! mail search, its ranking and its tests stay as they are.
//!
//! One document per message (`account|event_id`). An edit (`m.replace`)
//! replaces the message's text; whichever text is newest wins, so history
//! read backwards (edits before the message they edit) ends the same as
//! live order. Only the message's sender, in its room, can edit it. A
//! redaction deletes the document (when it comes from the message's room);
//! a redacted edit brings the message's own text back.
//!
//! A file's text is indexed in full, but only its first
//! [`FILE_HEAD_BYTES`] are stored (for snippets): a document written again
//! (an edit, a redacted edit) then holds only that part, and the file is
//! read again ([`ChatIndex::apply_if`] says which).

// Without chat (feature `matrix`) only the tests use it.
#![cfg_attr(not(feature = "matrix"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::ops::Bound;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tantivy::collector::{Count, DocSetCollector, TopDocs};
use tantivy::query::{AllQuery, BooleanQuery, Occur, Query, QueryParser, RangeQuery, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, Schema, Value, FAST, INDEXED, STORED, STRING, TEXT};
use tantivy::{Index, IndexReader, IndexWriter, Order, ReloadPolicy, TantivyDocument, Term};

use super::highlight::{Highlighter, Target};

/// Most body text indexed per message (as the chat timeline caps it).
pub const MAX_BODY: usize = 64 * 1024;
/// File text stored for snippets (the whole text is indexed).
pub const FILE_HEAD_BYTES: usize = 16 * 1024;
/// Longest snippet around a match, in characters.
const SNIPPET_CHARS: usize = 200;
/// Most results on one page.
pub const MAX_LIMIT: usize = 100;

/// Mail search operators that chats do not have: a query using one is
/// a mail query, and chat search answers it with nothing.
const MAIL_ONLY: &[&str] = &[
    "to", "cc", "bcc", "in", "folder", "tag", "label", "has", "is", "subject", "larger", "smaller", "size", "list",
    "deliveredto", "older", "newer", "date",
];

/// A chat message (or the file it carries) as indexed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatDoc {
    /// `main` or `external`.
    pub account: String,
    pub room: String,
    pub room_name: String,
    /// `whatsapp`, `signal`, ..., `matrix`; empty for an internal plain room.
    pub network: String,
    /// The message's event ID (for an edit: the edited message's).
    pub event_id: String,
    pub sender: String,
    pub sender_name: String,
    pub own: bool,
    /// When the message was sent (ms).
    pub ts: i64,
    pub msgtype: String,
    /// Plain text (of the formatted body when there is one).
    pub body: String,
    pub filename: String,
    /// Text Tika extracted from the file; `None`: keep what is indexed.
    /// Read back from the index: its stored first part only.
    pub file_text: Option<String>,
    /// The file's text is longer than what is stored
    /// ([`FILE_HEAD_BYTES`]).
    pub file_cut: bool,
    /// When the text was written: `ts` for the message, the edit's time
    /// for an edit.
    pub content_ts: i64,
    /// From an edit: `ts` and the sender are the edit's until the message
    /// itself is seen.
    pub is_edit: bool,
    /// The edit event whose text `body` is (empty: the message's own).
    pub edit_id: String,
    /// The message's own text (to come back when its edit is redacted);
    /// empty while only an edit is known.
    pub orig_body: String,
    /// A file message's content as JSON (`msgtype`, `body`, `filename`,
    /// `url`/`file`, `info`; see `matrix::index::media_content`), for
    /// Files' *Chat files*; empty for text. An edit that turns a
    /// placeholder into the file brings the file's.
    pub media: String,
}

/// A redaction: delete `event_id` (or bring back the text an edit with this
/// ID replaced), if it is in `room`.
#[derive(Debug, Clone, PartialEq)]
pub struct Removal {
    pub account: String,
    pub room: String,
    pub event_id: String,
}

impl ChatDoc {
    fn key(&self) -> String {
        doc_key(&self.account, &self.event_id)
    }
}

fn doc_key(account: &str, event_id: &str) -> String {
    format!("{account}|{event_id}")
}

/// What to search for.
#[derive(Debug, Clone, Default)]
pub struct ChatQuery {
    /// As typed (free text, `from:`, `after:`, `before:`, `filename:`, `has:`).
    pub text: String,
    pub account: Option<String>,
    pub room: Option<String>,
    pub network: Option<String>,
    /// A Matrix ID (exact) or words of the sender's name.
    pub sender: Option<String>,
    /// Sent at or after / before (ms).
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub offset: usize,
    pub limit: usize,
    /// Best match first instead of newest first.
    pub relevance: bool,
}

/// One search result, with snippets (plain text: from untrusted chats) and
/// `[start, end)` highlight ranges in UTF-16 code units.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ChatHit {
    pub account: String,
    pub room: String,
    pub room_name: String,
    pub network: Option<String>,
    pub event_id: String,
    pub sender: String,
    pub sender_name: String,
    pub own: bool,
    pub ts: i64,
    pub msgtype: String,
    pub snippet: String,
    pub snippet_highlights: Vec<[u32; 2]>,
    pub sender_highlights: Vec<[u32; 2]>,
    pub filename: Option<String>,
    pub filename_highlights: Vec<[u32; 2]>,
    pub file_snippet: Option<String>,
    pub file_highlights: Vec<[u32; 2]>,
    /// A message others deleted that the user kept (`deleted` or
    /// `disappeared`; set by the search route from `db::chat_kept`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<String>,
}

/// The parts of a query: operators taken out, the rest for the parser.
#[derive(Debug, Default, PartialEq)]
pub struct ParsedQuery {
    pub text: String,
    pub from: Option<String>,
    pub filename: Option<String>,
    pub after: Option<i64>,
    pub before: Option<i64>,
    /// `has:file`, `has:image`, ...: the message types wanted (any of them).
    pub msgtypes: Vec<&'static str>,
    /// `-has:...`: message types left out.
    pub not_msgtypes: Vec<&'static str>,
    /// A mail-only operator was used.
    pub mail_only: bool,
}

/// The message types a chat `has:` value stands for; None for one chat does
/// not know (`has:invite` is mail's).
fn has_msgtypes(value: &str) -> Option<&'static [&'static str]> {
    Some(match value.to_ascii_lowercase().as_str() {
        "file" | "files" | "document" => &["m.file"],
        "image" | "images" | "photo" | "photos" | "picture" | "pictures" => &["m.image"],
        "video" | "videos" => &["m.video"],
        "audio" | "voice" => &["m.audio"],
        "media" => &["m.image", "m.video"],
        "attachment" | "attachments" => &["m.file", "m.image", "m.video", "m.audio"],
        _ => return None,
    })
}

/// `YYYY-MM-DD` (or with `/`) as ms at the start of that day (UTC).
fn day_ms(s: &str) -> Option<i64> {
    let d = chrono::NaiveDate::parse_from_str(&s.replace('/', "-"), "%Y-%m-%d").ok()?;
    Some(d.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
}

/// Split a query as typed into free text and the operators chat knows.
pub fn parse_query(q: &str) -> ParsedQuery {
    let mut out = ParsedQuery::default();
    let mut text: Vec<String> = Vec::new();
    // Words, with quoted parts kept whole (quotes included).
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in q.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            cur.push(ch);
        } else if ch.is_whitespace() && !in_quotes {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    for w in words {
        let negated = w.starts_with(['-', '!']);
        let bare = w.trim_start_matches(['-', '!', '+']);
        if let Some((op, value)) = bare.split_once(':')
            && !op.is_empty()
            && op.chars().all(|c| c.is_ascii_alphabetic())
        {
            let op = op.to_ascii_lowercase();
            let value = value.trim_matches('"').to_string();
            match op.as_str() {
                "from" if !value.is_empty() => out.from = Some(value),
                "filename" if !value.is_empty() => out.filename = Some(value),
                "after" => out.after = day_ms(&value),
                "before" => out.before = day_ms(&value),
                "has" if has_msgtypes(&value).is_some() => {
                    let types = has_msgtypes(&value).unwrap_or_default();
                    let into = if negated { &mut out.not_msgtypes } else { &mut out.msgtypes };
                    for t in types {
                        if !into.contains(t) {
                            into.push(t);
                        }
                    }
                }
                _ if MAIL_ONLY.contains(&op.as_str()) => out.mail_only = true,
                // Anything else (a time, a URL): text.
                _ => text.push(w.replace(':', " ")),
            }
            continue;
        }
        // A colon elsewhere (`10:30`, a URL) is not a field for the parser.
        text.push(if w.starts_with('"') { w } else { w.replace(':', " ") });
    }
    out.text = text.join(" ");
    out
}

#[derive(Clone)]
struct Fields {
    key: Field,
    account: Field,
    room: Field,
    room_name: Field,
    network: Field,
    event_id: Field,
    sender: Field,
    sender_name: Field,
    own: Field,
    ts: Field,
    msgtype: Field,
    body: Field,
    filename: Field,
    file_text: Field,
    file_head: Field,
    file_cut: Field,
    content_ts: Field,
    is_edit: Field,
    edit_id: Field,
    orig_body: Field,
    media: Field,
}

fn build_schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let fields = Fields {
        key: b.add_text_field("key", STRING | STORED),
        account: b.add_text_field("account", STRING | STORED),
        room: b.add_text_field("room", STRING | STORED),
        room_name: b.add_text_field("room_name", STORED),
        network: b.add_text_field("network", STRING | STORED),
        event_id: b.add_text_field("event_id", STRING | STORED),
        sender: b.add_text_field("sender", STRING | STORED),
        sender_name: b.add_text_field("sender_name", TEXT | STORED),
        own: b.add_u64_field("own", STORED),
        ts: b.add_i64_field("ts", INDEXED | STORED | FAST),
        msgtype: b.add_text_field("msgtype", STRING | STORED),
        body: b.add_text_field("body", TEXT | STORED),
        filename: b.add_text_field("filename", TEXT | STORED),
        file_text: b.add_text_field("file_text", TEXT),
        file_head: b.add_text_field("file_head", STORED),
        file_cut: b.add_u64_field("file_cut", STORED),
        content_ts: b.add_i64_field("content_ts", STORED),
        is_edit: b.add_u64_field("is_edit", STORED),
        edit_id: b.add_text_field("edit_id", STRING | STORED),
        orig_body: b.add_text_field("orig_body", STORED),
        media: b.add_text_field("media", STORED),
    };
    (b.build(), fields)
}

/// One user's chat index. Writes block while another write to it runs:
/// call them off the async runtime.
#[derive(Clone)]
pub struct ChatIndex {
    index: Index,
    reader: IndexReader,
    fields: Fields,
    write_lock: Arc<Mutex<()>>,
    /// Made new on opening (none was there, or one with other fields): what
    /// was indexed before is to be read again.
    pub created: bool,
}

impl ChatIndex {
    /// Open (or create) the index in `dir`; one made with other fields is
    /// made again (empty: the backfill fills it).
    pub fn open(dir: &std::path::Path, write_lock: Arc<Mutex<()>>) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create the chat index directory: {e}"))?;
        let (schema, fields) = build_schema();
        let (index, created) = match Index::open_in_dir(dir) {
            Ok(existing) if existing.schema() == schema => (existing, false),
            Ok(old) => {
                drop(old);
                tracing::info!("Chat search index has an older schema; recreating it");
                std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                (Index::create_in_dir(dir, schema).map_err(|e| format!("Failed to create the chat index: {e}"))?, true)
            }
            Err(_) => (Index::create_in_dir(dir, schema).map_err(|e| format!("Failed to create the chat index: {e}"))?, true),
        };
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|e| format!("Failed to create the chat index reader: {e}"))?;
        Ok(Self { index, reader, fields, write_lock, created })
    }

    pub fn num_docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }

    fn writer(&self) -> Result<IndexWriter, String> {
        super::engine::new_writer(&self.index).map_err(|e| format!("Failed to create the chat index writer: {e}"))
    }

    fn commit(&self, mut writer: IndexWriter) -> Result<(), String> {
        writer.commit().map_err(|e| format!("Failed to commit the chat index: {e}"))?;
        writer.wait_merging_threads().map_err(|e| format!("Failed to merge the chat index: {e}"))?;
        self.reader.reload().map_err(|e| format!("Failed to reload the chat index: {e}"))
    }

    fn stored(&self, searcher: &tantivy::Searcher, key: &str) -> Option<ChatDoc> {
        let q = TermQuery::new(Term::from_field_text(self.fields.key, key), IndexRecordOption::Basic);
        let (_, address) = searcher.search(&q, &TopDocs::with_limit(1).order_by_score()).ok()?.into_iter().next()?;
        let doc: TantivyDocument = searcher.doc(address).ok()?;
        Some(self.read_doc(&doc))
    }

    fn read_doc(&self, doc: &TantivyDocument) -> ChatDoc {
        let s = |f: Field| doc.get_first(f).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let i = |f: Field| doc.get_first(f).and_then(|v| v.as_i64()).unwrap_or(0);
        let u = |f: Field| doc.get_first(f).and_then(|v| v.as_u64()).unwrap_or(0);
        let file_text = s(self.fields.file_head);
        ChatDoc {
            account: s(self.fields.account),
            room: s(self.fields.room),
            room_name: s(self.fields.room_name),
            network: s(self.fields.network),
            event_id: s(self.fields.event_id),
            sender: s(self.fields.sender),
            sender_name: s(self.fields.sender_name),
            own: u(self.fields.own) == 1,
            ts: i(self.fields.ts),
            msgtype: s(self.fields.msgtype),
            body: s(self.fields.body),
            filename: s(self.fields.filename),
            file_text: (!file_text.is_empty()).then_some(file_text),
            file_cut: u(self.fields.file_cut) == 1,
            content_ts: i(self.fields.content_ts),
            is_edit: u(self.fields.is_edit) == 1,
            edit_id: s(self.fields.edit_id),
            orig_body: s(self.fields.orig_body),
            media: s(self.fields.media),
        }
    }

    fn to_doc(&self, d: &ChatDoc) -> TantivyDocument {
        let f = &self.fields;
        let mut doc = TantivyDocument::default();
        doc.add_text(f.key, d.key());
        doc.add_text(f.account, &d.account);
        doc.add_text(f.room, &d.room);
        doc.add_text(f.room_name, &d.room_name);
        doc.add_text(f.network, &d.network);
        doc.add_text(f.event_id, &d.event_id);
        doc.add_text(f.sender, &d.sender);
        doc.add_text(f.sender_name, &d.sender_name);
        doc.add_u64(f.own, u64::from(d.own));
        doc.add_i64(f.ts, d.ts);
        doc.add_text(f.msgtype, &d.msgtype);
        doc.add_text(f.body, &d.body);
        doc.add_text(f.filename, &d.filename);
        if let Some(t) = d.file_text.as_deref().filter(|t| !t.is_empty()) {
            doc.add_text(f.file_text, t);
            let head = head(t, FILE_HEAD_BYTES);
            doc.add_text(f.file_head, head);
            doc.add_u64(f.file_cut, u64::from(d.file_cut || head.len() < t.len()));
        }
        doc.add_i64(f.content_ts, d.content_ts);
        doc.add_u64(f.is_edit, u64::from(d.is_edit));
        doc.add_text(f.edit_id, &d.edit_id);
        doc.add_text(f.orig_body, &d.orig_body);
        if !d.media.is_empty() {
            doc.add_text(f.media, &d.media);
        }
        doc
    }

    /// The message an edit with this ID gave its text, if any.
    fn edited_by(&self, searcher: &tantivy::Searcher, account: &str, edit_id: &str) -> Option<ChatDoc> {
        if edit_id.is_empty() {
            return None;
        }
        let q = BooleanQuery::new(vec![
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_text(self.fields.account, account), IndexRecordOption::Basic)) as Box<dyn Query>),
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_text(self.fields.edit_id, edit_id), IndexRecordOption::Basic))),
        ]);
        let (_, address) = searcher.search(&q, &TopDocs::with_limit(1).order_by_score()).ok()?.into_iter().next()?;
        let doc: TantivyDocument = searcher.doc(address).ok()?;
        Some(self.read_doc(&doc))
    }

    /// Add or update messages and apply redactions, in one commit.
    /// Redactions apply after the upserts of the same batch.
    #[cfg(test)]
    pub fn apply(&self, upserts: Vec<ChatDoc>, removals: &[Removal]) -> Result<(), String> {
        self.apply_if(upserts, removals, &|| true).map(|_| ())
    }

    /// [`Self::apply`] if `current()` still holds once the write lock is
    /// taken (the account was not disconnected meanwhile): `None` if it
    /// did not, else the event IDs of files whose text has to be read again
    /// (their document was written again with only the stored part).
    pub fn apply_if(&self, upserts: Vec<ChatDoc>, removals: &[Removal], current: &dyn Fn() -> bool) -> Result<Option<Vec<String>>, String> {
        if upserts.is_empty() && removals.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !current() {
            return Ok(None);
        }
        let writer = self.writer()?;
        let searcher = self.reader.searcher();
        // Documents changed in this batch, by key (not visible to the
        // searcher yet), with what was stored before.
        let mut pending: HashMap<String, (Option<ChatDoc>, ChatDoc)> = HashMap::new();
        let mut deleted: HashSet<String> = HashSet::new();
        for new in upserts {
            let key = new.key();
            let (stored, old) = match pending.remove(&key) {
                Some((stored, cur)) => (stored, Some(cur)),
                None => {
                    let stored = self.stored(&searcher, &key);
                    (stored.clone(), stored)
                }
            };
            deleted.remove(&key);
            pending.insert(key, (stored, merge(old, new)));
        }
        for r in removals {
            let key = doc_key(&r.account, &r.event_id);
            let target = match pending.get(&key) {
                Some((_, cur)) => Some(cur.clone()),
                None if deleted.contains(&key) => None,
                None => self.stored(&searcher, &key),
            };
            if let Some(doc) = target {
                // A redaction counts only in the message's own room.
                if doc.room == r.room {
                    pending.remove(&key);
                    deleted.insert(key.clone());
                    writer.delete_term(Term::from_field_text(self.fields.key, &key));
                }
                continue;
            }
            // A redacted edit: the message shows its own text again.
            let edited = pending
                .iter()
                .find(|(_, (_, d))| d.account == r.account && d.edit_id == r.event_id)
                .map(|(k, (stored, d))| (k.clone(), stored.clone(), d.clone()))
                .or_else(|| {
                    let d = self.edited_by(&searcher, &r.account, &r.event_id)?;
                    let k = d.key();
                    (!deleted.contains(&k)).then(|| (k, Some(d.clone()), d))
                });
            let Some((k, stored, mut doc)) = edited else { continue };
            if doc.room != r.room {
                continue;
            }
            if doc.is_edit {
                // Only the edit was known: nothing of the message is left.
                pending.remove(&k);
                deleted.insert(k.clone());
                writer.delete_term(Term::from_field_text(self.fields.key, &k));
            } else {
                doc.body = doc.orig_body.clone();
                doc.content_ts = doc.ts;
                doc.edit_id.clear();
                pending.insert(k, (stored, doc));
            }
        }
        let mut file_again = Vec::new();
        for (key, (stored, doc)) in &pending {
            if stored.as_ref() == Some(doc) {
                continue;
            }
            if doc.file_cut && doc.file_text.is_some() {
                file_again.push(doc.event_id.clone());
            }
            writer.delete_term(Term::from_field_text(self.fields.key, key));
            writer.add_document(self.to_doc(doc)).map_err(|e| format!("Failed to add a chat message: {e}"))?;
        }
        self.commit(writer)?;
        Ok(Some(file_again))
    }

    /// The indexed message, if any (a deleted message to keep, tests).
    pub fn get(&self, account: &str, event_id: &str) -> Option<ChatDoc> {
        self.stored(&self.reader.searcher(), &doc_key(account, event_id))
    }

    /// Set the text of a message's file (it is kept when the message is
    /// indexed again without one).
    #[cfg(test)]
    pub fn set_file_text(&self, account: &str, event_id: &str, text: String) -> Result<bool, String> {
        self.set_file_text_if(account, event_id, text, &|| true)
    }

    /// [`Self::set_file_text`] if `current()` still holds once the write lock
    /// is taken (see [`Self::apply_if`]). The message is read under the lock,
    /// so a redaction committed meanwhile is not undone.
    pub fn set_file_text_if(&self, account: &str, event_id: &str, text: String, current: &dyn Fn() -> bool) -> Result<bool, String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !current() {
            return Ok(false);
        }
        let Some(mut doc) = self.stored(&self.reader.searcher(), &doc_key(account, event_id)) else { return Ok(false) };
        doc.file_text = Some(text);
        doc.file_cut = false;
        let writer = self.writer()?;
        writer.delete_term(Term::from_field_text(self.fields.key, &doc.key()));
        writer.add_document(self.to_doc(&doc)).map_err(|e| e.to_string())?;
        self.commit(writer)?;
        Ok(true)
    }

    /// Remove every message of one account.
    pub fn delete_account(&self, account: &str) -> Result<(), String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let writer = self.writer()?;
        writer.delete_term(Term::from_field_text(self.fields.account, account));
        self.commit(writer)
    }

    /// Remove one room's messages (of one account).
    pub fn delete_room(&self, account: &str, room: &str) -> Result<(), String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let writer = self.writer()?;
        writer.delete_query(Box::new(BooleanQuery::new(vec![
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_text(self.fields.account, account), IndexRecordOption::Basic)) as Box<dyn Query>),
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_text(self.fields.room, room), IndexRecordOption::Basic))),
        ])))
        .map_err(|e| format!("Failed to delete chat room: {e}"))?;
        self.commit(writer)
    }

    /// The file messages of `account` that are HEIC/HEIF pictures by their
    /// stored type (the file's content, `media`) or name: (room, event,
    /// ts). For the one pass that queues those indexed before Rave read them
    /// (#102, `matrix::index`).
    pub fn heic_files(&self, account: &str) -> Result<Vec<(String, String, i64)>, String> {
        let f = &self.fields;
        let term = |field: Field, v: &str| -> Box<dyn Query> {
            Box::new(TermQuery::new(Term::from_field_text(field, v), IndexRecordOption::Basic))
        };
        let any: Vec<(Occur, Box<dyn Query>)> = FILE_MSGTYPES.iter().map(|t| (Occur::Should, term(f.msgtype, t))).collect();
        let query = BooleanQuery::new(vec![(Occur::Must, Box::new(BooleanQuery::new(any))), (Occur::Must, term(f.account, account))]);
        let searcher = self.reader.searcher();
        let found = searcher.search(&query, &DocSetCollector).map_err(|e| format!("Chat files failed: {e}"))?;
        let mut out = Vec::new();
        for address in found {
            let Ok(doc) = searcher.doc::<TantivyDocument>(address) else { continue };
            let d = self.read_doc(&doc);
            if d.is_edit {
                continue;
            }
            let media: serde_json::Value = serde_json::from_str(&d.media).unwrap_or_default();
            let mime = media["info"]["mimetype"].as_str().unwrap_or_default();
            let name = media["filename"].as_str().or(media["body"].as_str()).filter(|n| !n.is_empty()).unwrap_or(&d.filename);
            if crate::ocr::render::named_heif(mime, Some(name)) {
                out.push((d.room, d.event_id, d.ts));
            }
        }
        Ok(out)
    }

    /// File messages (newest first, at most `q.limit`) that carry their
    /// file's content: what Files lists as *Chat files*. Read as they are
    /// taken, so a page stops reading once it is full.
    pub fn files(&self, q: &FileScan) -> Result<impl Iterator<Item = ChatDoc> + '_, String> {
        let f = &self.fields;
        let term = |field: Field, v: &str| -> Box<dyn Query> {
            Box::new(TermQuery::new(Term::from_field_text(field, v), IndexRecordOption::Basic))
        };
        let any: Vec<(Occur, Box<dyn Query>)> = FILE_MSGTYPES.iter().map(|t| (Occur::Should, term(f.msgtype, t))).collect();
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, Box::new(BooleanQuery::new(any)))];
        if let Some(a) = &q.account {
            clauses.push((Occur::Must, term(f.account, a)));
        }
        if let Some(r) = &q.room {
            clauses.push((Occur::Must, term(f.room, r)));
        }
        if let Some(n) = &q.network {
            clauses.push((Occur::Must, term(f.network, n)));
        }
        if let Some(sender) = &q.sender {
            if sender.starts_with('@') && sender.contains(':') {
                clauses.push((Occur::Must, term(f.sender, sender)));
            } else {
                let mut parser = QueryParser::for_index(&self.index, vec![f.sender_name]);
                parser.set_conjunction_by_default();
                clauses.push((Occur::Must, parser.parse_query_lenient(sender).0));
            }
        }
        if q.after.is_some() || q.before.is_some() {
            let lower = q.after.map_or(Bound::Unbounded, |t| Bound::Included(Term::from_field_i64(f.ts, t)));
            let upper = q.before.map_or(Bound::Unbounded, |t| Bound::Excluded(Term::from_field_i64(f.ts, t)));
            clauses.push((Occur::Must, Box::new(RangeQuery::new(lower, upper))));
        }
        let searcher = self.reader.searcher();
        let docs = searcher
            .search(&BooleanQuery::new(clauses), &TopDocs::with_limit(q.limit.max(1)).order_by_fast_field::<i64>("ts", Order::Desc))
            .map_err(|e| format!("Chat files failed: {e}"))?;
        Ok(docs.into_iter().filter_map(move |(_, address)| {
            let doc: TantivyDocument = match searcher.doc(address) {
                Ok(d) => d,
                Err(e) => {
                    tracing::warn!(error = %e, "Chat files: a message could not be read");
                    return None;
                }
            };
            Some(self.read_doc(&doc)).filter(|d| !d.media.is_empty() && !d.is_edit)
        }))
    }

    /// Search; returns one page of hits and the number of matches.
    pub fn search(&self, q: &ChatQuery) -> Result<(Vec<ChatHit>, usize), String> {
        let parsed = parse_query(&q.text);
        if parsed.mail_only {
            return Ok((Vec::new(), 0));
        }
        let f = &self.fields;
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        if !parsed.text.trim().is_empty() {
            let mut parser = QueryParser::for_index(&self.index, vec![f.body, f.sender_name, f.filename, f.file_text]);
            parser.set_conjunction_by_default();
            // The message itself ranks above a mention deep in a file.
            parser.set_field_boost(f.file_text, 0.5);
            let (query, _errors) = parser.parse_query_lenient(&parsed.text);
            clauses.push((Occur::Must, query));
        }
        if let Some(name) = &parsed.filename {
            let parser = QueryParser::for_index(&self.index, vec![f.filename]);
            clauses.push((Occur::Must, parser.parse_query_lenient(name).0));
        }
        if clauses.is_empty() {
            clauses.push((Occur::Must, Box::new(AllQuery)));
        }
        let term = |field: Field, v: &str| -> Box<dyn Query> {
            Box::new(TermQuery::new(Term::from_field_text(field, v), IndexRecordOption::Basic))
        };
        if let Some(a) = &q.account {
            clauses.push((Occur::Must, term(f.account, a)));
        }
        if let Some(r) = &q.room {
            clauses.push((Occur::Must, term(f.room, r)));
        }
        if let Some(n) = &q.network {
            clauses.push((Occur::Must, term(f.network, n)));
        }
        for sender in q.sender.iter().chain(parsed.from.iter()) {
            if sender.starts_with('@') && sender.contains(':') {
                clauses.push((Occur::Must, term(f.sender, sender)));
            } else {
                let parser = QueryParser::for_index(&self.index, vec![f.sender_name]);
                clauses.push((Occur::Must, parser.parse_query_lenient(sender).0));
            }
        }
        if !parsed.msgtypes.is_empty() {
            let any: Vec<(Occur, Box<dyn Query>)> = parsed.msgtypes.iter().map(|t| (Occur::Should, term(f.msgtype, t))).collect();
            clauses.push((Occur::Must, Box::new(BooleanQuery::new(any))));
        }
        for t in &parsed.not_msgtypes {
            clauses.push((Occur::MustNot, term(f.msgtype, t)));
        }
        let after = [q.after, parsed.after].into_iter().flatten().max();
        let before = [q.before, parsed.before].into_iter().flatten().min();
        if after.is_some() || before.is_some() {
            let lower = after.map_or(Bound::Unbounded, |t| Bound::Included(Term::from_field_i64(f.ts, t)));
            let upper = before.map_or(Bound::Unbounded, |t| Bound::Excluded(Term::from_field_i64(f.ts, t)));
            clauses.push((Occur::Must, Box::new(RangeQuery::new(lower, upper))));
        }
        let query = BooleanQuery::new(clauses);
        let limit = q.limit.clamp(1, MAX_LIMIT);
        let searcher = self.reader.searcher();
        let wanted = q.offset + limit;
        let (total, addresses) = if q.relevance {
            let (total, docs) = searcher
                .search(&query, &(Count, TopDocs::with_limit(wanted).order_by_score()))
                .map_err(|e| format!("Chat search failed: {e}"))?;
            (total, docs.into_iter().map(|(_, a)| a).collect::<Vec<_>>())
        } else {
            let (total, docs) = searcher
                .search(&query, &(Count, TopDocs::with_limit(wanted).order_by_fast_field::<i64>("ts", Order::Desc)))
                .map_err(|e| format!("Chat search failed: {e}"))?;
            (total, docs.into_iter().map(|(_, a)| a).collect::<Vec<_>>())
        };
        let highlighter = Highlighter::parse(&q.text);
        let mut hits = Vec::new();
        for address in addresses.into_iter().skip(q.offset) {
            let doc: TantivyDocument = searcher.doc(address).map_err(|e| format!("Failed to read a chat result: {e}"))?;
            hits.push(hit(self.read_doc(&doc), &highlighter));
        }
        Ok((hits, total))
    }
}

/// Which file messages [`ChatIndex::files`] looks at.
#[derive(Debug, Clone, Default)]
pub struct FileScan {
    pub account: Option<String>,
    pub room: Option<String>,
    pub network: Option<String>,
    /// A Matrix ID (exact) or words of the sender's name.
    pub sender: Option<String>,
    /// Sent at or after / before (ms).
    pub after: Option<i64>,
    pub before: Option<i64>,
    /// Most messages read (newest first).
    pub limit: usize,
}

/// The message types that carry a file (stickers are their own event type
/// and never indexed).
pub const FILE_MSGTYPES: [&str; 4] = ["m.file", "m.image", "m.video", "m.audio"];

/// The longest start of `s` of at most `max` bytes, at a character boundary.
fn head(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Sent by the same account in the same room: only then may one edit the
/// other.
fn same_author(a: &ChatDoc, b: &ChatDoc) -> bool {
    a.room == b.room && a.sender == b.sender
}

/// The document after `new` arrives where `old` was indexed: the newest
/// text wins; the message itself gives the time and sender. An edit from
/// anyone but the message's sender, or from another room, is ignored.
fn merge(old: Option<ChatDoc>, new: ChatDoc) -> ChatDoc {
    let Some(old) = old else {
        let mut doc = new;
        if !doc.is_edit {
            doc.orig_body = doc.body.clone();
            doc.edit_id.clear();
        }
        return doc;
    };
    if new.is_edit {
        if !same_author(&old, &new) || new.content_ts < old.content_ts {
            return old;
        }
        // An edit keeps what the message gave (time, sender, room facts).
        let mut out = old;
        out.room_name = new.room_name;
        out.body = new.body;
        out.content_ts = new.content_ts;
        out.edit_id = new.edit_id;
        if !new.filename.is_empty() {
            out.filename = new.filename;
        }
        if !new.msgtype.is_empty() {
            out.msgtype = new.msgtype;
        }
        if new.file_text.is_some() {
            out.file_text = new.file_text;
            out.file_cut = new.file_cut;
        }
        if !new.media.is_empty() {
            out.media = new.media;
        }
        return out;
    }
    // The message: its facts and own text; a newer edit's text if the edit
    // is the sender's own.
    let mut out = new;
    out.is_edit = false;
    out.orig_body = out.body.clone();
    out.edit_id.clear();
    if (old.is_edit || !old.edit_id.is_empty()) && old.content_ts > out.content_ts && same_author(&old, &out) {
        out.body = old.body;
        out.content_ts = old.content_ts;
        out.edit_id = old.edit_id;
        if !old.filename.is_empty() {
            out.filename = old.filename;
        }
        if !old.msgtype.is_empty() {
            out.msgtype = old.msgtype;
        }
        if !old.media.is_empty() {
            out.media = old.media;
        }
    }
    if out.file_text.is_none() {
        out.file_text = old.file_text;
        out.file_cut = old.file_cut;
    }
    out
}

fn first_chars(s: &str, n: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match collapsed.char_indices().nth(n) {
        Some((i, _)) => format!("{} …", &collapsed[..i]),
        None => collapsed,
    }
}

fn hit(d: ChatDoc, h: &Highlighter) -> ChatHit {
    let snippet = h.fragment(Target::Body, &d.body, SNIPPET_CHARS).unwrap_or_else(|| first_chars(&d.body, SNIPPET_CHARS));
    let file_snippet = d.file_text.as_deref().and_then(|t| h.fragment(Target::AttachmentText, t, SNIPPET_CHARS));
    let filename = (!d.filename.is_empty()).then(|| d.filename.clone());
    ChatHit {
        snippet_highlights: h.ranges(Target::Body, &snippet),
        sender_highlights: h.ranges(Target::From, &d.sender_name),
        filename_highlights: filename.as_deref().map(|n| h.ranges(Target::AttachmentName, n)).unwrap_or_default(),
        file_highlights: file_snippet.as_deref().map(|s| h.ranges(Target::AttachmentText, s)).unwrap_or_default(),
        account: d.account,
        room: d.room,
        room_name: d.room_name,
        network: (!d.network.is_empty()).then_some(d.network),
        event_id: d.event_id,
        sender: d.sender,
        sender_name: d.sender_name,
        own: d.own,
        ts: d.ts,
        msgtype: d.msgtype,
        snippet,
        filename,
        file_snippet,
        deleted: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup() -> (TempDir, ChatIndex) {
        let dir = TempDir::new().unwrap();
        let ix = ChatIndex::open(&dir.path().join("tantivy-chat"), Arc::default()).unwrap();
        (dir, ix)
    }

    fn msg(event: &str, ts: i64, body: &str) -> ChatDoc {
        ChatDoc {
            account: "main".into(),
            room: "!room:example.com".into(),
            room_name: "Anna".into(),
            network: "whatsapp".into(),
            event_id: event.into(),
            sender: "@anna:example.com".into(),
            sender_name: "Anna Example".into(),
            ts,
            msgtype: "m.text".into(),
            body: body.into(),
            content_ts: ts,
            ..Default::default()
        }
    }

    fn q(text: &str) -> ChatQuery {
        ChatQuery { text: text.into(), limit: 20, ..Default::default() }
    }

    fn ids(ix: &ChatIndex, query: &ChatQuery) -> Vec<String> {
        ix.search(query).unwrap().0.into_iter().map(|h| h.event_id).collect()
    }

    #[test]
    fn messages_are_found_newest_first_with_highlights() {
        let (_d, ix) = setup();
        ix.apply(vec![msg("$1", 1000, "the invoice is attached"), msg("$2", 2000, "another invoice today"), msg("$3", 3000, "lunch?")], &[])
            .unwrap();
        let (hits, total) = ix.search(&q("invoice")).unwrap();
        assert_eq!(total, 2);
        assert_eq!(hits.iter().map(|h| h.event_id.as_str()).collect::<Vec<_>>(), ["$2", "$1"]);
        assert_eq!(hits[1].snippet, "the invoice is attached");
        assert_eq!(hits[1].snippet_highlights, vec![[4, 11]]);
        assert_eq!(hits[0].network.as_deref(), Some("whatsapp"));
        // Both words must match.
        assert_eq!(ids(&ix, &q("invoice lunch")), Vec::<String>::new());
        // A bad query does not fail.
        assert!(ix.search(&q("invoice AND (")).is_ok());
    }

    #[test]
    fn edits_replace_the_text_in_any_order_and_redactions_delete() {
        let (_d, ix) = setup();
        let mut edit = msg("$1", 5000, "corrected text");
        edit.is_edit = true;
        edit.edit_id = "$1e".into();
        edit.sender_name = String::new();
        // Read backwards: the edit before the message.
        ix.apply(vec![edit.clone()], &[]).unwrap();
        ix.apply(vec![msg("$1", 1000, "typo txet")], &[]).unwrap();
        assert_eq!(ids(&ix, &q("corrected")), ["$1"]);
        assert!(ids(&ix, &q("txet")).is_empty());
        let doc = ix.get("main", "$1").unwrap();
        assert_eq!((doc.ts, doc.sender_name.as_str(), doc.is_edit), (1000, "Anna Example", false));
        // Live order: the message, then the edit.
        ix.apply(vec![msg("$2", 1000, "first words")], &[]).unwrap();
        let mut e2 = msg("$2", 2000, "second words");
        e2.is_edit = true;
        e2.edit_id = "$2e".into();
        ix.apply(vec![e2], &[]).unwrap();
        assert_eq!(ids(&ix, &q("second")), ["$2"]);
        assert!(ids(&ix, &q("first")).is_empty());
        assert_eq!(ix.get("main", "$2").unwrap().ts, 1000);
        // Redaction.
        ix.apply(vec![], &[redact("$2")]).unwrap();
        assert!(ids(&ix, &q("second")).is_empty());
        // In one batch: upsert then delete.
        ix.apply(vec![msg("$3", 1, "gone soon")], &[redact("$3")]).unwrap();
        assert!(ix.get("main", "$3").is_none());
    }

    fn redact(event: &str) -> Removal {
        Removal { account: "main".into(), room: "!room:example.com".into(), event_id: event.into() }
    }

    fn edit_of(event: &str, edit_id: &str, ts: i64, body: &str) -> ChatDoc {
        ChatDoc { is_edit: true, edit_id: edit_id.into(), sender_name: String::new(), ..msg(event, ts, body) }
    }

    #[test]
    fn only_the_sender_in_its_room_edits_a_message() {
        let (_d, ix) = setup();
        // Live order: the message, then edits by someone else and from
        // another room.
        ix.apply(vec![msg("$1", 1000, "original words")], &[]).unwrap();
        let other_sender = ChatDoc { sender: "@bob:example.com".into(), ..edit_of("$1", "$e1", 2000, "forged by bob") };
        let other_room = ChatDoc { room: "!elsewhere:example.com".into(), ..edit_of("$1", "$e2", 3000, "forged elsewhere") };
        ix.apply(vec![other_sender.clone(), other_room.clone()], &[]).unwrap();
        assert_eq!(ix.get("main", "$1").unwrap().body, "original words");
        assert!(ids(&ix, &q("forged")).is_empty());
        // History read backwards: the forged edit first, then the message.
        ix.apply(vec![ChatDoc { event_id: "$2".into(), ..other_sender }], &[]).unwrap();
        ix.apply(vec![msg("$2", 1000, "second original")], &[]).unwrap();
        let doc = ix.get("main", "$2").unwrap();
        assert_eq!((doc.body.as_str(), doc.sender.as_str(), doc.is_edit), ("second original", "@anna:example.com", false));
        // The sender's own edit, before the message, is kept.
        ix.apply(vec![edit_of("$3", "$e3", 5000, "fixed text")], &[]).unwrap();
        ix.apply(vec![msg("$3", 1000, "fxied txet")], &[]).unwrap();
        assert_eq!(ix.get("main", "$3").unwrap().body, "fixed text");
    }

    #[test]
    fn redactions_count_in_the_message_room_and_a_redacted_edit_restores_the_text() {
        let (_d, ix) = setup();
        ix.apply(vec![msg("$1", 1000, "keep me")], &[]).unwrap();
        let elsewhere = Removal { room: "!elsewhere:example.com".into(), ..redact("$1") };
        ix.apply(vec![], &[elsewhere]).unwrap();
        assert!(ix.get("main", "$1").is_some(), "a redaction from another room is ignored");
        // A redacted edit brings the message's own text back.
        ix.apply(vec![msg("$2", 1000, "first words"), edit_of("$2", "$e2", 2000, "edited words")], &[]).unwrap();
        assert_eq!(ix.get("main", "$2").unwrap().body, "edited words");
        ix.apply(vec![], &[redact("$e2")]).unwrap();
        let doc = ix.get("main", "$2").unwrap();
        assert_eq!((doc.body.as_str(), doc.content_ts, doc.edit_id.as_str()), ("first words", 1000, ""));
        assert_eq!(ids(&ix, &q("first")), ["$2"]);
        assert!(ids(&ix, &q("edited")).is_empty());
        // An older edit read later (history) still applies.
        ix.apply(vec![edit_of("$2", "$e1", 1500, "middle words")], &[]).unwrap();
        assert_eq!(ix.get("main", "$2").unwrap().body, "middle words");
        // Only the edit known, then redacted: nothing left.
        ix.apply(vec![edit_of("$3", "$e3", 2000, "lonely edit")], &[]).unwrap();
        ix.apply(vec![], &[redact("$e3")]).unwrap();
        assert!(ix.get("main", "$3").is_none());
        // The edit and its redaction in one batch.
        ix.apply(vec![msg("$4", 1000, "plain"), edit_of("$4", "$e4", 2000, "changed")], &[redact("$e4")]).unwrap();
        assert_eq!(ix.get("main", "$4").unwrap().body, "plain");
        // Another room cannot take an edit back either.
        ix.apply(vec![edit_of("$1", "$e5", 3000, "keep me edited")], &[]).unwrap();
        ix.apply(vec![], &[Removal { room: "!elsewhere:example.com".into(), ..redact("$e5") }]).unwrap();
        assert_eq!(ix.get("main", "$1").unwrap().body, "keep me edited");
    }

    #[test]
    fn writes_after_a_disconnect_are_dropped_and_file_text_does_not_revive_a_redacted_message() {
        let (_d, ix) = setup();
        assert_eq!(ix.apply_if(vec![msg("$1", 1, "too late")], &[], &|| false).unwrap(), None);
        assert!(ix.get("main", "$1").is_none());
        ix.apply(vec![msg("$2", 1, "a file")], &[]).unwrap();
        assert!(!ix.set_file_text_if("main", "$2", "text".into(), &|| false).unwrap());
        ix.apply(vec![], &[redact("$2")]).unwrap();
        assert!(!ix.set_file_text("main", "$2", "text".into()).unwrap());
        assert!(ix.get("main", "$2").is_none());
    }

    #[test]
    fn long_file_text_is_indexed_whole_but_stored_in_part() {
        let (_d, ix) = setup();
        let mut f = msg("$f", 1000, "report");
        f.msgtype = "m.file".into();
        f.filename = "report.pdf".into();
        ix.apply(vec![f], &[]).unwrap();
        let text = format!("budget overview {} closingword", "filler å ".repeat(4000));
        assert!(text.len() > FILE_HEAD_BYTES);
        assert!(ix.set_file_text("main", "$f", text).unwrap());
        assert_eq!(ids(&ix, &q("closingword")), ["$f"]);
        let (hits, _) = ix.search(&q("budget")).unwrap();
        assert_eq!(hits[0].file_snippet.as_deref().map(|s| s.starts_with("budget overview")), Some(true));
        assert_eq!(hits[0].file_highlights[0], [0, 6]);
        let doc = ix.get("main", "$f").unwrap();
        assert!(doc.file_cut);
        assert!(doc.file_text.as_ref().unwrap().len() <= FILE_HEAD_BYTES);
        // Indexed again unchanged: not written, nothing to read again.
        let again = ChatDoc { msgtype: "m.file".into(), filename: "report.pdf".into(), ..msg("$f", 1000, "report") };
        assert_eq!(ix.apply_if(vec![again], &[], &|| true).unwrap(), Some(vec![]));
        assert_eq!(ids(&ix, &q("closingword")), ["$f"]);
        // Written again (an edit): the file is to be read again.
        let edit = edit_of("$f", "$fe", 2000, "report v2");
        assert_eq!(ix.apply_if(vec![edit], &[], &|| true).unwrap(), Some(vec!["$f".to_string()]));
        assert_eq!(ids(&ix, &q("budget")), ["$f"]);
    }

    #[test]
    fn file_text_is_searched_kept_and_reported() {
        let (_d, ix) = setup();
        let mut f = msg("$f", 1000, "");
        f.msgtype = "m.file".into();
        f.filename = "offer.pdf".into();
        ix.apply(vec![f.clone()], &[]).unwrap();
        assert!(ix.set_file_text("main", "$f", "Quarterly budget for the garden".into()).unwrap());
        // Indexed again (a restart's backfill) without the text: kept.
        ix.apply(vec![f], &[]).unwrap();
        let (hits, _) = ix.search(&q("budget")).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].file_snippet.as_deref(), Some("Quarterly budget for the garden"));
        assert_eq!(hits[0].file_highlights, vec![[10, 16]]);
        assert_eq!(hits[0].snippet, "");
        assert_eq!(ids(&ix, &q("filename:offer")), ["$f"]);
        assert_eq!(ix.search(&q("offer")).unwrap().0[0].filename_highlights, vec![[0, 5]]);
        assert!(!ix.set_file_text("main", "$missing", "x".into()).unwrap());
    }

    #[test]
    fn filters_and_paging() {
        let (_d, ix) = setup();
        let mut docs = Vec::new();
        for i in 0..30 {
            let mut d = msg(&format!("${i}"), i64::from(i) * 1000, "hello there");
            if i % 2 == 1 {
                d.account = "external".into();
                d.network = "matrix".into();
                d.room = "!other:example.org".into();
                d.sender = "@bob:example.org".into();
                d.sender_name = "Bob".into();
            }
            docs.push(d);
        }
        ix.apply(docs, &[]).unwrap();
        let page = |offset| ChatQuery { offset, limit: 10, ..q("hello") };
        let (first, total) = ix.search(&page(0)).unwrap();
        assert_eq!(total, 30);
        assert_eq!(first[0].event_id, "$29");
        let (third, _) = ix.search(&page(20)).unwrap();
        assert_eq!(third.len(), 10);
        assert_eq!(third[9].event_id, "$0");
        let count = |query: ChatQuery| ix.search(&query).unwrap().1;
        assert_eq!(count(ChatQuery { account: Some("external".into()), ..q("hello") }), 15);
        assert_eq!(count(ChatQuery { network: Some("matrix".into()), ..q("") }), 15);
        assert_eq!(count(ChatQuery { room: Some("!room:example.com".into()), ..q("") }), 15);
        assert_eq!(count(ChatQuery { sender: Some("@bob:example.org".into()), ..q("") }), 15);
        assert_eq!(count(q("from:bob hello")), 15);
        assert_eq!(count(ChatQuery { after: Some(10_000), before: Some(20_000), ..q("hello") }), 10);
        // Mail-only operators: no chat results.
        assert_eq!(count(q("in:inbox hello")), 0);
        ix.delete_account("external").unwrap();
        assert_eq!(count(q("hello")), 15);
    }

    fn file_msg(event: &str, ts: i64, name: &str, media: &str) -> ChatDoc {
        ChatDoc { msgtype: "m.file".into(), filename: name.into(), body: String::new(), media: media.into(), ..msg(event, ts, "") }
    }

    #[test]
    fn files_are_scanned_newest_first_with_their_content() {
        let (_d, ix) = setup();
        let media = r#"{"msgtype":"m.file","body":"a.pdf","url":"mxc://example.com/a","info":{"mimetype":"application/pdf","size":10}}"#;
        let mut other = file_msg("$3", 3000, "c.pdf", media);
        other.room = "!other:example.com".into();
        other.network = String::new();
        ix.apply(vec![file_msg("$1", 1000, "a.pdf", media), msg("$2", 2000, "just text"), other, file_msg("$4", 4000, "", "")], &[]).unwrap();
        let ids = |scan: FileScan| ix.files(&FileScan { limit: 100, ..scan }).unwrap().map(|d| d.event_id).collect::<Vec<_>>();
        assert_eq!(ids(FileScan::default()), ["$3", "$1"], "text and files without content left out");
        assert_eq!(ids(FileScan { room: Some("!room:example.com".into()), ..Default::default() }), ["$1"]);
        assert_eq!(ids(FileScan { network: Some("whatsapp".into()), ..Default::default() }), ["$1"]);
        assert_eq!(ids(FileScan { after: Some(2000), ..Default::default() }), ["$3"]);
        assert_eq!(ids(FileScan { sender: Some("Anna".into()), ..Default::default() }), ["$3", "$1"]);
        assert_eq!(ids(FileScan { account: Some("external".into()), ..Default::default() }), Vec::<String>::new());
        assert_eq!(ix.get("main", "$1").unwrap().media, media);
        // A redacted file is gone from the list.
        ix.apply(vec![], &[redact("$1")]).unwrap();
        assert_eq!(ids(FileScan::default()), ["$3"]);
    }

    #[test]
    fn heic_files_are_found_by_type_or_name() {
        let (_d, ix) = setup();
        let heic = r#"{"msgtype":"m.image","body":"IMG_0001.HEIC","url":"mxc://example.com/a","info":{"mimetype":"image/heic","size":900000}}"#;
        let named = r#"{"msgtype":"m.file","body":"photo.heif","url":"mxc://example.com/b","info":{"mimetype":"application/octet-stream"}}"#;
        let jpeg = r#"{"msgtype":"m.image","body":"a.jpg","url":"mxc://example.com/c","info":{"mimetype":"image/jpeg"}}"#;
        let mut image = file_msg("$1", 1000, "IMG_0001.HEIC", heic);
        image.msgtype = "m.image".into();
        // Indexed before chat files kept the content: the name still says.
        let old = file_msg("$4", 4000, "old.heic", "");
        ix.apply(vec![image, file_msg("$2", 2000, "photo.heif", named), file_msg("$3", 3000, "a.jpg", jpeg), old, msg("$5", 5000, "a.heic as text")], &[]).unwrap();
        let mut got: Vec<String> = ix.heic_files("main").unwrap().into_iter().map(|(_, e, _)| e).collect();
        got.sort();
        assert_eq!(got, ["$1", "$2", "$4"]);
        assert!(ix.heic_files("external").unwrap().is_empty());
    }

    #[test]
    fn a_placeholder_edited_into_a_file_lists_the_file() {
        let (_d, ix) = setup();
        let media = r#"{"msgtype":"m.image","body":"photo.jpg","url":"mxc://example.com/p"}"#;
        let placeholder = msg("$1", 1000, "Waiting for attachment");
        let mut edit = edit_of("$1", "$2", 2000, "");
        (edit.msgtype, edit.filename, edit.media) = ("m.image".into(), "photo.jpg".into(), media.into());
        // Either order.
        ix.apply(vec![placeholder.clone(), edit.clone()], &[]).unwrap();
        assert_eq!(ix.get("main", "$1").unwrap().media, media);
        let (_d2, ix2) = setup();
        ix2.apply(vec![edit], &[]).unwrap();
        ix2.apply(vec![placeholder], &[]).unwrap();
        let d = ix2.get("main", "$1").unwrap();
        assert_eq!((d.media.as_str(), d.msgtype.as_str()), (media, "m.image"));
        assert_eq!(ix2.files(&FileScan { limit: 10, ..Default::default() }).unwrap().count(), 1);
    }

    #[test]
    fn queries_are_split_into_text_and_operators() {
        let p = parse_query("\"exact words\" from:anna after:2026-01-02 before:2026/02/01 filename:offer meet at 10:30");
        assert_eq!(p.text, "\"exact words\" meet at 10 30");
        assert_eq!(p.from.as_deref(), Some("anna"));
        assert_eq!(p.filename.as_deref(), Some("offer"));
        assert_eq!(p.after, Some(1_767_312_000_000));
        assert_eq!(p.before, Some(1_769_904_000_000));
        assert!(!p.mail_only);
        assert!(parse_query("has:invite").mail_only);
        assert!(parse_query("hello -in:spam").mail_only);
        let h = parse_query("has:media -has:video hello");
        assert!(!h.mail_only);
        assert_eq!(h.msgtypes, ["m.image", "m.video"]);
        assert_eq!(h.not_msgtypes, ["m.video"]);
        assert_eq!(h.text, "hello");
        assert_eq!(parse_query("has:attachment").msgtypes, ["m.file", "m.image", "m.video", "m.audio"]);
    }

    #[test]
    fn has_finds_messages_by_kind() {
        let (_d, ix) = setup();
        let mut file = msg("$file", 1, "the offer");
        file.msgtype = "m.file".into();
        let mut image = msg("$image", 2, "the garden");
        image.msgtype = "m.image".into();
        ix.apply(vec![msg("$text", 3, "the text"), file, image], &[]).unwrap();
        let found = |query: &str| {
            let mut v = ids(&ix, &q(query));
            v.sort();
            v
        };
        assert_eq!(found("has:file"), ["$file"]);
        assert_eq!(found("has:image"), ["$image"]);
        assert_eq!(found("has:attachment"), ["$file", "$image"]);
        assert_eq!(found("the -has:attachment"), ["$text"]);
        assert_eq!(found("garden has:photo"), ["$image"]);
    }

    #[test]
    fn an_index_with_another_schema_is_recreated() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("tantivy-chat");
        std::fs::create_dir_all(&path).unwrap();
        let mut b = Schema::builder();
        b.add_text_field("other", STRING);
        Index::create_in_dir(&path, b.build()).unwrap();
        let ix = ChatIndex::open(&path, Arc::default()).unwrap();
        ix.apply(vec![msg("$1", 1, "works")], &[]).unwrap();
        assert_eq!(ix.num_docs(), 1);
    }
}
