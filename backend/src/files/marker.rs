//! Which `FILES_DIR` belongs to which `DATA_DIR`.
//!
//! The user directories in `FILES_DIR` are named by the hash of the login,
//! the same in every Rave, so a `FILES_DIR` alone does not say whose it is.
//! A `DATA_DIR` that does not list its files (a new install, an older
//! backup, a test instance on the same share) must never act on it: the
//! orphan sweep would delete every blob it does not know. So the first use
//! writes one random id twice, as [`IN_FILES_DIR`] in `FILES_DIR` and as
//! [`IN_DATA_DIR`] in `DATA_DIR`, and Files is used only while the two
//! agree ([`status`]). [`IN_DATA_DIR`] also tells that this `DATA_DIR`'s
//! files are in a `FILES_DIR` at all: with it and `FILES_DIR` unset, the
//! files are not where Rave would look ([`Problem::Unset`]).

use std::io;
use std::path::{Path, PathBuf};

/// In `FILES_DIR`: the id of the `DATA_DIR` whose files these are.
pub const IN_FILES_DIR: &str = ".rave-files";
/// In `DATA_DIR`: the id of the `FILES_DIR` that has this one's files.
pub const IN_DATA_DIR: &str = "files-dir.id";

/// Why `FILES_DIR` is not used now. Files is refused (for every user)
/// until it is fixed; nothing is deleted or written there meanwhile.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    /// `FILES_DIR` is not there, or not a directory (the share is not
    /// mounted).
    NotThere { files_dir: PathBuf },
    /// `DATA_DIR` has its files in a `FILES_DIR`, but this one has no
    /// marker: an empty mount point, or another folder.
    NoMarker { files_dir: PathBuf },
    /// `FILES_DIR` is another `DATA_DIR`'s, or this `DATA_DIR` is new or
    /// older than it (restored from before `FILES_DIR` was set).
    OtherInstance {
        files_dir: PathBuf,
        data_dir: PathBuf,
    },
    /// `DATA_DIR` has its files in a `FILES_DIR`, but none is set.
    Unset { data_dir: PathBuf },
    /// A marker could not be read or written.
    Io { path: PathBuf, error: String },
}

impl Problem {
    /// For the log (paths for the administrator; never shown to the user).
    pub fn log_message(&self) -> String {
        match self {
            Problem::NotThere { files_dir } => format!(
                "Files: FILES_DIR ({}) is not there: is the share mounted? Files is refused until it is back. Nothing was deleted.",
                files_dir.display()
            ),
            Problem::NoMarker { files_dir } => format!(
                "Files: FILES_DIR ({}) has no {IN_FILES_DIR}, but this DATA_DIR keeps its files in one: is the share mounted, \
                 or is FILES_DIR another folder than before? Files is refused until the right one is there. To start an empty \
                 FILES_DIR on purpose, remove {IN_DATA_DIR} from DATA_DIR (the files kept in the old one are then not used). \
                 Nothing was deleted.",
                files_dir.display()
            ),
            Problem::OtherInstance {
                files_dir,
                data_dir,
            } => format!(
                "Files: FILES_DIR ({}) belongs to another DATA_DIR than {} (its {IN_FILES_DIR} does not match {IN_DATA_DIR} \
                 there, or this DATA_DIR has none: a new install, a backup from before FILES_DIR, or another Rave on the same \
                 share). Files is refused so that nothing there is taken for a leftover and deleted. Restore the DATA_DIR that \
                 goes with it, or point FILES_DIR at a folder of this Rave's own. Nothing was deleted.",
                files_dir.display(),
                data_dir.display()
            ),
            Problem::Unset { data_dir } => format!(
                "Files: FILES_DIR is not set, but this DATA_DIR ({}) keeps its files in one ({IN_DATA_DIR}). Files is refused \
                 until FILES_DIR is set again (in the all-in-one image: map the share to /data/files again). To keep the files \
                 in DATA_DIR again, move each FILES_DIR/<user> back to DATA_DIR/<user>/files with Rave stopped, then remove \
                 {IN_DATA_DIR}. Nothing was deleted.",
                data_dir.display()
            ),
            Problem::Io { path, error } => {
                format!(
                    "Files: {} could not be read or written ({error}); Files is refused until it can. Nothing was deleted.",
                    path.display()
                )
            }
        }
    }
}

/// How the two markers stand when nothing is wrong.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// No `FILES_DIR`, and `DATA_DIR` never had one.
    NotUsed,
    /// Both markers there and the same.
    Matched,
    /// `FILES_DIR` there, neither marker yet: not used by this `DATA_DIR`
    /// so far ([`adopt`] makes it this one's).
    Unmarked,
}

fn read_id(path: &Path) -> Result<Option<String>, Problem> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s.trim().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Problem::Io {
            path: path.to_path_buf(),
            error: e.to_string(),
        }),
    }
}

/// Whether this `DATA_DIR` has (had) its files in a `FILES_DIR`.
pub fn data_dir_marked(data_dir: &Path) -> bool {
    std::fs::symlink_metadata(data_dir.join(IN_DATA_DIR)).is_ok()
}

/// Whether `FILES_DIR` has a marker (blocking; one stat). A write that
/// would make a user's directory there checks this first, so a share
/// that dropped away while Rave runs is not filled on the disk below it.
pub fn files_dir_marked(files_dir: &Path) -> bool {
    std::fs::symlink_metadata(files_dir.join(IN_FILES_DIR)).is_ok_and(|m| m.is_file())
}

