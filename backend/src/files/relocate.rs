//! `rav-email-server files-move`: after `FILES_DIR` is set, move every
//! user's files from where they were (`DATA_DIR/<user>/files`) to
//! `FILES_DIR/<user>`. Run with Rave stopped: it refuses while the server
//! holds `DATA_DIR/rave.lock` ([`crate::data_lock`]). Until the files are
//! moved, Files is refused for those users (`super::check_placement`).
//!
//! On one file system a user's store is one rename. Across file systems (a
//! NAS share) it is copied into `FILES_DIR/.moving-<user>` (each file
//! synced, its size checked), renamed into place, and only then removed
//! from `DATA_DIR`: stopped half-way, the old store is still whole and the
//! command can be run again. Unfinished uploads (`tmp/`) and thumbnails
//! (made again) are not copied. A user who already has files in
//! `FILES_DIR` is left alone, with a message: merging is for a person.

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
    if std::fs::symlink_metadata(&new).is_ok() {
        // Only derived data or nothing (a thumbnail, an empty tmp/) may be
        // replaced; files there already are not mixed with these.
        if ["blobs", "import"].iter().any(|d| std::fs::read_dir(new.join(d)).is_ok_and(|mut r| r.next().is_some())) {
            return Err(format!(
                "{} has files already, and so has {}: not merged; move what is needed by hand",
                new.display(),
                old.display()
            ));
        }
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
    if let Ok(d) = std::fs::File::open(files_dir) {
        let _ = d.sync_all();
    }
    std::fs::remove_dir_all(&old).map_err(|e| format!("copied to {}, but {} could not be removed: {e}", new.display(), old.display()))?;
    Ok(Outcome::Copied { files, bytes })
}

/// 0700, as Rave makes the users' directories.
fn private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
}

/// Copy the directory `src` to `dst` (new): plain files and directories
/// (links are not followed), each file synced and its size checked; at the
/// top, `tmp/` and `thumbs/` are left out.
fn copy_tree(src: &Path, dst: &Path, top: bool, files: &mut u64, bytes: &mut u64) -> io::Result<()> {
    std::fs::create_dir(dst)?;
    let mut entries: Vec<_> = std::fs::read_dir(src)?.collect::<io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let t = e.file_type()?;
        if top && t.is_dir() && (name == "tmp" || name == store::THUMBS) {
            continue;
        }
        let to: PathBuf = dst.join(&name);
        if t.is_dir() {
            copy_tree(&e.path(), &to, false, files, bytes)?;
        } else if t.is_file() {
            let n = std::fs::copy(e.path(), &to)?;
            if n != e.metadata()?.len() {
                return Err(io::Error::other(format!("{} changed while it was copied", e.path().display())));
            }
            std::fs::File::open(&to)?.sync_all()?;
            *files += 1;
            *bytes += n;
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

    fn old_store(data: &Path, user: &str) {
        let blobs = data.join(user).join("files/blobs/ab");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join("ab".repeat(32)), b"hello").unwrap();
        std::fs::create_dir_all(data.join(user).join("files/tmp")).unwrap();
        std::fs::write(data.join(user).join("files/tmp/partial"), b"half").unwrap();
        std::fs::create_dir_all(data.join(user).join("files/import")).unwrap();
        std::fs::write(data.join(user).join("files/import/3.zip"), b"zip").unwrap();
    }

    #[test]
    fn moves_by_rename_and_leaves_what_is_not_a_store() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        old_store(data.path(), A);
        std::fs::create_dir_all(data.path().join(B)).unwrap();
        let mut lines = Vec::new();
        assert_eq!(move_all(data.path(), share.path(), &mut |l| lines.push(l)), 0);
        assert_eq!(lines, [format!("{A}: moved")]);
        assert_eq!(std::fs::read(share.path().join(A).join("blobs/ab").join("ab".repeat(32))).unwrap(), b"hello");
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

    #[test]
    fn files_on_both_sides_are_not_merged() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        old_store(data.path(), A);
        std::fs::create_dir_all(share.path().join(A).join("blobs/cd")).unwrap();
        std::fs::write(share.path().join(A).join("blobs/cd/x"), b"new").unwrap();
        let mut lines = Vec::new();
        assert_eq!(move_all(data.path(), share.path(), &mut |l| lines.push(l)), 1);
        assert!(lines[0].contains("not merged"), "{lines:?}");
        assert!(data.path().join(A).join("files/blobs").is_dir(), "both left as they were");
        assert!(share.path().join(A).join("blobs/cd/x").exists());
        // Only derived data there (thumbnails, an empty tmp/): replaced.
        std::fs::remove_dir_all(share.path().join(A).join("blobs")).unwrap();
        std::fs::create_dir_all(share.path().join(A).join("thumbs/ab")).unwrap();
        assert_eq!(move_user(data.path(), share.path(), A), Ok(Outcome::Renamed));
        assert!(share.path().join(A).join("blobs/ab").is_dir() && !share.path().join(A).join("thumbs").exists());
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
