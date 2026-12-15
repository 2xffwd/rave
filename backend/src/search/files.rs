//! The Files search index: one Tantivy index per user next to the mail and
//! chat indexes (`DATA_DIR/<user>/tantivy-files/`), holding the name and the
//! text of each live file's current version (see `crate::files::text`, which
//! fills it).
//!
//! A sibling index, as chat's: its own schema, ranking and tokenizer (the
//! same `default` one as mail and chat), no database migration, and the
//! state of the text reading lives with the text, so a backfill cut short by
//! a restart goes on where it was.
//!
//! Two kinds of document:
//!
//! - `file`, one per live file (`f:<id>`): its name and its text, the SHA-256
//!   of the version they are of, and how far reading the text has come
//!   ([`PENDING`], [`DONE`], [`RETRY`] with a time for the next try, or
//!   [`NONE`]: nothing to read, or given up).
//! - `text`, one per content no live file has any more (`s:<sha>`): the text
//!   of a file put in the trash or of a replaced version, stored but not
//!   searchable, so that restoring it reads nothing again. It goes with its
//!   blob (see [`FilesIndex::reconcile`]).
//!
//! The index follows the database: [`FilesIndex::reconcile`] compares it with
//! the live files and adds, renames and removes documents; a content whose
//! text is known (another file with the same bytes, or a `text` document) is
//! never read twice.

use std::collections::{HashMap, HashSet};
use std::ops::Bound;
use std::sync::{Arc, Mutex};

use tantivy::collector::{Count, TopDocs};
use tantivy::query::{BooleanQuery, BoostQuery, Occur, Query, RangeQuery, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, Schema, Value, FAST, INDEXED, STORED, STRING, TEXT};
use tantivy::{DocAddress, Index, IndexReader, IndexWriter, Order, ReloadPolicy, TantivyDocument, Term};

/// Most text kept per file (as per mail message).
pub const MAX_TEXT: usize = super::attachments::MAX_TEXT_PER_MESSAGE;

/// Waiting to be read.
pub const PENDING: u64 = 0;
/// Read, with text.
pub const DONE: u64 = 1;
/// Failed; tried again at `next_try`.
pub const RETRY: u64 = 2;
/// No text: a type or size no reader takes, unreadable, given up on, or
/// read and nothing found (a scan before OCR, a PDF the worker could not
/// read); read again when the readers change.
pub const NONE: u64 = 3;

/// A change the user made: read before what the backfill queued.
pub const PRIO_CHANGE: u64 = 1;
pub const PRIO_BACKFILL: u64 = 0;

const KIND_FILE: &str = "file";
const KIND_TEXT: &str = "text";

/// A live file as the database has it.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveFile {
    pub id: i64,
    pub name: String,
    pub mime: String,
    pub sha: String,
    pub size: i64,
}

impl LiveFile {
    fn sig(&self) -> String {
        sig(&self.sha, &self.name, &self.mime)
    }
}

/// What a document's name, type and content are, in one value: a change
/// to any of them rewrites the document.
fn sig(sha: &str, name: &str, mime: &str) -> String {
    format!("{sha}\n{mime}\n{name}")
}

/// A file document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileDoc {
    pub file_id: i64,
    pub name: String,
    pub mime: String,
    pub sha: String,
    pub size: i64,
    pub text: String,
    pub state: u64,
    pub attempts: u64,
    pub next_try: i64,
    pub prio: u64,
}

/// What reading a content gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Text(String),
    /// Nothing to read (type, size, unreadable).
    Nothing,
    /// Failed: try again after the back-off, or give up after
    /// `max_attempts`.
    Failed { now: i64, max_attempts: u64 },
}

/// What a reconcile changed.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Reconciled {
    pub added: usize,
    /// Of `added` and `replaced`: those whose text is still to read.
    pub queued: usize,
    pub replaced: usize,
    pub renamed: usize,
    pub removed: usize,
}

impl Reconciled {
    #[cfg(test)]
    pub fn changed(&self) -> bool {
        self.added + self.replaced + self.renamed + self.removed > 0
    }
}

/// How far reading has come.
#[derive(Debug, Default, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Progress {
    /// Live files.
    pub files: u64,
    /// Of them, waiting to be read (or to be tried again).
    pub pending: u64,
    /// Of them, read with text found: what search finds by its words.
    pub with_text: u64,
}

/// A file document as the fast fields have it: signature, content, state.
type Indexed = (String, String, u64);

