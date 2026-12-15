//! A Google Takeout archive into Files: the way without OAuth. The user
//! uploads the zip (`POST /api/files/import/takeout`, streamed to
//! `DATA_DIR/<user>/files/import/<job>.zip`, at most `FILES_MAX_UPLOAD_MB`
//! like any upload: Takeout splits archives at a size the user picks), and
//! a background job unpacks it into
//! *Google Drive (imported YYYY-MM-DD)* (the same folder for every part of
//! one day). Google Docs are in the archive as docx, xlsx and pptx already.
//!
//! - **Safe unpacking:** nothing is written to disk by its name in the
//!   archive; each entry's path is split into levels, and an absolute path,
//!   a drive letter, a `..` level, a NUL or a path too deep is refused
//!   (listed as `unsafe_path`); each level then goes through Files' name
//!   rules. Links and encrypted entries are skipped.
//! - **Zip bombs:** the central directory is read first (at most
//!   [`MAX_ENTRIES`] entries and [`MAX_DIRECTORY`] bytes of it, before the
//!   zip reader allocates anything for them); the entries' declared sizes
//!   together at most [`MAX_TOTAL`] and [`MAX_TOTAL_RATIO`] times the
//!   archive; an entry over 1 MB at most [`MAX_ENTRY_RATIO`] times its
//!   compressed size. While unpacking, an entry that gives more than it
//!   declared is stopped. An entry over `FILES_MAX_UPLOAD_MB` is skipped.
//! - **Takeout's layout:** `Takeout/Drive/...` (also `Takeout/Google
//!   Drive/...`) goes to the top folder; other products in the archive keep
//!   their folder (`Takeout/Mail/...` → `Mail/...`); `archive_browser.html`
//!   is left out.
//! - **Not twice:** a file another Takeout import brought (same path in the
//!   archive, size and CRC-32) that is still in Files is not brought again.
//!   The archive is removed when the import is done.
//! - **Kept archives:** archives do not count against the Files quota, so
//!   few are kept: the one of a stopped or failed import (for Resume) only
//!   until another archive is uploaded, and at most [`KEEP_STOPPED`]; what
//!   an interrupted upload left is removed too ([`sweep`]).

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use futures::{Stream, StreamExt};
use rusqlite::{params, Connection};
use tokio::io::AsyncWriteExt;

use super::db::{self, item, phase, Item, Listed, Settle};
use super::drive::{still_running, stopped};
use super::{codes, dbq, Env, Fail, Outcome, RunState, Sink, Wrote};
use crate::files::db::{self as fdb, FilesError, OnExisting};
use crate::files::names;

/// Entries in one archive at most.
pub const MAX_ENTRIES: u64 = 100_000;
/// Bytes of the central directory at most.
pub const MAX_DIRECTORY: u64 = 64 * 1024 * 1024;
/// The entries' declared sizes together at most.
pub const MAX_TOTAL: u64 = 1024 * 1024 * 1024 * 1024;
/// ... and at most this many times the archive.
pub const MAX_TOTAL_RATIO: u64 = 50;
/// An entry over [`RATIO_FROM`] at most this many times its compressed size.
pub const MAX_ENTRY_RATIO: u64 = 1000;
const RATIO_FROM: u64 = 1024 * 1024;
/// Longest entry name read.
const MAX_ENTRY_NAME: usize = 4096;
/// Files settled per batch read from the ledger.
const BATCH: u32 = 50;
/// An upload that sends nothing this long is given up.
const IDLE: std::time::Duration = std::time::Duration::from_secs(120);

pub fn archive_path(env: &Env, user: &str, job: i64) -> Option<PathBuf> {
    env.import_dir(user).map(|d| d.join(format!("{job}.zip")))
}

/// How long the archive of a stopped or failed import is kept for Resume.
pub const KEEP_STOPPED: i64 = 7 * 24 * 3600;

/// What [`sweep`] keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Archives of running imports, and of stopped or failed ones for
    /// [`KEEP_STOPPED`].
    Recent,
    /// Archives of running imports only (a new archive is coming).
    Running,
}

