//! `DATA_DIR/rave.lock`: the server holds an exclusive lock on it (`flock`)
//! while it runs, so a command that must not run beside it
//! (`rav-email-server files-move`) can tell, whatever container or host
//! name it runs under: it takes the same lock without waiting and refuses
//! when it cannot. The lock goes with the process (also when it is
//! killed); the file itself stays.

use std::fs::{File, TryLockError};
use std::path::Path;

pub const FILE: &str = "rave.lock";

fn open(data_dir: &Path) -> std::io::Result<File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(data_dir.join(FILE))
}

/// The lock, when nobody else holds it (`Ok(None)`: someone does). Held
/// until the returned file is dropped.
pub fn try_hold(data_dir: &Path) -> std::io::Result<Option<File>> {
    let f = open(data_dir)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// For the server, at start (`DATA_DIR` made when it is not there yet):
/// hold the lock until the process ends. When it is taken (`files-move` running), say so and wait for it.
pub async fn hold_for_server(data_dir: &str) -> Result<(), String> {
    static HELD: std::sync::OnceLock<File> = std::sync::OnceLock::new();
    let dir = std::path::PathBuf::from(data_dir);
    let file = tokio::task::spawn_blocking(move || -> std::io::Result<File> {
        std::fs::create_dir_all(&dir)?;
        if let Some(f) = try_hold(&dir)? {
            return Ok(f);
        }
        tracing::warn!("{} is held by another process (rav-email-server files-move, or another Rave on this DATA_DIR): waiting for it", dir.join(FILE).display());
        let f = open(&dir)?;
        f.lock()?;
        Ok(f)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Cannot lock {FILE} in DATA_DIR ({data_dir}): {e}"))?;
    let _ = HELD.set(file);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let first = try_hold(dir.path()).unwrap().expect("free");
        assert!(
            try_hold(dir.path()).unwrap().is_none(),
            "held: refused, not waited for"
        );
        drop(first);
        assert!(
            try_hold(dir.path()).unwrap().is_some(),
            "free again once dropped"
        );
    }
}
