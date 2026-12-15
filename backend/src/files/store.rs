//! The blob store under `DATA_DIR/<user>/files`: every content once, named
//! by its SHA-256 (`blobs/<first two hex>/<sha256>`), immutable. A write
//! streams into `tmp/` while it is hashed and counted ([`stage`]), is moved
//! into place ([`Staged::place`]) and only then gets its database rows, in
//! one transaction: a crash leaves a stray file in `tmp/` (removed at the
//! next start, [`sweep_tmp`]) or an unreferenced blob (removed by
//! [`sweep_orphans`]), never a row without its bytes.
//!
//! Placing a blob and recording it, and removing rows and then their blobs,
//! each run under the user's [`lock`]: otherwise a blob found already in
//! place could be deleted by an emptied trash between the two steps.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use futures::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// The directory below the user's.
pub const DIR: &str = "files";
const BLOBS: &str = "blobs";
const TMP: &str = "tmp";
/// Thumbnails of pictures, by the blob they are of: derived data, made
/// again when missing (not exported).
pub const THUMBS: &str = "thumbs";

/// A stray upload in `tmp/` older than this is removed by the sweep (one
/// in progress is written to all the time).
pub const TMP_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// At start, uploads in `tmp/` older than this are left from before (one
/// that began as the server came up is younger).
pub const TMP_STARTUP_AGE: Duration = Duration::from_secs(60);
/// An unreferenced blob older than this is removed (a younger one may be
/// about to get its row).
pub const ORPHAN_MAX_AGE: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone)]
pub struct Store {
    /// `DATA_DIR/<user>`.
    user_dir: PathBuf,
}

impl Store {
    /// `None` for a user hash that is not one (it names a directory).
    pub fn for_user(data_dir: &str, user_hash: &str) -> Option<Self> {
        crate::db::pool::valid_user_hash(user_hash).then(|| Self { user_dir: Path::new(data_dir).join(user_hash) })
    }

    pub fn root(&self) -> PathBuf {
        self.user_dir.join(DIR)
    }

    fn tmp_dir(&self) -> PathBuf {
        self.root().join(TMP)
    }

    /// Where the blob `sha256` (64 lower-case hex digits) is kept.
    pub fn blob_path(&self, sha256: &str) -> PathBuf {
        let prefix = sha256.get(..2).unwrap_or("00");
        self.root().join(BLOBS).join(prefix).join(sha256)
    }

    /// Where the thumbnail of the blob `sha256` is kept (`files::thumbs`).
    pub fn thumb_path(&self, sha256: &str) -> PathBuf {
        let prefix = sha256.get(..2).unwrap_or("00");
        self.root().join(THUMBS).join(prefix).join(sha256)
    }

    /// The blob's path relative to the user's directory (the export manifest).
    pub fn blob_rel(sha256: &str) -> String {
        format!("{DIR}/{BLOBS}/{}/{sha256}", sha256.get(..2).unwrap_or("00"))
    }

    /// Make `files/tmp`, but never the user's directory itself: a user who
    /// is being deleted (it was moved away) gets an error, not a new one.
    async fn ensure_tmp(&self) -> std::io::Result<PathBuf> {
        if !tokio::fs::metadata(&self.user_dir).await.map(|m| m.is_dir()).unwrap_or(false) {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no user directory"));
        }
        let tmp = self.tmp_dir();
        tokio::fs::create_dir_all(&tmp).await?;
        Ok(tmp)
    }
}

/// Why a write stopped.
#[derive(Debug)]
pub enum StageError {
    /// Over the largest single file (`FILES_MAX_UPLOAD_MB`).
    TooLarge,
    /// Over what the quota leaves.
    OverQuota,
    /// The request body broke off.
    Body(String),
    Io(String),
}