/// Remove from the user's import directory the archives no import needs:
/// of jobs that are gone or done, of stopped or failed ones per `keep`, and
/// `.zip.part` files no upload has written to for a while (a restart or a
/// broken connection mid-upload). Returns how many files went.
pub async fn sweep(env: &Env, user: &str, keep: Keep, now: i64) -> Result<usize, Fail> {
    let Some(dir) = env.import_dir(user) else { return Ok(0) };
    let jobs = dbq(env, user, db::jobs).await?;
    let mut entries = match tokio::fs::read_dir(&dir).await {
        Ok(e) => e,
        Err(_) => return Ok(0),
    };
    let mut removed = 0;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().into_owned();
        let goes = if name.ends_with(".zip.part") {
            // An upload in progress writes at least every IDLE.
            let age = entry.metadata().await.ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok());
            age.is_some_and(|a| a > IDLE * 2)
        } else if let Some(id) = name.strip_suffix(".zip").and_then(|n| n.parse::<i64>().ok()) {
            match jobs.iter().find(|j| j.id == id && j.kind == db::kind::TAKEOUT) {
                None => true,
                Some(j) => match j.state.as_str() {
                    db::state::RUNNING => false,
                    db::state::STOPPED | db::state::ERROR => keep == Keep::Running || now - j.updated_at >= KEEP_STOPPED,
                    _ => true,
                },
            }
        } else {
            false
        };
        if goes && tokio::fs::remove_file(entry.path()).await.is_ok() {
            tracing::info!(file = %name, "Files import: removed an archive no import needs");
            removed += 1;
        }
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// The upload
// ---------------------------------------------------------------------------

/// Why an upload stopped.
#[derive(Debug)]
pub enum UploadError {
    TooLarge,
    Body(String),
    Io(String),
}