#[derive(Clone)]
struct Fields {
    key: Field,
    kind: Field,
    file_id: Field,
    name: Field,
    mime: Field,
    sha: Field,
    sig: Field,
    size: Field,
    content: Field,
    cached: Field,
    state: Field,
    attempts: Field,
    next_try: Field,
    prio: Field,
}

fn build_schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let fields = Fields {
        key: b.add_text_field("key", STRING | STORED),
        kind: b.add_text_field("kind", STRING | STORED),
        file_id: b.add_u64_field("file_id", INDEXED | STORED | FAST),
        name: b.add_text_field("name", TEXT | STORED),
        mime: b.add_text_field("mime", STORED),
        sha: b.add_text_field("sha", STRING | STORED | FAST),
        sig: b.add_text_field("sig", STRING | FAST),
        size: b.add_i64_field("size", STORED),
        content: b.add_text_field("content", TEXT | STORED),
        cached: b.add_text_field("cached", STORED),
        state: b.add_u64_field("state", INDEXED | STORED | FAST),
        attempts: b.add_u64_field("attempts", STORED),
        next_try: b.add_i64_field("next_try", INDEXED | STORED | FAST),
        prio: b.add_u64_field("prio", STORED | FAST),
    };
    (b.build(), fields)
}

/// Wait before try `attempts + 1` (as chat files and mail attachments).
fn backoff_secs(attempts: u64) -> i64 {
    15 * 60 * 4i64.pow(attempts.clamp(1, 4) as u32 - 1)
}

/// One user's Files index. Writes block while another write to it runs:
/// call them off the async runtime.
#[derive(Clone)]
pub struct FilesIndex {
    index: Index,
    reader: IndexReader,
    fields: Fields,
    write_lock: Arc<Mutex<()>>,
}

