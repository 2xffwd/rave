//! Administration → Users → Export: one user's mail, Sieve scripts and Rave
//! data as a `.tar.gz`, streamed to the browser as it is made.
//!
//! Mail is exported as **Maildir**, one directory per folder below `mail/`
//! with its name in UTF-8 (`mail/INBOX`, `mail/Köp`, `mail/Archive/2024`):
//! Dovecot's `fs` layout with `mailbox_list_utf8`, which the stack can mount
//! as an existing Maildir, and which mutt, KMail, Evolution, Claws, Dovecot
//! (`doveadm import`) and imapsync read directly. Maildir rather than mbox
//! because it streams: every message is a file whose size is known before it
//! is written, so the archive needs no temporary copy (mbox per folder would,
//! since a tar entry's size comes first and mbox escaping changes it). It is
//! also lossless: the files are copied byte for byte with their names (flags
//! after `:2,`) and times (the received date), and `dovecot-keywords` keeps
//! the tags' letters.
//!
//! The messages are read from the mail volume (mounted read-only into Rave)
//! at the paths the doveadm API gives; the API cannot hand them over intact
//! (see `doveadm.rs`). Rave's database is copied through SQLite
//! (`VACUUM INTO`), so the copy is consistent while Rave keeps running;
//! the search index and cached files are copied as they are.

use std::fs::{File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use axum::body::{Body, Bytes};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde::Serialize;

use super::doveadm::{Doveadm, DoveadmError, Mailbox, SieveScript};

/// Bytes handed to the response at a time.
const CHUNK: usize = 64 * 1024;

/// What to export, gathered before the first byte is sent (so a missing user
/// or an unreachable API is an ordinary error answer, not a broken download).
pub struct ExportPlan {
    pub login: String,
    pub at: chrono::DateTime<chrono::Utc>,
    pub mailboxes: Vec<Mailbox>,
    pub sieve: Vec<SieveScript>,
    /// (directory in the archive, a data directory of the user's).
    pub rave_dirs: Vec<(String, PathBuf)>,
    /// DATA_DIR: where the database snapshot is made for a moment.
    pub data_dir: PathBuf,
    /// FILES_DIR, when set: a data directory's files are exported from
    /// `FILES_DIR/<its name>` (when there) into its `files/`, as without.
    pub files_dir: Option<PathBuf>,
}

/// `manifest.json`, the archive's last entry.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub login: String,
    pub exported_at: String,
    pub mail_format: &'static str,
    pub folders: Vec<FolderCount>,
    pub messages: u64,
    /// Messages that went away (expunged) while the export ran.
    pub skipped: u64,
    pub sieve_scripts: Vec<String>,
    pub active_sieve_script: Option<String>,
    pub rave_data_files: u64,
    /// Files and folders of My files (`crate::files`), listed with their
    /// paths and versions in `rave-data/files/manifest.json`; their bytes
    /// are the blobs in `rave-data/files/blobs/`.
    pub files: u64,
    /// Notes (`crate::notebook`), also as Markdown files in
    /// `rave-data/notes/Notes.zip` (as Notes → Export makes it).
    pub notes: u64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct FolderCount {
    pub name: String,
    pub path: String,
    pub messages: u64,
}

impl ExportPlan {
    /// Ask the mail server what there is. `rave_dirs` are the user's data
    /// directories that exist (the first is `rave-data/`).
    pub async fn gather(
        doveadm: &Doveadm,
        login: &str,
        data_dir: &str,
        files_dir: Option<&str>,
        hashes: &[String],
    ) -> Result<Self, DoveadmError> {
        let mailboxes = doveadm.mailboxes(login).await?;
        let sieve = doveadm.sieve_scripts(login).await?;
        let rave_dirs = hashes
            .iter()
            .map(|h| Path::new(data_dir).join(h))
            .filter(|d| d.is_dir())
            .enumerate()
            .map(|(i, d)| {
                let name = if i == 0 {
                    "rave-data".to_string()
                } else {
                    format!("rave-data-{}", d.file_name().unwrap_or_default().to_string_lossy())
                };
                (name, d)
            })
            .collect();
        Ok(Self {
            login: login.to_string(),
            at: chrono::Utc::now(),
            mailboxes,
            sieve,
            rave_dirs,
            data_dir: PathBuf::from(data_dir),
            files_dir: files_dir.map(PathBuf::from),
        })
    }

    /// The archive's top directory, also the file's name (as `rave-stack export`).
    pub fn root(&self) -> String {
        let login: String = self
            .login
            .replace('@', "_at_")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || "._+-".contains(c) { c } else { '_' })
            .collect();
        format!("rave-export-{login}-{}", self.at.format("%Y%m%d-%H%M%S"))
    }

    pub fn file_name(&self) -> String {
        format!("{}.tar.gz", self.root())
    }
}

