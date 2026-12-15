//! `rav-email-server files-move`: after `FILES_DIR` is set, move every
//! user's files from where they were (`DATA_DIR/<user>/files`) to
//! `FILES_DIR/<user>`. Run with Rave stopped: it refuses while the server
//! holds `DATA_DIR/rave.lock` ([`crate::data_lock`]). Until the files are
//! moved, Files is refused for those users (`super::check_placement`).
//!
//! On one file system a user's store is one rename. Across file systems (a
//! NAS share) it is copied into `FILES_DIR/.moving-<user>` (each file
//! synced, its size and, for a blob, its content checked against its
//! name), renamed into place, and only then removed from `DATA_DIR`:
//! stopped half-way, the old store is still whole and the command can be
//! run again. Unfinished uploads (`tmp/`) and thumbnails (made again) are
//! not copied. When `FILES_DIR/<user>` has files already (a run that
//! stopped while removing the old copy), the two are merged: blobs are
//! named by their content, so one on both sides is the same file (checked);
//! what is missing is copied, and then the old copy removed. A file on
//! both sides that differs stops the merge, with both kept. Links and
//! other special files are refused, never left behind with the source.

use std::io;
use std::path::{Path, PathBuf};

use super::store;

/// What became of one user.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Nothing in `DATA_DIR` to move.
    Nothing,
    /// Moved with one rename.
    Renamed,
    /// Copied across file systems: so many files, bytes.
    Copied { files: u64, bytes: u64 },
    /// `FILES_DIR/<user>` had files already (a run that stopped before
    /// removing the old copy): the missing ones copied, so many files,
    /// bytes; those on both sides found the same.
    Merged { files: u64, bytes: u64 },
}

/// The store of `user` (a valid hash) in `data_dir` to `files_dir`.
pub fn move_user(data_dir: &Path, files_dir: &Path, user: &str) -> Result<Outcome, String> {
    let old = data_dir.join(user).join(store::DIR);
    match std::fs::symlink_metadata(&old) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err(format!("{} is not a plain directory; left as it is", old.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Outcome::Nothing),
        Err(e) => return Err(format!("{}: {e}", old.display())),
    }
    let new = files_dir.join(user);
    if let Ok(m) = std::fs::symlink_metadata(&new) {
        if !m.file_type().is_dir() {
            return Err(format!("{} is not a plain directory; left as it is", new.display()));
        }
        if ["blobs", "import"].iter().any(|d| std::fs::read_dir(new.join(d)).is_ok_and(|mut r| r.next().is_some())) {
            // Files on both sides: blobs are named by their content, so the
            // same name is the same file (checked); the others are copied.
            let (mut files, mut bytes) = (0, 0);
            merge_tree(&old, &new, true, &mut files, &mut bytes)
                .map_err(|e| format!("merging {} into {}: {e} (nothing was removed)", old.display(), new.display()))?;
            sync_dir(&new);
            std::fs::remove_dir_all(&old).map_err(|e| format!("merged into {}, but {} could not be removed: {e}", new.display(), old.display()))?;
            return Ok(Outcome::Merged { files, bytes });
        }
        // Only derived data or nothing (a thumbnail, an empty tmp/): replaced.
        std::fs::remove_dir_all(&new).map_err(|e| format!("{}: {e}", new.display()))?;
    }
    match std::fs::rename(&old, &new) {
        Ok(()) => {
            private(&new);
            return Ok(Outcome::Renamed);
        }
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        Err(e) => return Err(format!("moving {} to {}: {e}", old.display(), new.display())),
    }
    let staging = files_dir.join(format!(".moving-{user}"));
    if std::fs::symlink_metadata(&staging).is_ok() {
        // From a run that stopped half-way: the old store is still whole.
        std::fs::remove_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    }
    let (mut files, mut bytes) = (0, 0);
    let copied = copy_tree(&old, &staging, true, &mut files, &mut bytes).and_then(|()| std::fs::rename(&staging, &new));
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("copying {} to {}: {e} (nothing was removed)", old.display(), new.display()));
    }
    private(&new);
    sync_dir(files_dir);
    std::fs::remove_dir_all(&old).map_err(|e| format!("copied to {}, but {} could not be removed: {e}", new.display(), old.display()))?;
    Ok(Outcome::Copied { files, bytes })
}

fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// 0700, as Rave makes the users' directories.
fn private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
}

/// The SHA-256 of a file's bytes (lower-case hex).
fn sha256_of(path: &Path) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// A blob's name: its content's SHA-256.
fn is_blob_name(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|n| n.len() == 64 && n.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Copy the file `src` to `to`, synced and checked: its size, and for a
/// blob (`blob`: below `blobs/`, named by its SHA-256) the copy's content
/// against its name, so a share that garbles writes is caught before the
/// original goes.
fn copy_file(src: &Path, to: &Path, blob: bool) -> io::Result<u64> {
    let n = std::fs::copy(src, to)?;
    if n != std::fs::metadata(src)?.len() {
        return Err(io::Error::other(format!("{} changed while it was copied", src.display())));
    }
    std::fs::File::open(to)?.sync_all()?;
    if blob
        && let Some(name) = src.file_name().filter(|n| is_blob_name(n))
        && sha256_of(to)? != name.to_string_lossy()
    {
        return Err(io::Error::other(format!("the copy of {} does not have the same content", src.display())));
    }
    Ok(n)
}

/// What may be copied: plain files and directories. Anything else (a
/// link, a device) is an error rather than left behind with the source.
fn plain(e: &std::fs::DirEntry) -> io::Result<std::fs::FileType> {
    let t = e.file_type()?;
    if t.is_dir() || t.is_file() {
        Ok(t)
    } else {
        Err(io::Error::other(format!("{} is not a plain file or directory; move it by hand", e.path().display())))
    }
}

/// Copy the directory `src` to `dst` (new): plain files and directories,
/// each file synced and checked ([`copy_file`]); at the top, `tmp/` and
/// `thumbs/` are left out.
fn copy_tree(src: &Path, dst: &Path, top: bool, files: &mut u64, bytes: &mut u64) -> io::Result<()> {
    copy_tree_in(src, dst, top, false, files, bytes)
}

fn copy_tree_in(src: &Path, dst: &Path, top: bool, blobs: bool, files: &mut u64, bytes: &mut u64) -> io::Result<()> {
    std::fs::create_dir(dst)?;
    let mut entries: Vec<_> = std::fs::read_dir(src)?.collect::<io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let t = e.file_type()?;
        if top && t.is_dir() && (name == "tmp" || name == store::THUMBS) {
            continue;
        }
        let t = plain(&e)?;
        let to: PathBuf = dst.join(&name);
        if t.is_dir() {
            copy_tree_in(&e.path(), &to, false, blobs || (top && name == "blobs"), files, bytes)?;
        } else {
            *bytes += copy_file(&e.path(), &to, blobs)?;
            *files += 1;
        }
    }
    std::fs::File::open(dst)?.sync_all()
}

/// Copy into the existing `dst` what of `src` it lacks (as [`copy_tree`]),
/// each file through a name of its own and renamed into place, so a merge
/// that stops leaves no half file under a real name. A file on both sides
/// must be the same (size and content), or the merge stops.
fn merge_tree(src: &Path, dst: &Path, top: bool, files: &mut u64, bytes: &mut u64) -> io::Result<()> {
    merge_tree_in(src, dst, top, false, files, bytes)
}

