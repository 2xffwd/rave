use std::ops::Bound;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};

use serde::Serialize;

use super::highlight::{Highlighter, Target};
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{BooleanQuery, Occur, QueryParser, RangeQuery, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, INDEXED, STORED, STRING, TEXT,
};
use tantivy::schema::Value;
use tantivy::{doc, Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

/// A writer for `index` (15 MB of memory). The lock a dropped writer held is
/// only free once its merge threads are done, which on a busy machine can be a
/// moment after the drop: `LockBusy` is then waited out (up to about 5 s)
/// instead of failing the write. Every index of a user takes its writers here.
pub(crate) fn new_writer(index: &Index) -> tantivy::Result<IndexWriter> {
    let mut wait = std::time::Duration::from_millis(10);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match index.writer(15_000_000) {
            Err(tantivy::TantivyError::LockFailure(tantivy::directory::error::LockError::LockBusy, _))
                if std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(wait);
                wait = (wait * 2).min(std::time::Duration::from_millis(250));
            }
            other => return other,
        }
    }
}

/// A message ready to be indexed into the search engine.
pub struct IndexableMessage {
    pub uid: u32,
    pub folder: String,
    pub subject: String,
    pub from_address: String,
    pub from_name: String,
    pub to_addresses: String,
    pub body_text: String,
    pub date_epoch: i64,
    pub has_attachments: bool,
    /// Attachment names and text. `None`: keep what the index has for the
    /// message (a re-index for another reason, such as the message being
    /// opened, must not drop the text Tika extracted).
    pub attachments: Option<AttachmentFields>,
}

/// The attachment part of a message's index document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttachmentFields {
    pub names: Vec<String>,
    /// Text extracted from the attachments. `None`: keep what is indexed.
    pub texts: Option<Vec<AttachmentText>>,
}

/// The text of one attachment.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentText {
    pub name: String,
    pub text: String,
}

/// A single search result returned from a query.
#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub uid: u32,
    pub folder: String,
    pub score: f32,
    /// The query matched this attachment (its text or its name).
    pub attachment: Option<AttachmentHit>,
}

/// Where in the attachments a result matched.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AttachmentHit {
    pub name: String,
    /// Plain text around the match in the attachment's text (empty when only
    /// the name matched). Not HTML: it comes from an untrusted file.
    pub snippet: String,
}