/// `mail/<folder>` for a folder name: its levels as directories, in UTF-8.
/// A level that would leave the directory (`..`) or be empty is replaced.
fn folder_dir(name: &str) -> String {
    let levels: Vec<String> = name
        .split('/')
        .map(|l| match l {
            "" | "." | ".." => "_".to_string(),
            l => l.replace('\0', "_"),
        })
        .collect();
    format!("mail/{}", levels.join("/"))
}

/// Reads exactly `len` bytes: a file that shrank meanwhile is padded with
/// zeros, so the tar entry stays the size its header says.
struct Exact<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let want = buf.len().min(self.left as usize);
        let n = match self.inner.read(&mut buf[..want])? {
            0 => {
                buf[..want].fill(0);
                want
            }
            n => n,
        };
        self.left -= n as u64;
        Ok(n)
    }
}

fn mtime(meta: &Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct Archive<W: Write> {
    tar: tar::Builder<GzEncoder<W>>,
    root: String,
    now: u64,
}

impl<W: Write> Archive<W> {
    fn dir(&mut self, path: &str) -> io::Result<()> {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Directory);
        h.set_mode(0o700);
        h.set_size(0);
        h.set_mtime(self.now);
        self.tar.append_data(&mut h, format!("{}/{path}/", self.root), io::empty())
    }

    fn file(&mut self, path: &str, len: u64, mtime: u64, data: impl Read) -> io::Result<()> {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_mode(0o600);
        h.set_size(len);
        h.set_mtime(mtime);
        self.tar.append_data(&mut h, format!("{}/{path}", self.root), Exact { inner: data, left: len })
    }

    fn bytes(&mut self, path: &str, data: &[u8]) -> io::Result<()> {
        let now = self.now;
        self.file(path, data.len() as u64, now, data)
    }
}

