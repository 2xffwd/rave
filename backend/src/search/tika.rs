//! Text extraction from attachments through an optional Apache Tika server
//! (`TIKA_URL`), for Rave's search index. Rave reads most documents itself
//! (`search::builtin`); Tika reads the types it does not and the files its
//! readers fail on (see `search::extract`).
//!
//! Attachments are untrusted: they are only ever sent to the configured Tika
//! URL (redirects are refused), only types on the allow-list and up to
//! `TIKA_MAX_BYTES` are sent, the reply is read up to a limit and is used as
//! plain text only.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::config::AppConfig;

/// Content types sent to Tika unless `TIKA_CONTENT_TYPES` says otherwise. A
/// trailing `*` matches a prefix.
pub const DEFAULT_TYPES: &[&str] = &[
    "application/pdf",
    // MS Office (binary formats)
    "application/msword",
    "application/vnd.ms-excel",
    "application/vnd.ms-powerpoint",
    "application/vnd.ms-word*",
    "application/vnd.ms-excel*",
    "application/vnd.ms-powerpoint*",
    // OOXML (docx, xlsx, pptx and their macro/template variants)
    "application/vnd.openxmlformats-officedocument.*",
    // OpenDocument (odt, ods, odp, ...)
    "application/vnd.oasis.opendocument.*",
    "application/rtf",
    "text/rtf",
    "text/plain",
    "text/csv",
    "text/html",
    // An attached e-mail (.eml): Tika reads its body and its attachments.
    "message/rfc822",
];

/// Image types sent to Tika when it runs OCR (`TIKA_OCR`): what scanners and
/// phone cameras produce. Not WebP: Tika 3.4 has no OCR for it (it answers
/// with no text); GIF and BMP are almost always graphics.
pub const OCR_IMAGE_TYPES: &[&str] = &["image/jpeg", "image/jpg", "image/pjpeg", "image/png", "image/tiff"];

/// Default `TIKA_MIN_IMAGE_BYTES`.
pub const DEFAULT_MIN_IMAGE_BYTES: u64 = 30 * 1024;

/// Why an attachment's text could not be extracted.
#[derive(Debug, PartialEq, Eq)]
pub enum TikaError {
    /// Tika is not reachable (connection refused, DNS, 503, a redirect):
    /// extraction pauses for everyone, the message is not to blame.
    Down(String),
    /// Tika took longer than `TIKA_TIMEOUT_SECS`.
    Timeout,
    /// Tika cannot read this file (422, 415: encrypted, corrupt, unknown):
    /// trying again will not help.
    Unreadable(u16),
    /// Tika failed on this file (500, other errors): worth another try later.
    Failed(String),
}

impl std::fmt::Display for TikaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TikaError::Down(e) => write!(f, "Tika unreachable: {e}"),
            TikaError::Timeout => write!(f, "Tika timed out"),
            TikaError::Unreadable(s) => write!(f, "Tika cannot read the file (HTTP {s})"),
            TikaError::Failed(e) => write!(f, "Tika failed: {e}"),
        }
    }
}

/// First pause after Tika was found down; doubles up to `MAX_PAUSE`.
const FIRST_PAUSE: Duration = Duration::from_secs(60);
const MAX_PAUSE: Duration = Duration::from_secs(30 * 60);

/// A Tika server and the rules for what is sent to it.
pub struct Tika {
    /// `<TIKA_URL>/tika`
    endpoint: url::Url,
    /// `<TIKA_URL>/version`, for the status page.
    version_url: url::Url,
    http: reqwest::Client,
    pub max_bytes: u64,
    pub timeout: Duration,
    allowed: Vec<String>,
    /// The types from `TIKA_CONTENT_TYPES` (or the defaults), without the
    /// images `ocr` adds.
    configured: Vec<String>,
    /// Tika runs OCR (`TIKA_OCR`): images go too, and OCR is not skipped.
    pub ocr: bool,
    /// Images smaller than this are not sent (`TIKA_MIN_IMAGE_BYTES`).
    pub min_image_bytes: u64,
    /// `TIKA_GENERATION`.
    generation: u32,
    /// Tika was found down: no extraction until then (and the next pause).
    down: Mutex<Option<(Instant, Duration)>>,
}

static GLOBAL: OnceLock<Arc<Tika>> = OnceLock::new();

