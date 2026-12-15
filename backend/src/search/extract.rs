//! Where attachment text comes from: the Tika server (`TIKA_URL`), the
//! built-in OCR (`crate::ocr`), or both. What each reads:
//!
//! - Images (JPEG, PNG, WebP, TIFF): the built-in OCR when it is on;
//!   otherwise Tika with `TIKA_OCR`.
//! - PDFs: Tika reads the text layer (with OCR skipped when the built-in OCR
//!   is on), and the built-in OCR the pages that have none (scans). Without
//!   Tika, only the scanned pages are read.
//! - Everything else (Office, OpenDocument, ...): Tika.
//!
//! `TIKA_OCR` thus only counts when the built-in OCR is off (a build without
//! it, `OCR_ENABLED=false` or no language data).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::config::AppConfig;
use crate::ocr::{Ocr, OcrError};
use crate::search::tika::{self, Tika, TikaError, is_image};

/// Why an attachment's text could not be extracted.
#[derive(Debug, PartialEq, Eq)]
pub enum ExtractError {
    /// Tika is not reachable: extraction pauses for everyone, the message is
    /// not to blame.
    Down(String),
    Timeout,
    /// The file cannot be read (encrypted, damaged, unknown): trying again
    /// will not help.
    Unreadable(String),
    /// Worth another try later.
    Failed(String),
    /// The built-in OCR had no free worker before the deadline: the file was
    /// not tried, so this is no failure of the message.
    Busy,
    /// The deadline passed while Tika was reading.
    OutOfTime,
}

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExtractError::Down(e) => write!(f, "Tika unreachable: {e}"),
            ExtractError::Timeout => write!(f, "text extraction timed out"),
            ExtractError::Unreadable(e) => write!(f, "the file cannot be read ({e})"),
            ExtractError::Failed(e) => write!(f, "text extraction failed: {e}"),
            ExtractError::Busy => write!(f, "the OCR is busy with other files"),
            ExtractError::OutOfTime => write!(f, "out of time"),
        }
    }
}

impl From<TikaError> for ExtractError {
    fn from(e: TikaError) -> Self {
        match e {
            TikaError::Down(e) => ExtractError::Down(e),
            TikaError::Timeout => ExtractError::Timeout,
            TikaError::Unreadable(status) => ExtractError::Unreadable(format!("Tika: HTTP {status}")),
            TikaError::Failed(e) => ExtractError::Failed(format!("Tika: {e}")),
        }
    }
}

impl From<OcrError> for ExtractError {
    fn from(e: OcrError) -> Self {
        match e {
            OcrError::Unreadable(e) => ExtractError::Unreadable(format!("OCR: {e}")),
            OcrError::Timeout => ExtractError::Timeout,
            OcrError::Failed(e) => ExtractError::Failed(format!("OCR: {e}")),
            OcrError::Busy => ExtractError::Busy,
        }
    }
}

impl ExtractError {
    /// Worth another try (not `Unreadable`).
    fn retryable(&self) -> bool {
        !matches!(self, ExtractError::Unreadable(_))
    }
}

/// The configured sources of attachment text.
pub struct Extractor {
    pub tika: Option<Arc<Tika>>,
    pub ocr: Option<Arc<Ocr>>,
}

static GLOBAL: OnceLock<Arc<Extractor>> = OnceLock::new();

/// The longest the backfill waits for one attachment: well inside a sync
/// cycle (`SYNC_CYCLE_TIMEOUT_SECS`, 120 s), which would otherwise be cut
/// off before the attachment is recorded as failed, and so be tried again
/// at once, every cycle.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(90);

/// Set up the built-in OCR and Tika from the config; nothing is set when
/// neither is there.
pub fn init(config: &AppConfig) {
    let ocr = crate::ocr::init(config);
    if ocr.is_some() && config.tika_ocr && config.tika_url.as_deref().is_some_and(|u| !u.trim().is_empty()) {
        tracing::info!("TIKA_OCR is not used: the built-in OCR reads images and scanned PDF pages; Tika reads text layers");
    }
    tika::init(config, ocr.is_some());
    let extractor = Extractor::new(tika::global().cloned(), ocr);
    if extractor.tika.is_some() || extractor.ocr.is_some() {
        let _ = GLOBAL.set(Arc::new(extractor));
    }
}

/// The configured extractor, when attachment text is read at all.
pub fn global() -> Option<&'static Arc<Extractor>> {
    GLOBAL.get()
}