/// How `DATA_DIR` and `FILES_DIR` (when set) stand; read only.
pub fn status(data_dir: &Path, files_dir: Option<&Path>) -> Result<State, Problem> {
    let ours = read_id(&data_dir.join(IN_DATA_DIR))?;
    let Some(files_dir) = files_dir else {
        return match ours {
            Some(_) => Err(Problem::Unset {
                data_dir: data_dir.to_path_buf(),
            }),
            None => Ok(State::NotUsed),
        };
    };
    if !files_dir.is_dir() {
        return Err(Problem::NotThere {
            files_dir: files_dir.to_path_buf(),
        });
    }
    let theirs = read_id(&files_dir.join(IN_FILES_DIR))?;
    match (ours, theirs) {
        (Some(a), Some(b)) if a == b && !a.is_empty() => Ok(State::Matched),
        (Some(_), None) => Err(Problem::NoMarker {
            files_dir: files_dir.to_path_buf(),
        }),
        (None, None) => Ok(State::Unmarked),
        _ => Err(Problem::OtherInstance {
            files_dir: files_dir.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
        }),
    }
}

/// Write `id` to `path` (aside, synced, renamed into place), 0600.
fn write_id(path: &Path, id: &str) -> Result<(), Problem> {
    let io_err = |e: io::Error| Problem::Io {
        path: path.to_path_buf(),
        error: e.to_string(),
    };
    let tmp = path.with_file_name(format!(
        ".{}.new-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("marker"),
        std::process::id()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let written = (|| {
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(format!("{id}\n").as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)?;
        if let Some(dir) = path.parent()
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(io_err)
}

/// [`status`], and on first use ([`State::Unmarked`]) make `FILES_DIR`
/// this `DATA_DIR`'s: one new id in both (`FILES_DIR` first). Returns
/// whether the markers were written now.
pub fn adopt(data_dir: &Path, files_dir: &Path) -> Result<bool, Problem> {
    match status(data_dir, Some(files_dir))? {
        State::Unmarked => {}
        _ => return Ok(false),
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    write_id(&files_dir.join(IN_FILES_DIR), &id)?;
    write_id(&data_dir.join(IN_DATA_DIR), &id)?;
    tracing::info!(files_dir = %files_dir.display(), "Files: FILES_DIR is this DATA_DIR's from now on ({IN_FILES_DIR} and {IN_DATA_DIR} written)");
    Ok(true)
}

/// A `FILES_DIR` copied elsewhere, as an administrator moves one (tests):
/// give it this `DATA_DIR`'s id.
#[cfg(test)]
pub fn copy_marker(data_dir: &Path, files_dir: &Path) -> Result<(), Problem> {
    match read_id(&data_dir.join(IN_DATA_DIR))? {
        Some(id) if !id.is_empty() => write_id(&files_dir.join(IN_FILES_DIR), &id),
        _ => Err(Problem::Io {
            path: data_dir.join(IN_DATA_DIR),
            error: "no id".into(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_use_marks_both_and_a_stranger_is_refused() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (d, f) = (data.path(), share.path());
        assert_eq!(status(d, None), Ok(State::NotUsed));
        assert_eq!(status(d, Some(f)), Ok(State::Unmarked));
        assert_eq!(adopt(d, f), Ok(true));
        assert_eq!(status(d, Some(f)), Ok(State::Matched));
        assert_eq!(adopt(d, f), Ok(false), "once");
        assert!(data_dir_marked(d) && files_dir_marked(f));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(f.join(IN_FILES_DIR))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        // FILES_DIR unset later: refused, not silently empty.
        assert!(matches!(status(d, None), Err(Problem::Unset { .. })));

        // A new DATA_DIR meets the share (a reinstall, a test instance).
        let fresh = tempfile::tempdir().unwrap();
        let p = status(fresh.path(), Some(f)).unwrap_err();
        assert!(matches!(p, Problem::OtherInstance { .. }));
        assert!(p.log_message().contains("Nothing was deleted"));
        assert!(
            matches!(adopt(fresh.path(), f), Err(Problem::OtherInstance { .. })),
            "never taken over"
        );
        // An empty folder for a used DATA_DIR (a share mounted fresh).
        let empty = tempfile::tempdir().unwrap();
        assert!(
            matches!(status(d, Some(empty.path())), Err(Problem::NoMarker { .. })),
            "an empty folder for a used DATA_DIR"
        );
        // Another Rave's share entirely.
        let other_data = tempfile::tempdir().unwrap();
        let other_share = tempfile::tempdir().unwrap();
        adopt(other_data.path(), other_share.path()).unwrap();
        assert!(matches!(
            status(d, Some(other_share.path())),
            Err(Problem::OtherInstance { .. })
        ));

        // The share not mounted.
        let gone = f.join("not-mounted");
        assert!(matches!(
            status(d, Some(&gone)),
            Err(Problem::NotThere { .. })
        ));

        // Moved to a new FILES_DIR: the copy takes the id along.
        let next = tempfile::tempdir().unwrap();
        copy_marker(d, next.path()).unwrap();
        assert_eq!(status(d, Some(next.path())), Ok(State::Matched));
    }
}