/// Stream the archive to `path` (through a `.part` file), at most `max`
/// bytes, giving up when the body stalls. Returns its size.
pub async fn receive<S, E>(path: &std::path::Path, mut body: S, max: u64) -> Result<u64, UploadError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let part = path.with_extension("zip.part");
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(|e| UploadError::Io(e.to_string()))?;
    }
    let result = async {
        let mut file = tokio::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&part).await.map_err(|e| UploadError::Io(e.to_string()))?;
        let mut size = 0u64;
        loop {
            let chunk = match tokio::time::timeout(IDLE, body.next()).await {
                Ok(Some(c)) => c.map_err(|e| UploadError::Body(e.to_string()))?,
                Ok(None) => break,
                Err(_) => return Err(UploadError::Body("no data for too long".into())),
            };
            size += chunk.len() as u64;
            if size > max {
                return Err(UploadError::TooLarge);
            }
            file.write_all(&chunk).await.map_err(|e| UploadError::Io(e.to_string()))?;
        }
        file.sync_all().await.map_err(|e| UploadError::Io(e.to_string()))?;
        Ok(size)
    }
    .await;
    match result {
        Ok(size) => {
            tokio::fs::rename(&part, path).await.map_err(|e| UploadError::Io(e.to_string()))?;
            Ok(size)
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Reading the archive safely
// ---------------------------------------------------------------------------

/// What the end of the central directory says: entries and its size.
pub fn directory_of<R: Read + Seek>(r: &mut R) -> std::io::Result<(u64, u64)> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    let len = r.seek(SeekFrom::End(0))?;
    let tail = len.min(22 + 65_535);
    r.seek(SeekFrom::Start(len - tail))?;
    let mut buf = vec![0u8; tail as usize];
    r.read_exact(&mut buf)?;
    let at = (0..buf.len().saturating_sub(21)).rev().find(|&i| buf[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]).ok_or_else(|| bad("not a zip archive"))?;
    let u16_at = |o: usize| u16::from_le_bytes([buf[at + o], buf[at + o + 1]]) as u64;
    let u32_at = |o: usize| u32::from_le_bytes([buf[at + o], buf[at + o + 1], buf[at + o + 2], buf[at + o + 3]]) as u64;
    let (entries, size) = (u16_at(10), u32_at(12));
    if entries != 0xFFFF && size != 0xFFFF_FFFF && u32_at(16) != 0xFFFF_FFFF {
        return Ok((entries, size));
    }
    // Zip64: the locator right before, then the record it points to.
    if at < 20 || buf[at - 20..at - 16] != [0x50, 0x4b, 0x06, 0x07] {
        return Ok((entries, size));
    }
    let off = u64::from_le_bytes(buf[at - 12..at - 4].try_into().map_err(|_| bad("zip64 locator"))?);
    if off >= len {
        return Err(bad("zip64 record out of the file"));
    }
    r.seek(SeekFrom::Start(off))?;
    let mut rec = [0u8; 56];
    r.read_exact(&mut rec)?;
    if rec[..4] != [0x50, 0x4b, 0x06, 0x06] {
        return Err(bad("zip64 record"));
    }
    let n = u64::from_le_bytes(rec[32..40].try_into().map_err(|_| bad("zip64 record"))?);
    let s = u64::from_le_bytes(rec[40..48].try_into().map_err(|_| bad("zip64 record"))?);
    Ok((n, s))
}

/// An entry's path as levels of Files names, below the import's top
/// folder. `Err`: refused (unsafe). `Ok(None)`: left out (Takeout's index,
/// the top itself).
pub fn clean_path(raw: &str) -> Result<Option<Vec<String>>, ()> {
    if raw.len() > MAX_ENTRY_NAME || raw.contains('\0') {
        return Err(());
    }
    let raw = raw.replace('\\', "/");
    let b = raw.as_bytes();
    if raw.starts_with('/') || (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()) {
        return Err(());
    }
    let mut levels: Vec<&str> = Vec::new();
    for l in raw.split('/') {
        match l {
            "" | "." => {}
            ".." => return Err(()),
            l => levels.push(l),
        }
    }
    if levels.first() == Some(&"Takeout") {
        levels.remove(0);
        if levels == ["archive_browser.html"] {
            return Ok(None);
        }
        if matches!(levels.first(), Some(&"Drive") | Some(&"Google Drive")) {
            levels.remove(0);
        }
    }
    if levels.is_empty() {
        return Ok(None);
    }
    if levels.len() > names::MAX_DEPTH {
        return Err(());
    }
    Ok(Some(levels.iter().map(|l| names::sanitize(l, "_")).collect()))
}

/// What the listing found in the archive.
#[derive(Debug, Default)]
pub struct Scan {
    pub items: Vec<Listed>,
    /// Entries left out at once, by name: the reason's code.
    pub skipped: Vec<(String, &'static str)>,
}

/// Unix seconds of a zip time (taken as UTC).
fn zip_time(t: zip::DateTime) -> Option<i64> {
    chrono::NaiveDate::from_ymd_opt(t.year() as i32, t.month() as u32, t.day() as u32)?
        .and_hms_opt(t.hour() as u32, t.minute() as u32, t.second() as u32)
        .map(|d| d.and_utc().timestamp())
}

/// Check the archive against the limits and list its entries.
pub fn scan(path: &std::path::Path) -> Result<Scan, Fail> {
    let bad = |m: String| Fail::fatal(codes::BAD_ARCHIVE, m);
    let mut file = std::fs::File::open(path).map_err(|_| Fail::fatal(codes::NO_ARCHIVE, "The uploaded archive is gone; upload it again"))?;
    let archive_size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let (entries, dir) = directory_of(&mut file).map_err(|e| bad(format!("Not a zip archive ({e})")))?;
    if entries > MAX_ENTRIES {
        return Err(bad(format!("The archive has more than {MAX_ENTRIES} entries")));
    }
    if dir > MAX_DIRECTORY {
        return Err(bad("The archive's directory is too large".into()));
    }
    file.seek(SeekFrom::Start(0)).map_err(|e| Fail::transient(e.to_string()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad(format!("Not a zip archive ({e})")))?;
    if zip.len() as u64 > MAX_ENTRIES {
        return Err(bad(format!("The archive has more than {MAX_ENTRIES} entries")));
    }
    let mut out = Scan::default();
    let mut total = 0u64;
    let mut seen = std::collections::HashSet::new();
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i).map_err(|e| bad(format!("A broken entry ({e})")))?;
        let raw = match e.name() {
            Ok(n) => n.into_owned(),
            Err(_) => continue,
        };
        let (size, packed) = (e.size(), e.compressed_size());
        total = total.saturating_add(size);
        if total > MAX_TOTAL || total > archive_size.saturating_mul(MAX_TOTAL_RATIO).max(RATIO_FROM) {
            return Err(bad("The archive unpacks to far more than its size (a zip bomb?)".into()));
        }
        if size > RATIO_FROM && size / packed.max(1) > MAX_ENTRY_RATIO {
            return Err(bad("An entry unpacks to far more than its size (a zip bomb?)".into()));
        }
        let item_id: String = raw.chars().take(MAX_ENTRY_NAME).collect();
        if !seen.insert(item_id.clone()) {
            continue;
        }
        let levels = match clean_path(&raw) {
            Ok(Some(l)) => l,
            Ok(None) => continue,
            Err(()) => {
                out.skipped.push((item_id, "unsafe_path"));
                continue;
            }
        };
        let is_dir = e.is_dir();
        if !is_dir && e.is_symlink() {
            out.skipped.push((item_id, "link"));
            continue;
        }
        if !is_dir && e.encrypted() {
            out.skipped.push((item_id, "encrypted"));
            continue;
        }
        let (parent, name) = (levels[..levels.len() - 1].join("/"), levels[levels.len() - 1].clone());
        out.items.push(Listed {
            item_id,
            kind: if is_dir { db::FOLDER } else { db::FILE },
            name,
            parent_item: Some(parent),
            mime: String::new(),
            size: Some(size),
            md5: (!is_dir).then(|| format!("{size}:{:08x}", e.crc32())),
            modified: None,
            modified_at: e.last_modified().and_then(zip_time),
        });
    }
    Ok(out)
}

/// Read one entry into `tx` in chunks; stop when it gives more than it
/// declared. Runs on a blocking thread.
fn read_entry(zip: &Mutex<zip::ZipArchive<std::fs::File>>, name: &str, declared: u64, tx: tokio::sync::mpsc::Sender<Result<Bytes, String>>) {
    let mut zip = zip.lock().unwrap_or_else(|e| e.into_inner());
    let mut entry = match zip.by_name(name) {
        Ok(e) => e,
        Err(e) => {
            let _ = tx.blocking_send(Err(e.to_string()));
            return;
        }
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        match entry.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                total += n as u64;
                if total > declared {
                    let _ = tx.blocking_send(Err("the entry is larger than it says".into()));
                    return;
                }
                if tx.blocking_send(Ok(Bytes::copy_from_slice(&buf[..n]))).is_err() {
                    return;
                }
            }
            Err(e) => {
                let _ = tx.blocking_send(Err(e.to_string()));
                return;
            }
        }
    }
}