/// Set up from the config (`TIKA_URL`); a bad URL is logged and leaves it off.
/// With the built-in OCR on (`builtin_ocr`), Tika runs no OCR (`TIKA_OCR` is
/// not used): see `search::extract`.
pub fn init(config: &AppConfig, builtin_ocr: bool) {
    let Some(url) = config.tika_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
        return;
    };
    let made = Tika::new(url, config.tika_max_bytes, Duration::from_secs(config.tika_timeout()), config.tika_content_types.as_deref())
        .map(|t| t.with_ocr(config.tika_ocr && !builtin_ocr, config.tika_min_image_bytes, config.tika_generation));
    match made {
        Ok(tika) => {
            tracing::info!(url = %tika.endpoint, max_bytes = tika.max_bytes, ocr = tika.ocr, timeout_secs = tika.timeout.as_secs(), "Attachment text extraction through Tika");
            let _ = GLOBAL.set(Arc::new(tika));
        }
        Err(e) => tracing::warn!(error = %e, "TIKA_URL is not usable; attachment contents are not indexed"),
    }
}

/// The configured Tika server, if any.
pub fn global() -> Option<&'static Arc<Tika>> {
    GLOBAL.get()
}

impl Tika {
    pub fn new(base: &str, max_bytes: u64, timeout: Duration, content_types: Option<&str>) -> Result<Self, String> {
        let mut base = url::Url::parse(base).map_err(|e| format!("{base}: {e}"))?;
        if !matches!(base.scheme(), "http" | "https") || base.host_str().is_none() {
            return Err(format!("{base}: not an http(s) URL"));
        }
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        let endpoint = base.join("tika").map_err(|e| e.to_string())?;
        let version_url = base.join("version").map_err(|e| e.to_string())?;
        let http = reqwest::Client::builder()
            // Only the configured server ever gets an attachment.
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(timeout)
            .build()
            .map_err(|e| e.to_string())?;
        let configured: Vec<String> = match content_types {
            Some(list) if !list.trim().is_empty() => {
                list.split(',').map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).collect()
            }
            _ => DEFAULT_TYPES.iter().map(|t| t.to_string()).collect(),
        };
        Ok(Self {
            endpoint,
            version_url,
            http,
            max_bytes,
            timeout,
            allowed: configured.clone(),
            configured,
            ocr: false,
            min_image_bytes: DEFAULT_MIN_IMAGE_BYTES,
            generation: 0,
            down: Mutex::new(None),
        })
    }

    /// OCR on the Tika server (`TIKA_OCR`): images are sent as well (from
    /// `min_image_bytes` up), and Tika is not asked to skip OCR.
    pub fn with_ocr(mut self, ocr: bool, min_image_bytes: u64, generation: u32) -> Self {
        self.ocr = ocr;
        self.min_image_bytes = min_image_bytes;
        self.generation = generation;
        self.allowed = self.configured.clone();
        if ocr {
            for t in OCR_IMAGE_TYPES {
                if !self.allows_type(t) {
                    self.allowed.push(t.to_string());
                }
            }
        }
        self
    }

    /// What decides which attachments give text: when it changes, attachments
    /// that gave none (or were not sent) are worth reading again (see
    /// `db::attachment_index::start_recheck`).
    pub fn extractor_key(&self) -> String {
        Self::key(self.ocr, &self.configured, self.max_bytes, self.min_image_bytes, self.generation)
    }

    /// The key a Rave from before OCR support had with this configuration
    /// (no OCR, generation 0): an install that never recorded a key counts as
    /// having read everything with that.
    pub fn legacy_extractor_key(&self) -> String {
        Self::key(false, &self.configured, self.max_bytes, self.min_image_bytes, 0)
    }

    fn key(ocr: bool, configured: &[String], max_bytes: u64, min_image_bytes: u64, generation: u32) -> String {
        let mut types = configured.to_vec();
        types.sort();
        types.dedup();
        // Without images on the list the floor changes nothing.
        let images = ocr || types.iter().any(|t| t.starts_with("image/"));
        let floor = if images { min_image_bytes } else { 0 };
        format!("ocr={};max={max_bytes};min_image={floor};gen={generation};types={}", u8::from(ocr), types.join(","))
    }

    /// Whether an attachment of this (effective) type and size goes to Tika.
    /// Images below `min_image_bytes` stay here (logos, signatures).
    pub fn allows(&self, content_type: &str, size: u64) -> bool {
        size > 0
            && size <= self.max_bytes
            && !(is_image(content_type) && size < self.min_image_bytes)
            && self.allows_type(content_type)
    }

    pub fn allows_type(&self, content_type: &str) -> bool {
        let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        !ct.is_empty()
            && self.allowed.iter().any(|a| match a.strip_suffix('*') {
                Some(prefix) => ct.starts_with(prefix),
                None => *a == ct,
            })
    }

    /// Extraction is paused because Tika was found down a moment ago.
    pub fn paused(&self) -> bool {
        matches!(*self.down.lock().unwrap_or_else(|e| e.into_inner()), Some((until, _)) if until > Instant::now())
    }

    fn mark_down(&self, why: &str) {
        let mut down = self.down.lock().unwrap_or_else(|e| e.into_inner());
        let pause = match *down {
            Some((_, last)) => (last * 2).min(MAX_PAUSE),
            None => FIRST_PAUSE,
        };
        tracing::warn!(error = %why, pause_secs = pause.as_secs(), "Tika unreachable; attachment indexing paused");
        *down = Some((Instant::now() + pause, pause));
    }

    fn mark_up(&self) {
        let mut down = self.down.lock().unwrap_or_else(|e| e.into_inner());
        if down.take().is_some() {
            tracing::info!("Tika reachable again; attachment indexing resumes");
        }
    }

    /// Whether Tika answers (`GET /version`), for the status page.
    pub async fn reachable(&self) -> bool {
        let ok = matches!(
            self.http.get(self.version_url.clone()).timeout(Duration::from_secs(3)).send().await,
            Ok(r) if r.status().is_success()
        );
        if ok {
            self.mark_up();
        }
        ok
    }

    /// The text of one attachment (`PUT /tika`, `Accept: text/plain`), at most
    /// `limit` bytes of it (cut at a character boundary).
    pub async fn extract(&self, data: &[u8], content_type: &str, limit: usize) -> Result<String, TikaError> {
        let ct = content_type.split(';').next().unwrap_or("").trim();
        let ct = if ct.is_empty() { "application/octet-stream" } else { ct };
        let mut request = self
            .http
            .put(self.endpoint.clone())
            .header(reqwest::header::ACCEPT, "text/plain; charset=UTF-8")
            .header(reqwest::header::CONTENT_TYPE, ct);
        if !self.ocr {
            // Without TIKA_OCR, text layers only: OCR (when the server has
            // it) is slow and was not asked for.
            request = request.header("X-Tika-OCRskipOcr", "true");
        }
        let sent = request.body(data.to_vec()).send().await;
        let mut response = match sent {
            Ok(r) => r,
            Err(e) if e.is_timeout() => return Err(TikaError::Timeout),
            Err(e) => {
                let why = e.to_string();
                self.mark_down(&why);
                return Err(TikaError::Down(why));
            }
        };
        let status = response.status();
        if status.is_redirection() || status == reqwest::StatusCode::SERVICE_UNAVAILABLE || status == reqwest::StatusCode::BAD_GATEWAY {
            let why = format!("HTTP {status}");
            self.mark_down(&why);
            return Err(TikaError::Down(why));
        }
        self.mark_up();
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(String::new());
        }
        if status == reqwest::StatusCode::UNPROCESSABLE_ENTITY || status == reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE {
            return Err(TikaError::Unreadable(status.as_u16()));
        }
        if !status.is_success() {
            return Err(TikaError::Failed(format!("HTTP {status}")));
        }
        let mut body: Vec<u8> = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    let room = (limit + 4).saturating_sub(body.len());
                    body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                    if body.len() > limit {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) if e.is_timeout() => return Err(TikaError::Timeout),
                Err(e) => return Err(TikaError::Failed(e.to_string())),
            }
        }
        // Some extractors leave character references (`&#32;`) in the text.
        Ok(truncate_text(&crate::snippet::decode_entities(&String::from_utf8_lossy(&body)), limit))
    }
}

