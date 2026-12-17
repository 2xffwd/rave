//! The notebook's search index: one Tantivy index per user next to the mail,
//! chat and Files indexes (`DATA_DIR/<user>/tantivy-notebook/`), with each
//! live note's title, body and tag names (protected notes are never in it).
//!
//! It follows the database by signature (etag and tag ids):
//! [`NotebookIndex::reconcile`] adds, rewrites and removes documents. It is
//! run before every search ([`sync`], cheap when nothing changed) and in
//! the background after changes ([`changed`]), so a search always sees the
//! notes as they are.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, BoostQuery, Occur, Query, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, Schema, Value, FAST, STORED, STRING, TEXT};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

use super::db::IndexDoc;

#[derive(Clone)]
struct Fields {
    id: Field,
    sig: Field,
    title: Field,
    body: Field,
    tags: Field,
}

fn build_schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let fields = Fields {
        id: b.add_text_field("id", STRING | STORED | FAST),
        sig: b.add_text_field("sig", STRING | FAST),
        title: b.add_text_field("title", TEXT | STORED),
        body: b.add_text_field("body", TEXT | STORED),
        tags: b.add_text_field("tags", TEXT),
    };
    (b.build(), fields)
}

/// One user's notebook index.
#[derive(Clone)]
pub struct NotebookIndex {
    index: Index,
    reader: IndexReader,
    fields: Fields,
    write_lock: Arc<Mutex<()>>,
}

impl NotebookIndex {
    pub fn open(dir: &std::path::Path, write_lock: Arc<Mutex<()>>) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create the notebook index directory: {e}"))?;
        let (schema, fields) = build_schema();
        let index = match Index::open_in_dir(dir) {
            Ok(existing) if existing.schema() == schema => existing,
            Ok(old) => {
                drop(old);
                std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                Index::create_in_dir(dir, schema).map_err(|e| format!("Failed to create the notebook index: {e}"))?
            }
            Err(_) => Index::create_in_dir(dir, schema).map_err(|e| format!("Failed to create the notebook index: {e}"))?,
        };
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|e| format!("Failed to create the notebook index reader: {e}"))?;
        Ok(Self { index, reader, fields, write_lock })
    }

    /// Note id → signature, as indexed.
    fn scan(&self) -> Result<HashMap<String, String>, String> {
        let searcher = self.reader.searcher();
        let mut out = HashMap::new();
        let e = |e: tantivy::TantivyError| format!("Failed to read the notebook index: {e}");
        for segment in searcher.segment_readers() {
            let ff = segment.fast_fields();
            let ids = ff.str("id").map_err(e)?;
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
                out.insert(str_of(&ids, doc), str_of(&sigs, doc));
            }
        }
        Ok(out)
    }

    /// Make the index hold the notes of `want` (id → signature): those whose
    /// signature differs are read with `load` and written. Returns how many
    /// documents changed.
    pub fn reconcile(&self, want: &HashMap<String, String>, load: impl FnOnce(&[String]) -> Result<Vec<IndexDoc>, String>) -> Result<usize, String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let have = self.scan()?;
        let gone: Vec<&String> = have.keys().filter(|id| !want.contains_key(*id)).collect();
        let stale: Vec<String> = want.iter().filter(|(id, sig)| have.get(*id) != Some(*sig)).map(|(id, _)| id.clone()).collect();
        if gone.is_empty() && stale.is_empty() {
            return Ok(0);
        }
        let docs = load(&stale)?;
        let mut writer: IndexWriter = crate::search::engine::new_writer(&self.index).map_err(|e| format!("Failed to open the notebook index: {e}"))?;
        let f = &self.fields;
        for id in &gone {
            writer.delete_term(Term::from_field_text(f.id, id));
        }
        for d in &docs {
            writer.delete_term(Term::from_field_text(f.id, &d.id));
            let mut doc = TantivyDocument::default();
            doc.add_text(f.id, &d.id);
            doc.add_text(f.sig, want.get(&d.id).map(String::as_str).unwrap_or(""));
            doc.add_text(f.title, &d.title);
            doc.add_text(f.body, &d.body);
            doc.add_text(f.tags, d.tags.join(" "));
            writer.add_document(doc).map_err(|e| format!("Failed to index a note: {e}"))?;
        }
        writer.commit().map_err(|e| format!("Failed to commit the notebook index: {e}"))?;
        writer.wait_merging_threads().map_err(|e| format!("Failed to merge the notebook index: {e}"))?;
        self.reader.reload().map_err(|e| format!("Failed to reload the notebook index: {e}"))?;
        Ok(gone.len() + docs.len())
    }

    fn tokens(&self, text: &str) -> Vec<String> {
        let Ok(mut analyzer) = self.index.tokenizer_for_field(self.fields.body) else { return Vec::new() };
        let mut stream = analyzer.token_stream(text);
        let mut out = Vec::new();
        stream.process(&mut |t| out.push(t.text.clone()));
        out
    }

    /// Notes with every word of `words` in their title, body or tags, and
    /// every word of `title_words` in the title; best first (a title match
    /// weighs most). At most `limit`.
    pub fn search(&self, words: &[String], title_words: &[String], limit: usize) -> Result<Vec<(String, f32)>, String> {
        let f = &self.fields;
        let term = |field: Field, t: &str| TermQuery::new(Term::from_field_text(field, t), IndexRecordOption::WithFreqs);
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        for t in words.iter().flat_map(|w| self.tokens(w)) {
            let any: Vec<(Occur, Box<dyn Query>)> = vec![
                (Occur::Should, Box::new(BoostQuery::new(Box::new(term(f.title, &t)), 4.0))),
                (Occur::Should, Box::new(BoostQuery::new(Box::new(term(f.tags, &t)), 2.0))),
                (Occur::Should, Box::new(term(f.body, &t))),
            ];
            clauses.push((Occur::Must, Box::new(BooleanQuery::new(any))));
        }
        for t in title_words.iter().flat_map(|w| self.tokens(w)) {
            clauses.push((Occur::Must, Box::new(term(f.title, &t))));
        }
        if clauses.is_empty() {
            return Ok(Vec::new());
        }
        let searcher = self.reader.searcher();
        let found = searcher
            .search(&BooleanQuery::new(clauses), &TopDocs::with_limit(limit.max(1)).order_by_score())
            .map_err(|e| format!("Notebook search failed: {e}"))?;
        let mut out = Vec::with_capacity(found.len());
        for (score, address) in found {
            let doc: TantivyDocument = searcher.doc(address).map_err(|e| e.to_string())?;
            if let Some(id) = doc.get_first(f.id).and_then(|v| v.as_str()) {
                out.push((id.to_string(), score));
            }
        }
        Ok(out)
    }

    /// How many notes the index holds.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.scan().map(|m| m.len()).unwrap_or(0)
    }
}

