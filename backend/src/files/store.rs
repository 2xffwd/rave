//! The blob store under `DATA_DIR/<user>/files`, or `FILES_DIR/<user>` when
//! `FILES_DIR` is set (a NAS share for the growing part; the rows stay in
//! the user's database in `DATA_DIR`): every content once, named
//! by its SHA-256 (`blobs/<first two hex>/<sha256>`), immutable. A write
//! streams into `tmp/` while it is hashed and counted ([`stage`]), is moved
//! into place ([`Staged::place`]) and only then gets its database rows, in
//! one transaction: a crash leaves a stray file in `tmp/` (removed at the
//! next start, [`sweep_tmp`]) or an unreferenced blob (removed by
//! [`sweep_orphans`]), never a row without its bytes. `tmp/` is inside the
//! store's own directory, so placing a blob is a rename within one file
//! system wherever `FILES_DIR` is.
//!
//! Placing a blob and recording it, and removing rows and then their blobs,
//! each run under the user's [`lock`]: otherwise a blob found already in
//! place could be deleted by an emptied trash between the two steps.
//!
//! With `FILES_DIR` set, [`misplaced`] tells when a user's files are not
//! where the rows expect them (left in `DATA_DIR`, or the share missing):
//! Files is then refused for that user rather than shown without its bytes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use futures::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// The directory below the user's in `DATA_DIR` (without `FILES_DIR`).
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
    /// `DATA_DIR/<user>/files`, or `FILES_DIR/<user>`.
    root: PathBuf,
    /// `FILES_DIR` is set: `root` is not below `user_dir`.
    separate: bool,
}

impl Store {
    /// The user's store: below `files_dir` (`FILES_DIR`) when set, else in
    /// `data_dir`. `None` for a user hash that is not one (it names a
    /// directory).
    pub fn for_user(data_dir: &str, files_dir: Option<&str>, user_hash: &str) -> Option<Self> {
        if !crate::db::pool::valid_user_hash(user_hash) {
            return None;
        }
        let user_dir = Path::new(data_dir).join(user_hash);
        Some(match files_dir {
            Some(f) => Self { root: Path::new(f).join(user_hash), user_dir, separate: true },
            None => Self { root: user_dir.join(DIR), user_dir, separate: false },
        })
    }

    /// [`Store::for_user`] as configured (`DATA_DIR`, `FILES_DIR`).
    pub fn of(config: &crate::config::AppConfig, user_hash: &str) -> Option<Self> {
        Self::for_user(&config.data_dir, config.files_dir(), user_hash)
    }

    pub fn root(&self) -> PathBuf {
        self.root.clone()
    }

    /// With `FILES_DIR` set: where the files were kept without it
    /// (`DATA_DIR/<user>/files`).
    pub fn legacy_root(&self) -> Option<PathBuf> {
        self.separate.then(|| self.user_dir.join(DIR))
    }

    fn tmp_dir(&self) -> PathBuf {
        self.root.join(TMP)
    }

    /// Where the blob `sha256` (64 lower-case hex digits) is kept.
    pub fn blob_path(&self, sha256: &str) -> PathBuf {
        let prefix = sha256.get(..2).unwrap_or("00");
        self.root.join(BLOBS).join(prefix).join(sha256)
    }

    /// Where the thumbnail of the blob `sha256` is kept (`files::thumbs`).
    pub fn thumb_path(&self, sha256: &str) -> PathBuf {
        let prefix = sha256.get(..2).unwrap_or("00");
        self.root.join(THUMBS).join(prefix).join(sha256)
    }

    /// The blob's path relative to the user's directory (the export manifest).
    pub fn blob_rel(sha256: &str) -> String {
        format!("{DIR}/{BLOBS}/{}/{sha256}", sha256.get(..2).unwrap_or("00"))
    }

