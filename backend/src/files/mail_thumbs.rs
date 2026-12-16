//! Where the thumbnails of mail attachments are kept (issue #115): the
//! Files place *Mail attachments* shows them in its rows and tiles. They are
//! made by [`super::thumbs`] (pictures in the server; HEIC, PSD, PDF and
//! video in the worker; Office documents through the preview's converter;
//! the same limits and remembered failures as Files) and kept under
//! `DATA_DIR/<user>/mail-thumbs/<key>`:
//!
//! - `m<sha256>` of the folder, its UIDVALIDITY, the UID and the part: a
//!   message never changes under one UIDVALIDITY, so the cache answers
//!   without fetching the message again, and the browser may keep the
//!   answer for good;
//! - `c<sha256>` of the attachment's bytes when the folder's UIDVALIDITY is
//!   not known yet (the message is fetched on every view, the cache only
//!   saves the decoding).
//!
//! A user has at most [`PER_USER_FETCHES`] attachments being fetched and
//! made at once ([`fetch_slot`]; the others wait), so a grid of a hundred
//! pictures does not open a hundred IMAP fetches.
//!
//! An empty file is "no thumbnail" (and `<key>.tries` counts the worker's
//! failures), as in Files. The directory is held to [`CACHE_BYTES`] and
//! [`MAX_ENTRIES`], the oldest made going first; it is derived data, left
//! out of exports, and goes with the user's directory.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// The directory below the user's.
pub const DIR: &str = "mail-thumbs";
/// Bytes of thumbnails kept per user (a few thousand pictures).
pub const CACHE_BYTES: u64 = 64 * 1024 * 1024;
/// Files kept per user (also the empty "no thumbnail" ones).
pub const MAX_ENTRIES: usize = 20_000;

/// Attachments one user may have fetched and made into thumbnails at once.
pub const PER_USER_FETCHES: usize = 2;

/// A number of slots per user for work that should not run all at once
/// (a grid of a hundred pictures is not a hundred fetches). A user's entry
/// goes when nobody holds or waits for one of their slots.
pub struct UserGate {
    per_user: usize,
    users: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>>,
}

impl UserGate {
    pub const fn new(per_user: usize) -> Self {
        Self { per_user, users: LazyLock::new(Default::default) }
    }

    /// Wait for one of `user`'s slots.
    pub async fn slot(&'static self, user: &str) -> FetchSlot {
        let gate = {
            let mut map = self.users.lock().unwrap_or_else(|e| e.into_inner());
            map.entry(user.to_string()).or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(self.per_user))).clone()
        };
        // The semaphore is never closed.
        let permit = gate.acquire_owned().await.ok();
        FetchSlot { gate: self, user: user.to_string(), permit }
    }
}

/// The mail attachments' thumbnails: [`PER_USER_FETCHES`] per user.
static FETCHES: UserGate = UserGate::new(PER_USER_FETCHES);