/// Parameters for a search query, with optional filters.
#[derive(Default)]
pub struct SearchQuery {
    pub text: String,
    pub subject_only: Option<String>,
    pub folder: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub date_from: Option<i64>,
    pub date_to: Option<i64>,
    pub has_attachment: Option<bool>,
    /// `filename:` - words in an attachment's name.
    pub filename: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

/// Top-level search engine that manages per-user indices.
pub struct SearchEngine {
    base_dir: PathBuf,
    /// Indexes opened before, by user: opening one (meta.json, segment
    /// readers, a new reader) cost more than a typical search.
    open: Mutex<std::collections::HashMap<String, UserIndex>>,
    /// Users whose index was recreated with a new schema (see
    /// `take_rebuild_request`).
    rebuild_requests: Mutex<std::collections::HashSet<String>>,
    /// Users shut down (see `crate::users::shutdown`): a deleted user's index
    /// is not opened, so their directory is not made again.
    gate: Arc<crate::users::gate::UserGate>,
    /// Chat indexes opened before, by user (see `super::chat`).
    chat_open: Mutex<std::collections::HashMap<String, super::chat::ChatIndex>>,
    /// How often each user's chat index was made new (see
    /// [`Self::chat_epoch`]).
    chat_epochs: Mutex<std::collections::HashMap<String, u64>>,
    /// Files indexes opened before, by user (see `super::files`).
    files_open: Mutex<std::collections::HashMap<String, super::files::FilesIndex>>,
    /// Notebook indexes opened before, by user (see `crate::notebook::index`).
    notebook_open: Mutex<std::collections::HashMap<String, crate::notebook::index::NotebookIndex>>,
}

/// Most user indexes kept open; beyond that the cache starts over.
const MAX_OPEN_INDEXES: usize = 64;

/// Named field handles for convenient access within the schema.
#[derive(Clone)]
struct SchemaFields {
    uid: Field,
    folder: Field,
    subject: Field,
    from_address: Field,
    from_name: Field,
    to_addresses: Field,
    body_text: Field,
    date_epoch: Field,
    has_attachments: Field,
    attachment_names: Field,
    attachment_text: Field,
    /// Stored only: the attachment each `attachment_text` value came from.
    attachment_sources: Field,
}

/// Commit, then let the merges that the commit started finish. Dropping an
/// `IndexWriter` kills its merge threads, so with a writer per write and no
/// wait, segments were never merged: every write left a segment behind
/// (28 000 of them for one mailbox, slowing every search and write).
fn commit_and_merge(mut writer: IndexWriter, what: &str) -> Result<(), String> {
    writer.commit().map_err(|e| format!("{what}: {e}"))?;
    writer.wait_merging_threads().map_err(|e| format!("{what} (merging): {e}"))
}

/// More segments than this when an index is opened: merge them (see
/// `UserIndex::compact`). The merge policy keeps a healthy index far below it.
const FRAGMENTED_SEGMENTS: usize = 200;
/// Segments merged in one step while compacting.
const COMPACT_CHUNK: usize = 200;

/// One writer lock per user index. Tantivy allows a single `IndexWriter` per
/// index and refuses a second one at once, so a message opened while the deep
/// indexer committed lost its index write (logged, or ignored). Writers now
/// wait for each other instead.
static WRITE_LOCKS: LazyLock<Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

/// The write lock key of a user's chat index.
fn chat_lock_key(user_hash: &str) -> String {
    format!("{user_hash}|chat")
}

/// The write lock key of a user's Files index.
fn notebook_lock_key(user_hash: &str) -> String {
    format!("{user_hash}|notebook")
}

fn files_lock_key(user_hash: &str) -> String {
    format!("{user_hash}|files")
}

fn write_lock(user_hash: &str) -> Arc<Mutex<()>> {
    WRITE_LOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(user_hash.to_string())
        .or_default()
        .clone()
}

/// A per-user Tantivy index with reader and schema. Writing blocks while
/// another write to the same index runs: call it off the async runtime.
#[derive(Clone)]
pub struct UserIndex {
    index: Index,
    reader: IndexReader,
    #[allow(dead_code)]
    schema: Schema,
    fields: SchemaFields,
    write_lock: Arc<Mutex<()>>,
}

/// Build the shared schema used by all user indices.
fn build_schema() -> (Schema, SchemaFields) {
    let mut builder = Schema::builder();

    let uid = builder.add_u64_field("uid", INDEXED | STORED);
    let folder = builder.add_text_field("folder", STRING | STORED);

    let text_indexing = TextFieldIndexing::default()
        .set_tokenizer("default")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let text_stored = TextOptions::default()
        .set_stored()
        .set_indexing_options(text_indexing);

    let subject = builder.add_text_field("subject", text_stored.clone());
    let from_address = builder.add_text_field("from_address", STRING | STORED);
    let from_name = builder.add_text_field("from_name", TEXT | STORED);
    let to_addresses = builder.add_text_field("to_addresses", TEXT);
    let body_text = builder.add_text_field("body_text", TEXT);
    let date_epoch = builder.add_i64_field("date_epoch", INDEXED | STORED);
    let has_attachments = builder.add_u64_field("has_attachments", INDEXED);
    // Stored, so that a re-index for another reason keeps them and a result
    // can say which attachment matched (with a snippet). Capped per message
    // (`attachments::MAX_TEXT_PER_MESSAGE`).
    let attachment_names = builder.add_text_field("attachment_names", text_stored.clone());
    let attachment_text = builder.add_text_field("attachment_text", text_stored.clone());
    let attachment_sources = builder.add_text_field("attachment_sources", STORED);

    let schema = builder.build();
    let fields = SchemaFields {
        uid,
        folder,
        subject,
        from_address,
        from_name,
        to_addresses,
        body_text,
        date_epoch,
        has_attachments,
        attachment_names,
        attachment_text,
        attachment_sources,
    };

    (schema, fields)
}

impl SearchEngine {
    /// Create a new search engine with the given base directory.
    pub fn new(base_dir: PathBuf) -> Self {
        Self {
            base_dir,
            open: Mutex::new(std::collections::HashMap::new()),
            rebuild_requests: Mutex::new(std::collections::HashSet::new()),
            gate: Arc::default(),
            chat_open: Mutex::new(std::collections::HashMap::new()),
            chat_epochs: Mutex::new(std::collections::HashMap::new()),
            files_open: Mutex::new(std::collections::HashMap::new()),
            notebook_open: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Share the user gate of the database pools (see `DbPoolManager::gate`).
    pub fn with_gate(mut self, gate: Arc<crate::users::gate::UserGate>) -> Self {
        self.gate = gate;
        self
    }

    /// Drop the user's cached index (reader, schema) once a write still
    /// running has finished. Handles held elsewhere close when dropped.
    /// Blocks: call it off the async runtime.
    pub fn close_user(&self, user_hash: &str) {
        self.open.lock().unwrap_or_else(|e| e.into_inner()).remove(user_hash);
        self.rebuild_requests.lock().unwrap_or_else(|e| e.into_inner()).remove(user_hash);
        // Writers (and compaction) hold this lock: taking it waits them out.
        drop(write_lock(user_hash).lock().unwrap_or_else(|e| e.into_inner()));
        self.chat_open.lock().unwrap_or_else(|e| e.into_inner()).remove(user_hash);
        drop(write_lock(&chat_lock_key(user_hash)).lock().unwrap_or_else(|e| e.into_inner()));
        self.files_open.lock().unwrap_or_else(|e| e.into_inner()).remove(user_hash);
        drop(write_lock(&files_lock_key(user_hash)).lock().unwrap_or_else(|e| e.into_inner()));
        self.notebook_open.lock().unwrap_or_else(|e| e.into_inner()).remove(user_hash);
        drop(write_lock(&notebook_lock_key(user_hash)).lock().unwrap_or_else(|e| e.into_inner()));
    }

    fn notebook_dir(&self, user_hash: &str) -> PathBuf {
        self.base_dir.join(user_hash).join("tantivy-notebook")
    }

    /// The user's notebook index (`DATA_DIR/<user>/tantivy-notebook/`),
    /// opened (or created) on first use and then kept.
    pub fn open_notebook_index(&self, user_hash: &str) -> Result<crate::notebook::index::NotebookIndex, String> {
        if self.gate.is_deleted(user_hash) {
            return Err("This user's data is being removed".to_string());
        }
        if !crate::db::pool::valid_user_hash(user_hash) {
            return Err("Not a user".to_string());
        }
        let mut open = self.notebook_open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ix) = open.get(user_hash) {
            return Ok(ix.clone());
        }
        let ix = crate::notebook::index::NotebookIndex::open(&self.notebook_dir(user_hash), write_lock(&notebook_lock_key(user_hash)))?;
        if open.len() >= MAX_OPEN_INDEXES {
            open.clear();
        }
        open.insert(user_hash.to_string(), ix.clone());
        Ok(ix)
    }

    fn files_dir(&self, user_hash: &str) -> PathBuf {
        self.base_dir.join(user_hash).join("tantivy-files")
    }

    /// The user's Files index (`DATA_DIR/<user>/tantivy-files/`), opened
    /// (or created) on first use and then kept.
    pub fn open_files_index(&self, user_hash: &str) -> Result<super::files::FilesIndex, String> {
        if self.gate.is_deleted(user_hash) {
            return Err("This user's data is being removed".to_string());
        }
        if !crate::db::pool::valid_user_hash(user_hash) {
            return Err("Not a user".to_string());
        }
        let mut open = self.files_open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ix) = open.get(user_hash) {
            return Ok(ix.clone());
        }
        let ix = super::files::FilesIndex::open(&self.files_dir(user_hash), write_lock(&files_lock_key(user_hash)))?;
        if open.len() >= MAX_OPEN_INDEXES {
            open.clear();
        }
        open.insert(user_hash.to_string(), ix.clone());
        Ok(ix)
    }

