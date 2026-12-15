//! Where attachment text comes from: Rave's own readers
//! (`search::builtin`), the built-in OCR (`crate::ocr`) and, optionally, a
//! Tika server (`TIKA_URL`). What each reads:
//!
//! - PDF, OOXML (docx, xlsx, pptx), OpenDocument, RTF, the legacy binary
//!   Office files (best effort), plain text, CSV, HTML and attached
//!   messages: Rave itself. When that fails on a file (damaged, a variant
//!   it does not know) and Tika takes the type, Tika reads it instead.
//! - PDFs: Rave reads the text layer, the built-in OCR the pages that have
//!   none (scans). Without the built-in OCR but with `TIKA_OCR`, Tika reads
//!   the whole PDF (text layer and scans), as before.
//! - Images (JPEG, PNG, WebP, TIFF): the built-in OCR when it is on;
//!   otherwise Tika with `TIKA_OCR`.
//! - Everything else on `TIKA_CONTENT_TYPES` (Excel 95, xlsb, ...): Tika.
//!
//! `TIKA_OCR` thus only counts when the built-in OCR is off (a build without
//! it, `OCR_ENABLED=false` or no language data).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::config::AppConfig;
use crate::ocr::{Ocr, OcrError};
use crate::search::builtin::{Builtin, BuiltinError};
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

impl From<BuiltinError> for ExtractError {
    fn from(e: BuiltinError) -> Self {
        match e {
            BuiltinError::Unreadable(e) => ExtractError::Unreadable(e),
            BuiltinError::Timeout => ExtractError::Timeout,
            BuiltinError::OutOfTime => ExtractError::OutOfTime,
            BuiltinError::Busy => ExtractError::Busy,
            BuiltinError::Failed(e) => ExtractError::Failed(e),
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
    /// Rave's own readers; always there outside tests.
    pub builtin: Option<Arc<Builtin>>,
    pub tika: Option<Arc<Tika>>,
    pub ocr: Option<Arc<Ocr>>,
}

static GLOBAL: OnceLock<Arc<Extractor>> = OnceLock::new();

/// The longest the backfill waits for one attachment: well inside a sync
/// cycle (`SYNC_CYCLE_TIMEOUT_SECS`, 120 s), which would otherwise be cut
/// off before the attachment is recorded as failed, and so be tried again
/// at once, every cycle.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(90);

/// Set up Rave's own readers, the built-in OCR and Tika from the config.
pub fn init(config: &AppConfig) {
    let ocr = crate::ocr::init(config);
    if ocr.is_some() && config.tika_ocr && config.tika_url.as_deref().is_some_and(|u| !u.trim().is_empty()) {
        tracing::info!("TIKA_OCR is not used: the built-in OCR reads images and scanned PDF pages; Rave reads text layers itself");
    }
    tika::init(config, ocr.is_some());
    let builtin = Builtin::from_config(config);
    tracing::info!(max_bytes = builtin.max_bytes, timeout_secs = builtin.timeout.as_secs(), tika = tika::global().is_some(), "Attachment text read by Rave (PDF, Office, OpenDocument, RTF, text)");
    let extractor = Extractor::new(Some(Arc::new(builtin)), tika::global().cloned(), ocr);
    let _ = GLOBAL.set(Arc::new(extractor));
}

/// The configured extractor, when attachment text is read at all.
pub fn global() -> Option<&'static Arc<Extractor>> {
    GLOBAL.get()
}

fn is_pdf(content_type: &str) -> bool {
    crate::search::builtin::kind_of(content_type) == Some(crate::search::builtin::Kind::Pdf)
}

impl Extractor {
    pub fn new(builtin: Option<Arc<Builtin>>, tika: Option<Arc<Tika>>, ocr: Option<Arc<Ocr>>) -> Self {
        Self { builtin, tika, ocr }
    }

    /// Rave's own readers take the file. Not a PDF that Tika reads whole
    /// because it runs the OCR (`TIKA_OCR`, no built-in OCR): its text layer
    /// and its scans come from one place, as before.
    fn builtin_reads(&self, content_type: &str, size: u64) -> Option<&Builtin> {
        let b = self.builtin.as_deref().filter(|b| b.allows(content_type, size))?;
        if is_pdf(content_type) && self.ocr.is_none() && self.tika.as_ref().is_some_and(|t| t.ocr && t.allows(content_type, size)) {
            return None;
        }
        Some(b)
    }

    /// Tika reads the file first: a type Rave does not read itself.
    fn tika_reads(&self, content_type: &str, size: u64) -> Option<&Tika> {
        if self.builtin_reads(content_type, size).is_some() {
            return None;
        }
        let t = self.tika.as_deref().filter(|t| t.allows(content_type, size))?;
        // Images are the built-in OCR's when it reads them.
        if is_image(content_type) && self.ocr_reads(content_type, size).is_some() {
            return None;
        }
        Some(t)
    }