/// Open a message listed in `sub` (cur or new). Dovecot may have renamed it
/// since (new flags, or moved from new/ to cur/): then it is looked for by
/// the part of its name before the flags. `None`: expunged meanwhile.
fn open_message(maildir: &Path, sub: &str, name: &str) -> io::Result<Option<(String, String, File, Metadata)>> {
    match File::open(maildir.join(sub).join(name)) {
        Ok(f) => {
            let meta = f.metadata()?;
            return Ok(Some((sub.to_string(), name.to_string(), f, meta)));
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    let base = name.split(':').next().unwrap_or(name);
    for sub in ["cur", "new"] {
        for entry in std::fs::read_dir(maildir.join(sub)).into_iter().flatten().flatten() {
            let found = entry.file_name().to_string_lossy().to_string();
            if found.split(':').next() == Some(base)
                && let Ok(f) = File::open(entry.path())
            {
                let meta = f.metadata()?;
                return Ok(Some((sub.to_string(), found, f, meta)));
            }
        }
    }
    Ok(None)
}

/// Regular files in a directory, sorted (a missing directory is empty).
fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// A consistent copy of a SQLite database next to DATA_DIR's other files,
/// removed when dropped.
struct Snapshot(PathBuf);

impl Snapshot {
    fn take(db: &Path, data_dir: &Path) -> Result<Self, String> {
        let path = data_dir.join(format!(".export-{}.sqlite", uuid::Uuid::new_v4()));
        let conn = rusqlite::Connection::open_with_flags(
            db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| e.to_string())?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(10));
        let snapshot = Self(path);
        conn.execute("VACUUM INTO ?1", [snapshot.0.to_string_lossy()]).map_err(|e| e.to_string())?;
        Ok(snapshot)
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl<W: Write> Archive<W> {
    /// One folder's Maildir; returns (messages, skipped).
    fn maildir(&mut self, mailbox: &Mailbox) -> io::Result<(u64, u64)> {
        let dir = folder_dir(&mailbox.name);
        for sub in ["cur", "new", "tmp"] {
            self.dir(&format!("{dir}/{sub}"))?;
        }
        let keywords = mailbox.path.join("dovecot-keywords");
        if let Ok(k) = std::fs::read(&keywords) {
            self.bytes(&format!("{dir}/dovecot-keywords"), &k)?;
        }
        let (mut count, mut skipped) = (0, 0);
        for sub in ["cur", "new"] {
            for name in files_in(&mailbox.path.join(sub)) {
                match open_message(&mailbox.path, sub, &name)? {
                    Some((sub, name, f, meta)) => {
                        self.file(&format!("{dir}/{sub}/{name}"), meta.len(), mtime(&meta), f)?;
                        count += 1;
                    }
                    None => skipped += 1,
                }
            }
        }
        Ok((count, skipped))
    }

    /// The Files manifest of a data directory (see [`Manifest::files`]);
    /// returns the number of entries.
    fn files_manifest(&mut self, name: &str, dir: &Path) -> io::Result<u64> {
        let Some(m) = crate::files::export_manifest(&dir.join("db.sqlite")) else { return Ok(0) };
        let count = m["entries"].as_array().map_or(0, |e| e.len() as u64);
        let json = serde_json::to_vec_pretty(&m).map_err(io::Error::other)?;
        self.bytes(&format!("{name}/{}/manifest.json", crate::files::store::DIR), &json)?;
        Ok(count)
    }

    /// The data directory's notes (`crate::notebook`) as the Markdown zip
    /// Notes itself exports, `<name>/notes/Notes.zip`: readable without
    /// Rave, beside the database that holds them. Returns the number of
    /// notes; a notebook that cannot be written is left to the database.
    fn notes_zip(&mut self, name: &str, dir: &Path, files: Option<&Path>, data_dir: &Path) -> io::Result<u64> {
        let db = dir.join("db.sqlite");
        if !db.is_file() {
            return Ok(0);
        }
        let Ok(conn) = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX) else {
            return Ok(0);
        };
        let _ = conn.busy_timeout(std::time::Duration::from_secs(10));
        if !crate::notebook::db::has_notebook(&conn) {
            return Ok(0);
        }
        let hash = dir.file_name().map(|h| h.to_string_lossy().to_string()).unwrap_or_default();
        let store = crate::files::store::Store::for_user(
            &data_dir.to_string_lossy(),
            files.and_then(|f| f.parent()).map(|f| f.to_string_lossy().to_string()).as_deref(),
            &hash,
        );
        // One read transaction: the notes as they were at one moment.
        let tmp = Snapshot(data_dir.join(format!(".export-notes-{}.zip", uuid::Uuid::new_v4())));
        let written = conn.execute_batch("BEGIN").map_err(|e| e.to_string()).and_then(|()| {
            let file = File::create(&tmp.0).map_err(|e| e.to_string())?;
            let blob = |sha: &str| store.as_ref().map(|s| s.blob_path(sha));
            crate::notebook::export::write_zip(&conn, None, &blob, file).map_err(|e| format!("{e:?}"))
        });
        let _ = conn.execute_batch("ROLLBACK");
        let exported = match written {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!(error = %e, "Export: the notes could not be written as Markdown");
                return Ok(0);
            }
        };
        let f = File::open(&tmp.0)?;
        let meta = f.metadata()?;
        self.dir(&format!("{name}/notes"))?;
        let now = self.now;
        self.file(&format!("{name}/notes/Notes.zip"), meta.len(), now, f)?;
        Ok(exported.notes as u64)
    }

    /// A data directory of the user's; returns the number of files. Its
    /// Files store is `files/` in it, or `files` (`FILES_DIR/<user>`) when
    /// given: exported as `files/` either way.
    fn rave_dir(&mut self, name: &str, dir: &Path, files: Option<&Path>, data_dir: &Path) -> io::Result<u64> {
        self.dir(name)?;
        let mut count = 0;
        let mut stack = vec![(dir.to_path_buf(), name.to_string())];
        if let Some(f) = files {
            let dst = format!("{name}/{}", crate::files::store::DIR);
            self.dir(&dst)?;
            stack.push((f.to_path_buf(), dst));
        }
        let store_root = files.map(Path::to_path_buf).unwrap_or_else(|| dir.join(crate::files::store::DIR));
        while let Some((src, dst)) = stack.pop() {
            let mut entries: Vec<_> = std::fs::read_dir(&src).into_iter().flatten().flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let file_name = e.file_name().to_string_lossy().to_string();
                let path = format!("{dst}/{file_name}");
                // Symlinks are not followed (nothing outside the directory).
                let Ok(t) = e.file_type() else { continue };
                // Converted office previews and mail attachments' thumbnails:
                // derived data, made again on view.
                if t.is_dir() && src == dir && (file_name == crate::office_preview::CACHE_DIR || file_name == crate::files::mail_thumbs::DIR) {
                    continue;
                }
                // The store is exported from FILES_DIR (an old `files/` left in
                // DATA_DIR would clash with it).
                if t.is_dir() && src == dir && files.is_some() && file_name == crate::files::store::DIR {
                    continue;
                }
                // Uploads that never finished, and thumbnails (made again on view).
                if t.is_dir() && src == store_root && (file_name == "tmp" || file_name == crate::files::store::THUMBS) {
                    continue;
                }
                if t.is_dir() {
                    self.dir(&path)?;
                    stack.push((e.path(), path));
                    continue;
                }
                if !t.is_file() {
                    continue;
                }
                let top = src == dir;
                if top && ["db.sqlite-wal", "db.sqlite-shm", "db.sqlite-journal"].contains(&file_name.as_str()) {
                    continue;
                }
                let snapshot = if top && file_name == "db.sqlite" {
                    match Snapshot::take(&e.path(), data_dir) {
                        Ok(s) => Some(s),
                        Err(err) => {
                            tracing::warn!(error = %err, "Export: no database snapshot, copying the file");
                            None
                        }
                    }
                } else {
                    None
                };
                let source = snapshot.as_ref().map(|s| s.0.clone()).unwrap_or_else(|| e.path());
                // A file removed meanwhile (an index merge) is left out.
                let Ok(f) = File::open(&source) else { continue };
                let meta = f.metadata()?;
                self.file(&path, meta.len(), mtime(&meta), f)?;
                count += 1;
            }
        }
        Ok(count)
    }
}