    /// Whether the user has a Files index on disk (searching does not make
    /// one: the indexer does).
    pub fn has_files_index(&self, user_hash: &str) -> bool {
        self.files_dir(user_hash).join("meta.json").exists()
    }

    fn chat_dir(&self, user_hash: &str) -> PathBuf {
        self.base_dir.join(user_hash).join("tantivy-chat")
    }

    /// The user's chat index (`DATA_DIR/<user>/tantivy-chat/`), opened (or
    /// created) on first use and then kept.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub fn open_chat_index(&self, user_hash: &str) -> Result<super::chat::ChatIndex, String> {
        if self.gate.is_deleted(user_hash) {
            return Err("This user's data is being removed".to_string());
        }
        let mut open = self.chat_open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ix) = open.get(user_hash) {
            return Ok(ix.clone());
        }
        let ix = super::chat::ChatIndex::open(&self.chat_dir(user_hash), write_lock(&chat_lock_key(user_hash)))?;
        if ix.created {
            *self.chat_epochs.lock().unwrap_or_else(|e| e.into_inner()).entry(user_hash.to_string()).or_default() += 1;
        }
        if open.len() >= MAX_OPEN_INDEXES {
            open.clear();
        }
        open.insert(user_hash.to_string(), ix.clone());
        Ok(ix)
    }

    /// How often the user's chat index was made new since the server
    /// started (none was there, or it had other fields): the chat indexer
    /// reads history again when this changes.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub fn chat_epoch(&self, user_hash: &str) -> u64 {
        self.chat_epochs.lock().unwrap_or_else(|e| e.into_inner()).get(user_hash).copied().unwrap_or(0)
    }

    /// Whether the user has a chat index on disk.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub fn has_chat_index(&self, user_hash: &str) -> bool {
        self.chat_dir(user_hash).exists()
    }

    /// Delete the user's chat index (chat disconnected). Blocks until a
    /// write still running has finished: call it off the async runtime.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub fn remove_chat_index(&self, user_hash: &str) -> Result<(), String> {
        self.chat_open.lock().unwrap_or_else(|e| e.into_inner()).remove(user_hash);
        let lock = write_lock(&chat_lock_key(user_hash));
        let _writing = lock.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.chat_dir(user_hash);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("Failed to remove the chat index: {e}"))?;
        }
        Ok(())
    }

    /// Whether an index is cached for the user.
    #[cfg(test)]
    pub fn is_open(&self, user_hash: &str) -> bool {
        self.open.lock().unwrap_or_else(|e| e.into_inner()).contains_key(user_hash)
    }

    /// True once for a user whose index was recreated for a new schema: it
    /// must be filled again from the cache (`rebuild::start`).
    pub fn take_rebuild_request(&self, user_hash: &str) -> bool {
        self.rebuild_requests.lock().unwrap_or_else(|e| e.into_inner()).remove(user_hash)
    }

    /// Marks a rebuild as unfinished, so that one cut short by a restart is
    /// asked for again when the index is next opened.
    fn rebuild_marker(&self, user_hash: &str) -> PathBuf {
        self.base_dir.join(user_hash).join("search-rebuild-pending")
    }

    pub fn rebuild_started(&self, user_hash: &str) {
        let _ = std::fs::write(self.rebuild_marker(user_hash), b"");
    }

    pub fn rebuild_finished(&self, user_hash: &str) {
        let _ = std::fs::remove_file(self.rebuild_marker(user_hash));
    }

    /// The Tantivy index for a specific user, opened (or created) on first use
    /// and then kept: all handles share one reader, reloaded by every write.
    pub fn open_user_index(&self, user_hash: &str) -> Result<UserIndex, String> {
        if self.gate.is_deleted(user_hash) {
            return Err("This user's data is being removed".to_string());
        }
        if let Some(ix) = self.open.lock().unwrap_or_else(|e| e.into_inner()).get(user_hash) {
            return Ok(ix.clone());
        }
        let ix = self.open_uncached(user_hash)?;
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        // Another request may have opened it meanwhile: keep a single reader.
        if let Some(existing) = open.get(user_hash) {
            return Ok(existing.clone());
        }
        if open.len() >= MAX_OPEN_INDEXES {
            open.clear();
        }
        open.insert(user_hash.to_string(), ix.clone());
        drop(open);
        if ix.segment_count() > FRAGMENTED_SEGMENTS {
            let compacting = ix.clone();
            std::thread::spawn(move || {
                let started = std::time::Instant::now();
                match compacting.compact() {
                    Ok((before, after)) => tracing::info!(
                        before,
                        after,
                        seconds = started.elapsed().as_secs(),
                        "Search index compacted"
                    ),
                    Err(e) => tracing::warn!(error = %e, "Search index compaction failed"),
                }
            });
        }
        Ok(ix)
    }

    fn open_uncached(&self, user_hash: &str) -> Result<UserIndex, String> {
        let index_dir = self.base_dir.join(user_hash).join("tantivy");
        std::fs::create_dir_all(&index_dir)
            .map_err(|e| format!("Failed to create index directory: {e}"))?;

        let (schema, fields) = build_schema();

        let index = match Index::open_in_dir(&index_dir) {
            Ok(existing) if existing.schema() == schema => existing,
            Ok(old) => {
                // Made by a version with other fields (before attachments were
                // indexed): Tantivy cannot add fields to an index, so it is
                // made again and filled from the cache in the background.
                drop(old);
                tracing::info!("Search index has an older schema; recreating it and rebuilding from the cache");
                std::fs::remove_dir_all(&index_dir).map_err(|e| format!("Failed to remove the old index: {e}"))?;
                std::fs::create_dir_all(&index_dir).map_err(|e| format!("Failed to create index directory: {e}"))?;
                self.rebuild_started(user_hash);
                Index::create_in_dir(&index_dir, schema.clone()).map_err(|e| format!("Failed to create index: {e}"))?
            }
            Err(_) => Index::create_in_dir(&index_dir, schema.clone()).map_err(|e| format!("Failed to create index: {e}"))?,
        };

        if self.rebuild_marker(user_hash).exists() {
            self.rebuild_requests.lock().unwrap_or_else(|e| e.into_inner()).insert(user_hash.to_string());
        }

        let reader = index
            .reader_builder()
            // Only this process writes, and every write reloads the reader
            // itself; a watcher would add a polling thread per open index.
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|e| format!("Failed to create index reader: {e}"))?;

        Ok(UserIndex {
            index,
            reader,
            schema,
            fields,
            write_lock: write_lock(user_hash),
        })
    }
}