fn merge_tree_in(src: &Path, dst: &Path, top: bool, blobs: bool, files: &mut u64, bytes: &mut u64) -> io::Result<()> {
    match std::fs::symlink_metadata(dst) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err(io::Error::other(format!("{} is not a plain directory", dst.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(dst)?,
        Err(e) => return Err(e),
    }
    let mut entries: Vec<_> = std::fs::read_dir(src)?.collect::<io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let t = e.file_type()?;
        if top && t.is_dir() && (name == "tmp" || name == store::THUMBS) {
            continue;
        }
        let t = plain(&e)?;
        let to: PathBuf = dst.join(&name);
        if t.is_dir() {
            merge_tree_in(&e.path(), &to, false, blobs || (top && name == "blobs"), files, bytes)?;
            continue;
        }
        match std::fs::symlink_metadata(&to) {
            Ok(m) if m.file_type().is_file() => {
                let want = if blobs && is_blob_name(&name) { name.to_string_lossy().into_owned() } else { sha256_of(&e.path())? };
                if m.len() != e.metadata()?.len() || sha256_of(&to)? != want {
                    return Err(io::Error::other(format!("{} differs from {}; move what is needed by hand", e.path().display(), to.display())));
                }
            }
            Ok(_) => return Err(io::Error::other(format!("{} is not a plain file", to.display()))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let part = dst.join(format!(".{}.moving", name.to_string_lossy()));
                let n = copy_file(&e.path(), &part, false).and_then(|n| {
                    if blobs && is_blob_name(&name) && sha256_of(&part)? != name.to_string_lossy() {
                        return Err(io::Error::other(format!("the copy of {} does not have the same content", e.path().display())));
                    }
                    std::fs::rename(&part, &to).map(|()| n)
                });
                if n.is_err() {
                    let _ = std::fs::remove_file(&part);
                }
                *bytes += n?;
                *files += 1;
            }
            Err(err) => return Err(err),
        }
    }
    std::fs::File::open(dst)?.sync_all()
}

/// Every user directory in `data_dir` with a store there.
fn users_with_old_stores(data_dir: &Path) -> Vec<String> {
    let mut users: Vec<String> = std::fs::read_dir(data_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| crate::db::pool::valid_user_hash(n) && data_dir.join(n).join(store::DIR).is_dir())
        .collect();
    users.sort();
    users
}

/// Move every user's store; returns how many could not be moved.
pub fn move_all(data_dir: &Path, files_dir: &Path, out: &mut impl FnMut(String)) -> usize {
    let mut failed = 0;
    for user in users_with_old_stores(data_dir) {
        match move_user(data_dir, files_dir, &user) {
            Ok(Outcome::Nothing) => {}
            Ok(Outcome::Renamed) => out(format!("{user}: moved")),
            Ok(Outcome::Copied { files, bytes }) => out(format!("{user}: copied {files} files ({} MB) and removed the old copy", bytes / (1024 * 1024))),
            Ok(Outcome::Merged { files, bytes }) => out(format!(
                "{user}: merged with the files already in FILES_DIR (copied {files} missing files, {} MB) and removed the old copy",
                bytes / (1024 * 1024)
            )),
            Err(e) => {
                failed += 1;
                out(format!("{user}: NOT moved: {e}"));
            }
        }
    }
    failed
}

/// `rav-email-server files-move`: exit code 0 when every store moved (or
/// there was none), 1 otherwise, 2 for a setting that does not allow it.
pub async fn cli(config: &crate::config::AppConfig) -> i32 {
    let Some(files_dir) = config.files_dir() else {
        eprintln!("files-move: FILES_DIR is not set; set it to where the files should go");
        return 2;
    };
    // FILES_DIR checked as the server checks it at start, whether or not
    // Files is on now; it must be there (it is not made: an unmounted
    // share would take the files on the wrong disk).
    let mut checked = config.clone();
    checked.files_enabled = true;
    if let Err(e) = checked.check_files_dir() {
        eprintln!("files-move: {e}");
        return 2;
    }
    // The server holds DATA_DIR/rave.lock while it runs (from any container).
    let _held = match crate::data_lock::try_hold(Path::new(&config.data_dir)) {
        Ok(Some(f)) => f,
        Ok(None) => {
            eprintln!("files-move: Rave is running on this DATA_DIR (it holds {}); stop it first (files being uploaded would be lost)", crate::data_lock::FILE);
            return 2;
        }
        Err(e) => {
            eprintln!("files-move: cannot lock {} in DATA_DIR: {e}", crate::data_lock::FILE);
            return 2;
        }
    };
    if !Path::new(files_dir).is_dir() {
        eprintln!("files-move: FILES_DIR ({files_dir}) is not there; make it (or mount the share) first");
        return 2;
    }
    if let Err(p) = super::marker::adopt(Path::new(&config.data_dir), Path::new(files_dir)) {
        eprintln!("files-move: {}", p.log_message());
        return 2;
    }
    let (data, files) = (PathBuf::from(&config.data_dir), PathBuf::from(files_dir));
    let failed = tokio::task::spawn_blocking(move || move_all(&data, &files, &mut |line| println!("files-move: {line}")))
        .await
        .unwrap_or(1);
    if failed > 0 {
        eprintln!("files-move: {failed} user(s) not moved (above); Files stays refused for them");
        return 1;
    }
    println!("files-move: done; files are in {files_dir}");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aa11";
    const B: &str = "bb22";
    /// SHA-256 of "hello": a blob's name is its content's hash.
    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    /// SHA-256 of "world".
    const WORLD: &str = "486ea46224d1bb4fb680f34f7c9ad96a8f24ec88be73ea8e5a6c65260e9cb8a7";

    fn blob(root: &Path, sha: &str, bytes: &[u8]) {
        let dir = root.join("blobs").join(&sha[..2]);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(sha), bytes).unwrap();
    }

    fn old_store(data: &Path, user: &str) {
        let root = data.join(user).join("files");
        blob(&root, HELLO, b"hello");
        std::fs::create_dir_all(root.join("tmp")).unwrap();
        std::fs::write(root.join("tmp/partial"), b"half").unwrap();
        std::fs::create_dir_all(root.join("import")).unwrap();
        std::fs::write(root.join("import/3.zip"), b"zip").unwrap();
    }

    #[test]
    fn moves_by_rename_and_leaves_what_is_not_a_store() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        old_store(data.path(), A);
        std::fs::create_dir_all(data.path().join(B)).unwrap();
        let mut lines = Vec::new();
        assert_eq!(move_all(data.path(), share.path(), &mut |l| lines.push(l)), 0);
        assert_eq!(lines, [format!("{A}: moved")]);
        assert_eq!(std::fs::read(share.path().join(A).join("blobs/2c").join(HELLO)).unwrap(), b"hello");
        assert!(!data.path().join(A).join("files").exists());
        assert!(!share.path().join(B).exists(), "no store, nothing made");
        // Again: nothing left to do.
        assert_eq!(move_user(data.path(), share.path(), A), Ok(Outcome::Nothing));
        let store = store::Store::for_user(data.path().to_str().unwrap(), share.path().to_str(), A).unwrap();
        assert_eq!(store::misplaced(&store, true), None, "Files is no longer refused");
    }

    /// The copy across file systems, tried directly (a test cannot count on
    /// two file systems): the bytes, without tmp/ and thumbnails, synced.
    #[test]
    fn copies_a_tree_without_unfinished_uploads() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        old_store(data.path(), A);
        std::fs::create_dir_all(data.path().join(A).join("files/thumbs/ab")).unwrap();
        std::fs::write(data.path().join(A).join("files/thumbs/ab/x"), b"t").unwrap();
        let (mut files, mut bytes) = (0, 0);
        let dst = share.path().join(".moving-x");
        copy_tree(&data.path().join(A).join("files"), &dst, true, &mut files, &mut bytes).unwrap();
        assert_eq!((files, bytes), (2, 8));
        assert_eq!(std::fs::read(dst.join("import/3.zip")).unwrap(), b"zip");
        assert!(!dst.join("tmp").exists() && !dst.join("thumbs").exists());
        // The source is untouched.
        assert!(data.path().join(A).join("files/tmp/partial").exists());
    }

    /// A blob whose bytes do not match its name (a garbled copy, or a
    /// garbled source) is not taken as copied; links are not skipped.
    #[test]
    fn a_copy_is_checked_and_special_files_are_refused() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = data.path().join(A).join("files");
        blob(&root, HELLO, b"not hello");
        let (mut files, mut bytes) = (0, 0);
        let err = copy_tree(&root, &share.path().join("x"), true, &mut files, &mut bytes).unwrap_err();
        assert!(err.to_string().contains("same content"), "{err}");

        std::fs::write(root.join("blobs/2c").join(HELLO), b"hello").unwrap();
        std::os::unix::fs::symlink("/etc/hostname", root.join("import-link")).unwrap();
        let err = copy_tree(&root, &share.path().join("y"), true, &mut files, &mut bytes).unwrap_err();
        assert!(err.to_string().contains("not a plain file"), "{err}");
        // Through the merge it is refused as well, and the source kept.
        blob(&share.path().join(A), WORLD, b"world");
        let mut lines = Vec::new();
        assert_eq!(move_all(data.path(), share.path(), &mut |l| lines.push(l)), 1);
        assert!(root.join("import-link").exists(), "the source is kept: {lines:?}");
    }

    /// A run that stopped while removing the old copy: blobs on both sides.
    /// They are merged (the same name is the same content), and only a
    /// real difference stops it.
    #[test]
    fn files_on_both_sides_are_merged() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        old_store(data.path(), A);
        let new = share.path().join(A);
        blob(&new, HELLO, b"hello");
        blob(&new, WORLD, b"world");
        let mut lines = Vec::new();
        assert_eq!(move_all(data.path(), share.path(), &mut |l| lines.push(l)), 0, "{lines:?}");
        assert!(lines[0].contains("merged"), "{lines:?}");
        assert_eq!(std::fs::read(new.join("import/3.zip")).unwrap(), b"zip", "the missing ones copied");
        assert_eq!(std::fs::read(new.join("blobs/48").join(WORLD)).unwrap(), b"world");
        assert!(!data.path().join(A).join("files").exists(), "and the old copy removed");
        assert!(std::fs::read_dir(new.join("import")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".moving")));

        // A blob on the new side that does not match its name: not merged, both kept.
        old_store(data.path(), B);
        blob(&share.path().join(B), HELLO, b"garbled");
        let mut lines = Vec::new();
        assert_eq!(move_all(data.path(), share.path(), &mut |l| lines.push(l)), 1);
        assert!(lines[0].contains("differs"), "{lines:?}");
        assert!(data.path().join(B).join("files/blobs").is_dir(), "the old copy is kept");

        // Only derived data there (thumbnails, an empty tmp/): replaced.
        let c = "cc33";
        old_store(data.path(), c);
        std::fs::create_dir_all(share.path().join(c).join("thumbs/ab")).unwrap();
        assert_eq!(move_user(data.path(), share.path(), c), Ok(Outcome::Renamed));
        assert!(share.path().join(c).join("blobs/2c").is_dir() && !share.path().join(c).join("thumbs").exists());
    }

    #[test]
    fn the_server_lock_stops_the_move() {
        let (data, share, web) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let server = crate::data_lock::try_hold(data.path()).unwrap().unwrap();
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        config.data_dir = data.path().to_string_lossy().into_owned();
        config.static_dir = web.path().to_string_lossy().into_owned();
        config.files_dir = Some(share.path().to_string_lossy().into_owned());
        old_store(data.path(), A);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert_eq!(rt.block_on(cli(&config)), 2);
        assert!(data.path().join(A).join("files/blobs").is_dir(), "nothing moved");
        drop(server);
        assert_eq!(rt.block_on(cli(&config)), 0);
        assert!(share.path().join(A).join("blobs").is_dir());
        assert!(super::super::marker::files_dir_marked(share.path()), "made this DATA_DIR's");
    }
}