impl Extractor {
    pub fn new(tika: Option<Arc<Tika>>, ocr: Option<Arc<Ocr>>) -> Self {
        Self { tika, ocr }
    }

    fn tika_reads(&self, content_type: &str, size: u64) -> Option<&Tika> {
        let t = self.tika.as_deref().filter(|t| t.allows(content_type, size))?;
        // Images are the built-in OCR's when it reads them.
        if is_image(content_type) && self.ocr_reads(content_type, size).is_some() {
            return None;
        }
        Some(t)
    }

    fn ocr_reads(&self, content_type: &str, size: u64) -> Option<&Ocr> {
        self.ocr.as_deref().filter(|o| o.allows(content_type, size))
    }

    /// Whether an attachment of this (effective) type and size is read.
    pub fn allows(&self, content_type: &str, size: u64) -> bool {
        self.tika_reads(content_type, size).is_some() || self.ocr_reads(content_type, size).is_some()
    }

    /// Extraction is paused because Tika was found down a moment ago.
    pub fn paused(&self) -> bool {
        self.tika.as_ref().is_some_and(|t| t.paused())
    }

    /// How long one attachment may take: Tika's time and the OCR's (a PDF
    /// goes to both, one after the other), within `MAX_TIMEOUT`.
    pub fn timeout(&self) -> Duration {
        let tika = self.tika.as_ref().map_or(Duration::ZERO, |t| t.timeout);
        let ocr = self.ocr.as_ref().map_or(Duration::ZERO, |o| o.timeout);
        (tika + ocr).min(MAX_TIMEOUT)
    }

    /// Scanned pages and images are read (built-in OCR, or `TIKA_OCR`).
    pub fn ocr_on(&self) -> bool {
        self.ocr.is_some() || self.tika.as_ref().is_some_and(|t| t.ocr)
    }

    /// What decides which attachments give text: when it changes,
    /// attachments that gave none are worth reading again (see
    /// `db::attachment_index::start_recheck`). With Tika alone it is Tika's
    /// key, as before the built-in OCR.
    pub fn extractor_key(&self) -> String {
        let tika = self.tika.as_ref().map_or_else(|| "tika=off".to_string(), |t| t.extractor_key());
        match &self.ocr {
            Some(o) => format!("{tika};{}", o.key()),
            None => tika,
        }
    }

    /// The key of a Rave from before OCR support (see `Tika::legacy_extractor_key`).
    pub fn legacy_extractor_key(&self) -> String {
        self.tika.as_ref().map_or_else(|| "tika=off".to_string(), |t| t.legacy_extractor_key())
    }

    /// The text of one attachment, at most `limit` bytes of it. A PDF that
    /// both read gives Tika's text (its text layer) followed by the OCR's
    /// (its scanned pages).
    // The chat index's (feature `matrix`); mail goes through `extract_by`.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub async fn extract(&self, data: &[u8], content_type: &str, limit: usize) -> Result<String, ExtractError> {
        self.extract_by(data, content_type, limit, None).await
    }

    /// `extract` with a deadline: Tika still reading then gives `OutOfTime`,
    /// and the OCR waits for a free worker only until then (`Busy`). Once
    /// the OCR's worker runs it has its own `OCR_TIMEOUT_SECS`, whatever the
    /// deadline: time spent queued behind other files never counts against
    /// this one.
    pub async fn extract_by(&self, data: &[u8], content_type: &str, limit: usize, deadline: Option<std::time::Instant>) -> Result<String, ExtractError> {
        let size = data.len() as u64;
        let (tika, ocr) = (self.tika_reads(content_type, size), self.ocr_reads(content_type, size));
        let read_tika = async |t: &Tika| match deadline {
            None => t.extract(data, content_type, limit).await.map_err(ExtractError::from),
            Some(at) => tokio::time::timeout_at(at.into(), t.extract(data, content_type, limit))
                .await
                .map_err(|_| ExtractError::OutOfTime)?
                .map_err(ExtractError::from),
        };
        match (tika, ocr) {
            (None, None) => Err(ExtractError::Unreadable(format!("type {content_type} is not read"))),
            (Some(t), None) => read_tika(t).await,
            (None, Some(o)) => Ok(o.extract_by(data, content_type, limit, deadline).await?),
            (Some(t), Some(o)) => {
                let layer = match read_tika(t).await {
                    Err(e @ (ExtractError::Down(_) | ExtractError::OutOfTime)) => return Err(e),
                    other => other,
                };
                let room = limit.saturating_sub(layer.as_ref().map_or(0, |t| t.len() + 2));
                let scanned = if room >= 64 { o.extract_by(data, content_type, room, deadline).await.map_err(ExtractError::from) } else { Ok(String::new()) };
                if scanned == Err(ExtractError::Busy) {
                    // The scanned pages are still to read: not done.
                    return Err(ExtractError::Busy);
                }
                combine(layer, scanned)
            }
        }
    }
}