/// `text` cut to at most `limit` bytes, at a character boundary, with runs
/// of blank lines and spaces (Tika's layout) squeezed.
pub fn truncate_text(text: &str, limit: usize) -> String {
    let mut out = String::with_capacity(text.len().min(limit));
    let mut blank = false;
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank = true;
            continue;
        }
        let sep = if out.is_empty() { "" } else if blank { "\n\n" } else { "\n" };
        blank = false;
        if out.len() + sep.len() + line.len() > limit {
            let room = limit.saturating_sub(out.len() + sep.len());
            let mut cut = room.min(line.len());
            while cut > 0 && !line.is_char_boundary(cut) {
                cut -= 1;
            }
            if cut > 0 {
                out.push_str(sep);
                out.push_str(&line[..cut]);
            }
            break;
        }
        out.push_str(sep);
        out.push_str(&line);
    }
    out
}

/// An `image/...` type.
pub fn is_image(content_type: &str) -> bool {
    content_type.trim_start().get(..6).is_some_and(|p| p.eq_ignore_ascii_case("image/"))
}

/// The type to treat an attachment as: its declared type, or for the
/// `application/octet-stream` many mail programs send, the type its file name
/// suggests.
pub fn effective_type(content_type: &str, filename: Option<&str>) -> String {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !ct.is_empty() && ct != "application/octet-stream" && ct != "application/x-download" && ct != "application/force-download" {
        return ct;
    }
    let ext = filename
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let guessed = match ext.as_str() {
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "odg" => "application/vnd.oasis.opendocument.graphics",
        "docm" => "application/vnd.ms-word.document.macroenabled.12",
        "dotx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "xlsm" => "application/vnd.ms-excel.sheet.macroenabled.12",
        "xltx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
        "xlsb" => "application/vnd.ms-excel.sheet.binary.macroenabled.12",
        "pptm" => "application/vnd.ms-powerpoint.presentation.macroenabled.12",
        "ppsx" => "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
        "potx" => "application/vnd.openxmlformats-officedocument.presentationml.template",
        "tsv" => "text/tab-separated-values",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "rtf" => "application/rtf",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "htm" | "html" => "text/html",
        "eml" => "message/rfc822",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "heif" | "hif" => "image/heif",
        "jp2" | "jpf" | "jpx" => "image/jp2",
        "j2k" | "j2c" | "jpc" => "image/j2c",
        _ => return if ct.is_empty() { "application/octet-stream".to_string() } else { ct },
    };
    guessed.to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What the fake Tika server does with a request.
    #[derive(Clone, Copy, Debug)]
    pub(crate) enum FakeTika {
        /// 200 with "extracted: <the body>" (the body must be UTF-8).
        Echo,
        Status(u16),
        /// Answers after this long.
        Slow(Duration),
    }

    /// A fake Tika on a local port; returns its base URL and a counter of the
    /// `PUT /tika` requests it got.
    pub(crate) async fn fake_tika(mode: FakeTika) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use axum::routing::{get, put};
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        let app = axum::Router::new()
            .route("/version", get(|| async { "Apache Tika 3.0.0" }))
            .route(
                "/tika",
                put(move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                    let counter = counter.clone();
                    async move {
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        assert_eq!(headers.get("accept").and_then(|v| v.to_str().ok()), Some("text/plain; charset=UTF-8"));
                        // Without the skip header Tika would OCR: say so.
                        let ocr = if headers.contains_key("x-tika-ocrskipocr") { "" } else { " (ocr)" };
                        match mode {
                            FakeTika::Echo => (axum::http::StatusCode::OK, format!("extracted{ocr}: {}", String::from_utf8_lossy(&body))),
                            FakeTika::Status(s) => (axum::http::StatusCode::from_u16(s).unwrap(), String::new()),
                            FakeTika::Slow(d) => {
                                tokio::time::sleep(d).await;
                                (axum::http::StatusCode::OK, "late".to_string())
                            }
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), hits)
    }

    /// A URL where nothing listens.
    pub(crate) async fn dead_url() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}")
    }

    pub(crate) fn tika(url: &str) -> Tika {
        Tika::new(url, 1024 * 1024, Duration::from_secs(2), None).unwrap()
    }

    #[tokio::test]
    async fn extracts_text() {
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let t = tika(&url);
        assert_eq!(t.extract(b"hello   world", "application/pdf", 1000).await.unwrap(), "extracted: hello world");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(t.reachable().await);
        // The reply is cut at the limit.
        let long = "x".repeat(5000);
        assert_eq!(t.extract(long.as_bytes(), "text/plain", 100).await.unwrap().len(), 100);
    }

    #[tokio::test]
    async fn character_references_are_decoded() {
        let (url, _) = fake_tika(FakeTika::Echo).await;
        let t = tika(&url);
        let got = t.extract("F&#246;rs&#xE4;kringsbrev&#32;2026 &amp; villkor&nbsp;&#32;&#32;s.&#160;3".as_bytes(), "application/pdf", 1000).await.unwrap();
        assert_eq!(got, "extracted: Försäkringsbrev 2026 & villkor s. 3");
    }

    #[tokio::test]
    async fn unreadable_and_failed_files() {
        let (url, _) = fake_tika(FakeTika::Status(422)).await;
        assert_eq!(tika(&url).extract(b"x", "application/pdf", 10).await, Err(TikaError::Unreadable(422)));
        let (url, _) = fake_tika(FakeTika::Status(500)).await;
        let t = tika(&url);
        assert!(matches!(t.extract(b"x", "application/pdf", 10).await, Err(TikaError::Failed(_))));
        assert!(!t.paused(), "a file Tika fails on does not pause extraction");
    }

    #[tokio::test]
    async fn timeout() {
        let (url, _) = fake_tika(FakeTika::Slow(Duration::from_secs(5))).await;
        let t = Tika::new(&url, 1024, Duration::from_millis(300), None).unwrap();
        assert_eq!(t.extract(b"x", "application/pdf", 10).await, Err(TikaError::Timeout));
        assert!(!t.paused());
    }

    #[tokio::test]
    async fn down_pauses_extraction() {
        let t = tika(&dead_url().await);
        assert!(matches!(t.extract(b"x", "application/pdf", 10).await, Err(TikaError::Down(_))));
        assert!(t.paused());
        assert!(!t.reachable().await);
        let (url, _) = fake_tika(FakeTika::Status(503)).await;
        let t = tika(&url);
        assert!(matches!(t.extract(b"x", "application/pdf", 10).await, Err(TikaError::Down(_))));
        assert!(t.paused());
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let (url, hits) = fake_tika(FakeTika::Status(307)).await;
        let t = tika(&url);
        assert!(matches!(t.extract(b"x", "application/pdf", 10).await, Err(TikaError::Down(_))));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn allow_list_and_size() {
        let t = Tika::new("http://tika:9998", 100, Duration::from_secs(1), None).unwrap();
        assert_eq!(t.endpoint.as_str(), "http://tika:9998/tika");
        for ct in ["application/pdf", "APPLICATION/PDF; name=x.pdf", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "application/vnd.oasis.opendocument.text", "text/csv", "message/rfc822"] {
            assert!(t.allows(ct, 50), "{ct}");
        }
        for ct in ["image/png", "application/zip", "video/mp4", "application/octet-stream", ""] {
            assert!(!t.allows(ct, 50), "{ct}");
        }
        assert!(!t.allows("application/pdf", 101), "over TIKA_MAX_BYTES");
        assert!(!t.allows("application/pdf", 0));
        let custom = Tika::new("http://tika:9998/sub", 100, Duration::from_secs(1), Some("application/pdf, image/*")).unwrap();
        assert_eq!(custom.endpoint.as_str(), "http://tika:9998/sub/tika");
        assert!(!custom.allows("text/plain", 5));
        assert!(!custom.allows("image/jpeg", 5), "below TIKA_MIN_IMAGE_BYTES");
        assert!(custom.with_ocr(false, 5, 0).allows("image/jpeg", 5));
        assert!(Tika::new("file:///etc/passwd", 1, Duration::from_secs(1), None).is_err());
    }

    #[tokio::test]
    async fn ocr_lets_tika_run_it() {
        let (url, _) = fake_tika(FakeTika::Echo).await;
        assert_eq!(tika(&url).extract(b"scan", "application/pdf", 100).await.unwrap(), "extracted: scan", "OCR skipped");
        let ocr = tika(&url).with_ocr(true, 10, 0);
        assert_eq!(ocr.extract(b"scan", "application/pdf", 100).await.unwrap(), "extracted (ocr): scan");
    }

    #[test]
    fn images_only_with_ocr_and_above_the_floor() {
        let plain = Tika::new("http://tika:9998", 1_000_000, Duration::from_secs(1), None).unwrap();
        for ct in ["image/jpeg", "image/png", "image/tiff"] {
            assert!(!plain.allows(ct, 100_000), "{ct} without OCR");
        }
        let ocr = Tika::new("http://tika:9998", 1_000_000, Duration::from_secs(1), None).unwrap().with_ocr(true, 30 * 1024, 0);
        for ct in ["image/jpeg", "IMAGE/PNG; name=scan.png", "image/tiff", "image/jpg"] {
            assert!(ocr.allows(ct, 30 * 1024), "{ct}");
            assert!(!ocr.allows(ct, 30 * 1024 - 1), "{ct} below TIKA_MIN_IMAGE_BYTES");
        }
        assert!(!ocr.allows("image/gif", 100_000));
        assert!(!ocr.allows("image/webp", 100_000), "Tika has no OCR for WebP");
        assert!(!ocr.allows("image/jpeg", 1_000_001), "over TIKA_MAX_BYTES");
        // Documents have no floor.
        assert!(ocr.allows("application/pdf", 10));
        // Images on TIKA_CONTENT_TYPES keep the floor; OCR does not add them twice.
        let listed = Tika::new("http://tika:9998", 1_000_000, Duration::from_secs(1), Some("application/pdf,image/*")).unwrap().with_ocr(true, 1000, 0);
        assert!(listed.allows("image/gif", 1000) && !listed.allows("image/gif", 999));
        assert_eq!(listed.allowed, ["application/pdf", "image/*"]);
        // Switching OCR off again drops the images.
        let off = ocr.with_ocr(false, 30 * 1024, 0);
        assert!(!off.allows("image/jpeg", 100_000));
    }

    #[test]
    fn extractor_key_follows_what_gives_text() {
        let base = || Tika::new("http://tika:9998", 1000, Duration::from_secs(1), None).unwrap();
        let plain = base();
        assert_eq!(plain.extractor_key(), plain.legacy_extractor_key(), "nothing changed since before OCR support");
        assert_eq!(plain.extractor_key(), base().with_ocr(false, 5, 0).extractor_key(), "the image floor does not matter without images");
        let ocr = base().with_ocr(true, DEFAULT_MIN_IMAGE_BYTES, 0);
        assert_ne!(ocr.extractor_key(), ocr.legacy_extractor_key());
        assert_ne!(ocr.extractor_key(), base().with_ocr(true, 1, 0).extractor_key());
        assert_ne!(plain.extractor_key(), base().with_ocr(false, DEFAULT_MIN_IMAGE_BYTES, 1).extractor_key(), "TIKA_GENERATION");
        assert_ne!(plain.extractor_key(), Tika::new("http://tika:9998", 2000, Duration::from_secs(1), None).unwrap().extractor_key());
        // The order of TIKA_CONTENT_TYPES does not matter.
        let ab = Tika::new("http://t:1", 1, Duration::from_secs(1), Some("text/plain,application/pdf")).unwrap();
        let ba = Tika::new("http://t:1", 1, Duration::from_secs(1), Some("application/pdf, text/plain")).unwrap();
        assert_eq!(ab.extractor_key(), ba.extractor_key());
    }

    #[test]
    fn effective_types() {
        assert_eq!(effective_type("application/octet-stream", Some("Offert.PDF")), "application/pdf");
        assert_eq!(effective_type("", Some("a.docx")), "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
        assert_eq!(effective_type("application/octet-stream", Some("a.zip")), "application/octet-stream");
        assert_eq!(effective_type("Application/PDF; name=x", None), "application/pdf");
        assert_eq!(effective_type("application/octet-stream", Some("Skanning.JPG")), "image/jpeg");
        assert_eq!(effective_type("", Some("scan.tif")), "image/tiff");
        assert_eq!(effective_type("application/octet-stream", Some("Plan.XLSM")), "application/vnd.ms-excel.sheet.macroenabled.12");
        assert_eq!(effective_type("application/octet-stream", Some("invite.ics")), "text/calendar");
        assert_eq!(effective_type("application/octet-stream", Some("IMG_0042.HEIC")), "image/heic");
        assert_eq!(effective_type("", Some("photo.heif")), "image/heif");
        assert_eq!(effective_type("application/octet-stream", Some("scan.JP2")), "image/jp2");
        assert_eq!(effective_type("", Some("tile.j2k")), "image/j2c");
        assert!(is_image("Image/PNG") && !is_image("application/pdf") && !is_image("img"));
        // A declared type wins over the name.
        assert_eq!(effective_type("image/png", Some("x.pdf")), "image/png");
    }

    #[test]
    fn truncation_keeps_characters_whole() {
        assert_eq!(truncate_text("åäö", 3), "å");
        assert_eq!(truncate_text("a\n\n\n  b   c\n", 100), "a\n\nb c");
    }
}