    /// Make the store's own directory when it is not there: with
    /// `FILES_DIR` the user's directory there (0700), only while
    /// `FILES_DIR` has its marker (a share that dropped away is not filled
    /// on the disk below its mount point), and never the user's directory
    /// in `DATA_DIR`: a user who is being deleted (it was moved away) gets
    /// an error, not a new one.
    pub async fn ensure_root(&self) -> std::io::Result<()> {
        if !tokio::fs::metadata(&self.user_dir).await.map(|m| m.is_dir()).unwrap_or(false) {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no user directory"));
        }
        if self.separate && !tokio::fs::metadata(&self.root).await.map(|m| m.is_dir()).unwrap_or(false) {
            let files_dir = self.root.parent().map(Path::to_path_buf).unwrap_or_default();
            if !tokio::task::spawn_blocking(move || super::marker::files_dir_marked(&files_dir)).await.unwrap_or(false) {
                return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "FILES_DIR is not there (no marker)"));
            }
            make_private_dir(&self.root)?;
        }
        Ok(())
    }

    /// Make `tmp/` ([`Store::ensure_root`] first).
    async fn ensure_tmp(&self) -> std::io::Result<PathBuf> {
        self.ensure_root().await?;
        let tmp = self.tmp_dir();
        tokio::fs::create_dir_all(&tmp).await?;
        Ok(tmp)
    }
}

/// `FILES_DIR/<user>`, only its owner may enter (0700); its parent
/// (`FILES_DIR`) must exist, it is never made here.
fn make_private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    match b.create(path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        r => r,
    }
}

/// Why a user's files are not where the rows expect them (`FILES_DIR`).
#[derive(Debug, Clone, PartialEq)]
pub enum Misplaced {
    /// Blobs are still in `DATA_DIR/<user>/files` (FILES_DIR set later and
    /// the files not moved).
    LeftBehind { old: PathBuf, new: PathBuf },
    /// The rows list files but `FILES_DIR/<user>` has no blobs directory
    /// (the share not mounted, or the files not moved back after FILES_DIR
    /// changed).
    Missing { root: PathBuf },
    /// `FILES_DIR` as a whole cannot be used now (not there, or not this
    /// `DATA_DIR`'s: [`super::marker`]).
    Unavailable(super::marker::Problem),
}

impl Misplaced {
    /// For the log (paths for the administrator; never shown to the user).
    pub fn log_message(&self) -> String {
        match self {
            Misplaced::LeftBehind { old, new } => format!(
                "Files: FILES_DIR is set, but this user's files are still in {}. Files is refused for the user until they \
                 are moved to {} (stop Rave, run `rav-email-server files-move`, start it) or FILES_DIR is unset. \
                 Nothing was deleted.",
                old.display(),
                new.display()
            ),
            Misplaced::Missing { root } => format!(
                "Files: the user's files are listed in the database but {} (FILES_DIR) has none: is the share mounted, \
                 or were the files moved elsewhere? Files is refused for the user until they are back. Nothing was deleted.",
                root.display()
            ),
            Misplaced::Unavailable(p) => p.log_message(),
        }
    }
}

/// Whether `dir` has any entry (a missing one has none).
fn has_entries(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some())
}