impl UserIndex {
    /// Index a single message. Uses delete-before-insert for upsert semantics.
    pub fn index_message(&self, msg: &IndexableMessage) -> Result<(), String> {
        self.index_messages_batch(std::slice::from_ref(msg))
    }

    /// Index multiple messages in a single batch. Uses delete-before-insert for each.
    pub fn index_messages_batch(&self, messages: &[IndexableMessage]) -> Result<(), String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut writer: IndexWriter = new_writer(&self.index)
            .map_err(|e| format!("Failed to create index writer: {e}"))?;

        // What is indexed now, for messages that keep their attachment fields.
        let searcher = self.reader.searcher();
        for msg in messages {
            let kept = match &msg.attachments {
                Some(AttachmentFields { texts: Some(_), .. }) => None,
                _ => self.stored_attachments(&searcher, msg.uid, &msg.folder),
            };
            self.delete_existing(&mut writer, msg.uid, &msg.folder);
            let doc = self.build_document(msg, kept);
            writer
                .add_document(doc)
                .map_err(|e| format!("Failed to add document: {e}"))?;
        }

        commit_and_merge(writer, "Failed to commit batch")?;

        self.reader
            .reload()
            .map_err(|e| format!("Failed to reload reader: {e}"))?;

        Ok(())
    }

    /// Remove every document (before the index is rebuilt).
    pub fn clear(&self) -> Result<(), String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let writer: IndexWriter = new_writer(&self.index)
            .map_err(|e| format!("Failed to create index writer: {e}"))?;
        writer
            .delete_all_documents()
            .map_err(|e| format!("Failed to clear the index: {e}"))?;
        commit_and_merge(writer, "Failed to commit")?;
        self.reader.reload().map_err(|e| format!("Failed to reload reader: {e}"))?;
        Ok(())
    }

    /// Merge a fragmented index (left by versions that never merged) down
    /// to a single segment, a chunk at a time, then drop the old files.
    /// Returns the number of segments before and after. Blocks: run it off
    /// the async runtime.
    pub fn compact(&self) -> Result<(usize, usize), String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let before = self.index.searchable_segment_ids().map_err(|e| e.to_string())?.len();
        if before <= 1 {
            return Ok((before, before));
        }
        let mut writer: IndexWriter = new_writer(&self.index)
            .map_err(|e| format!("Failed to create index writer: {e}"))?;
        loop {
            let ids = self.index.searchable_segment_ids().map_err(|e| e.to_string())?;
            if ids.len() <= 1 {
                break;
            }
            for chunk in ids.chunks(COMPACT_CHUNK) {
                if chunk.len() > 1 {
                    writer.merge(chunk).wait().map_err(|e| format!("Failed to merge segments: {e}"))?;
                }
            }
            if ids.len() <= COMPACT_CHUNK {
                break;
            }
        }
        writer.garbage_collect_files().wait().map_err(|e| format!("Failed to remove old index files: {e}"))?;
        writer.wait_merging_threads().map_err(|e| format!("Failed to finish merging: {e}"))?;
        self.reader.reload().map_err(|e| format!("Failed to reload reader: {e}"))?;
        let after = self.index.searchable_segment_ids().map_err(|e| e.to_string())?.len();
        Ok((before, after))
    }

    /// Number of segments the index is made of.
    pub fn segment_count(&self) -> usize {
        self.index.searchable_segment_ids().map(|ids| ids.len()).unwrap_or(0)
    }

    /// Number of documents in the index.
    pub fn num_docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }

    /// Delete a message from the index by uid and folder.
    pub fn delete_message(&self, uid: u32, folder: &str) -> Result<(), String> {
        self.delete_messages(folder, &[uid])
    }

    /// Delete several messages of one folder from the index in a single commit.
    pub fn delete_messages(&self, folder: &str, uids: &[u32]) -> Result<(), String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut writer: IndexWriter = new_writer(&self.index)
            .map_err(|e| format!("Failed to create index writer: {e}"))?;

        for uid in uids {
            self.delete_existing(&mut writer, *uid, folder);
        }

        commit_and_merge(writer, "Failed to commit delete")?;

        self.reader
            .reload()
            .map_err(|e| format!("Failed to reload reader: {e}"))?;

        Ok(())
    }

    /// Search the index with a text query and optional filters.
    /// Returns matching results and total count.
    pub fn search(&self, query: &SearchQuery) -> Result<(Vec<SearchResult>, usize), String> {
        let searcher = self.reader.searcher();

        // Collect all sub-queries into a BooleanQuery with Must clauses.
        let mut clauses: Vec<(Occur, Box<dyn tantivy::query::Query>)> = Vec::new();

        // Build the full-text query across subject, body_text, from_name, to_addresses.
        if !query.text.is_empty() {
            let mut query_parser = QueryParser::for_index(
                &self.index,
                vec![
                    self.fields.subject,
                    self.fields.body_text,
                    self.fields.from_name,
                    self.fields.to_addresses,
                    self.fields.attachment_text,
                    self.fields.attachment_names,
                ],
            );
            // The message itself ranks above a mention deep in an attachment.
            query_parser.set_field_boost(self.fields.attachment_text, 0.5);

            let text_query = query_parser
                .parse_query(&query.text)
                .map_err(|e| format!("Failed to parse query: {e}"))?;

            clauses.push((Occur::Must, text_query));
        }

        // Optional subject-only search (searches only the subject field).
        if let Some(ref subject_text) = query.subject_only {
            let subject_parser = QueryParser::for_index(
                &self.index,
                vec![self.fields.subject],
            );
            let subject_query = subject_parser
                .parse_query(subject_text)
                .map_err(|e| format!("Failed to parse subject query: {e}"))?;
            clauses.push((Occur::Must, subject_query));
        }

        // Optional attachment name search (`filename:`).
        if let Some(ref filename) = query.filename {
            let parser = QueryParser::for_index(&self.index, vec![self.fields.attachment_names]);
            let filename_query = parser
                .parse_query(filename)
                .map_err(|e| format!("Failed to parse filename query: {e}"))?;
            clauses.push((Occur::Must, filename_query));
        }

        // If no text clauses were added, use a match-all query so filters still work.
        if clauses.is_empty() {
            clauses.push((Occur::Must, Box::new(tantivy::query::AllQuery)));
        }

        // Optional folder filter (STRING field -> TermQuery).
        if let Some(ref folder) = query.folder {
            let term = Term::from_field_text(self.fields.folder, folder);
            let folder_query = TermQuery::new(term, IndexRecordOption::Basic);
            clauses.push((Occur::Must, Box::new(folder_query)));
        }

        // Optional from filter: if value contains '@', exact match on from_address;
        // otherwise, text search on from_name.
        if let Some(ref from) = query.from {
            if from.contains('@') {
                let term = Term::from_field_text(self.fields.from_address, from);
                let from_query = TermQuery::new(term, IndexRecordOption::Basic);
                clauses.push((Occur::Must, Box::new(from_query)));
            } else {
                let from_parser = QueryParser::for_index(
                    &self.index,
                    vec![self.fields.from_name],
                );
                let from_query = from_parser
                    .parse_query(from)
                    .map_err(|e| format!("Failed to parse from query: {e}"))?;
                clauses.push((Occur::Must, from_query));
            }
        }

        // Optional to filter (TEXT field -> text search on to_addresses).
        if let Some(ref to) = query.to {
            let to_parser = QueryParser::for_index(
                &self.index,
                vec![self.fields.to_addresses],
            );
            let to_query = to_parser
                .parse_query(to)
                .map_err(|e| format!("Failed to parse to query: {e}"))?;
            clauses.push((Occur::Must, to_query));
        }

        // Optional date range filter.
        if query.date_from.is_some() || query.date_to.is_some() {
            let lower = match query.date_from {
                Some(ts) => Bound::Included(Term::from_field_i64(self.fields.date_epoch, ts)),
                None => Bound::Unbounded,
            };
            let upper = match query.date_to {
                Some(ts) => Bound::Included(Term::from_field_i64(self.fields.date_epoch, ts)),
                None => Bound::Unbounded,
            };
            let range_query = RangeQuery::new(lower, upper);
            clauses.push((Occur::Must, Box::new(range_query)));
        }

        // Optional has_attachment filter.
        if let Some(has_att) = query.has_attachment {
            let val = if has_att { 1u64 } else { 0u64 };
            let term = Term::from_field_u64(self.fields.has_attachments, val);
            let att_query = TermQuery::new(term, IndexRecordOption::Basic);
            clauses.push((Occur::Must, Box::new(att_query)));
        }

        let combined_query = BooleanQuery::new(clauses);

        // Get total count and paginated results.
        let total_limit = query.offset + query.limit;
        let (total_count, top_docs) = searcher
            .search(
                &combined_query,
                &(Count, TopDocs::with_limit(total_limit).order_by_score()),
            )
            .map_err(|e| format!("Search failed: {e}"))?;

        // Which attachment matched: the query's own terms (not the negated
        // ones), on this page of results only.
        let mut highlighter = Highlighter::parse(&query.text);
        if let Some(ref filename) = query.filename {
            highlighter.add_filename(filename);
        }

        let mut results = Vec::new();
        for (i, (score, doc_address)) in top_docs.into_iter().enumerate() {
            if i < query.offset {
                continue;
            }

            let retrieved_doc: TantivyDocument = searcher
                .doc(doc_address)
                .map_err(|e| format!("Failed to retrieve document: {e}"))?;

            let uid_val = retrieved_doc
                .get_first(self.fields.uid)
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;

            let folder_val = retrieved_doc
                .get_first(self.fields.folder)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let attachment = if highlighter.is_empty() { None } else { self.attachment_hit(&retrieved_doc, &highlighter) };

            results.push(SearchResult {
                uid: uid_val,
                folder: folder_val,
                score,
                attachment,
            });
        }

        Ok((results, total_count))
    }

    /// Delete existing documents that match the uid+folder combination.
    fn delete_existing(&self, writer: &mut IndexWriter, uid: u32, folder: &str) {
        let uid_term = Term::from_field_u64(self.fields.uid, uid as u64);
        let folder_term = Term::from_field_text(self.fields.folder, folder);

        let uid_query = TermQuery::new(uid_term, IndexRecordOption::Basic);
        let folder_query = TermQuery::new(folder_term, IndexRecordOption::Basic);

        let delete_query = BooleanQuery::new(vec![
            (Occur::Must, Box::new(uid_query)),
            (Occur::Must, Box::new(folder_query)),
        ]);

        let _ = writer.delete_query(Box::new(delete_query));
    }

    /// The attachment texts a message has in the index now (empty when it
    /// has none or is not indexed).
    pub fn attachment_texts(&self, uid: u32, folder: &str) -> Vec<AttachmentText> {
        self.stored_attachments(&self.reader.searcher(), uid, folder)
            .and_then(|f| f.texts)
            .unwrap_or_default()
    }

    /// The attachment fields a message has in the index now.
    fn stored_attachments(&self, searcher: &tantivy::Searcher, uid: u32, folder: &str) -> Option<AttachmentFields> {
        let query = BooleanQuery::new(vec![
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_u64(self.fields.uid, uid as u64), IndexRecordOption::Basic)) as Box<dyn tantivy::query::Query>),
            (Occur::Must, Box::new(TermQuery::new(Term::from_field_text(self.fields.folder, folder), IndexRecordOption::Basic))),
        ]);
        let (_, address) = searcher.search(&query, &TopDocs::with_limit(1).order_by_score()).ok()?.into_iter().next()?;
        let doc: TantivyDocument = searcher.doc(address).ok()?;
        Some(self.attachment_fields_of(&doc))
    }

    fn attachment_fields_of(&self, doc: &TantivyDocument) -> AttachmentFields {
        let all = |field: Field| -> Vec<String> {
            doc.get_all(field).filter_map(|v| v.as_str().map(str::to_string)).collect()
        };
        let names = all(self.fields.attachment_names);
        let sources = all(self.fields.attachment_sources);
        let texts = all(self.fields.attachment_text)
            .into_iter()
            .enumerate()
            // Decoded here too for text indexed before extraction decoded
            // character references: read back and re-indexed clean.
            .map(|(i, text)| AttachmentText {
                name: sources.get(i).cloned().unwrap_or_default(),
                text: crate::snippet::decode_entities(&text),
            })
            .collect();
        AttachmentFields { names, texts: Some(texts) }
    }

    /// Build a Tantivy document from an IndexableMessage. `kept`: the
    /// attachment fields indexed before, for what the message leaves as is.
    fn build_document(&self, msg: &IndexableMessage, kept: Option<AttachmentFields>) -> TantivyDocument {
        let mut doc = doc!(
            self.fields.uid => msg.uid as u64,
            self.fields.folder => msg.folder.as_str(),
            self.fields.subject => msg.subject.as_str(),
            self.fields.from_address => msg.from_address.as_str(),
            self.fields.from_name => msg.from_name.as_str(),
            self.fields.to_addresses => msg.to_addresses.as_str(),
            self.fields.body_text => msg.body_text.as_str(),
            self.fields.date_epoch => msg.date_epoch,
            self.fields.has_attachments => if msg.has_attachments { 1u64 } else { 0u64 }
        );
        let kept = kept.unwrap_or_default();
        let names = msg.attachments.as_ref().map_or(&kept.names, |a| &a.names);
        let texts = msg
            .attachments
            .as_ref()
            .and_then(|a| a.texts.as_ref())
            .or(kept.texts.as_ref());
        for name in names {
            doc.add_text(self.fields.attachment_names, name);
        }
        for t in texts.into_iter().flatten() {
            doc.add_text(self.fields.attachment_text, &t.text);
            doc.add_text(self.fields.attachment_sources, &t.name);
        }
        doc
    }

    /// The attachment a result matched: the first whose text holds a query
    /// term (with the text around it), else the first whose name does.
    fn attachment_hit(&self, doc: &TantivyDocument, highlighter: &Highlighter) -> Option<AttachmentHit> {
        let fields = self.attachment_fields_of(doc);
        for t in fields.texts.iter().flatten() {
            if let Some(snippet) = highlighter.fragment(Target::AttachmentText, &t.text, ATTACHMENT_SNIPPET_CHARS) {
                return Some(AttachmentHit { name: t.name.clone(), snippet });
            }
        }
        fields
            .names
            .iter()
            .find(|name| !highlighter.byte_ranges(Target::AttachmentName, name).is_empty())
            .map(|name| AttachmentHit { name: name.clone(), snippet: String::new() })
    }
}

