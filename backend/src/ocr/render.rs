//! HEIC/HEIF pictures as JPEG, for the thumbnails of Files and for the
//! previews in the browser (only Safari shows HEIC), and the first page of
//! a PDF as JPEG, for the thumbnails. The file is decoded by a worker
//! process, `rav-email-server ocr-worker --kind jpeg|pdf-jpeg`, with the
//! OCR's limits (`OCR_MEMORY_MB`, CPU and wall time, no files written, ...;
//! see `super::limit_child`), never in the server process, so a damaged or
//! hostile file can take down only the worker. Works whether or not the
//! OCR itself is on.
//!
//! At most [`MAX_RUNNING`] workers at once on the server, and one per user
//! ([`slot`]), so one user's files cannot keep the others waiting.

use std::path::PathBuf;
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

use super::{OcrError, WorkerLimits};
use crate::config::AppConfig;

/// The long side of a browser preview, pixels (a 48 MP iPhone photo is
/// 8064 px wide; a screen needs less).
pub const PREVIEW_SIDE: u32 = 4096;
/// JPEG quality of a preview.
pub const PREVIEW_QUALITY: u8 = 85;
/// Largest picture or PDF converted, bytes.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Largest JPEG a worker may write.
const MAX_OUTPUT: usize = 64 * 1024 * 1024;
/// Pictures converted at once on the server (each a worker on up to two cores).
const MAX_RUNNING: usize = 2;
/// Wall time for one picture or PDF page.
const TIMEOUT: Duration = Duration::from_secs(30);

static SLOTS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(MAX_RUNNING));

/// Each user's one slot (entries go when nobody holds or waits for them).
static USERS: LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Semaphore>>>> = LazyLock::new(Default::default);

/// A worker slot: the user's own, then one of the server's.
pub struct Slot {
    user: String,
    gate: Option<tokio::sync::OwnedSemaphorePermit>,
    _global: tokio::sync::SemaphorePermit<'static>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        drop(self.gate.take());
        let mut users = USERS.lock().unwrap_or_else(|e| e.into_inner());
        // Only the map's own reference left: nobody holds or waits for it.
        if users.get(&self.user).is_some_and(|s| std::sync::Arc::strong_count(s) == 1) {
            users.remove(&self.user);
        }
    }
}

/// Wait for a worker slot for `user` (the user hash): one per user, at most
/// [`MAX_RUNNING`] in all. A user waiting for their own slot holds none of
/// the server's.
pub async fn slot(user: &str) -> Result<Slot, OcrError> {
    let gate = {
        let mut users = USERS.lock().unwrap_or_else(|e| e.into_inner());
        users.entry(user.to_string()).or_insert_with(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1))).clone()
    };
    let gate = gate.acquire_owned().await.map_err(|e| OcrError::Failed(e.to_string()))?;
    let global = SLOTS.acquire().await.map_err(|e| OcrError::Failed(e.to_string()))?;
    Ok(Slot { user: user.to_string(), gate: Some(gate), _global: global })
}

struct Setup {
    program: PathBuf,
    program_args: Vec<String>,
    memory_bytes: u64,
}

static SETUP: OnceLock<Setup> = OnceLock::new();

/// The worker's memory limit from the config (`OCR_MEMORY_MB`). Without
/// it, the default.
pub fn init(config: &AppConfig) {
    let _ = SETUP.set(Setup { program: "/proc/self/exe".into(), program_args: vec![], memory_bytes: config.ocr_memory_mb.max(128) << 20 });
}

/// Tests: run `program args` as the worker.
#[cfg(test)]
pub fn init_for_test(program: &str, args: &[&str]) {
    let _ = SETUP.set(Setup { program: program.into(), program_args: args.iter().map(|a| a.to_string()).collect(), memory_bytes: 1024 << 20 });
}

fn setup() -> &'static Setup {
    SETUP.get_or_init(|| Setup { program: "/proc/self/exe".into(), program_args: vec![], memory_bytes: 1024 << 20 })
}