/// An upload in `tmp/`, hashed: removed when dropped unless placed.
#[derive(Debug)]
pub struct Staged {
    path: PathBuf,
    pub sha256: String,
    pub size: u64,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Uploads (and saves) one user may have streaming at once.
pub const MAX_UPLOADS: usize = 4;
/// An upload whose body sends nothing this long is given up (its tmp file
/// goes with it).
pub const IDLE: Duration = Duration::from_secs(120);

/// What a user has streaming into `tmp/` now.
#[derive(Debug, Default)]
struct InFlight {
    uploads: usize,
    bytes: u64,
}

fn in_flight() -> std::sync::MutexGuard<'static, HashMap<String, InFlight>> {
    static MAP: std::sync::OnceLock<Mutex<HashMap<String, InFlight>>> = std::sync::OnceLock::new();
    MAP.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// One of the user's [`MAX_UPLOADS`] uploads at a time, with the bytes it
/// has staged so far: those count against the quota for the user's other
/// uploads until the rows are written ([`Slot::settle`]) or it ends.
#[derive(Debug)]
pub struct Slot {
    user: String,
    bytes: u64,
}

/// A slot for an upload into `store`, or `None` when the user has
/// [`MAX_UPLOADS`] going.
pub fn begin_upload(store: &Store) -> Option<Slot> {
    let user = store.user_dir.to_string_lossy().into_owned();
    let mut map = in_flight();
    let e = map.entry(user.clone()).or_default();
    if e.uploads >= MAX_UPLOADS {
        return None;
    }
    e.uploads += 1;
    Some(Slot { user, bytes: 0 })
}

impl Slot {
    /// Take `n` more bytes, when this upload's `size` (them included) and
    /// what the user's other uploads hold fit in `room`.
    fn reserve(&mut self, n: u64, size: u64, room: u64) -> bool {
        let mut map = in_flight();
        let e = map.entry(self.user.clone()).or_default();
        let others = e.bytes.saturating_sub(self.bytes);
        if size.saturating_add(others) > room {
            return false;
        }
        e.bytes += n;
        self.bytes += n;
        true
    }

    /// The staged bytes are in the database now (or gone): they no longer
    /// count here. The slot stays for the request's next file.
    pub fn settle(&mut self) {
        let mut map = in_flight();
        if let Some(e) = map.get_mut(&self.user) {
            e.bytes = e.bytes.saturating_sub(self.bytes);
        }
        self.bytes = 0;
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut map = in_flight();
        if let Some(e) = map.get_mut(&self.user) {
            e.bytes = e.bytes.saturating_sub(self.bytes);
            e.uploads = e.uploads.saturating_sub(1);
            if e.uploads == 0 {
                map.remove(&self.user);
            }
        }
    }
}

/// Stream `body` into a new file in `tmp/`, hashing and counting as it
/// comes; stop at `max_bytes` (the size limit) or `room` (what the quota
/// leaves, checked again exactly when the rows are written), less what the
/// user's other uploads have staged meanwhile (the `slot`), and when the
/// body stalls for [`IDLE`]. Never holds more than one chunk in memory.
pub async fn stage<S, E>(store: &Store, body: S, max_bytes: u64, room: u64, slot: &mut Slot) -> Result<Staged, StageError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let staged = stage_into(store, body, max_bytes, room, slot).await;
    if staged.is_err() {
        // Its tmp file is gone: so is what it held of the room.
        slot.settle();
    }
    staged
}

async fn stage_into<S, E>(store: &Store, mut body: S, max_bytes: u64, room: u64, slot: &mut Slot) -> Result<Staged, StageError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let tmp = store.ensure_tmp().await.map_err(|e| StageError::Io(e.to_string()))?;
    let path = tmp.join(uuid::Uuid::new_v4().to_string());
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .await
        .map_err(|e| StageError::Io(e.to_string()))?;
    // From here on the file goes when `staged` is dropped (an error too).
    let mut staged = Staged { path, sha256: String::new(), size: 0 };
    let mut hasher = Sha256::new();
    loop {
        let chunk = match tokio::time::timeout(IDLE, body.next()).await {
            Ok(Some(chunk)) => chunk.map_err(|e| StageError::Body(e.to_string()))?,
            Ok(None) => break,
            Err(_) => return Err(StageError::Body("no data for too long".into())),
        };
        let size = staged.size + chunk.len() as u64;
        if size > max_bytes {
            return Err(StageError::TooLarge);
        }
        if size > room || !slot.reserve(chunk.len() as u64, size, room) {
            return Err(StageError::OverQuota);
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(|e| StageError::Io(e.to_string()))?;
        staged.size = size;
    }
    file.sync_all().await.map_err(|e| StageError::Io(e.to_string()))?;
    drop(file);
    staged.sha256 = hex(&hasher.finalize());
    Ok(staged)
}

/// [`stage`] for bytes already in memory (a mail attachment).
pub async fn stage_bytes(store: &Store, data: Vec<u8>, max_bytes: u64, room: u64, slot: &mut Slot) -> Result<Staged, StageError> {
    let once = futures::stream::once(async move { Ok::<_, std::convert::Infallible>(Bytes::from(data)) });
    stage(store, Box::pin(once), max_bytes, room, slot).await
}