/// Write the whole archive to `out` (blocking: run it off the async threads).
pub fn write_archive<W: Write>(plan: &ExportPlan, out: W) -> io::Result<(Manifest, W)> {
    let now = plan.at.timestamp().max(0) as u64;
    let mut a = Archive { tar: tar::Builder::new(GzEncoder::new(out, Compression::default())), root: plan.root(), now };
    a.tar.mode(tar::HeaderMode::Complete);
    a.dir("mail")?;

    let mut folders = Vec::new();
    let (mut total, mut skipped) = (0, 0);
    for mailbox in &plan.mailboxes {
        let (n, s) = a.maildir(mailbox)?;
        total += n;
        skipped += s;
        folders.push(FolderCount { name: mailbox.name.clone(), path: folder_dir(&mailbox.name), messages: n });
    }

    let mut sieve_names = Vec::new();
    if !plan.sieve.is_empty() {
        a.dir("sieve")?;
    }
    for s in &plan.sieve {
        let name = s.name.replace(['/', '\0'], "_");
        a.bytes(&format!("sieve/{name}.sieve"), s.script.as_bytes())?;
        sieve_names.push(s.name.clone());
    }

    let (mut rave_files, mut files, mut notes) = (0, 0, 0);
    for (name, dir) in &plan.rave_dirs {
        // FILES_DIR/<user>, when set and there (else what DATA_DIR has:
        // files not moved yet). A FILES_DIR that cannot be reached, or is not
        // this DATA_DIR's, fails the export rather than leave the files out
        // while the manifest lists them.
        let store = plan.files_dir.as_ref().and_then(|f| dir.file_name().map(|h| f.join(h))).filter(|d| d.is_dir());
        if store.is_none()
            && let Some(f) = &plan.files_dir
            && let Err(p) = crate::files::marker::status(&plan.data_dir, Some(f))
        {
            return Err(io::Error::other(p.log_message()));
        }
        rave_files += a.rave_dir(name, dir, store.as_deref(), &plan.data_dir)?;
        files += a.files_manifest(name, dir)?;
        notes += a.notes_zip(name, dir, store.as_deref(), &plan.data_dir)?;
    }

    let manifest = Manifest {
        login: plan.login.clone(),
        exported_at: plan.at.to_rfc3339(),
        mail_format: "Maildir: one directory per folder below mail/ (UTF-8 names, INBOX in mail/INBOX), \
                      files as stored, flags after ':2,'",
        folders,
        messages: total,
        skipped,
        sieve_scripts: sieve_names,
        active_sieve_script: plan.sieve.iter().find(|s| s.active).map(|s| s.name.clone()),
        rave_data_files: rave_files,
        files,
        notes,
    };
    let json = serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?;
    a.bytes("manifest.json", &json)?;
    let out = a.tar.into_inner()?.finish()?;
    Ok((manifest, out))
}

/// Hands what is written to the response in chunks; the bounded channel
/// makes the writer wait for a slow download instead of buffering it.
struct ChannelWriter {
    tx: tokio::sync::mpsc::Sender<io::Result<Bytes>>,
    buf: Vec<u8>,
}