    /// Tika as the second try after Rave's reader failed on the file.
    fn tika_fallback(&self, content_type: &str, size: u64) -> Option<&Tika> {
        self.tika.as_deref().filter(|t| t.allows(content_type, size) && !t.paused())
    }

    fn ocr_reads(&self, content_type: &str, size: u64) -> Option<&Ocr> {
        self.ocr.as_deref().filter(|o| o.allows(content_type, size))
    }

    /// Whether an attachment of this (effective) type and size is read.
    pub fn allows(&self, content_type: &str, size: u64) -> bool {
        self.builtin_reads(content_type, size).is_some() || self.tika_reads(content_type, size).is_some() || self.ocr_reads(content_type, size).is_some()
    }

    /// Only Tika reads this attachment (see `tika_paused`).
    pub fn needs_tika(&self, content_type: &str, size: u64) -> bool {
        self.tika_reads(content_type, size).is_some()
    }

    /// Tika was found down a moment ago: what only Tika reads waits.
    pub fn tika_paused(&self) -> bool {
        self.tika.as_ref().is_some_and(|t| t.paused())
    }

    /// Nothing can be read for now: Tika is down and it is the only reader
    /// besides the OCR (a test setup; Rave's own readers are always there).
    pub fn paused(&self) -> bool {
        self.builtin.is_none() && self.tika_paused()
    }

    /// How long one attachment may take: Rave's reader and then Tika (a
    /// file Rave fails on goes to Tika), and the OCR's time (a PDF goes to
    /// the OCR too), within `MAX_TIMEOUT`.
    pub fn timeout(&self) -> Duration {
        let builtin = self.builtin.as_ref().map_or(Duration::ZERO, |b| b.timeout);
        let tika = self.tika.as_ref().map_or(Duration::ZERO, |t| t.timeout);
        let ocr = self.ocr.as_ref().map_or(Duration::ZERO, |o| o.timeout);
        (builtin + tika + ocr).min(MAX_TIMEOUT)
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
        let mut key = self.tika.as_ref().map_or_else(|| "tika=off".to_string(), |t| t.extractor_key());
        if let Some(b) = &self.builtin {
            key = format!("{key};{}", b.key());
        }
        if let Some(o) = &self.ocr {
            key = format!("{key};{}", o.key());
        }
        key
    }

    /// The key of a Rave from before OCR support (see `Tika::legacy_extractor_key`).
    pub fn legacy_extractor_key(&self) -> String {
        self.tika.as_ref().map_or_else(|| "tika=off".to_string(), |t| t.legacy_extractor_key())
    }

    /// The text of one attachment, at most `limit` bytes of it. A PDF gives
    /// its text layer followed by the OCR's text of its scanned pages. With
    /// a deadline of `timeout()` from now, as `extract_by`: a reader still
    /// at it then gives `OutOfTime`, a reader slot not free by then `Busy`.
    // The chat index's (feature `matrix`); mail goes through `extract_by`.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub async fn extract(&self, data: &[u8], content_type: &str, limit: usize) -> Result<String, ExtractError> {
        self.extract_by(data, content_type, limit, Some(std::time::Instant::now() + self.timeout())).await
    }

    /// Tika's text of one file, `OutOfTime` once the deadline passes.
    async fn read_tika(&self, t: &Tika, data: &[u8], content_type: &str, limit: usize, deadline: Option<std::time::Instant>) -> Result<String, ExtractError> {
        match deadline {
            None => t.extract(data, content_type, limit).await.map_err(ExtractError::from),
            Some(at) => tokio::time::timeout_at(at.into(), t.extract(data, content_type, limit))
                .await
                .map_err(|_| ExtractError::OutOfTime)?
                .map_err(ExtractError::from),
        }
    }

    /// The text (layer) of a file: Rave's reader, then Tika when that
    /// failed on the file and Tika takes the type; or Tika alone.
    async fn read_text(&self, data: &[u8], content_type: &str, limit: usize, deadline: Option<std::time::Instant>) -> Option<Result<String, ExtractError>> {
        let size = data.len() as u64;
        if let Some(b) = self.builtin_reads(content_type, size) {
            let read = b.extract(data, content_type, limit, deadline).await.map_err(ExtractError::from);
            return Some(match read {
                Err(e @ (ExtractError::Unreadable(_) | ExtractError::Timeout | ExtractError::Failed(_))) => match self.tika_fallback(content_type, size) {
                    Some(t) => {
                        tracing::debug!(content_type, error = %e, "Rave could not read the attachment; trying Tika");
                        match self.read_tika(t, data, content_type, limit, deadline).await {
                            // Tika going down then is no reason to wait: the
                            // file was read as far as Rave can.
                            Err(ExtractError::Down(_)) => Err(e),
                            other => other,
                        }
                    }
                    None => Err(e),
                },
                other => other,
            });
        }
        let t = self.tika_reads(content_type, size)?;
        Some(self.read_tika(t, data, content_type, limit, deadline).await)
    }