/// With `FILES_DIR` set: where the user's files are not where they should
/// be (blocking). `has_files`: the user's database lists versions (so
/// blobs must exist). Without `FILES_DIR` always `None` (as before).
pub fn misplaced(store: &Store, has_files: bool) -> Option<Misplaced> {
    let old = store.legacy_root()?;
    if has_entries(&old.join(BLOBS)) {
        return Some(Misplaced::LeftBehind { old, new: store.root() });
    }
    if has_files && !store.root.join(BLOBS).is_dir() {
        return Some(Misplaced::Missing { root: store.root() });
    }
    None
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
        let store = Store::for_user(dir.path().to_str().unwrap(), None, "ab12").unwrap();
        (dir, store)
    }

    fn slot() -> Slot {
        let dir = std::env::temp_dir().join(format!("t{}", uuid::Uuid::new_v4().simple()));
        begin_upload(&Store { root: dir.join(DIR), user_dir: dir, separate: false }).unwrap()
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
        let files = dir.path().join("files");
        std::fs::create_dir(&files).unwrap();
        for files_dir in [None, files.to_str()] {
            let store = Store::for_user(dir.path().to_str().unwrap(), files_dir, "cd34").unwrap();
            assert!(matches!(stage_bytes(&store, b"x".to_vec(), 10, 10, &mut slot()).await, Err(StageError::Io(_))));
            assert!(!dir.path().join("cd34").exists());
            assert!(!files.join("cd34").exists(), "nor its directory in FILES_DIR");
            assert!(Store::for_user(dir.path().to_str().unwrap(), files_dir, "../x").is_none());
        }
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

    /// With FILES_DIR the store is `FILES_DIR/<user>` (made 0700 at the first
    /// write), its `tmp/` beside the blobs (so placing is a rename on one
    /// file system), and nothing is written in `DATA_DIR/<user>`.
    #[tokio::test]
    async fn files_dir_keeps_the_blobs_and_their_tmp_on_the_share() {
        let data = tempfile::TempDir::new().unwrap();
        let share = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(data.path().join("ab12")).unwrap();
        let store = Store::for_user(data.path().to_str().unwrap(), share.path().to_str(), "ab12").unwrap();
        // Not this DATA_DIR's FILES_DIR yet (no marker): the user's directory
        // is not made there (an empty mount point is never written to).
        assert!(matches!(stage_bytes(&store, b"x".to_vec(), 100, 100, &mut slot()).await, Err(StageError::Io(_))));
        assert!(!share.path().join("ab12").exists());
        super::super::marker::adopt(data.path(), share.path()).unwrap();
        assert_eq!(store.root(), share.path().join("ab12"));
        assert_eq!(store.legacy_root(), Some(data.path().join("ab12").join(DIR)));
        assert_eq!(store.thumb_path(&"cd".repeat(32)), share.path().join("ab12/thumbs/cd").join("cd".repeat(32)));
        let staged = stage_bytes(&store, b"hello".to_vec(), 100, 100, &mut slot()).await.unwrap();
        assert!(staged.path.starts_with(share.path().join("ab12/tmp")), "staged inside FILES_DIR");
        let sha = staged.sha256.clone();
        staged.place(&store).unwrap();
        assert_eq!(std::fs::read(share.path().join("ab12/blobs").join(&sha[..2]).join(&sha)).unwrap(), b"hello");
        assert!(!data.path().join("ab12").join(DIR).exists(), "nothing in DATA_DIR");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(share.path().join("ab12")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert_eq!(misplaced(&store, true), None);
        // Without FILES_DIR there is no other place to look at.
        let plain = Store::for_user(data.path().to_str().unwrap(), None, "ab12").unwrap();
        assert_eq!(plain.legacy_root(), None);
        assert_eq!(misplaced(&plain, true), None, "unset: as before, never refused");
    }

    /// FILES_DIR set while the files are still in DATA_DIR, or the share
    /// not there: refused, never shown empty.
    #[test]
    fn misplaced_files_are_told() {
        let data = tempfile::TempDir::new().unwrap();
        let share = tempfile::TempDir::new().unwrap();
        let store = Store::for_user(data.path().to_str().unwrap(), share.path().to_str(), "ab12").unwrap();
        // A new user: nothing anywhere, nothing listed.
        assert_eq!(misplaced(&store, false), None);
        // Listed in the database, nothing on the share (not mounted).
        assert_eq!(misplaced(&store, true), Some(Misplaced::Missing { root: share.path().join("ab12") }));
        // Left in DATA_DIR: told even when the share has some (a half move).
        let old = data.path().join("ab12/files/blobs/aa");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("aa".repeat(32)), b"x").unwrap();
        std::fs::create_dir_all(share.path().join("ab12/blobs")).unwrap();
        let m = misplaced(&store, true).unwrap();
        assert_eq!(m, Misplaced::LeftBehind { old: data.path().join("ab12/files"), new: share.path().join("ab12") });
        assert!(m.log_message().contains("files-move"));
        assert_eq!(misplaced(&store, false), Some(m), "whether or not the rows list any");
        // Moved: fine (an empty blobs directory left behind is no data).
        std::fs::remove_dir_all(&old).unwrap();
        assert_eq!(misplaced(&store, true), None);
    }
}