impl ChannelWriter {
    fn send(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = Bytes::from(std::mem::replace(&mut self.buf, Vec::with_capacity(CHUNK)));
        // The download was cancelled: stop reading mail.
        self.tx.blocking_send(Ok(chunk)).map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "download cancelled"))
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(CHUNK - self.buf.len());
        self.buf.extend_from_slice(&data[..n]);
        if self.buf.len() >= CHUNK {
            self.send()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send()
    }
}

/// The archive as a response body, made while it is sent.
pub fn body(plan: ExportPlan) -> Body {
    let (tx, rx) = tokio::sync::mpsc::channel::<io::Result<Bytes>>(4);
    tokio::task::spawn_blocking(move || {
        let writer = ChannelWriter { tx: tx.clone(), buf: Vec::with_capacity(CHUNK) };
        match write_archive(&plan, writer).and_then(|(m, mut w)| w.flush().map(|_| m)) {
            Ok(m) => tracing::info!(messages = m.messages, skipped = m.skipped, files = m.rave_data_files, "Export sent"),
            Err(e) => {
                tracing::warn!(error = %e, "Export stopped");
                let _ = tx.blocking_send(Err(e));
            }
        }
    });
    Body::from_stream(futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|item| (item, rx)) }))
}

#[cfg(test)]
mod tests {
    use super::super::doveadm::mock::*;
    use super::*;
    use flate2::read::GzDecoder;
    use http_body_util::BodyExt;
    use std::collections::BTreeMap;