/// Longest text shown around a match in an attachment, in characters.
const ATTACHMENT_SNIPPET_CHARS: usize = 160;

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Helper: create a SearchEngine + UserIndex in a temp directory.
    fn setup() -> (TempDir, UserIndex) {
        let tmp = TempDir::new().expect("Failed to create temp dir");
        let engine = SearchEngine::new(tmp.path().to_path_buf());
        let user_index = engine
            .open_user_index("testuser")
            .expect("Failed to open user index");
        (tmp, user_index)
    }

    #[test]
    fn handles_share_one_reader_that_sees_every_write() {
        let tmp = TempDir::new().unwrap();
        let engine = SearchEngine::new(tmp.path().to_path_buf());
        let before = engine.open_user_index("u").unwrap();
        engine.open_user_index("u").unwrap().index_message(&make_message(1, "INBOX", "Hello", "needle")).unwrap();
        let query = SearchQuery { text: "needle".into(), limit: 10, ..Default::default() };
        assert_eq!(before.search(&query).unwrap().0.len(), 1, "a handle opened before the write");
        assert_eq!(engine.open_user_index("u").unwrap().search(&query).unwrap().0.len(), 1);
        assert_eq!(engine.open_user_index("other").unwrap().search(&query).unwrap().0.len(), 0);
    }

    #[test]
    fn concurrent_writers_wait_instead_of_failing() {
        let tmp = TempDir::new().unwrap();
        let engine = SearchEngine::new(tmp.path().to_path_buf());
        let handles: Vec<_> = (0..4u32)
            .map(|t| {
                let ix = engine.open_user_index("concurrent").unwrap();
                std::thread::spawn(move || {
                    for i in 0..5u32 {
                        ix.index_message(&make_message(t * 100 + i, "INBOX", "s", "b")).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("a writer failed");
        }
    }

    #[test]
    fn single_writes_are_merged_instead_of_piling_up() {
        let (_tmp, idx) = setup();
        for uid in 1..=60 {
            idx.index_message(&make_message(uid, "INBOX", &format!("Subject {uid}"), "body")).unwrap();
        }
        // LogMergePolicy merges 8 similar segments at a time: 60 writes used
        // to leave 60 segments.
        assert!(idx.segment_count() < 20, "{} segments", idx.segment_count());
        assert_eq!(idx.num_docs(), 60);
    }

    #[test]
    fn compact_merges_a_fragmented_index_into_one_segment() {
        let (tmp, idx) = setup();
        // What older versions left: a writer per write, dropped before merging.
        for uid in 1..=30u32 {
            let mut writer: IndexWriter = new_writer(&idx.index).unwrap();
            // No merging, and the writer's threads finished before the next
            // one takes the lock (a plain drop left it busy on a loaded CI).
            writer.set_merge_policy(Box::new(tantivy::indexer::NoMergePolicy));
            writer.add_document(idx.build_document(&make_message(uid, "INBOX", "Fragment", "body"), None)).unwrap();
            writer.commit().unwrap();
            writer.wait_merging_threads().unwrap();
        }
        idx.reader.reload().unwrap();
        assert!(idx.segment_count() >= 25, "{} segments", idx.segment_count());

        let (before, after) = idx.compact().unwrap();
        assert!(before >= 25);
        assert_eq!(after, 1);
        assert_eq!(idx.num_docs(), 30);
        let query = SearchQuery { text: "fragment".to_string(), limit: 50, ..Default::default() };
        assert_eq!(idx.search(&query).unwrap().1, 30);
        // The merged-away segments' files are gone.
        let files = std::fs::read_dir(tmp.path().join("testuser").join("tantivy")).unwrap().count();
        assert!(files < 20, "{files} files left");
    }

    fn make_message(uid: u32, folder: &str, subject: &str, body: &str) -> IndexableMessage {
        IndexableMessage {
            uid,
            folder: folder.to_string(),
            subject: subject.to_string(),
            from_address: "sender@example.com".to_string(),
            from_name: "Sender Name".to_string(),
            to_addresses: "recipient@example.com".to_string(),
            body_text: body.to_string(),
            date_epoch: 1700000000,
            has_attachments: false,
            attachments: None,
        }
    }

    #[test]
    fn index_and_search_by_subject() {
        let (_tmp, idx) = setup();

        let msg1 = make_message(1, "INBOX", "Meeting tomorrow morning", "Let us meet.");
        let msg2 = make_message(2, "INBOX", "Invoice for October", "Please pay the invoice.");

        idx.index_message(&msg1).unwrap();
        idx.index_message(&msg2).unwrap();

        let query = SearchQuery {
            text: "meeting".to_string(),
            limit: 10,
            ..Default::default()
        };
        let (results, total) = idx.search(&query).unwrap();

        assert_eq!(total, 1);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].uid, 1);
        assert_eq!(results[0].folder, "INBOX");
    }

    #[test]
    fn index_and_search_by_body() {
        let (_tmp, idx) = setup();

        let msg1 = make_message(1, "INBOX", "Hello", "The quarterly report is attached.");
        let msg2 = make_message(2, "INBOX", "Greetings", "Please review the budget proposal.");

        idx.index_messages_batch(&[msg1, msg2]).unwrap();

        let query = SearchQuery {
            text: "quarterly".to_string(),
            limit: 10,
            ..Default::default()
        };
        let (results, total) = idx.search(&query).unwrap();

        assert_eq!(total, 1);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].uid, 1);
    }

    #[test]
    fn search_with_folder_filter() {
        let (_tmp, idx) = setup();

        let msg1 = make_message(1, "INBOX", "Project update", "Status of the project.");
        let msg2 = make_message(2, "Sent", "Project update", "Status of the project.");

        idx.index_messages_batch(&[msg1, msg2]).unwrap();

        // Search with folder filter for "Sent" only.
        let query = SearchQuery {
            text: "project".to_string(),
            folder: Some("Sent".to_string()),
            limit: 10,
            ..Default::default()
        };
        let (results, total) = idx.search(&query).unwrap();

        assert_eq!(total, 1);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].uid, 2);
        assert_eq!(results[0].folder, "Sent");
    }

    #[test]
    fn search_with_date_range() {
        let (_tmp, idx) = setup();

        let mut msg1 = make_message(1, "INBOX", "January news", "News from January.");
        msg1.date_epoch = 1704067200; // 2024-01-01

        let mut msg2 = make_message(2, "INBOX", "March news", "News from March.");
        msg2.date_epoch = 1709251200; // 2024-03-01

        let mut msg3 = make_message(3, "INBOX", "June news", "News from June.");
        msg3.date_epoch = 1717200000; // 2024-06-01

        idx.index_messages_batch(&[msg1, msg2, msg3]).unwrap();

        // Search for "news" within February to April.
        let query = SearchQuery {
            text: "news".to_string(),
            date_from: Some(1706745600), // 2024-02-01
            date_to: Some(1714521600),   // 2024-05-01
            limit: 10,
            ..Default::default()
        };
        let (results, total) = idx.search(&query).unwrap();

        assert_eq!(total, 1);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].uid, 2);
    }

    #[test]
    fn delete_removes_from_index() {
        let (_tmp, idx) = setup();

        let msg1 = make_message(1, "INBOX", "Important email", "Very important content.");
        let msg2 = make_message(2, "INBOX", "Another email", "Some other important content.");

        idx.index_messages_batch(&[msg1, msg2]).unwrap();

        // Verify both are found.
        let query = SearchQuery {
            text: "important".to_string(),
            limit: 10,
            ..Default::default()
        };
        let (_, total) = idx.search(&query).unwrap();
        assert_eq!(total, 2);

        // Delete message 1.
        idx.delete_message(1, "INBOX").unwrap();

        let (results, total) = idx.search(&query).unwrap();
        assert_eq!(total, 1);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].uid, 2);
    }

    #[test]
    fn search_empty_text_returns_all() {
        let (_tmp, idx) = setup();

        let msg = make_message(1, "INBOX", "Test subject", "Test body text.");
        idx.index_message(&msg).unwrap();

        // Empty text with no filters uses AllQuery — returns everything.
        let query = SearchQuery {
            text: "".to_string(),
            limit: 10,
            ..Default::default()
        };
        let (results, total) = idx.search(&query).unwrap();

        assert_eq!(total, 1);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn search_pagination() {
        let (_tmp, idx) = setup();

        let messages: Vec<IndexableMessage> = (1..=5)
            .map(|i| make_message(i, "INBOX", &format!("Report number {i}"), "Detailed report content here."))
            .collect();

        idx.index_messages_batch(&messages).unwrap();

        // Page 1: limit=2, offset=0.
        let query_page1 = SearchQuery {
            text: "report".to_string(),
            limit: 2,
            offset: 0,
            ..Default::default()
        };
        let (results1, total1) = idx.search(&query_page1).unwrap();
        assert_eq!(total1, 5);
        assert_eq!(results1.len(), 2);

        // Page 2: limit=2, offset=2.
        let query_page2 = SearchQuery {
            text: "report".to_string(),
            limit: 2,
            offset: 2,
            ..Default::default()
        };
        let (results2, total2) = idx.search(&query_page2).unwrap();
        assert_eq!(total2, 5);
        assert_eq!(results2.len(), 2);

        // Results from page 1 and page 2 should be different.
        let uids1: Vec<u32> = results1.iter().map(|r| r.uid).collect();
        let uids2: Vec<u32> = results2.iter().map(|r| r.uid).collect();
        for uid in &uids2 {
            assert!(
                !uids1.contains(uid),
                "Page 2 result uid {uid} should not appear in page 1"
            );
        }
    }

    fn with_attachment(uid: u32, name: &str, text: &str) -> IndexableMessage {
        let mut msg = make_message(uid, "INBOX", "Quote attached", "See the attachment.");
        msg.has_attachments = true;
        msg.attachments = Some(AttachmentFields {
            names: vec![name.to_string(), "photo.jpg".to_string()],
            texts: Some(vec![AttachmentText { name: name.to_string(), text: text.to_string() }]),
        });
        msg
    }

    fn query(text: &str) -> SearchQuery {
        SearchQuery { text: text.to_string(), limit: 10, ..Default::default() }
    }

    #[test]
    fn attachment_text_and_names_are_searchable_and_reported() {
        let (_tmp, idx) = setup();
        idx.index_messages_batch(&[
            with_attachment(1, "offert.pdf", "Price for the <b>xylophone</b> repair: 500 kr"),
            make_message(2, "INBOX", "Other", "No attachments here"),
        ])
        .unwrap();

        let (results, total) = idx.search(&query("xylophone")).unwrap();
        assert_eq!(total, 1);
        let hit = results[0].attachment.as_ref().expect("the attachment is named");
        assert_eq!(hit.name, "offert.pdf");
        assert!(hit.snippet.contains("xylophone"), "{}", hit.snippet);
        // Plain text: markup in the file is not turned into HTML here.
        assert!(hit.snippet.contains("<b>xylophone</b>"), "{}", hit.snippet);

        // A plain word matches attachment names too.
        let (results, _) = idx.search(&query("offert")).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].attachment.as_ref().unwrap(), &AttachmentHit { name: "offert.pdf".into(), snippet: String::new() });

        // filename: looks at names only.
        let by_name = |f: &str| idx.search(&SearchQuery { filename: Some(f.into()), limit: 10, ..Default::default() }).unwrap().1;
        assert_eq!(by_name("offert"), 1);
        assert_eq!(by_name("photo"), 1);
        assert_eq!(by_name("xylophone"), 0);

        // A body match is not reported as an attachment match.
        let (results, _) = idx.search(&query("attachments")).unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].attachment.is_none());
    }

    #[test]
    fn attachment_text_indexed_with_character_references_reads_back_decoded() {
        let (_tmp, idx) = setup();
        // Indexed before extraction decoded them.
        idx.index_message(&with_attachment(1, "brev.pdf", "Policy&#32;no&#32;42 &amp; terms")).unwrap();
        let texts = idx.attachment_texts(1, "INBOX");
        assert_eq!(texts[0].text, "Policy no 42 & terms");
        // Re-indexed with the attachments kept: stored clean from then on.
        let mut reopened = make_message(1, "INBOX", "Quote attached", "New body text");
        reopened.has_attachments = true;
        idx.index_message(&reopened).unwrap();
        assert_eq!(idx.attachment_texts(1, "INBOX")[0].text, "Policy no 42 & terms");
    }

    #[test]
    fn reindexing_without_attachments_keeps_them() {
        let (_tmp, idx) = setup();
        idx.index_message(&with_attachment(1, "offert.pdf", "xylophone")).unwrap();
        // Opened in the app: the body is indexed again, attachments untouched.
        let mut reopened = make_message(1, "INBOX", "Quote attached", "New body text");
        reopened.has_attachments = true;
        idx.index_message(&reopened).unwrap();
        assert_eq!(idx.search(&query("xylophone")).unwrap().1, 1);
        assert_eq!(idx.search(&query("new")).unwrap().1, 1);
        assert_eq!(idx.num_docs(), 1);

        // Names given, text not: the text stays.
        let mut names_only = make_message(1, "INBOX", "Quote attached", "body");
        names_only.attachments = Some(AttachmentFields { names: vec!["renamed.pdf".into()], texts: None });
        idx.index_message(&names_only).unwrap();
        assert_eq!(idx.search(&query("xylophone")).unwrap().0[0].attachment.as_ref().unwrap().name, "offert.pdf");
        assert_eq!(idx.search(&query("renamed")).unwrap().1, 1);
        assert_eq!(idx.search(&query("photo")).unwrap().1, 0);

        // New text replaces the old.
        idx.index_message(&with_attachment(1, "offert.pdf", "marimba")).unwrap();
        assert_eq!(idx.search(&query("xylophone")).unwrap().1, 0);
        assert_eq!(idx.search(&query("marimba")).unwrap().1, 1);
    }

    #[test]
    fn an_index_with_an_older_schema_is_recreated() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("old").join("tantivy");
        std::fs::create_dir_all(&dir).unwrap();
        {
            // The schema before attachments were indexed.
            let mut b = Schema::builder();
            let uid = b.add_u64_field("uid", INDEXED | STORED);
            b.add_text_field("folder", STRING | STORED);
            let index = Index::create_in_dir(&dir, b.build()).unwrap();
            let mut w: IndexWriter = index.writer(15_000_000).unwrap();
            w.add_document(doc!(uid => 1u64)).unwrap();
            w.commit().unwrap();
        }
        let engine = SearchEngine::new(tmp.path().to_path_buf());
        let ix = engine.open_user_index("old").unwrap();
        assert_eq!(ix.num_docs(), 0);
        ix.index_message(&with_attachment(1, "offert.pdf", "xylophone")).unwrap();
        assert_eq!(ix.search(&query("xylophone")).unwrap().1, 1);
        assert!(engine.take_rebuild_request("old"), "a rebuild from the cache is asked for");
        assert!(!engine.take_rebuild_request("old"), "once");
        assert!(!engine.take_rebuild_request("testuser"));
        // Cut short by a restart: asked for again.
        let engine = SearchEngine::new(tmp.path().to_path_buf());
        engine.open_user_index("old").unwrap();
        assert!(engine.take_rebuild_request("old"));
        engine.rebuild_finished("old");
        let engine = SearchEngine::new(tmp.path().to_path_buf());
        engine.open_user_index("old").unwrap();
        assert!(!engine.take_rebuild_request("old"));
    }
}