fn entry_stream(zip: Arc<Mutex<zip::ZipArchive<std::fs::File>>>, name: String, declared: u64) -> impl Stream<Item = Result<Bytes, String>> + Unpin {
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::task::spawn_blocking(move || read_entry(&zip, &name, declared, tx));
    Box::pin(futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|x| (x, rx)) }))
}

// ---------------------------------------------------------------------------
// The run
// ---------------------------------------------------------------------------

pub async fn run(env: &Env, user: &str, job: &db::Job, rs: &mut RunState, stop: &AtomicBool) -> Result<Outcome, Fail> {
    let id = job.id;
    let path = archive_path(env, user, id).ok_or_else(|| Fail::fatal(codes::FAILED, "not a user"))?;
    let now = super::now();
    dbq(env, user, move |c| db::set_wait(c, id, None, None, now)).await?;
    let result = go(env, user, job, &path, rs, stop).await;
    // Done, or an archive that cannot be imported: it goes.
    let fatal = matches!(&result, Err(f) if f.kind == super::FailKind::Fatal && f.code != codes::QUOTA);
    if matches!(result, Ok(Outcome::Done)) || fatal {
        let _ = tokio::fs::remove_file(&path).await;
    }
    result
}

async fn go(env: &Env, user: &str, job: &db::Job, path: &std::path::Path, rs: &mut RunState, stop: &AtomicBool) -> Result<Outcome, Fail> {
    let id = job.id;
    if job.phase == phase::LIST {
        let p = path.to_path_buf();
        let scan = tokio::task::spawn_blocking(move || scan(&p)).await.map_err(|e| Fail::transient(e.to_string()))??;
        let (run, now) = (job.run, super::now());
        dbq(env, user, move |c| {
            crate::db::write_atomic(c, |c| {
                db::upsert_listed(c, id, run, &scan.items, now)?;
                let skipped: Vec<Listed> = scan
                    .skipped
                    .iter()
                    .map(|(n, _)| Listed { item_id: n.clone(), kind: db::FILE, name: n.rsplit(['/', '\\']).next().unwrap_or(n).chars().take(255).collect(), ..Listed::default() })
                    .collect();
                db::upsert_listed(c, id, run, &skipped, now)?;
                for (n, reason) in &scan.skipped {
                    db::settle(c, id, n, &Settle { state: item::SKIPPED, reason: Some(reason.to_string()), ..Settle::default() }, now)?;
                }
                db::set_phase(c, id, phase::FILES, now)
            })
        })
        .await?;
    }
    let p = path.to_path_buf();
    let zip = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&p).map_err(|_| Fail::fatal(codes::NO_ARCHIVE, "The uploaded archive is gone; upload it again"))?;
        zip::ZipArchive::new(f).map_err(|e| Fail::fatal(codes::BAD_ARCHIVE, format!("Not a zip archive ({e})")))
    })
    .await
    .map_err(|e| Fail::transient(e.to_string()))??;
    let zip = Arc::new(Mutex::new(zip));

    let (j, now) = (job.clone(), super::now());
    let (root, made) = dbq(env, user, move |c| {
        fdb::tx(c, |c| {
            let (root, _) = super::ensure_roots(c, &j, false, now)?;
            let made = make_folders(c, j.id, root, now)?;
            Ok((root, made))
        })
        .map_err(|e| format!("{e:?}"))
    })
    .await?;
    let mut sink = Sink::open(env, user).await?;
    if !made.is_empty() {
        super::publish(env, user, vec![0, root], made).await;
    }
    loop {
        let batch = dbq(env, user, move |c| db::pending_files(c, id, BATCH)).await?;
        if batch.is_empty() {
            break;
        }
        for it in batch {
            if stopped(env, user, stop) || still_running(env, user, id).await? != Some(true) {
                sink.flush().await;
                return Ok(Outcome::Stopped);
            }
            if let Err(f) = one(env, user, &mut sink, id, root, &zip, it).await {
                sink.flush().await;
                return Err(f);
            }
            rs.failures = 0;
        }
    }
    sink.flush().await;
    let now = super::now();
    dbq(env, user, move |c| db::set_state(c, id, db::state::DONE, now)).await?;
    tracing::info!(job = id, "Files import: Takeout archive done");
    Ok(Outcome::Done)
}

