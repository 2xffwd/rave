//! Scratch files: what desktop clients write next to real files over WebDAV
//! and delete again, which should not fill the trash or the version history.
//!
//! - **Metadata and lock files** ([`Scratch::Metadata`]): macOS's
//!   `.DS_Store` and AppleDouble `._name`, Windows' `Thumbs.db` and
//!   `desktop.ini`, Office's owner files `~$name`, LibreOffice's
//!   `.~lock.name#` and editor swap files `*.swp`. A save over one replaces
//!   its content (no versions), and a DELETE removes it for good.
//! - **Temporary files** ([`Scratch::Temp`]): `*.tmp`. A DELETE removes one
//!   for good only when WebDAV made it minutes ago with a single version;
//!   anything else (Word renames the original document to `~WRLnnnn.tmp`
//!   before it deletes it, history and all) goes to the trash as usual.
//!
//! Both rules hold only for files whose every version was made over WebDAV:
//! a `desktop.ini` uploaded in the web app is the user's file.
//!
//! Nothing is refused: macOS reports an error for the whole copy when it
//! cannot write `._name`, and clients write these files whatever the server
//! says.

/// How recently a `*.tmp` must have been made for a DELETE to skip the trash.
pub const TEMP_SECS: i64 = 10 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scratch {
    /// A real file, as far as the name says.
    No,
    Metadata,
    Temp,
}

/// What a name says about a file.
pub fn kind(name: &str) -> Scratch {
    let lower = name.to_lowercase();
    let metadata = name == ".DS_Store"
        || (name.starts_with("._") && name.len() > 2)
        || lower == "thumbs.db"
        || lower == "desktop.ini"
        || (name.starts_with("~$") && name.len() > 2)
        || (name.starts_with(".~lock.") && name.ends_with('#'))
        || (lower.ends_with(".swp") && lower.len() > 4);
    if metadata {
        Scratch::Metadata
    } else if lower.ends_with(".tmp") && lower.len() > 4 {
        Scratch::Temp
    } else {
        Scratch::No
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for n in [".DS_Store", "._report.docx", "Thumbs.db", "thumbs.db", "Desktop.ini", "~$report.docx", ".~lock.report.odt#", ".notes.txt.swp"] {
            assert_eq!(kind(n), Scratch::Metadata, "{n}");
        }
        for n in ["~WRL0001.tmp", "upload.TMP"] {
            assert_eq!(kind(n), Scratch::Temp, "{n}");
        }
        for n in ["report.docx", ".DS_Store.txt", "._", "~$", ".tmp", "tmp", ".~lock.report.odt", "ds_store", "swp", "a.tmp.docx", ".ds_store"] {
            assert_eq!(kind(n), Scratch::No, "{n}");
        }
    }
}