/// Tika's text and the OCR's: what there is, or (neither gave any) the
/// error worth retrying.
fn combine(layer: Result<String, ExtractError>, scanned: Result<String, ExtractError>) -> Result<String, ExtractError> {
    match (layer, scanned) {
        (Ok(a), Ok(b)) => Ok([a.trim(), b.trim()].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join("\n\n")),
        (Ok(a), Err(e)) | (Err(e), Ok(a)) => {
            if a.trim().is_empty() && e.retryable() { Err(e) } else { Ok(a) }
        }
        (Err(a), Err(b)) => Err(if a.retryable() { a } else { b }),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::search::tika::tests::{FakeTika, fake_tika};

    /// Tika alone.
    pub(crate) fn tika_only(t: Tika) -> Extractor {
        Extractor::new(Some(Arc::new(t)), None)
    }

    /// A built-in OCR whose worker echoes "ocr: <input>".
    pub(crate) fn fake_ocr() -> Arc<Ocr> {
        let config: AppConfig = figment::Figment::new().merge(("ocr_min_image_bytes", 1)).extract().unwrap();
        Arc::new(Ocr::new("/bin/sh".into(), vec!["-c".into(), "printf 'ocr: '; cat".into(), "sh".into()], "/x".into(), "swe".into(), &config))
    }

    #[tokio::test]
    async fn who_reads_what() {
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let tika = Arc::new(crate::search::tika::tests::tika(&url).with_ocr(false, 1, 0));
        let both = Extractor::new(Some(tika.clone()), Some(fake_ocr()));
        // Images: the built-in OCR.
        assert_eq!(both.extract(b"scan", "image/jpeg", 1000).await.unwrap(), "ocr: scan");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        // PDFs: Tika's text layer (OCR skipped there), then the scanned pages.
        assert_eq!(both.extract(b"doc", "application/pdf", 1000).await.unwrap(), "extracted: doc\n\nocr: doc");
        // Office files: Tika.
        assert_eq!(both.extract(b"docx", "application/vnd.oasis.opendocument.text", 1000).await.unwrap(), "extracted: docx");
        assert!(both.ocr_on());
        // The built-in OCR alone: images and PDFs, nothing else.
        let ocr = Extractor::new(None, Some(fake_ocr()));
        assert_eq!(ocr.extract(b"doc", "application/pdf", 1000).await.unwrap(), "ocr: doc");
        assert!(!ocr.allows("application/msword", 10) && ocr.allows("image/tiff", 10));
        assert!(matches!(ocr.extract(b"x", "application/msword", 100).await, Err(ExtractError::Unreadable(_))));
        assert!(!ocr.paused());
    }

    #[tokio::test]
    async fn keys() {
        let (url, _) = fake_tika(FakeTika::Echo).await;
        let tika = Arc::new(crate::search::tika::tests::tika(&url));
        let plain = Extractor::new(Some(tika.clone()), None);
        assert_eq!(plain.extractor_key(), tika.extractor_key(), "Tika alone: the key as before");
        let both = Extractor::new(Some(tika.clone()), Some(fake_ocr()));
        assert_ne!(both.extractor_key(), plain.extractor_key(), "the built-in OCR coming reads attachments again");
        assert_eq!(both.legacy_extractor_key(), tika.legacy_extractor_key());
        assert_ne!(Extractor::new(None, Some(fake_ocr())).extractor_key(), Extractor::new(None, Some(fake_ocr())).legacy_extractor_key());
    }

    #[test]
    fn combined_results() {
        let ok = |s: &str| Ok::<_, ExtractError>(s.to_string());
        assert_eq!(combine(ok("a"), ok("")), ok("a"));
        assert_eq!(combine(ok(""), Err(ExtractError::Timeout)), Err(ExtractError::Timeout), "nothing yet: try again");
        assert_eq!(combine(ok("layer"), Err(ExtractError::Timeout)), ok("layer"));
        assert_eq!(combine(Err(ExtractError::Unreadable("x".into())), ok("scan")), ok("scan"));
        assert_eq!(combine(Err(ExtractError::Unreadable("x".into())), Err(ExtractError::Timeout)), Err(ExtractError::Timeout));
    }
}