fn levels(parent: &Option<String>) -> Vec<String> {
    parent.as_deref().unwrap_or("").split('/').filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// The archive's folders (also empty ones) under `root`.
fn make_folders(c: &Connection, job: i64, root: i64, now: i64) -> Result<Vec<i64>, FilesError> {
    let mut made = Vec::new();
    for f in db::items_of_kind(c, job, db::FOLDER).map_err(FilesError::Db)? {
        if f.state != item::PENDING {
            continue;
        }
        let mut path = levels(&f.parent_item);
        path.push(f.name.clone());
        let (at, new) = fdb::ensure_folders(c, Some(root), &path, now)?;
        super::mark_imported(c, &new)?;
        made.extend(new);
        c.execute("UPDATE files_import_items SET state = 'done', local_id = ?3, updated_at = ?4 WHERE job_id = ?1 AND item_id = ?2", params![job, f.item_id, at, now])?;
    }
    Ok(made)
}

fn skipped(reason: &str) -> Settle {
    Settle { state: item::SKIPPED, reason: Some(reason.to_string()), ..Settle::default() }
}

async fn one(env: &Env, user: &str, sink: &mut Sink<'_>, job: i64, root: i64, zip: &Arc<Mutex<zip::ZipArchive<std::fs::File>>>, it: Item) -> Result<(), Fail> {
    let settle = |s: Settle| {
        let (iid, now) = (it.item_id.clone(), super::now());
        async move { dbq(env, user, move |c| db::settle(c, job, &iid, &s, now)).await }
    };
    let (iid, fp) = (it.item_id.clone(), it.md5.clone().unwrap_or_default());
    if dbq(env, user, move |c| db::takeout_twin(c, job, &iid, &fp)).await?.is_some() {
        return settle(skipped("already_imported")).await;
    }
    let declared = it.size.unwrap_or(0);
    if declared > sink.max {
        return settle(skipped("too_large")).await;
    }
    let mime = crate::files::kinds::mime_for(&it.name, None);
    let (quota, it2) = (sink.quota, it.clone());
    let written = sink
        .write(entry_stream(Arc::clone(zip), it.item_id.clone(), declared), mime, "import".into(), move |c, content| {
            let now = super::now();
            let (at, made) = fdb::ensure_folders(c, Some(root), &levels(&it2.parent_item), now)?;
            super::mark_imported(c, &made)?;
            let (f, _) = fdb::add_file(c, at, &it2.name, content, OnExisting::Rename, quota, now)?;
            super::keep_modified(c, f.id, it2.modified_at)?;
            let s = Settle {
                state: item::DONE,
                reason: None,
                local_id: Some(f.id),
                local_version_id: f.current_version_id,
                imported: Some((None, it2.md5.clone())),
                bytes: content.size,
            };
            db::settle(c, job, &it2.item_id, &s, now).map_err(FilesError::Db)?;
            Ok((f.parent_id, f.id))
        })
        .await;
    match written {
        Ok(Wrote::Ok((parent, fid))) => sink.touched(parent, fid).await,
        Ok(Wrote::TooLarge) => settle(skipped("too_large")).await?,
        Ok(Wrote::Refused(e)) => settle(Settle { state: item::FAILED, reason: Some(super::short(&format!("{e:?}"))), ..Settle::default() }).await?,
        // A damaged entry: recorded, the rest goes on.
        Err(f) if f.code == codes::FAILED && f.message.starts_with("the download broke off") => {
            settle(Settle { state: item::FAILED, reason: Some(super::short(&f.message.replacen("the download broke off", "the entry could not be read", 1))), ..Settle::default() }).await?
        }
        Err(f) => return Err(f),
    }
    Ok(())
}