/// Whether this build converts HEIC/HEIF (cargo feature `heic`).
pub const fn available() -> bool {
    super::heif::available()
}

/// Whether `data` is a HEIC/HEIF picture (from its first bytes).
pub fn is_heif(data: &[u8]) -> bool {
    super::heif::is_heif(data)
}

/// Whether a file of this type and name is a HEIC/HEIF picture by its
/// label (what the browser cannot show).
pub fn named_heif(content_type: &str, filename: Option<&str>) -> bool {
    let ct = crate::search::tika::effective_type(content_type, filename);
    matches!(ct.as_str(), "image/heic" | "image/heif" | "image/heic-sequence" | "image/heif-sequence")
}

/// The HEIC/HEIF picture `data` as a JPEG, upright, at most `max_side`
/// pixels on the long side. Waits for a free slot for `user`.
pub async fn heic_to_jpeg(user: &str, data: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, OcrError> {
    if !available() {
        return Err(OcrError::Unreadable("this build of Rave has no HEIC decoder (cargo feature `heic`)".into()));
    }
    let slot = slot(user).await?;
    heic_to_jpeg_in(&slot, data, max_side, quality).await
}

/// [`heic_to_jpeg`] in a slot already taken.
pub async fn heic_to_jpeg_in(_slot: &Slot, data: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, OcrError> {
    if !available() {
        return Err(OcrError::Unreadable("this build of Rave has no HEIC decoder (cargo feature `heic`)".into()));
    }
    to_jpeg("jpeg", data, max_side, quality).await
}

/// The first page of the PDF `data` as a JPEG on white, at most `max_side`
/// pixels on the long side (`super::pdf_thumb`), in a slot already taken.
pub async fn pdf_to_jpeg_in(_slot: &Slot, data: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, OcrError> {
    to_jpeg("pdf-jpeg", data, max_side, quality).await
}

/// `data` through `ocr-worker --kind <kind>`, a JPEG back (the caller holds
/// a [`Slot`]).
async fn to_jpeg(kind: &str, data: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, OcrError> {
    if data.len() as u64 > MAX_BYTES {
        return Err(OcrError::Unreadable("over the size limit".into()));
    }
    let s = setup();
    let mut args: Vec<std::ffi::OsString> = s.program_args.iter().map(Into::into).collect();
    args.extend(["ocr-worker", "--kind", kind].map(Into::into));
    args.extend(["--max-side".into(), max_side.to_string().into(), "--quality".into(), quality.to_string().into()]);
    let limits = WorkerLimits { memory_bytes: s.memory_bytes, timeout: TIMEOUT };
    let run = super::run_limited(&s.program, &args, data, &limits, MAX_OUTPUT).await?;
    if run.out.len() > MAX_OUTPUT {
        return Err(OcrError::Failed("the JPEG is over the size limit".into()));
    }
    run.outcome(MAX_OUTPUT)?;
    if !run.out.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(OcrError::Failed("the worker gave no JPEG".into()));
    }
    Ok(run.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heic_by_its_label() {
        assert!(named_heif("image/heic", None) && named_heif("IMAGE/HEIF; x=y", None));
        assert!(named_heif("application/octet-stream", Some("IMG_0001.HEIC")));
        assert!(!named_heif("image/jpeg", Some("a.heic")), "the declared type counts first");
        assert!(!named_heif("image/png", None));
    }

    #[tokio::test]
    async fn one_slot_per_user() {
        let a = slot("user-a").await.unwrap();
        // The same user waits for their own slot...
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), slot("user-a")).await.is_err());
        // ...while another user gets one of the server's.
        let b = tokio::time::timeout(std::time::Duration::from_secs(5), slot("user-b")).await.unwrap().unwrap();
        drop(a);
        let again = tokio::time::timeout(std::time::Duration::from_secs(5), slot("user-a")).await.unwrap().unwrap();
        drop((again, b));
        let users = USERS.lock().unwrap();
        assert!(!users.contains_key("user-a") && !users.contains_key("user-b"), "no entry left behind");
    }
}