/// Bring the user's index up to date with their database (blocking: call
/// it off the async runtime).
pub fn sync_blocking(engine: &crate::search::engine::SearchEngine, conn: &rusqlite::Connection, user: &str) -> Result<usize, String> {
    let ix = engine.open_notebook_index(user)?;
    let want = super::db::index_sigs(conn).map_err(|e| format!("{e:?}"))?;
    ix.reconcile(&want, |ids| super::db::index_docs(conn, ids).map_err(|e| format!("{e:?}")))
}

/// [`sync_blocking`] on the user's database.
pub async fn sync(engine: &Arc<crate::search::engine::SearchEngine>, pools: &crate::db::pool::DbPoolManager, user: &str) -> Result<usize, String> {
    let (engine, u) = (engine.clone(), user.to_string());
    crate::db::pool::with_user_db(pools, user, move |c| sync_blocking(&engine, c, &u)).await
}

/// Users whose index a background sync is under way for (one at a time).
fn pending() -> std::sync::MutexGuard<'static, HashSet<String>> {
    static SET: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    SET.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The user's notes changed: sync their index in the background (a search
/// syncs first anyway; this keeps that cheap).
pub fn changed(engine: &Arc<crate::search::engine::SearchEngine>, pools: &Arc<crate::db::pool::DbPoolManager>, user: &str) {
    if !pending().insert(user.to_string()) {
        return;
    }
    let (engine, pools, user) = (engine.clone(), pools.clone(), user.to_string());
    tokio::spawn(async move {
        // Saves come in bursts (typing): one pass after them.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        pending().remove(&user);
        if let Err(e) = sync(&engine, &pools, &user).await {
            tracing::warn!(error = %e, "Notes: the search index could not be updated");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(id: &str, title: &str, body: &str, tags: &[&str]) -> IndexDoc {
        IndexDoc { id: id.into(), title: title.into(), body: body.into(), tags: tags.iter().map(|t| t.to_string()).collect(), modified_at: 0 }
    }

    #[test]
    fn reconcile_follows_signatures_and_search_ranks_titles_first() {
        let dir = tempfile::TempDir::new().unwrap();
        let ix = NotebookIndex::open(&dir.path().join("tantivy-notebook"), Arc::default()).unwrap();
        let mut want: HashMap<String, String> = [("a".to_string(), "1".to_string()), ("b".to_string(), "1".to_string())].into_iter().collect();
        let docs = |ids: &[String]| -> Result<Vec<IndexDoc>, String> {
            Ok(ids
                .iter()
                .map(|id| if id == "a" { doc("a", "Garden plan", "tomatoes and beans", &["home"]) } else { doc("b", "Recipes", "beans with garden herbs", &[]) })
                .collect())
        };
        assert_eq!(ix.reconcile(&want, docs).unwrap(), 2);
        assert_eq!(ix.reconcile(&want, docs).unwrap(), 0, "nothing changed");
        let hits = ix.search(&["garden".into()], &[], 10).unwrap();
        assert_eq!(hits.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), ["a", "b"], "title first");
        assert_eq!(ix.search(&["home".into()], &[], 10).unwrap().len(), 1, "tags are searched");
        assert_eq!(ix.search(&["beans".into()], &["recipes".into()], 10).unwrap().len(), 1);
        want.remove("b");
        assert_eq!(ix.reconcile(&want, docs).unwrap(), 1);
        assert_eq!(ix.len(), 1);
    }
}