impl Staged {
    /// Move into `blobs/` (or drop it, when the same bytes are there
    /// already). Call under the user's [`lock`], then write the rows.
    pub fn place(self, store: &Store) -> std::io::Result<()> {
        let target = store.blob_path(&self.sha256);
        if target.is_file() {
            return Ok(());
        }
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::rename(&self.path, &target)?;
        // The directory entry is on disk before the rows say so.
        if let Some(dir) = target.parent()
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok(())
    }
}

/// Remove blobs no row uses any more (after a commit, under the [`lock`]),
/// and their thumbnails.
pub fn remove_blobs(store: &Store, shas: &[String]) {
    for sha in shas {
        if let Err(e) = std::fs::remove_file(store.blob_path(sha))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = %e, "Files: could not remove a blob");
        }
        let _ = std::fs::remove_file(store.thumb_path(sha));
        let _ = std::fs::remove_file(super::thumbs::tries_path(&store.thumb_path(sha)));
    }
}

/// One lock per user for placing/recording and deleting blobs.
pub fn lock(user_hash: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = std::sync::OnceLock::new();
    let mut map = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    // Locks no one holds are dropped now and then, so the map stays small.
    if map.len() > 1000 {
        map.retain(|_, l| Arc::strong_count(l) > 1);
    }
    map.entry(user_hash.to_string()).or_default().clone()
}

fn older_than(path: &Path, age: Duration, now: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| now.duration_since(t).ok())
        .is_some_and(|d| d >= age)
}

/// Remove uploads left in `tmp/` by a crash or a cut connection. Returns
/// how many.
pub fn sweep_tmp(store: &Store, max_age: Duration) -> usize {
    let now = SystemTime::now();
    let Ok(entries) = std::fs::read_dir(store.tmp_dir()) else { return 0 };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && older_than(&e.path(), max_age, now))
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

/// Every blob file on disk (sha256 names).
pub fn blob_files(store: &Store) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(prefixes) = std::fs::read_dir(store.root().join(BLOBS)) else { return out };
    for p in prefixes.flatten() {
        let Ok(files) = std::fs::read_dir(p.path()) else { continue };
        out.extend(files.flatten().filter_map(|f| f.file_name().into_string().ok()));
    }
    out
}