/// One slot of a [`UserGate`], given back when dropped.
pub struct FetchSlot {
    gate: &'static UserGate,
    user: String,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl Drop for FetchSlot {
    fn drop(&mut self) {
        drop(self.permit.take());
        let mut map = self.gate.users.lock().unwrap_or_else(|e| e.into_inner());
        if map.get(&self.user).is_some_and(|s| Arc::strong_count(s) == 1) {
            map.remove(&self.user);
        }
    }
}

/// Wait for one of `user`'s mail thumbnail slots.
pub async fn fetch_slot(user: &str) -> FetchSlot {
    FETCHES.slot(user).await
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The key of part `part` of message `uid` in `folder` (raw IMAP name)
/// under `uid_validity`: the same for as long as that message exists.
pub fn message_key(folder: &str, uid_validity: u32, uid: u32, part: usize) -> String {
    let mut h = Sha256::new();
    h.update(b"mail-thumb-v1\0");
    h.update(folder.as_bytes());
    h.update([0]);
    h.update(format!("{uid_validity}/{uid}/{part}").as_bytes());
    format!("m{}", hex(&h.finalize()))
}

/// The key of an attachment by its content.
pub fn content_key(data: &[u8]) -> String {
    format!("c{}", hex(&Sha256::digest(data)))
}

/// The user's cache directory; `None` for a user hash that is not one, or
/// a user whose directory is gone (being deleted: nothing is written then).
pub fn dir_for(data_dir: &str, user_hash: &str) -> Option<PathBuf> {
    if !crate::db::pool::valid_user_hash(user_hash) {
        return None;
    }
    let user = Path::new(data_dir).join(user_hash);
    user.is_dir().then(|| user.join(DIR))
}

/// Remove the oldest files until `dir` holds at most `limit` bytes and
/// `max_entries` files; `keep` (just made) stays. The number removed.
pub fn evict(dir: &Path, limit: u64, max_entries: usize, keep: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    let mut count = files.len();
    if total <= limit && count <= max_entries {
        return 0;
    }
    files.sort();
    let mut removed = 0;
    for (_, len, path) in files {
        if total <= limit && count <= max_entries {
            break;
        }
        if path == keep {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
            count -= 1;
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn gates_count_per_user_and_apart_from_each_other() {
        static GATE: UserGate = UserGate::new(3);
        let held: Vec<_> = futures::future::join_all((0..3).map(|_| GATE.slot("u1"))).await;
        // u1 is full, u2 and the mail thumbnails are not.
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), GATE.slot("u1")).await.is_err());
        let _other = GATE.slot("u2").await;
        let _mail = fetch_slot("u1").await;
        drop(held);
        let _again = GATE.slot("u1").await;
        drop(_again);
        drop(_other);
        assert!(GATE.users.lock().unwrap().is_empty());
    }

    #[test]
    fn keys_differ_by_every_part_and_name_no_path() {
        let k = message_key("INBOX", 7, 42, 0);
        assert!(k.starts_with('m') && k.len() == 65 && k[1..].chars().all(|c| c.is_ascii_hexdigit()));
        for other in [message_key("Sent", 7, 42, 0), message_key("INBOX", 8, 42, 0), message_key("INBOX", 7, 43, 0), message_key("INBOX", 7, 42, 1)] {
            assert_ne!(k, other);
        }
        assert_eq!(k, message_key("INBOX", 7, 42, 0));
        assert_ne!(content_key(b"a"), content_key(b"b"));
        assert!(content_key(b"a").starts_with('c'));
    }

    #[test]
    fn no_directory_for_a_user_that_is_gone_or_no_user() {
        let data = tempfile::TempDir::new().unwrap();
        let d = data.path().to_str().unwrap();
        assert_eq!(dir_for(d, "ab12"), None);
        assert_eq!(dir_for(d, "../x"), None);
        std::fs::create_dir(data.path().join("ab12")).unwrap();
        assert_eq!(dir_for(d, "ab12"), Some(data.path().join("ab12").join(DIR)));
    }

    #[tokio::test]
    async fn a_user_has_two_fetches_at_once_and_others_their_own() {
        let a = fetch_slot("aa01").await;
        let b = fetch_slot("aa01").await;
        let third = tokio::time::timeout(std::time::Duration::from_millis(50), fetch_slot("aa01")).await;
        assert!(third.is_err(), "the third waits");
        let other = tokio::time::timeout(std::time::Duration::from_millis(50), fetch_slot("bb02")).await;
        assert!(other.is_ok(), "another user does not");
        drop(other);
        drop(a);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), fetch_slot("aa01")).await.is_ok());
        drop(b);
        assert!(!FETCHES.users.lock().unwrap().contains_key("bb02"));
    }

    #[test]
    fn the_oldest_go_first_down_to_the_limits() {
        let dir = tempfile::TempDir::new().unwrap();
        let at = |name: &str, len: usize, secs: u64| {
            let p = dir.path().join(name);
            std::fs::write(&p, vec![1u8; len]).unwrap();
            let f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            f.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
            p
        };
        at("old", 10, 1);
        at("mid", 10, 2);
        let new = at("new", 10, 3);
        let keep = at("keep", 10, 0);
        assert_eq!(evict(dir.path(), 100, 10, &keep), 0);
        assert_eq!(evict(dir.path(), 25, 10, &keep), 2);
        assert!(keep.exists() && new.exists() && !dir.path().join("old").exists() && !dir.path().join("mid").exists());
        // By count too (empty "no thumbnail" files).
        at("e1", 0, 5);
        assert_eq!(evict(dir.path(), 1000, 2, &keep), 1);
        assert!(!new.exists());
    }
}