    /// Entries of a .tar.gz: path → contents (directories end in `/`).
    fn entries(gz: &[u8]) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut ar = tar::Archive::new(GzDecoder::new(gz));
        for e in ar.entries().unwrap() {
            let mut e = e.unwrap();
            let path = String::from_utf8(e.path_bytes().to_vec()).unwrap();
            let mut data = Vec::new();
            e.read_to_end(&mut data).unwrap();
            out.insert(path, data);
        }
        out
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        data_dir: PathBuf,
        url: String,
        big: Vec<u8>,
        latin1: Vec<u8>,
    }

    /// anna: INBOX (two messages, one 8-bit), Köp (one), Archive/2024 (a
    /// large one in new/), a Sieve script, and a Rave data directory with a
    /// database and an index file.
    async fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let mail = tmp.path().join("vmail");
        let latin1: Vec<u8> = b"Subject: R\xe4ksm\xf6rg\xe5s\n\nbin\x00\x01\xff\n".to_vec();
        // Larger than many chunks; compressible text would make the
        // response small, so a pseudo-random pattern.
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let big: Vec<u8> = (0..3_000_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        let mut user = MockUser::default();
        user.folders.insert(
            "INBOX".into(),
            maildir(&mail, "anna/Maildir", &[("1.a:2,S", b"Subject: one\n\nx\n"), ("2.b:2,Sa", &latin1)]),
        );
        std::fs::write(mail.join("anna/Maildir/dovecot-keywords"), "0 $label1\n").unwrap();
        user.folders.insert("Köp".into(), maildir(&mail, "anna/Maildir/.K&APY-p", &[("3.c:2,", b"Subject: kvitto\n\ny\n")]));
        let archive = maildir(&mail, "anna/Maildir/.Archive.2024", &[]);
        std::fs::write(archive.join("new/4.d"), &big).unwrap();
        user.folders.insert("Archive/2024".into(), archive);
        // Listed by Dovecot (auto-created) but never made on disk.
        user.folders.insert("Sent".into(), mail.join("anna/Maildir/.Sent"));
        user.sieve.insert("rave".into(), (true, "require \"fileinto\";\n".into()));
        let mut state = MockState::default();
        state.users.insert("anna@example.com".into(), user);
        let (url, _) = serve(state).await;

        let data_dir = tmp.path().join("data");
        let user_dir = data_dir.join("aa11");
        std::fs::create_dir_all(user_dir.join("search")).unwrap();
        std::fs::write(user_dir.join("search/meta.json"), "{}").unwrap();
        // Converted office previews: derived, left out of the export.
        std::fs::create_dir_all(user_dir.join(crate::office_preview::CACHE_DIR)).unwrap();
        std::fs::write(user_dir.join(crate::office_preview::CACHE_DIR).join("ab.pdf"), "%PDF-").unwrap();
        std::fs::create_dir_all(user_dir.join(crate::files::mail_thumbs::DIR)).unwrap();
        std::fs::write(user_dir.join(crate::files::mail_thumbs::DIR).join("m01"), "jpeg").unwrap();
        let conn = rusqlite::Connection::open(user_dir.join("db.sqlite")).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('kept');").unwrap();
        // Left open, as Rave's pool would: the row may be only in the WAL.
        std::mem::forget(conn);
        Fixture { _tmp: tmp, data_dir, url, big, latin1 }
    }

    async fn plan(f: &Fixture) -> ExportPlan {
        let api = Doveadm::with_key(&f.url, KEY);
        ExportPlan::gather(&api, "anna@example.com", f.data_dir.to_str().unwrap(), None, &["aa11".into(), "nope".into()])
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn archive_has_the_mail_as_maildir_with_utf8_folders_the_data_and_a_manifest() {
        let f = fixture().await;
        let plan = plan(&f).await;
        let root = plan.root();
        assert!(root.starts_with("rave-export-anna_at_example.com-"));
        let (manifest, gz) = tokio::task::spawn_blocking(move || write_archive(&plan, Vec::new()).unwrap()).await.unwrap();
        let e = entries(&gz);
        let get = |p: &str| e.get(&format!("{root}/{p}")).unwrap_or_else(|| panic!("{p} missing: {:?}", e.keys()));

        assert_eq!(get("mail/INBOX/cur/1.a:2,S"), b"Subject: one\n\nx\n");
        assert_eq!(get("mail/INBOX/cur/2.b:2,Sa"), &f.latin1, "8-bit bytes intact");
        assert_eq!(get("mail/INBOX/dovecot-keywords"), b"0 $label1\n");
        assert_eq!(get("mail/Köp/cur/3.c:2,"), b"Subject: kvitto\n\ny\n");
        assert!(get("mail/Archive/2024/new/4.d") == &f.big, "large message intact");
        for d in ["mail/Sent/cur/", "mail/Sent/new/", "mail/Sent/tmp/", "mail/Köp/tmp/"] {
            assert!(get(d).is_empty());
        }
        assert_eq!(get("sieve/rave.sieve"), b"require \"fileinto\";\n");
        assert_eq!(get("rave-data/search/meta.json"), b"{}");
        assert!(!e.keys().any(|k| k.ends_with("-wal") || k.ends_with("-shm")));
        assert!(!e.keys().any(|k| k.contains(crate::office_preview::CACHE_DIR)));
        assert!(!e.keys().any(|k| k.contains(crate::files::mail_thumbs::DIR)));

        // The database is a consistent copy with the row, and no snapshot is left behind.
        let db = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(db.path(), get("rave-data/db.sqlite")).unwrap();
        let v: String =
            rusqlite::Connection::open(db.path()).unwrap().query_row("SELECT v FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "kept");
        assert!(!std::fs::read_dir(&f.data_dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".export-")));

        let m: serde_json::Value = serde_json::from_slice(get("manifest.json")).unwrap();
        assert_eq!(m["login"], "anna@example.com");
        assert_eq!(m["messages"], 4);
        assert_eq!(m["activeSieveScript"], "rave");
        assert_eq!(m["raveDataFiles"], 2);
        assert_eq!(manifest.messages, 4);
        assert_eq!(
            manifest.folders.iter().map(|f| (f.name.as_str(), f.messages)).collect::<Vec<_>>(),
            [("INBOX", 2), ("Archive/2024", 1), ("Köp", 1), ("Sent", 0)]
        );
    }

    #[test]
    fn files_are_exported_as_blobs_with_a_manifest_without_unfinished_uploads() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let user_dir = data_dir.join("bb22");
        std::fs::create_dir_all(&user_dir).unwrap();
        let store = crate::files::store::Store::for_user(data_dir.to_str().unwrap(), None, "bb22").unwrap();
        let sha = "ab".repeat(32);
        std::fs::create_dir_all(store.blob_path(&sha).parent().unwrap()).unwrap();
        std::fs::write(store.blob_path(&sha), b"hello").unwrap();
        std::fs::create_dir_all(store.root().join("tmp")).unwrap();
        std::fs::write(store.root().join("tmp/partial"), b"half").unwrap();
        {
            let mut conn = rusqlite::Connection::open(user_dir.join("db.sqlite")).unwrap();
            crate::auth::user_data::run_user_migrations(&mut conn).unwrap();
            let d = crate::files::db::create_folder(&conn, None, "Projects", 1).unwrap();
            let c = crate::files::db::NewContent { sha256: sha.clone(), size: 5, mime: "text/plain".into(), created_by: "web".into(), note: None, source: "upload".into() };
            crate::files::db::add_file(&conn, Some(d.id), "a.txt", &c, crate::files::db::OnExisting::Rename, None, 1).unwrap();
        }
        let plan = ExportPlan {
            login: "bob@example.com".into(),
            at: chrono::Utc::now(),
            mailboxes: Vec::new(),
            sieve: Vec::new(),
            rave_dirs: vec![("rave-data".into(), user_dir)],
            data_dir: data_dir.clone(),
            files_dir: None,
        };
        let root = plan.root();
        let (manifest, gz) = write_archive(&plan, Vec::new()).unwrap();
        let e = entries(&gz);
        assert_eq!(manifest.files, 2);
        assert_eq!(e[&format!("{root}/rave-data/files/blobs/ab/{sha}")], b"hello");
        assert!(!e.keys().any(|k| k.contains("files/tmp")), "{:?}", e.keys());
        let m: serde_json::Value = serde_json::from_slice(&e[&format!("{root}/rave-data/files/manifest.json")]).unwrap();
        assert_eq!(m["entries"][1]["path"], "Projects/a.txt");
        assert_eq!(m["entries"][1]["versions"][0]["blob"], format!("files/blobs/ab/{sha}"));
    }

    #[test]
    fn notes_are_exported_as_markdown_too() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let user_dir = data_dir.join("cc33");
        std::fs::create_dir_all(&user_dir).unwrap();
        let store = crate::files::store::Store::for_user(data_dir.to_str().unwrap(), None, "cc33").unwrap();
        let sha = "cd".repeat(32);
        std::fs::create_dir_all(store.blob_path(&sha).parent().unwrap()).unwrap();
        std::fs::write(store.blob_path(&sha), b"picture").unwrap();
        {
            use crate::notebook::db as ndb;
            let mut conn = rusqlite::Connection::open(user_dir.join("db.sqlite")).unwrap();
            crate::auth::user_data::run_user_migrations(&mut conn).unwrap();
            let p = ndb::create(&conn, &ndb::NewNote { title: "Trips".into(), body: "Plans".into(), by: "web".into(), ..Default::default() }, 1).unwrap();
            let n = ndb::create(&conn, &ndb::NewNote { parent: Some(p.id.clone()), title: "Oslo".into(), by: "web".into(), ..Default::default() }, 1).unwrap();
            let a = ndb::add_attachment(&conn, ndb::NewAttachment { note: &n.id, id: None, name: "map.png", mime: "image/png", sha256: &sha, size: 7, by: "web" }, None, 1).unwrap();
            ndb::update(&conn, &n.id, &ndb::NoteChange { body: Some(format!("![map](attachment:{})", a.id)), by: "web".into(), ..Default::default() }, 2).unwrap();
        }
        let plan = ExportPlan {
            login: "cy@example.com".into(),
            at: chrono::Utc::now(),
            mailboxes: Vec::new(),
            sieve: Vec::new(),
            rave_dirs: vec![("rave-data".into(), user_dir)],
            data_dir: data_dir.clone(),
            files_dir: None,
        };
        let root = plan.root();
        let (manifest, gz) = write_archive(&plan, Vec::new()).unwrap();
        assert_eq!(manifest.notes, 2);
        let e = entries(&gz);
        let zip_bytes = e[&format!("{root}/rave-data/notes/Notes.zip")].clone();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
        let mut text = String::new();
        zip.by_name("Trips/Oslo.md").unwrap().read_to_string(&mut text).unwrap();
        assert!(text.contains("](<Oslo.assets/map.png>)"), "{text}");
        let mut pic = Vec::new();
        zip.by_name("Trips/Oslo.assets/map.png").unwrap().read_to_end(&mut pic).unwrap();
        assert_eq!(pic, b"picture");
        assert!(!std::fs::read_dir(&data_dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".export-")));
    }

    /// With FILES_DIR the blobs come from there, into the same place in the
    /// archive as without (`rave-data/files/`).
    #[test]
    fn files_in_files_dir_are_exported_as_without() {
        let tmp = tempfile::tempdir().unwrap();
        let (data_dir, share) = (tmp.path().join("data"), tmp.path().join("share"));
        let user_dir = data_dir.join("bb22");
        std::fs::create_dir_all(&user_dir).unwrap();
        let store = crate::files::store::Store::for_user(data_dir.to_str().unwrap(), share.to_str(), "bb22").unwrap();
        let sha = "cd".repeat(32);
        std::fs::create_dir_all(store.blob_path(&sha).parent().unwrap()).unwrap();
        std::fs::write(store.blob_path(&sha), b"on the share").unwrap();
        std::fs::create_dir_all(store.root().join("tmp")).unwrap();
        std::fs::write(store.root().join("tmp/partial"), b"half").unwrap();
        std::fs::create_dir_all(store.root().join("thumbs/cd")).unwrap();
        std::fs::write(store.root().join("thumbs/cd").join(&sha), b"thumb").unwrap();
        // An old store left in DATA_DIR is not mixed in.
        std::fs::create_dir_all(user_dir.join("files/blobs/ee")).unwrap();
        std::fs::write(user_dir.join("files/blobs/ee").join("ee".repeat(32)), b"old").unwrap();
        std::fs::write(user_dir.join("settings.json"), b"{}").unwrap();
        let plan = ExportPlan {
            login: "bob@example.com".into(),
            at: chrono::Utc::now(),
            mailboxes: Vec::new(),
            sieve: Vec::new(),
            rave_dirs: vec![("rave-data".into(), user_dir.clone())],
            data_dir: data_dir.clone(),
            files_dir: Some(share.clone()),
        };
        let root = plan.root();
        let (manifest, gz) = write_archive(&plan, Vec::new()).unwrap();
        let e = entries(&gz);
        assert_eq!(e[&format!("{root}/rave-data/files/blobs/cd/{sha}")], b"on the share");
        assert_eq!(e[&format!("{root}/rave-data/settings.json")], b"{}");
        assert!(!e.keys().any(|k| k.contains("files/tmp") || k.contains("files/thumbs") || k.contains(&"ee".repeat(32))), "{:?}", e.keys());
        assert_eq!(manifest.rave_data_files, 2);
        // FILES_DIR set but nothing there for the user (not moved yet): what
        // DATA_DIR has is exported.
        std::fs::remove_dir_all(store.root()).unwrap();
        let plan = ExportPlan { files_dir: Some(share.clone()), rave_dirs: vec![("rave-data".into(), user_dir.clone())], ..plan };
        let (_, gz) = write_archive(&plan, Vec::new()).unwrap();
        let e = entries(&gz);
        assert_eq!(e[&format!("{root}/rave-data/files/blobs/ee/{}", "ee".repeat(32))], b"old");
        // This DATA_DIR keeps its files in a FILES_DIR that is not there now
        // (the share not mounted): the export fails, it never leaves them out.
        crate::files::marker::adopt(&data_dir, &share).unwrap();
        std::fs::remove_file(share.join(crate::files::marker::IN_FILES_DIR)).unwrap();
        let err = write_archive(&plan, Vec::new()).unwrap_err();
        assert!(err.to_string().contains("FILES_DIR"), "{err}");
    }

    #[tokio::test]
    async fn the_body_streams_in_bounded_chunks() {
        let f = fixture().await;
        let plan = plan(&f).await;
        let mut body = body(plan);
        let (mut chunks, mut all) = (0, Vec::new());
        while let Some(frame) = body.frame().await {
            let data = frame.unwrap().into_data().unwrap();
            assert!(data.len() <= CHUNK);
            chunks += 1;
            all.extend_from_slice(&data);
        }
        assert!(chunks > 10, "sent as it was made ({chunks} chunks)");
        let e = entries(&all);
        assert!(e.iter().any(|(k, v)| k.ends_with("/mail/Archive/2024/new/4.d") && *v == f.big));
    }

    #[test]
    fn a_renamed_or_expunged_message_is_found_or_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = maildir(tmp.path(), "m", &[("5.e:2,RS", b"x")]);
        // Listed as new/5.e, read flagged in cur/.
        let (sub, name, _, meta) = open_message(&dir, "new", "5.e").unwrap().unwrap();
        assert_eq!((sub.as_str(), name.as_str(), meta.len()), ("cur", "5.e:2,RS", 1));
        assert!(open_message(&dir, "cur", "6.f:2,").unwrap().is_none());
    }

    #[test]
    fn folder_names_stay_inside_mail() {
        assert_eq!(folder_dir("INBOX"), "mail/INBOX");
        assert_eq!(folder_dir("Arkiv/2024/Köp"), "mail/Arkiv/2024/Köp");
        assert_eq!(folder_dir("../x"), "mail/_/x");
        assert_eq!(folder_dir("a//b"), "mail/a/_/b");
    }

    #[test]
    fn exact_pads_a_shrunken_file() {
        let mut out = Vec::new();
        Exact { inner: &b"abc"[..], left: 5 }.read_to_end(&mut out).unwrap();
        assert_eq!(out, b"abc\0\0");
        out.clear();
        Exact { inner: &b"abcdef"[..], left: 4 }.read_to_end(&mut out).unwrap();
        assert_eq!(out, b"abcd");
    }
}