    /// `extract` with a deadline: Rave's reader or Tika still reading then
    /// gives `OutOfTime`, and the OCR (or Rave's reader) waits for a free
    /// worker only until then (`Busy`). Once the OCR's worker runs it has
    /// its own `OCR_TIMEOUT_SECS`, whatever the deadline: time spent queued
    /// behind other files never counts against this one.
    pub async fn extract_by(&self, data: &[u8], content_type: &str, limit: usize, deadline: Option<std::time::Instant>) -> Result<String, ExtractError> {
        let size = data.len() as u64;
        let ocr = self.ocr_reads(content_type, size);
        // Images go to the OCR alone; a PDF Tika reads whole (TIKA_OCR) too.
        let reads_text = self.builtin_reads(content_type, size).is_some() || self.tika_reads(content_type, size).is_some();
        match (reads_text, ocr) {
            (false, None) => Err(ExtractError::Unreadable(format!("type {content_type} is not read"))),
            (false, Some(o)) => Ok(o.extract_by(data, content_type, limit, deadline).await?),
            (true, None) => self.read_text(data, content_type, limit, deadline).await.unwrap_or_else(|| Err(ExtractError::Unreadable(format!("type {content_type} is not read")))),
            (true, Some(o)) => {
                let layer = match self.read_text(data, content_type, limit, deadline).await {
                    Some(Err(e @ (ExtractError::Down(_) | ExtractError::OutOfTime | ExtractError::Busy))) => return Err(e),
                    Some(other) => other,
                    None => Ok(String::new()),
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

/// The text layer and the OCR's text: what there is, or (neither gave any) the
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
        Extractor::new(None, Some(Arc::new(t)), None)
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
        let both = Extractor::new(None, Some(tika.clone()), Some(fake_ocr()));
        // Images: the built-in OCR.
        assert_eq!(both.extract(b"scan", "image/jpeg", 1000).await.unwrap(), "ocr: scan");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        // PDFs: Tika's text layer (OCR skipped there), then the scanned pages.
        assert_eq!(both.extract(b"doc", "application/pdf", 1000).await.unwrap(), "extracted: doc\n\nocr: doc");
        // Office files: Tika.
        assert_eq!(both.extract(b"docx", "application/vnd.oasis.opendocument.text", 1000).await.unwrap(), "extracted: docx");
        assert!(both.ocr_on());
        // The built-in OCR alone: images and PDFs, nothing else.
        let ocr = Extractor::new(None, None, Some(fake_ocr()));
        assert_eq!(ocr.extract(b"doc", "application/pdf", 1000).await.unwrap(), "ocr: doc");
        assert!(!ocr.allows("application/msword", 10) && ocr.allows("image/tiff", 10));
        assert!(matches!(ocr.extract(b"x", "application/msword", 100).await, Err(ExtractError::Unreadable(_))));
        assert!(!ocr.paused());
    }

    #[tokio::test]
    async fn keys() {
        let (url, _) = fake_tika(FakeTika::Echo).await;
        let tika = Arc::new(crate::search::tika::tests::tika(&url));
        let plain = Extractor::new(None, Some(tika.clone()), None);
        assert_eq!(plain.extractor_key(), tika.extractor_key(), "Tika alone: the key as before");
        let both = Extractor::new(None, Some(tika.clone()), Some(fake_ocr()));
        assert_ne!(both.extractor_key(), plain.extractor_key(), "the built-in OCR coming reads attachments again");
        assert_eq!(both.legacy_extractor_key(), tika.legacy_extractor_key());
        assert_ne!(Extractor::new(None, None, Some(fake_ocr())).extractor_key(), Extractor::new(None, None, Some(fake_ocr())).legacy_extractor_key());
    }

    /// Rave's own readers, PDFs read by the real worker (the server binary)
    /// when there is one; for tests that read no PDFs.
    pub(crate) fn builtin() -> Arc<Builtin> {
        Arc::new(Builtin::new(1 << 20, Duration::from_secs(5)).with_pdf_worker(crate::search::builtin::tests::pdf_worker(1024 << 20)))
    }

    /// Rave's own readers, for tests that need PDF text: without the server
    /// binary as the worker they fail and say why, rather than find no text.
    pub(crate) fn builtin_reading_pdfs() -> Arc<Builtin> {
        Arc::new(Builtin::new(1 << 20, Duration::from_secs(5)).with_pdf_worker(Some(crate::search::builtin::tests::require_pdf_worker(1024 << 20))))
    }

    const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    const XLSB: &str = "application/vnd.ms-excel.sheet.binary.macroenabled.12";

    fn docx(text: &str) -> Vec<u8> {
        crate::search::builtin::tests::docx_with(&format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>"))
    }

    #[tokio::test]
    async fn rave_reads_first_and_tika_the_rest() {
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let x = Extractor::new(Some(builtin()), Some(Arc::new(crate::search::tika::tests::tika(&url))), None);
        let count = || hits.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(x.extract(&docx("from Rave"), DOCX, 1000).await.unwrap(), "from Rave");
        assert_eq!(count(), 0, "Tika not asked");
        // A file Rave cannot read: Tika's turn.
        assert_eq!(x.extract(b"broken", DOCX, 1000).await.unwrap(), "extracted: broken");
        assert_eq!(count(), 1);
        // A type only Tika reads.
        assert!(x.needs_tika(XLSB, 10) && !x.needs_tika(DOCX, 10));
        assert_eq!(x.extract(b"xlsb", XLSB, 1000).await.unwrap(), "extracted: xlsb");
        // Without Tika the covered types are still read, the rest not.
        let alone = Extractor::new(Some(builtin()), None, None);
        assert!(alone.allows(DOCX, 10) && alone.allows("application/pdf", 10) && alone.allows("message/rfc822", 10));
        assert!(!alone.allows(XLSB, 10) && !alone.allows("image/jpeg", 100_000));
        assert_eq!(alone.extract(&docx("alone"), DOCX, 1000).await.unwrap(), "alone");
        assert!(matches!(alone.extract(b"broken", DOCX, 1000).await, Err(ExtractError::Unreadable(_))));
        assert!(!alone.paused() && !alone.tika_paused());
    }

    #[tokio::test]
    async fn tika_down_only_holds_up_what_only_tika_reads() {
        let t = Arc::new(crate::search::tika::tests::tika(&crate::search::tika::tests::dead_url().await));
        let x = Extractor::new(Some(builtin()), Some(t), None);
        assert!(matches!(x.extract(b"xlsb", XLSB, 1000).await, Err(ExtractError::Down(_))));
        assert!(x.tika_paused() && !x.paused(), "Rave's readers go on");
        assert_eq!(x.extract(&docx("still read"), DOCX, 1000).await.unwrap(), "still read");
        // No fallback to a Tika that is down: the file is unreadable, not waiting.
        assert!(matches!(x.extract(b"broken", DOCX, 1000).await, Err(ExtractError::Unreadable(_))));
    }

    #[tokio::test]
    async fn pdfs_text_layer_and_scans() {
        let pdf = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/extract/standard-font.pdf")).unwrap();
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        // Tika runs the OCR (no built-in OCR): the PDF goes to Tika whole.
        let tika_ocr = Arc::new(crate::search::tika::tests::tika(&url).with_ocr(true, 1, 0));
        let x = Extractor::new(Some(builtin_reading_pdfs()), Some(tika_ocr), None);
        assert!(x.extract(&pdf, "application/pdf", 10_000).await.unwrap().starts_with("extracted (ocr): %PDF"));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        // The built-in OCR: Rave reads the text layer, the OCR the scans.
        let plain = Arc::new(crate::search::tika::tests::tika(&url));
        let x = Extractor::new(Some(builtin_reading_pdfs()), Some(plain), Some(fake_ocr()));
        let text = x.extract(&pdf, "application/pdf", 10_000).await.unwrap();
        assert!(text.starts_with("Invoice number 4711 for Example") && text.contains("\n\nocr: %PDF"), "{text}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "Tika not asked");
        // Rave alone, no OCR: the text layer.
        let alone = Extractor::new(Some(builtin_reading_pdfs()), None, None);
        assert!(alone.extract(&pdf, "application/pdf", 10_000).await.unwrap().starts_with("Invoice number"));
    }

    #[test]
    fn rave_readers_in_the_key() {
        let without = Extractor::new(None, None, Some(fake_ocr()));
        let with = Extractor::new(Some(builtin()), None, Some(fake_ocr()));
        assert_ne!(with.extractor_key(), without.extractor_key(), "attachments that gave no text are read again");
        assert_ne!(with.extractor_key(), with.legacy_extractor_key());
        // The OCR's part stays last, so an upgrade that only adds HEIC
        // (`ocr::HEIC_KEY`) is still seen as one.
        assert!(with.extractor_key().ends_with(&fake_ocr().key()));
        let heic_known = with.extractor_key().strip_suffix(crate::ocr::HEIC_KEY).map(str::to_string);
        if let Some(known) = heic_known {
            assert!(crate::ocr::adds_only_heic(&known, &with.extractor_key()));
        }
        // The same setup again: no re-check.
        assert!(crate::ocr::drops_only_languages(&with.extractor_key(), &Extractor::new(Some(builtin()), None, Some(fake_ocr())).extractor_key()));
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