impl FilesIndex {
    /// Open (or create) the index in `dir`; one made with other fields is
    /// made again (empty: the next reconcile fills it).
    pub fn open(dir: &std::path::Path, write_lock: Arc<Mutex<()>>) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create the Files index directory: {e}"))?;
        let (schema, fields) = build_schema();
        // Made new: the next reconcile queues every file again.
        let index = match Index::open_in_dir(dir) {
            Ok(existing) if existing.schema() == schema => existing,
            Ok(old) => {
                drop(old);
                tracing::info!("Files search index has an older schema; recreating it");
                std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                Index::create_in_dir(dir, schema).map_err(|e| format!("Failed to create the Files index: {e}"))?
            }
            Err(_) => Index::create_in_dir(dir, schema).map_err(|e| format!("Failed to create the Files index: {e}"))?,
        };
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|e| format!("Failed to create the Files index reader: {e}"))?;
        Ok(Self { index, reader, fields, write_lock })
    }

    fn writer(&self) -> Result<IndexWriter, String> {
        super::engine::new_writer(&self.index).map_err(|e| format!("Failed to create the Files index writer: {e}"))
    }

    /// The writer of a pass, made when it first writes.
    fn lazy_writer<'a>(&self, slot: &'a mut Option<IndexWriter>) -> Result<&'a mut IndexWriter, String> {
        if slot.is_none() {
            *slot = Some(self.writer()?);
        }
        Ok(slot.as_mut().expect("just set"))
    }

    fn commit(&self, mut writer: IndexWriter) -> Result<(), String> {
        writer.commit().map_err(|e| format!("Failed to commit the Files index: {e}"))?;
        writer.wait_merging_threads().map_err(|e| format!("Failed to merge the Files index: {e}"))?;
        self.reader.reload().map_err(|e| format!("Failed to reload the Files index: {e}"))
    }

    fn term(&self, field: Field, v: &str) -> Box<dyn Query> {
        Box::new(TermQuery::new(Term::from_field_text(field, v), IndexRecordOption::Basic))
    }

    fn read_doc(&self, doc: &TantivyDocument) -> FileDoc {
        let f = &self.fields;
        let s = |field: Field| doc.get_first(field).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let u = |field: Field| doc.get_first(field).and_then(|v| v.as_u64()).unwrap_or(0);
        let i = |field: Field| doc.get_first(field).and_then(|v| v.as_i64()).unwrap_or(0);
        let text = s(f.content);
        FileDoc {
            file_id: u(f.file_id) as i64,
            name: s(f.name),
            mime: s(f.mime),
            sha: s(f.sha),
            size: i(f.size),
            text: if text.is_empty() { s(f.cached) } else { text },
            state: u(f.state),
            attempts: u(f.attempts),
            next_try: i(f.next_try),
            prio: u(f.prio),
        }
    }

    fn to_doc(&self, d: &FileDoc) -> TantivyDocument {
        let f = &self.fields;
        let mut doc = TantivyDocument::default();
        doc.add_text(f.key, format!("f:{}", d.file_id));
        doc.add_text(f.kind, KIND_FILE);
        doc.add_u64(f.file_id, d.file_id.max(0) as u64);
        doc.add_text(f.name, &d.name);
        doc.add_text(f.mime, &d.mime);
        doc.add_text(f.sha, &d.sha);
        doc.add_text(f.sig, sig(&d.sha, &d.name, &d.mime));
        doc.add_i64(f.size, d.size);
        if !d.text.is_empty() {
            doc.add_text(f.content, &d.text);
        }
        doc.add_u64(f.state, d.state);
        doc.add_u64(f.attempts, d.attempts);
        doc.add_i64(f.next_try, d.next_try);
        doc.add_u64(f.prio, d.prio);
        doc
    }

    fn text_doc(&self, sha: &str, state: u64, text: &str) -> TantivyDocument {
        let f = &self.fields;
        let mut doc = TantivyDocument::default();
        doc.add_text(f.key, format!("s:{sha}"));
        doc.add_text(f.kind, KIND_TEXT);
        doc.add_text(f.sha, sha);
        doc.add_u64(f.state, state);
        // Every segment then has the columns the queue is sorted and
        // filtered by, also one of `text` documents only.
        doc.add_i64(f.next_try, 0);
        doc.add_u64(f.prio, 0);
        if !text.is_empty() {
            doc.add_text(f.cached, text);
        }
        doc
    }

    fn by_key(&self, searcher: &tantivy::Searcher, key: &str) -> Option<FileDoc> {
        let q = TermQuery::new(Term::from_field_text(self.fields.key, key), IndexRecordOption::Basic);
        let (_, address) = searcher.search(&q, &TopDocs::with_limit(1).order_by_score()).ok()?.into_iter().next()?;
        let doc: TantivyDocument = searcher.doc(address).ok()?;
        Some(self.read_doc(&doc))
    }

    /// The file's document (its state and text: MCP's `read_file_text`).
    pub fn get(&self, file_id: i64) -> Option<FileDoc> {
        self.by_key(&self.reader.searcher(), &format!("f:{file_id}"))
    }

    /// What is known of the content `sha`: the state and text of a file
    /// document with it that was read, or of its `text` document.
    fn known(&self, searcher: &tantivy::Searcher, sha: &str) -> Option<(u64, String)> {
        let q = BooleanQuery::new(vec![
            (Occur::Must, self.term(self.fields.sha, sha)),
            (Occur::Should, Box::new(TermQuery::new(Term::from_field_u64(self.fields.state, DONE), IndexRecordOption::Basic))),
            (Occur::Should, Box::new(TermQuery::new(Term::from_field_u64(self.fields.state, NONE), IndexRecordOption::Basic))),
        ]);
        let found = searcher.search(&q, &TopDocs::with_limit(8).order_by_score()).ok()?;
        for (_, address) in found {
            let Ok(doc) = searcher.doc::<TantivyDocument>(address) else { continue };
            let d = self.read_doc(&doc);
            if d.state == DONE || d.state == NONE {
                return Some((d.state, d.text));
            }
        }
        None
    }

    /// Every document as the fast fields have it: file documents by id
    /// (signature, content, state), and the contents of `text` documents.
    fn scan(&self, searcher: &tantivy::Searcher) -> Result<(HashMap<i64, Indexed>, HashSet<String>), String> {
        let mut files = HashMap::new();
        let mut texts = HashSet::new();
        let e = |e: tantivy::TantivyError| format!("Failed to read the Files index: {e}");
        for segment in searcher.segment_readers() {
            let ff = segment.fast_fields();
            // A segment of `text` documents only has no `file_id` column.
            let ids = ff.column_opt::<u64>("file_id").map_err(e)?;
            let states = ff.column_opt::<u64>("state").map_err(e)?;
            let shas = ff.str("sha").map_err(e)?;
            let sigs = ff.str("sig").map_err(e)?;
            let str_of = |col: &Option<tantivy::columnar::StrColumn>, doc: u32| -> String {
                let mut out = String::new();
                if let Some(c) = col
                    && let Some(ord) = c.term_ords(doc).next()
                {
                    let _ = c.ord_to_str(ord, &mut out);
                }
                out
            };
            let alive = segment.alive_bitset();
            for doc in 0..segment.max_doc() {
                if alive.is_some_and(|a| a.is_deleted(doc)) {
                    continue;
                }
                let sha = str_of(&shas, doc);
                match ids.as_ref().and_then(|c| c.first(doc)) {
                    Some(id) => {
                        let state = states.as_ref().and_then(|c| c.first(doc)).unwrap_or(PENDING);
                        files.insert(id as i64, (str_of(&sigs, doc), sha, state));
                    }
                    None => {
                        texts.insert(sha);
                    }
                }
            }
        }
        Ok((files, texts))
    }

    /// Make the index hold the `live` files (each with the content of its
    /// current version) and nothing else. `blobs`: the contents the database
    /// still has (in the trash, older versions); the text of one that leaves
    /// the index is kept for them. New contents whose text is not known are
    /// queued with `prio`.
    pub fn reconcile(&self, live: &[LiveFile], blobs: &HashSet<String>, prio: u64) -> Result<Reconciled, String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let searcher = self.reader.searcher();
        let (have, texts) = self.scan(&searcher)?;
        let live_ids: HashSet<i64> = live.iter().map(|f| f.id).collect();
        let mut out = Reconciled::default();
        let mut writer: Option<IndexWriter> = None;
        // Contents leaving: kept as `text` documents (when read).
        let mut leaving: Vec<FileDoc> = Vec::new();
        // What this pass learned of contents (also for files added together).
        let mut known: HashMap<String, Option<(u64, String)>> = HashMap::new();
        for id in have.keys() {
            if !live_ids.contains(id) {
                let wr = self.lazy_writer(&mut writer)?;
                wr.delete_term(Term::from_field_text(self.fields.key, &format!("f:{id}")));
                if let Some(d) = self.by_key(&searcher, &format!("f:{id}")) {
                    leaving.push(d);
                }
                out.removed += 1;
            }
        }
        for f in live {
            let existing = have.get(&f.id);
            if existing.is_some_and(|(s, _, _)| *s == f.sig()) {
                continue;
            }
            let wr = self.lazy_writer(&mut writer)?;
            let key = format!("f:{}", f.id);
            let old = existing.and_then(|_| self.by_key(&searcher, &key));
            let doc = match old {
                // The same content: a rename (or a new type), the text stays.
                Some(mut d) if d.sha == f.sha => {
                    d.name.clone_from(&f.name);
                    d.mime.clone_from(&f.mime);
                    d.size = f.size;
                    out.renamed += 1;
                    d
                }
                old => {
                    if let Some(d) = old {
                        out.replaced += 1;
                        leaving.push(d);
                    } else {
                        out.added += 1;
                    }
                    let found = known.entry(f.sha.clone()).or_insert_with(|| self.known(&searcher, &f.sha)).clone();
                    let (state, text) = found.unwrap_or_else(|| {
                        out.queued += 1;
                        (PENDING, String::new())
                    });
                    FileDoc { file_id: f.id, name: f.name.clone(), mime: f.mime.clone(), sha: f.sha.clone(), size: f.size, text, state, prio, ..Default::default() }
                }
            };
            wr.delete_term(Term::from_field_text(self.fields.key, &key));
            wr.add_document(self.to_doc(&doc)).map_err(|e| format!("Failed to add a file: {e}"))?;
        }
        // Texts of contents no live file has now, while their blob is kept.
        let live_shas: HashSet<&str> = live.iter().map(|f| f.sha.as_str()).collect();
        let mut kept: HashSet<String> = HashSet::new();
        for d in leaving {
            if !(d.state == DONE || d.state == NONE) || live_shas.contains(d.sha.as_str()) || !blobs.contains(&d.sha) || texts.contains(&d.sha) || !kept.insert(d.sha.clone()) {
                continue;
            }
            let wr = self.lazy_writer(&mut writer)?;
            wr.add_document(self.text_doc(&d.sha, d.state, &d.text)).map_err(|e| format!("Failed to keep a file's text: {e}"))?;
        }
        // Texts whose blob is gone (deleted for good, versions pruned).
        for sha in texts.iter().filter(|s| !blobs.contains(*s)) {
            let wr = self.lazy_writer(&mut writer)?;
            wr.delete_term(Term::from_field_text(self.fields.key, &format!("s:{sha}")));
        }
        if let Some(wr) = writer {
            self.commit(wr)?;
        }
        Ok(out)
    }

    /// Up to `limit` files whose text is due to be read (`now`, seconds):
    /// the user's changes before the backfill's.
    pub fn due(&self, now: i64, limit: usize) -> Result<Vec<FileDoc>, String> {
        let f = &self.fields;
        let state = |s: u64| -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_u64(f.state, s), IndexRecordOption::Basic)) };
        let q = BooleanQuery::new(vec![
            (Occur::Must, self.term(f.kind, KIND_FILE)),
            (Occur::Must, Box::new(BooleanQuery::new(vec![(Occur::Should, state(PENDING)), (Occur::Should, state(RETRY))]))),
            (Occur::Must, Box::new(RangeQuery::new(Bound::Unbounded, Bound::Included(Term::from_field_i64(f.next_try, now))))),
        ]);
        let searcher = self.reader.searcher();
        let found = searcher
            .search(&q, &TopDocs::with_limit(limit.max(1)).order_by_fast_field::<u64>("prio", Order::Desc))
            .map_err(|e| format!("Failed to read the Files queue: {e}"))?;
        let mut out = Vec::new();
        for (_, address) in found {
            let doc: TantivyDocument = searcher.doc(address).map_err(|e| format!("Failed to read the Files queue: {e}"))?;
            out.push(self.read_doc(&doc));
        }
        Ok(out)
    }

    /// Record what reading the content `sha` gave, on every file waiting
    /// for it. Returns how many were waiting (0: the files changed since).
    pub fn set_result(&self, sha: &str, outcome: &Outcome) -> Result<usize, String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let f = &self.fields;
        let searcher = self.reader.searcher();
        let q = BooleanQuery::new(vec![(Occur::Must, self.term(f.kind, KIND_FILE)), (Occur::Must, self.term(f.sha, sha))]);
        let found = searcher.search(&q, &TopDocs::with_limit(10_000).order_by_score()).map_err(|e| format!("Failed to read the Files index: {e}"))?;
        let mut waiting = Vec::new();
        for (_, address) in found {
            let doc: TantivyDocument = searcher.doc(address).map_err(|e| e.to_string())?;
            let d = self.read_doc(&doc);
            if d.state == PENDING || d.state == RETRY {
                waiting.push(d);
            }
        }
        if waiting.is_empty() {
            return Ok(0);
        }
        let writer = self.writer()?;
        for mut d in waiting.iter().cloned() {
            match outcome {
                // Nothing found counts as no text (and is read again
                // when the readers change).
                Outcome::Text(t) if t.trim().is_empty() => {
                    d.text = String::new();
                    d.state = NONE;
                }
                Outcome::Text(t) => {
                    d.text = crate::search::tika::truncate_text(t, MAX_TEXT);
                    d.state = DONE;
                }
                Outcome::Nothing => d.state = NONE,
                Outcome::Failed { now, max_attempts } => {
                    d.attempts += 1;
                    if d.attempts >= *max_attempts {
                        d.state = NONE;
                    } else {
                        d.state = RETRY;
                        d.next_try = now + backoff_secs(d.attempts);
                    }
                }
            }
            writer.delete_term(Term::from_field_text(f.key, &format!("f:{}", d.file_id)));
            writer.add_document(self.to_doc(&d)).map_err(|e| format!("Failed to add a file's text: {e}"))?;
        }
        self.commit(writer)?;
        Ok(waiting.len())
    }

    /// Queue again what gave nothing (the readers changed: OCR turned on, a
    /// new reader, other limits).
    pub fn requeue_unread(&self) -> Result<usize, String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let f = &self.fields;
        let searcher = self.reader.searcher();
        let q = BooleanQuery::new(vec![
            (Occur::Must, self.term(f.kind, KIND_FILE)),
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_u64(f.state, NONE), IndexRecordOption::Basic))),
        ]);
        let found = searcher.search(&q, &TopDocs::with_limit(1_000_000).order_by_score()).map_err(|e| format!("Failed to read the Files index: {e}"))?;
        if found.is_empty() {
            return Ok(0);
        }
        let writer = self.writer()?;
        // Their kept texts too: they said nothing either.
        writer.delete_query(Box::new(BooleanQuery::new(vec![
            (Occur::Must, self.term(f.kind, KIND_TEXT)),
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_u64(f.state, NONE), IndexRecordOption::Basic))),
        ])))
        .map_err(|e| e.to_string())?;
        for (_, address) in &found {
            let doc: TantivyDocument = searcher.doc(*address).map_err(|e| e.to_string())?;
            let mut d = self.read_doc(&doc);
            d.state = PENDING;
            d.attempts = 0;
            d.next_try = 0;
            d.prio = PRIO_BACKFILL;
            writer.delete_term(Term::from_field_text(f.key, &format!("f:{}", d.file_id)));
            writer.add_document(self.to_doc(&d)).map_err(|e| e.to_string())?;
        }
        self.commit(writer)?;
        Ok(found.len())
    }

    /// Live files, those waiting to be read, and those with text.
    pub fn progress(&self) -> Result<Progress, String> {
        let f = &self.fields;
        let searcher = self.reader.searcher();
        let count = |q: &dyn Query| searcher.search(q, &Count).map(|n| n as u64).map_err(|e| format!("Failed to count Files: {e}"));
        let files = count(&*self.term(f.kind, KIND_FILE))?;
        let state = |s: u64| -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_u64(f.state, s), IndexRecordOption::Basic)) };
        let pending = count(&BooleanQuery::new(vec![
            (Occur::Must, self.term(f.kind, KIND_FILE)),
            (Occur::Must, Box::new(BooleanQuery::new(vec![(Occur::Should, state(PENDING)), (Occur::Should, state(RETRY))]))),
        ]))?;
        let with_text = count(&BooleanQuery::new(vec![(Occur::Must, self.term(f.kind, KIND_FILE)), (Occur::Must, state(DONE))]))?;
        Ok(Progress { files, pending, with_text })
    }

    /// The index's tokens of `text` (as the `default` tokenizer splits it).
    fn tokens(&self, text: &str) -> Vec<String> {
        let Ok(mut analyzer) = self.index.tokenizer_for_field(self.fields.content) else { return Vec::new() };
        let mut stream = analyzer.token_stream(text);
        let mut out = Vec::new();
        stream.process(&mut |t| out.push(t.text.clone()));
        out
    }

    /// Files matching every word of `words` in their name or text, and of
    /// `content_words` in their text; best first (a name match weighs more),
    /// with their score. At most `limit`.
    pub fn search(&self, words: &[String], content_words: &[String], limit: usize) -> Result<Vec<(i64, f32)>, String> {
        let f = &self.fields;
        let term = |field: Field, t: &str| TermQuery::new(Term::from_field_text(field, t), IndexRecordOption::WithFreqs);
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        for t in words.iter().flat_map(|w| self.tokens(w)) {
            let either: Vec<(Occur, Box<dyn Query>)> = vec![
                (Occur::Should, Box::new(BoostQuery::new(Box::new(term(f.name, &t)), 3.0))),
                (Occur::Should, Box::new(term(f.content, &t))),
            ];
            clauses.push((Occur::Must, Box::new(BooleanQuery::new(either))));
        }
        for t in content_words.iter().flat_map(|w| self.tokens(w)) {
            clauses.push((Occur::Must, Box::new(term(f.content, &t))));
        }
        if clauses.is_empty() {
            return Ok(Vec::new());
        }
        clauses.push((Occur::Must, self.term(f.kind, KIND_FILE)));
        let searcher = self.reader.searcher();
        let found = searcher
            .search(&BooleanQuery::new(clauses), &TopDocs::with_limit(limit.max(1)).order_by_score())
            .map_err(|e| format!("Files search failed: {e}"))?;
        let mut out = Vec::with_capacity(found.len());
        for (score, DocAddress { segment_ord, doc_id }) in found {
            let ids = searcher.segment_reader(segment_ord).fast_fields().column_opt::<u64>("file_id").map_err(|e| e.to_string())?;
            if let Some(id) = ids.and_then(|c| c.first(doc_id)) {
                out.push((id as i64, score));
            }
        }
        Ok(out)
    }

    /// The text of each of these files (those that have one).
    pub fn texts(&self, ids: &[i64]) -> HashMap<i64, String> {
        let searcher = self.reader.searcher();
        ids.iter()
            .filter_map(|id| {
                let d = self.by_key(&searcher, &format!("f:{id}"))?;
                (!d.text.is_empty()).then_some((*id, d.text))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup() -> (TempDir, FilesIndex) {
        let dir = TempDir::new().unwrap();
        let ix = FilesIndex::open(&dir.path().join("tantivy-files"), Arc::default()).unwrap();
        (dir, ix)
    }

    fn file(id: i64, name: &str, sha: &str) -> LiveFile {
        LiveFile { id, name: name.into(), mime: "text/plain".into(), sha: sha.into(), size: 10 }
    }

    fn blobs(shas: &[&str]) -> HashSet<String> {
        shas.iter().map(|s| s.to_string()).collect()
    }

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| s.to_string()).collect()
    }

    fn ids(ix: &FilesIndex, w: &[&str]) -> Vec<i64> {
        ix.search(&words(w), &[], 50).unwrap().into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn queued_read_and_found() {
        let (_d, ix) = setup();
        let r = ix.reconcile(&[file(1, "a.txt", "s1"), file(2, "b.txt", "s2")], &blobs(&["s1", "s2"]), PRIO_BACKFILL).unwrap();
        assert_eq!((r.added, r.queued), (2, 2));
        assert_eq!(ix.progress().unwrap(), Progress { files: 2, pending: 2, with_text: 0 });
        // Nothing changed: nothing written.
        assert!(!ix.reconcile(&[file(1, "a.txt", "s1"), file(2, "b.txt", "s2")], &blobs(&["s1", "s2"]), PRIO_BACKFILL).unwrap().changed());
        assert_eq!(ix.due(0, 10).unwrap().len(), 2);
        assert_eq!(ix.set_result("s1", &Outcome::Text("quarterly invoice from Example".into())).unwrap(), 1);
        assert_eq!(ix.set_result("s2", &Outcome::Nothing).unwrap(), 1);
        assert_eq!(ix.progress().unwrap(), Progress { files: 2, pending: 0, with_text: 1 }, "read is not the same as text found");
        assert_eq!(ids(&ix, &["invoice"]), [1]);
        assert_eq!(ids(&ix, &["b"]), [2], "names are searched too");
        assert!(ids(&ix, &["invoice", "nowhere"]).is_empty(), "every word");
        assert!(ix.search(&[], &words(&["a"]), 10).unwrap().is_empty(), "content: is the text only");
        assert_eq!(ix.texts(&[1, 2]).len(), 1);
    }

    /// A file read with nothing found (a scan before OCR, a PDF that gave no
    /// text) has no text: not counted as such, and read again when the
    /// readers change.
    #[test]
    fn read_with_nothing_found_is_no_text() {
        let (_d, ix) = setup();
        ix.reconcile(&[file(1, "scan.pdf", "s1"), file(2, "a.txt", "s2")], &blobs(&["s1", "s2"]), PRIO_CHANGE).unwrap();
        ix.set_result("s1", &Outcome::Text(" \n\n ".into())).unwrap();
        ix.set_result("s2", &Outcome::Text("minutes".into())).unwrap();
        assert_eq!(ix.progress().unwrap(), Progress { files: 2, pending: 0, with_text: 1 });
        assert_eq!(ix.get(1).unwrap().state, NONE);
        assert_eq!(ix.requeue_unread().unwrap(), 1);
        assert_eq!(ix.due(0, 10).unwrap()[0].file_id, 1);
    }

    #[test]
    fn the_same_content_is_read_once() {
        let (_d, ix) = setup();
        ix.reconcile(&[file(1, "a.txt", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        ix.set_result("s1", &Outcome::Text("budget".into())).unwrap();
        // A copy: known at once.
        let r = ix.reconcile(&[file(1, "a.txt", "s1"), file(2, "copy.txt", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        assert_eq!((r.added, r.queued), (1, 0));
        assert_eq!(ids(&ix, &["budget"]).len(), 2);
        // Two new files with one new content: read once for both.
        ix.reconcile(&[file(1, "a.txt", "s1"), file(2, "copy.txt", "s1"), file(3, "c", "s3"), file(4, "d", "s3")], &blobs(&["s1", "s3"]), PRIO_CHANGE).unwrap();
        assert_eq!(ix.set_result("s3", &Outcome::Text("minutes".into())).unwrap(), 2);
        assert_eq!(ids(&ix, &["minutes"]).len(), 2);
    }

    #[test]
    fn renames_keep_the_text_and_trash_keeps_it_for_a_restore() {
        let (_d, ix) = setup();
        ix.reconcile(&[file(1, "a.txt", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        ix.set_result("s1", &Outcome::Text("budget".into())).unwrap();
        let r = ix.reconcile(&[file(1, "renamed.txt", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        assert_eq!(r.renamed, 1);
        assert_eq!(ids(&ix, &["renamed"]), [1]);
        assert_eq!(ids(&ix, &["budget"]), [1]);
        // To the trash: gone from search, its text kept.
        assert_eq!(ix.reconcile(&[], &blobs(&["s1"]), PRIO_CHANGE).unwrap().removed, 1);
        assert!(ids(&ix, &["budget"]).is_empty());
        assert_eq!(ix.progress().unwrap().files, 0);
        // Restored: nothing to read.
        let r = ix.reconcile(&[file(1, "renamed.txt", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        assert_eq!((r.added, r.queued), (1, 0));
        assert_eq!(ids(&ix, &["budget"]), [1]);
        // Deleted for good: the kept text goes with the blob.
        ix.reconcile(&[], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        ix.reconcile(&[], &blobs(&[]), PRIO_CHANGE).unwrap();
        let r = ix.reconcile(&[file(5, "again.txt", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        assert_eq!(r.queued, 1, "read again");
    }

    #[test]
    fn a_new_version_replaces_the_text() {
        let (_d, ix) = setup();
        ix.reconcile(&[file(1, "a.txt", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        ix.set_result("s1", &Outcome::Text("first draft".into())).unwrap();
        let r = ix.reconcile(&[file(1, "a.txt", "s2")], &blobs(&["s1", "s2"]), PRIO_CHANGE).unwrap();
        assert_eq!((r.replaced, r.queued), (1, 1));
        assert!(ids(&ix, &["draft"]).is_empty(), "only the current version");
        // A result for the old content changes nothing.
        assert_eq!(ix.set_result("s1", &Outcome::Text("first draft".into())).unwrap(), 0);
        ix.set_result("s2", &Outcome::Text("final text".into())).unwrap();
        assert_eq!(ids(&ix, &["final"]), [1]);
        // Back to the first version: its text was kept.
        assert_eq!(ix.reconcile(&[file(1, "a.txt", "s1")], &blobs(&["s1", "s2"]), PRIO_CHANGE).unwrap().queued, 0);
        assert_eq!(ids(&ix, &["draft"]), [1]);
    }

    #[test]
    fn failures_back_off_then_give_up() {
        let (_d, ix) = setup();
        ix.reconcile(&[file(1, "a.pdf", "s1")], &blobs(&["s1"]), PRIO_CHANGE).unwrap();
        ix.set_result("s1", &Outcome::Failed { now: 1000, max_attempts: 2 }).unwrap();
        assert!(ix.due(1000, 10).unwrap().is_empty(), "not before the back-off");
        assert_eq!(ix.due(1000 + backoff_secs(1), 10).unwrap().len(), 1);
        assert_eq!(ix.progress().unwrap().pending, 1);
        ix.set_result("s1", &Outcome::Failed { now: 5000, max_attempts: 2 }).unwrap();
        assert_eq!(ix.progress().unwrap().pending, 0, "given up");
        assert_eq!(ix.get(1).unwrap().state, NONE);
        // The readers changed: tried again.
        assert_eq!(ix.requeue_unread().unwrap(), 1);
        assert_eq!(ix.due(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn user_changes_come_before_the_backfill() {
        let (_d, ix) = setup();
        let old: Vec<LiveFile> = (1..=5).map(|i| file(i, &format!("old{i}"), &format!("o{i}"))).collect();
        ix.reconcile(&old, &blobs(&["o1", "o2", "o3", "o4", "o5"]), PRIO_BACKFILL).unwrap();
        let mut all = old.clone();
        all.push(file(9, "new", "n9"));
        ix.reconcile(&all, &blobs(&["o1", "o2", "o3", "o4", "o5", "n9"]), PRIO_CHANGE).unwrap();
        assert_eq!(ix.due(0, 1).unwrap()[0].file_id, 9);
    }

    #[test]
    fn reopened_it_goes_on() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("tantivy-files");
        {
            let ix = FilesIndex::open(&path, Arc::default()).unwrap();
            ix.reconcile(&[file(1, "a", "s1"), file(2, "b", "s2")], &blobs(&["s1", "s2"]), PRIO_BACKFILL).unwrap();
            ix.set_result("s1", &Outcome::Text("kept".into())).unwrap();
        }
        let ix = FilesIndex::open(&path, Arc::default()).unwrap();
        assert_eq!(ix.progress().unwrap(), Progress { files: 2, pending: 1, with_text: 1 });
        assert_eq!(ix.due(0, 10).unwrap()[0].sha, "s2");
        assert_eq!(ids(&ix, &["kept"]), [1]);
    }
}