/// Remove blob files older than `max_age` that `known` (the rows) does not
/// list: left by a crash between placing and recording. Call under the
/// [`lock`]. Returns how many.
pub fn sweep_orphans(store: &Store, known: &std::collections::HashSet<String>, max_age: Duration) -> usize {
    let now = SystemTime::now();
    // Thumbnails of blobs no row uses (one made while its file was deleted).
    if let Ok(prefixes) = std::fs::read_dir(store.root().join(THUMBS)) {
        for p in prefixes.flatten() {
            let Ok(files) = std::fs::read_dir(p.path()) else { continue };
            for f in files.flatten() {
                // `<sha>.tries`: the worker's failures on that thumbnail.
                let sha = |name: &str| name.strip_suffix(".tries").unwrap_or(name).to_string();
                if f.file_name().to_str().is_some_and(|n| !known.contains(&sha(n))) && older_than(&f.path(), max_age, now) {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }
    blob_files(store)
        .into_iter()
        .filter(|sha| !known.contains(sha))
        .map(|sha| store.blob_path(&sha))
        .filter(|p| older_than(p, max_age, now) && std::fs::remove_file(p).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("ab12")).unwrap();
        let store = Store::for_user(dir.path().to_str().unwrap(), "ab12").unwrap();
        (dir, store)
    }

    fn slot() -> Slot {
        let dir = std::env::temp_dir().join(format!("t{}", uuid::Uuid::new_v4().simple()));
        begin_upload(&Store { user_dir: dir }).unwrap()
    }

    fn chunks(parts: &[&'static [u8]]) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Unpin {
        futures::stream::iter(parts.iter().map(|p| Ok(Bytes::from_static(p))).collect::<Vec<_>>())
    }

    #[tokio::test]
    async fn streams_hashes_and_places_once() {
        let (_d, store) = store();
        let staged = stage(&store, chunks(&[b"hello ", b"world"]), 100, 100, &mut slot()).await.unwrap();
        assert_eq!(staged.size, 11);
        assert_eq!(staged.sha256, "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");
        let sha = staged.sha256.clone();
        staged.place(&store).unwrap();
        assert_eq!(std::fs::read(store.blob_path(&sha)).unwrap(), b"hello world");
        // The same bytes again: one blob, no tmp file left.
        let again = stage_bytes(&store, b"hello world".to_vec(), 100, 100, &mut slot()).await.unwrap();
        again.place(&store).unwrap();
        assert_eq!(blob_files(&store), [sha]);
        assert_eq!(std::fs::read_dir(store.tmp_dir()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn limits_stop_the_stream_and_leave_nothing() {
        let (_d, store) = store();
        assert!(matches!(stage(&store, chunks(&[b"12345", b"67890"]), 8, 100, &mut slot()).await, Err(StageError::TooLarge)));
        assert!(matches!(stage(&store, chunks(&[b"12345", b"67890"]), 100, 6, &mut slot()).await, Err(StageError::OverQuota)));
        let broken = futures::stream::iter(vec![Ok(Bytes::from_static(b"12")), Err(std::io::Error::other("reset"))]);
        assert!(matches!(stage(&store, broken, 100, 100, &mut slot()).await, Err(StageError::Body(_))));
        assert_eq!(std::fs::read_dir(store.tmp_dir()).unwrap().count(), 0);
    }

    /// Parallel uploads of one user share what the quota leaves while they
    /// stream, so together they never stage more than it on disk.
    #[tokio::test]
    async fn parallel_uploads_share_the_room_and_are_capped() {
        let (_d, store) = store();
        let mut slots: Vec<Slot> = (0..MAX_UPLOADS).map(|_| begin_upload(&store).unwrap()).collect();
        assert!(begin_upload(&store).is_none(), "at most {MAX_UPLOADS} at once");
        // Room for 10 bytes: the first holds 6 (not yet written as rows).
        let first = stage(&store, chunks(&[b"123", b"456"]), 100, 10, &mut slots[0]).await.unwrap();
        let second = stage(&store, chunks(&[b"abc", b"def"]), 100, 10, &mut slots[1]).await;
        assert!(matches!(second, Err(StageError::OverQuota)));
        assert_eq!(std::fs::read_dir(store.tmp_dir()).unwrap().count(), 1, "the refused one is gone");
        let third = stage(&store, chunks(&[b"abcd"]), 100, 10, &mut slots[2]).await.unwrap();
        // Written as rows: the room is the database's again.
        slots[0].settle();
        slots[2].settle();
        drop((first, third));
        assert!(stage(&store, chunks(&[b"abc", b"def"]), 100, 10, &mut slots[1]).await.is_ok());
        // A slot that ends gives its place back.
        slots.pop();
        assert!(begin_upload(&store).is_some());
    }

    #[tokio::test]
    async fn never_makes_the_user_directory() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::for_user(dir.path().to_str().unwrap(), "cd34").unwrap();
        assert!(matches!(stage_bytes(&store, b"x".to_vec(), 10, 10, &mut slot()).await, Err(StageError::Io(_))));
        assert!(!dir.path().join("cd34").exists());
        assert!(Store::for_user(dir.path().to_str().unwrap(), "../x").is_none());
    }

    #[test]
    fn sweeps_old_tmp_files_and_orphans() {
        let (_d, store) = store();
        std::fs::create_dir_all(store.tmp_dir()).unwrap();
        std::fs::write(store.tmp_dir().join("stray"), b"x").unwrap();
        let sha = "aa".repeat(32);
        std::fs::create_dir_all(store.blob_path(&sha).parent().unwrap()).unwrap();
        std::fs::write(store.blob_path(&sha), b"x").unwrap();
        // Young: kept.
        assert_eq!(sweep_tmp(&store, TMP_MAX_AGE), 0);
        assert_eq!(sweep_tmp(&store, TMP_STARTUP_AGE), 0, "an upload begun at start-up stays");
        assert_eq!(sweep_orphans(&store, &Default::default(), ORPHAN_MAX_AGE), 0);
        assert_eq!(sweep_tmp(&store, Duration::ZERO), 1);
        let known = [sha.clone()].into_iter().collect();
        assert_eq!(sweep_orphans(&store, &known, Duration::ZERO), 0);
        assert_eq!(sweep_orphans(&store, &Default::default(), Duration::ZERO), 1);
    }
}
