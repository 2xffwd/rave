//! Office attachment previews: Word, Excel, PowerPoint, OpenDocument and RTF
//! files are turned into PDF by a Gotenberg server (LibreOffice,
//! `OFFICE_CONVERTER_URL`) and shown with the same pdf.js preview as PDFs.
//!
//! With `OFFICE_CLI_URL` (the converter of the `rave-office` image, see
//! deploy/office/) Word, OpenDocument text, RTF, PowerPoint and Excel files
//! ([`CLI_FORMATS`]) go to ArtCraft's `wordcraft-cli` / `deckcraft-cli` /
//! `gridcraft-cli` instead, which answer the same
//! `POST /forms/libreoffice/convert` as Gotenberg and are many times faster.
//! OpenDocument spreadsheets go to Gotenberg first and to the CLI only
//! without it ([`CLI_LAST_FORMATS`]); old Excel files (`xls`) and
//! OpenDocument presentations only to Gotenberg. When the first converter
//! fails and there is a second, the file goes to that one; the first then
//! gets at most half the time, so both fit in `OFFICE_PREVIEW_TIMEOUT_SECS`.
//! Either one alone works: without Gotenberg `xls` and `odp` are not
//! previewed ([`ConvertError::Unsupported`]). A converter that does not take
//! a format (415, or an older rave-office's 400 "only doc, docx, ...": 0.18's
//! takes no spreadsheets) is not the file's fault: the next converter gets
//! it, or the client offers the download, and that format skips the CLI for
//! [`FAILED_TTL`].
//!
//! Attachments are untrusted: only types on the allow-list (content type and
//! file name extension must agree) and up to `OFFICE_PREVIEW_MAX_MB` are sent,
//! only to the configured URL (redirects are refused), under a fixed file name
//! (`document.<ext>`) and only when the bytes start like that format (an
//! HTML file named `.doc` is not sent: LibreOffice would read it as HTML).
//! At most `OFFICE_PREVIEW_CONCURRENCY` conversions run at a time, a few more
//! wait (then the server is busy), and each user has at most
//! [`PER_USER_IN_FLIGHT`] previews in progress, counted before the
//! attachment is fetched. One user's conversions take at most
//! `OFFICE_PREVIEW_CONCURRENCY - 1` of the slots (one with the default two),
//! so a user's slow workbooks (mailed in by anyone) leave a slot for everyone
//! else; the user's next one waits its turn. When Rave gives up on a
//! conversion it closes the connection, and rave-office's converter then
//! stops it and frees its own slot. A file that failed or timed out is not tried again
//! for [`FAILED_TTL`]. The reply is read up to a limit, must be a PDF, and is
//! only ever served as `application/pdf`. Gotenberg itself runs without
//! network access (see deploy/stack/compose.office.yml).
//!
//! Converted PDFs are cached per user under `DATA_DIR/<user>/office-preview/`,
//! keyed by a hash of the attachment's bytes (so a moved message still hits),
//! up to `OFFICE_PREVIEW_CACHE_MB` per user, the least recently viewed removed
//! first, and none kept longer than [`MAX_AGE`] after it was last viewed. The
//! cache is left out of exports (it is derived data) and goes with the
//! user's directory when the user is deleted.
//!
//! `OFFICE_PREVIEW_CACHE_ONLY=true`: previews come only from that cache (PDFs
//! put there earlier, such as the public demo's pre-converted seed); a miss
//! is [`ConvertError::NotCached`] and no converter is ever contacted. The
//! cache is then only read: nothing is stored and nothing is aged out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::config::AppConfig;

/// The cache directory's name under the user's data directory.
pub const CACHE_DIR: &str = "office-preview";

/// Largest PDF accepted from the converter.
const MAX_PDF_BYTES: usize = 50 * 1024 * 1024;

/// Previews one user may have in progress at a time.
pub const PER_USER_IN_FLIGHT: usize = 2;

/// How long a file that could not be converted (or timed out) is answered
/// from memory instead of being sent again.
pub const FAILED_TTL: Duration = Duration::from_secs(10 * 60);

/// Failures remembered at most (all users); the list is cleared when full.
const MAX_FAILED: usize = 4096;

/// Cached PDFs not viewed for this long are removed.
pub const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 3600);

/// Whether `data` starts like a file of type `ext`: the OOXML and
/// OpenDocument formats are ZIP files, the old Word/Excel/PowerPoint ones OLE
/// compound files, RTF text starting `{\rtf` (some mail programs name RTF
/// `.doc`).
pub fn looks_like(ext: &str, data: &[u8]) -> bool {
    const ZIP: &[u8] = b"PK\x03\x04";
    const OLE: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    const RTF: &[u8] = b"{\\rtf";
    match ext {
        "docx" | "xlsx" | "xlsm" | "xltx" | "xltm" | "pptx" | "odt" | "ods" | "odp" => data.starts_with(ZIP),
        "doc" => data.starts_with(OLE) || data.starts_with(RTF),
        "xls" | "ppt" => data.starts_with(OLE),
        "rtf" => data.starts_with(RTF),
        _ => false,
    }
}

/// The office formats previewed: file name extension and the content types
/// that name it.
const FORMATS: &[(&str, &[&str])] = &[
    ("doc", &["application/msword"]),
    ("docx", &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"]),
    ("odt", &["application/vnd.oasis.opendocument.text"]),
    ("rtf", &["application/rtf", "text/rtf", "application/x-rtf", "text/richtext"]),
    ("xls", &["application/vnd.ms-excel"]),
    ("xlsx", &["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"]),
    // Lower case: content types are compared lower-cased.
    ("xlsm", &["application/vnd.ms-excel.sheet.macroenabled.12"]),
    ("xltx", &["application/vnd.openxmlformats-officedocument.spreadsheetml.template"]),
    ("xltm", &["application/vnd.ms-excel.template.macroenabled.12"]),
    ("ods", &["application/vnd.oasis.opendocument.spreadsheet"]),
    ("ppt", &["application/vnd.ms-powerpoint"]),
    ("pptx", &["application/vnd.openxmlformats-officedocument.presentationml.presentation"]),
    ("odp", &["application/vnd.oasis.opendocument.presentation"]),
];

/// Content types mail programs use when they do not know better; the file
/// name extension decides for those.
const GENERIC_TYPES: &[&str] = &[
    "application/octet-stream",
    "binary/octet-stream",
    "application/binary",
    "application/unknown",
    "application/x-unknown",
    "application/zip",
    "application/x-zip-compressed",
];

fn base_type(content_type: &str) -> String {
    content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
}

fn extension_of(filename: &str) -> Option<String> {
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

/// The extension LibreOffice is told the attachment has, when it is an
/// office file to preview; `None` otherwise. Content type and name must
/// agree: an office type with an office (or no) extension, or a generic type
/// with an office extension. An office type with another extension (`.exe`)
/// is refused.
pub fn office_extension(content_type: &str, filename: Option<&str>) -> Option<&'static str> {
    let ct = base_type(content_type);
    let by_type = FORMATS.iter().find(|(_, types)| types.contains(&ct.as_str())).map(|(ext, _)| *ext);
    let ext = filename.and_then(extension_of);
    let by_name = ext.as_deref().and_then(|e| FORMATS.iter().find(|(x, _)| *x == e).map(|(x, _)| *x));
    match (by_type, by_name, ext.is_some()) {
        // The name decides between related types (a .docx sent as msword).
        (Some(_), Some(name), _) => Some(name),
        (Some(t), None, false) => Some(t),
        (Some(_), None, true) => None,
        (None, Some(name), _) if GENERIC_TYPES.contains(&ct.as_str()) => Some(name),
        _ => None,
    }
}

/// Why no PDF could be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertError {
    /// All conversion slots are taken and the wait queue is full (or the
    /// wait took the whole timeout).
    Busy,
    /// The converter is not reachable (connection refused, DNS, 503, a redirect).
    Down(String),
    /// The converter took longer than the timeout.
    Timeout,
    /// The converter cannot read this file (400, 422: encrypted, corrupt).
    Unreadable(u16),
    /// The converter failed otherwise, or did not answer with a PDF.
    Failed(String),
    /// Cache-only previews (`OFFICE_PREVIEW_CACHE_ONLY`) and this file is
    /// not in the cache.
    NotCached,
    /// No configured converter takes this format (only `OFFICE_CLI_URL`
    /// is set, and the file is a spreadsheet, say).
    Unsupported,
}

impl ConvertError {
    /// The file's own fault (it would fail again): remembered for a while.
    fn is_the_files(&self) -> bool {
        matches!(self, ConvertError::Timeout | ConvertError::Unreadable(_) | ConvertError::Failed(_))
    }
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConvertError::Busy => write!(f, "office converter busy"),
            ConvertError::Down(e) => write!(f, "office converter unreachable: {e}"),
            ConvertError::Timeout => write!(f, "office conversion timed out"),
            ConvertError::Unreadable(s) => write!(f, "the converter cannot read the file (HTTP {s})"),
            ConvertError::Failed(e) => write!(f, "office conversion failed: {e}"),
            ConvertError::NotCached => write!(f, "no cached preview (cache-only office previews)"),
            ConvertError::Unsupported => write!(f, "no office converter for this format"),
        }
    }
}

/// The formats the ArtCraft CLIs convert (`OFFICE_CLI_URL`): Word,
/// OpenDocument text and RTF with `wordcraft-cli`, PowerPoint with
/// `deckcraft-cli`, Excel workbooks and templates with `gridcraft-cli`
/// (every sheet, with its page setup). `xls` stays on Gotenberg (GridCraft's
/// import drops the page setup), and so does `odp` (DeckCraft cannot read
/// it).
pub const CLI_FORMATS: &[&str] = &["doc", "docx", "odt", "rtf", "ppt", "pptx", "xlsx", "xlsm", "xltx", "xltm"];

/// Formats the CLI converts only after Gotenberg (or without it): GridCraft
/// reads an OpenDocument spreadsheet's data but not its styles, page setup
/// or hidden sheets (storytold/gridcraft#4868, #4442), so LibreOffice's PDF
/// is the better one; the CLI's is still a preview when there is no
/// Gotenberg.
pub const CLI_LAST_FORMATS: &[&str] = &["ods"];

/// Which converter made (or was asked for) a PDF; for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Converter {
    /// ArtCraft's CLIs in rave-office (`OFFICE_CLI_URL`).
    Cli,
    /// Gotenberg with LibreOffice (`OFFICE_CONVERTER_URL`).
    Gotenberg,
}

impl Converter {
    pub fn name(self) -> &'static str {
        match self {
            Converter::Cli => "cli",
            Converter::Gotenberg => "gotenberg",
        }
    }
}

/// The office converters and the rules for what is sent to them.
pub struct OfficePreview {
    /// `<OFFICE_CONVERTER_URL>/forms/libreoffice/convert` (Gotenberg).
    endpoint: Option<url::Url>,
    /// `<OFFICE_CLI_URL>/forms/libreoffice/convert` (rave-office), for
    /// [`CLI_FORMATS`].
    cli: Option<url::Url>,
    /// `OFFICE_PREVIEW_CACHE_ONLY`: nothing is ever converted.
    cache_only: bool,
    http: reqwest::Client,
    pub max_bytes: u64,
    pub timeout: Duration,
    /// Per user, bytes.
    cache_bytes: u64,
    slots: Semaphore,
    /// Slots one user's conversions may take at a time.
    per_user_slots: usize,
    /// Each user's share of the slots (see [`OfficePreview::user_turn`]).
    user_slots: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// Conversions waiting for their turn or a slot, at most `max_waiting`.
    waiting: AtomicUsize,
    max_waiting: usize,
    /// Previews in progress per user (see [`OfficePreview::begin`]).
    in_flight: Arc<Mutex<HashMap<String, usize>>>,
    /// Cache path of a file that failed -> when, and how.
    failed: Mutex<HashMap<PathBuf, (Instant, ConvertError)>>,
    /// Formats the CLI said it does not take (an older rave-office) -> when.
    cli_refused: Mutex<HashMap<String, Instant>>,
    data_dir: PathBuf,
}

/// A user's preview in progress; dropped when the request ends (also when
/// the browser gives up on it).
pub struct UserSlot {
    in_flight: Arc<Mutex<HashMap<String, usize>>>,
    user: String,
}

impl Drop for UserSlot {
    fn drop(&mut self) {
        let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = map.get_mut(&self.user) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                map.remove(&self.user);
            }
        }
    }
}

/// One of a user's conversion turns; the user's entry goes with the last.
struct UserTurn<'a> {
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
    sem: Arc<Semaphore>,
    map: &'a Mutex<HashMap<String, Arc<Semaphore>>>,
    user: String,
}

impl Drop for UserTurn<'_> {
    fn drop(&mut self) {
        drop(self.permit.take());
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        // Ours and the map's: nobody else holds or waits for this user's turn.
        if Arc::strong_count(&self.sem) == 2 {
            map.remove(&self.user);
        }
    }
}

/// Leaves the wait queue when dropped.
struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `<base>/forms/libreoffice/convert`: Gotenberg's route, which rave-office's
/// converter answers too.
fn convert_endpoint(base: &str) -> Result<url::Url, String> {
    let mut base = url::Url::parse(base).map_err(|e| format!("{base}: {e}"))?;
    if !matches!(base.scheme(), "http" | "https") || base.host_str().is_none() {
        return Err(format!("{base}: not an http(s) URL"));
    }
    if !base.path().ends_with('/') {
        let path = format!("{}/", base.path());
        base.set_path(&path);
    }
    base.join("forms/libreoffice/convert").map_err(|e| e.to_string())
}

impl OfficePreview {
    /// Gotenberg at `base` (`OFFICE_CONVERTER_URL`).
    #[cfg(test)]
    pub fn new(base: &str, data_dir: &str, max_bytes: u64, timeout: Duration, cache_bytes: u64, concurrency: usize) -> Result<Self, String> {
        let endpoint = convert_endpoint(base)?;
        Self::with_converters(Some(endpoint), None, data_dir, max_bytes, timeout, cache_bytes, concurrency)
    }

    /// The ArtCraft CLIs at `base` (`OFFICE_CLI_URL`) take [`CLI_FORMATS`];
    /// Gotenberg (if any) the rest, and what the CLIs fail on.
    #[cfg(test)]
    pub fn with_cli(mut self, base: &str) -> Result<Self, String> {
        self.cli = Some(convert_endpoint(base)?);
        Ok(self)
    }

    fn with_converters(
        endpoint: Option<url::Url>,
        cli: Option<url::Url>,
        data_dir: &str,
        max_bytes: u64,
        timeout: Duration,
        cache_bytes: u64,
        concurrency: usize,
    ) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            // Only the configured server ever gets an attachment.
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| e.to_string())?;
        let mut p = Self::with_endpoint(endpoint, http, data_dir, max_bytes, timeout, cache_bytes, concurrency);
        p.cli = cli;
        Ok(p)
    }

    /// Previews only from the PDFs already in the users' caches: a miss is
    /// [`ConvertError::NotCached`], nothing is converted, stored or aged out.
    pub fn cache_only(data_dir: &str, max_bytes: u64) -> Self {
        // A client that is never used (there is no endpoint to send to).
        let mut p = Self::with_endpoint(None, reqwest::Client::new(), data_dir, max_bytes, Duration::from_secs(1), 0, 1);
        p.cache_only = true;
        p
    }

    fn with_endpoint(
        endpoint: Option<url::Url>,
        http: reqwest::Client,
        data_dir: &str,
        max_bytes: u64,
        timeout: Duration,
        cache_bytes: u64,
        concurrency: usize,
    ) -> Self {
        Self {
            endpoint,
            cli: None,
            cache_only: false,
            http,
            max_bytes,
            timeout: timeout.max(Duration::from_secs(1)),
            cache_bytes,
            slots: Semaphore::new(concurrency.max(1)),
            per_user_slots: concurrency.saturating_sub(1).max(1),
            user_slots: Mutex::default(),
            waiting: AtomicUsize::new(0),
            max_waiting: (concurrency.max(1) * 4).max(8),
            in_flight: Arc::default(),
            failed: Mutex::default(),
            cli_refused: Mutex::default(),
            data_dir: PathBuf::from(data_dir),
        }
    }

    /// Every slot taken and the wait queue full: the next conversion is
    /// [`ConvertError::Busy`] (tests elsewhere).
    #[cfg(test)]
    pub(crate) fn saturate_for_test(&self) {
        self.slots.close();
        self.waiting.store(self.max_waiting, Ordering::SeqCst);
    }

    /// Whether previews come only from the cache (`OFFICE_PREVIEW_CACHE_ONLY`).
    pub fn is_cache_only(&self) -> bool {
        self.cache_only
    }

    /// The converters that take `ext`, in the order they are tried: the CLI
    /// first for [`CLI_FORMATS`], then Gotenberg, then the CLI for
    /// [`CLI_LAST_FORMATS`].
    fn converters_for(&self, ext: &str) -> Vec<(Converter, &url::Url)> {
        let mut out = Vec::with_capacity(2);
        let cli_takes = !self.cli_refused_recently(ext);
        if let Some(cli) = &self.cli
            && cli_takes
            && CLI_FORMATS.contains(&ext)
        {
            out.push((Converter::Cli, cli));
        }
        if let Some(g) = &self.endpoint {
            out.push((Converter::Gotenberg, g));
        }
        if let Some(cli) = &self.cli
            && cli_takes
            && CLI_LAST_FORMATS.contains(&ext)
        {
            out.push((Converter::Cli, cli));
        }
        out
    }

    /// Whether a configured converter (or the cache, in cache-only mode)
    /// can give a preview of `ext`.
    pub fn handles(&self, ext: &str) -> bool {
        self.cache_only || !self.converters_for(ext).is_empty()
    }

    /// A preview slot of the user's, taken before the attachment is fetched;
    /// `None` when the user already has [`PER_USER_IN_FLIGHT`] in progress.
    pub fn begin(&self, user_hash: &str) -> Option<UserSlot> {
        let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let n = map.entry(user_hash.to_string()).or_insert(0);
        if *n >= PER_USER_IN_FLIGHT {
            return None;
        }
        *n += 1;
        Some(UserSlot { in_flight: self.in_flight.clone(), user: user_hash.to_string() })
    }

    /// Whether the CLI said within [`FAILED_TTL`] that it does not take `ext`.
    fn cli_refused_recently(&self, ext: &str) -> bool {
        let refused = self.cli_refused.lock().unwrap_or_else(|e| e.into_inner());
        refused.get(ext).is_some_and(|at| at.elapsed() < FAILED_TTL)
    }

    /// The CLI does not take `ext` (an older rave-office): logged once per
    /// [`FAILED_TTL`], and `ext` skips it meanwhile.
    fn remember_cli_refused(&self, ext: &str) {
        let mut refused = self.cli_refused.lock().unwrap_or_else(|e| e.into_inner());
        if refused.get(ext).is_some_and(|at| at.elapsed() < FAILED_TTL) {
            return;
        }
        refused.insert(ext.to_string(), Instant::now());
        tracing::warn!(
            ext,
            "Office previews: the converter at OFFICE_CLI_URL does not take this format (an older rave-office?); \
             run the rave-office image of this Rave version. Meanwhile these files go to Gotenberg, if any, or are downloads"
        );
    }

    /// The user's share of the conversion slots: at most
    /// `OFFICE_PREVIEW_CONCURRENCY - 1` (at least one) at a time, so that one
    /// user's slow files never hold them all. Not yet taken.
    fn user_turn(&self, user_hash: &str) -> UserTurn<'_> {
        let mut map = self.user_slots.lock().unwrap_or_else(|e| e.into_inner());
        let sem = map.entry(user_hash.to_string()).or_insert_with(|| Arc::new(Semaphore::new(self.per_user_slots))).clone();
        UserTurn { permit: None, sem, map: &self.user_slots, user: user_hash.to_string() }
    }

    /// A place in the wait queue, or [`ConvertError::Busy`] when it is full.
    fn enter_queue(&self) -> Result<Waiting<'_>, ConvertError> {
        if self.waiting.fetch_add(1, Ordering::SeqCst) >= self.max_waiting {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            return Err(ConvertError::Busy);
        }
        Ok(Waiting(&self.waiting))
    }

    /// How this file failed, when it did within [`FAILED_TTL`].
    fn failed_recently(&self, path: &Path) -> Option<ConvertError> {
        let failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
        failed.get(path).filter(|(at, _)| at.elapsed() < FAILED_TTL).map(|(_, e)| e.clone())
    }

    fn remember_failure(&self, path: PathBuf, error: ConvertError) {
        let mut failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
        failed.retain(|_, (at, _)| at.elapsed() < FAILED_TTL);
        if failed.len() >= MAX_FAILED {
            failed.clear();
        }
        failed.insert(path, (Instant::now(), error));
    }

    /// Remove every user's cached PDFs not viewed for [`MAX_AGE`], now and
    /// once a day.
    /// Not in cache-only mode: that cache is only read, and a pre-converted
    /// one (the demo's snapshot, restored with its old times) must stay.
    pub fn spawn_age_sweep(self: &Arc<Self>) {
        if self.cache_bytes == 0 || self.is_cache_only() {
            return;
        }
        let data_dir = self.data_dir.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(24 * 3600));
            loop {
                interval.tick().await;
                let dir = data_dir.clone();
                let removed = tokio::task::spawn_blocking(move || sweep(&dir, MAX_AGE)).await.unwrap_or(0);
                if removed > 0 {
                    tracing::info!(removed, "Removed office previews not viewed for 30 days");
                }
            }
        });
    }

    /// From the config (`OFFICE_CONVERTER_URL`, `OFFICE_CLI_URL`); both
    /// unset or empty is off, a bad URL is logged and left out.
    /// `OFFICE_PREVIEW_CACHE_ONLY` wins over the URLs: then no converter is
    /// used at all.
    pub fn from_config(config: &AppConfig) -> Option<Arc<Self>> {
        let set = |u: &Option<String>| u.as_deref().map(str::trim).filter(|u| !u.is_empty()).map(str::to_string);
        let (gotenberg, cli) = (set(&config.office_converter_url), set(&config.office_cli_url));
        if config.office_preview_cache_only {
            if gotenberg.is_some() || cli.is_some() {
                tracing::warn!("OFFICE_PREVIEW_CACHE_ONLY is on: OFFICE_CONVERTER_URL and OFFICE_CLI_URL are not used");
            }
            tracing::info!("Office attachment previews from the cache only (no converter)");
            return Some(Arc::new(Self::cache_only(&config.data_dir, config.office_preview_max_mb.saturating_mul(1024 * 1024))));
        }
        let endpoint = |name: &str, u: Option<String>| match u.as_deref().map(convert_endpoint) {
            Some(Ok(e)) => Some(e),
            Some(Err(e)) => {
                tracing::warn!(error = %e, "{name} is not usable; left out");
                None
            }
            None => None,
        };
        let (gotenberg, cli) = (endpoint("OFFICE_CONVERTER_URL", gotenberg), endpoint("OFFICE_CLI_URL", cli));
        if gotenberg.is_none() && cli.is_none() {
            return None;
        }
        let p = match Self::with_converters(
            gotenberg,
            cli,
            &config.data_dir,
            config.office_preview_max_mb.saturating_mul(1024 * 1024),
            Duration::from_secs(config.office_preview_timeout_secs),
            config.office_preview_cache_mb.saturating_mul(1024 * 1024),
            config.office_preview_concurrency,
        ) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(error = %e, "Office previews are off");
                return None;
            }
        };
        tracing::info!(
            gotenberg = %p.endpoint.as_ref().map(|u| u.as_str()).unwrap_or("-"),
            cli = %p.cli.as_ref().map(|u| u.as_str()).unwrap_or("-"),
            max_bytes = p.max_bytes,
            timeout_secs = p.timeout.as_secs(),
            cache_bytes = p.cache_bytes,
            "Office attachment previews"
        );
        Some(Arc::new(p))
    }

    /// The cached PDF's path for these bytes (sent as `ext`); `None` for a
    /// user hash that is not one (it names a directory).
    pub(crate) fn cache_path(&self, user_hash: &str, ext: &str, data: &[u8]) -> Option<PathBuf> {
        if !crate::db::pool::valid_user_hash(user_hash) {
            return None;
        }
        let mut h = Sha256::new();
        h.update(ext.as_bytes());
        h.update([0]);
        h.update(data);
        let key: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Some(self.data_dir.join(user_hash).join(CACHE_DIR).join(format!("{key}.pdf")))
    }

    /// The PDF of an office attachment: from the user's cache, or converted
    /// now (and cached unless `may_cache` is false: the user is being deleted).
    pub async fn pdf(&self, user_hash: &str, ext: &str, data: &[u8], may_cache: impl Fn() -> bool) -> Result<Vec<u8>, ConvertError> {
        let Some(path) = self.cache_path(user_hash, ext, data) else {
            return Err(ConvertError::Failed("invalid user".into()));
        };
        if let Some(pdf) = read_cached(&path).await {
            return Ok(pdf);
        }
        if self.is_cache_only() {
            return Err(ConvertError::NotCached);
        }
        if let Some(e) = self.failed_recently(&path) {
            return Err(e);
        }
        let started = tokio::time::Instant::now();
        // The user's turn, then a slot; waiting for either takes a place in
        // the queue (once), and both together at most the timeout.
        let mut queued = None;
        let mut turn = self.user_turn(user_hash);
        if let Ok(permit) = turn.sem.clone().try_acquire_owned() {
            turn.permit = Some(permit);
        } else {
            queued = Some(self.enter_queue()?);
            let permit = tokio::time::timeout(self.timeout, turn.sem.clone().acquire_owned())
                .await
                .map_err(|_| ConvertError::Busy)?
                .map_err(|_| ConvertError::Failed("closed".into()))?;
            turn.permit = Some(permit);
        }
        let _permit = match self.slots.try_acquire() {
            Ok(permit) => permit,
            Err(_) => {
                if queued.is_none() {
                    queued = Some(self.enter_queue()?);
                }
                let left = self.timeout.saturating_sub(started.elapsed());
                tokio::time::timeout(left, self.slots.acquire())
                    .await
                    .map_err(|_| ConvertError::Busy)?
                    .map_err(|_| ConvertError::Failed("closed".into()))?
            }
        };
        drop(queued);
        // Converted (or failed) meanwhile: the same file opened twice.
        if let Some(pdf) = read_cached(&path).await {
            return Ok(pdf);
        }
        if let Some(e) = self.failed_recently(&path) {
            return Err(e);
        }
        let left = self.timeout.saturating_sub(started.elapsed()).max(Duration::from_secs(1));
        let pdf = match self.convert_any(ext, data, left).await {
            Ok(pdf) => pdf,
            Err(e) => {
                if e.is_the_files() {
                    self.remember_failure(path, e.clone());
                }
                return Err(e);
            }
        };
        if self.cache_bytes > 0
            && (pdf.len() as u64) <= self.cache_bytes
            && may_cache()
            && let Err(e) = store(&path, &pdf, self.cache_bytes).await
        {
            tracing::debug!(error = %e, "Office preview not cached");
        }
        Ok(pdf)
    }

    /// The PDF from the first converter for `ext` that makes one
    /// ([`Self::converters_for`]): the first with at most half of `timeout`
    /// when there is a second to fall back on, the second with the time
    /// left. The last error otherwise.
    async fn convert_any(&self, ext: &str, data: &[u8], timeout: Duration) -> Result<Vec<u8>, ConvertError> {
        if self.cache_only {
            return Err(ConvertError::NotCached);
        }
        let converters = self.converters_for(ext);
        let started = tokio::time::Instant::now();
        let mut last = ConvertError::Unsupported;
        for (i, (which, endpoint)) in converters.iter().enumerate() {
            let left = timeout.saturating_sub(started.elapsed());
            let budget = if i + 1 < converters.len() { left / 2 } else { left };
            if budget < Duration::from_millis(100) {
                break;
            }
            let t0 = std::time::Instant::now();
            match self.convert(endpoint, ext, data, budget).await {
                Err(ConvertError::Unsupported) if *which == Converter::Cli => {
                    // Not the file's: the next converter, or none (a download).
                    self.remember_cli_refused(ext);
                    continue;
                }
                Ok(pdf) => {
                    tracing::debug!(converter = which.name(), ext, size = data.len(), ms = t0.elapsed().as_millis() as u64, "Office preview converted");
                    return Ok(pdf);
                }
                Err(e) => {
                    if let Some((next, _)) = converters.get(i + 1) {
                        tracing::info!(converter = which.name(), next = next.name(), error = %e, ext, "Office preview: the converter failed, trying the next");
                    }
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// `POST <endpoint>` (`/forms/libreoffice/convert`) with the file as `document.<ext>`.
    async fn convert(&self, endpoint: &url::Url, ext: &str, data: &[u8], timeout: Duration) -> Result<Vec<u8>, ConvertError> {
        let boundary = format!("rave-{:032x}", rand::random::<u128>());
        let mut body = Vec::with_capacity(data.len() + 256);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"document.{ext}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let sent = self
            .http
            .post(endpoint.clone())
            .header(reqwest::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
            .header(reqwest::header::ACCEPT, "application/pdf")
            .timeout(timeout)
            .body(body)
            .send()
            .await;
        let mut response = match sent {
            Ok(r) => r,
            Err(e) if e.is_timeout() => return Err(ConvertError::Timeout),
            Err(e) => return Err(ConvertError::Down(e.to_string())),
        };
        let status = response.status();
        if status.is_redirection() || status == reqwest::StatusCode::SERVICE_UNAVAILABLE || status == reqwest::StatusCode::BAD_GATEWAY {
            return Err(ConvertError::Down(format!("HTTP {status}")));
        }
        if status == reqwest::StatusCode::GATEWAY_TIMEOUT {
            return Err(ConvertError::Timeout);
        }
        if status == reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE {
            return Err(ConvertError::Unsupported);
        }
        if status == reqwest::StatusCode::BAD_REQUEST {
            // rave-office 0.18 refused a format with 400 "only doc, docx, ...".
            let mut head = Vec::new();
            while head.len() < 64
                && let Ok(Some(chunk)) = response.chunk().await
            {
                head.extend_from_slice(&chunk);
            }
            if head.starts_with(b"only ") {
                return Err(ConvertError::Unsupported);
            }
            return Err(ConvertError::Unreadable(status.as_u16()));
        }
        if status == reqwest::StatusCode::UNPROCESSABLE_ENTITY {
            return Err(ConvertError::Unreadable(status.as_u16()));
        }
        if !status.is_success() {
            return Err(ConvertError::Failed(format!("HTTP {status}")));
        }
        let mut pdf: Vec<u8> = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if pdf.len() + chunk.len() > MAX_PDF_BYTES {
                        return Err(ConvertError::Failed("PDF too large".into()));
                    }
                    pdf.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) if e.is_timeout() => return Err(ConvertError::Timeout),
                Err(e) => return Err(ConvertError::Failed(e.to_string())),
            }
        }
        if !pdf.starts_with(b"%PDF-") {
            return Err(ConvertError::Failed("the reply is not a PDF".into()));
        }
        Ok(pdf)
    }
}

async fn read_cached(path: &Path) -> Option<Vec<u8>> {
    let pdf = tokio::fs::read(path).await.ok()?;
    if !pdf.starts_with(b"%PDF-") {
        return None;
    }
    // Viewed now: eviction goes by modification time.
    let path = path.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(f) = std::fs::OpenOptions::new().append(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
    })
    .await;
    Some(pdf)
}

/// Write `pdf` to `path` (through a temporary file), then trim the directory
/// to `limit` bytes, oldest first.
async fn store(path: &Path, pdf: &[u8], limit: u64) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no directory"))?.to_path_buf();
    tokio::fs::create_dir_all(&dir).await?;
    let tmp = path.with_extension(format!("tmp{:08x}", rand::random::<u32>()));
    tokio::fs::write(&tmp, pdf).await?;
    if let Err(e) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    let keep = path.to_path_buf();
    tokio::task::spawn_blocking(move || evict(&dir, limit, &keep))
        .await
        .map_err(std::io::Error::other)
}

/// Remove the PDFs not viewed for [`MAX_AGE`], then the least recently
/// viewed until the directory holds at most `limit` bytes; `keep` (just
/// written) stays.
fn evict(dir: &Path, limit: u64, keep: &Path) {
    remove_older_than(dir, MAX_AGE, Some(keep));
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= limit {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        if path == keep {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Remove the files in `dir` last viewed (modified) more than `max_age`
/// ago, except `keep`; the number removed.
fn remove_older_than(dir: &Path, max_age: Duration, keep: Option<&Path>) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let Some(cutoff) = SystemTime::now().checked_sub(max_age) else { return 0 };
    let mut removed = 0;
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let path = e.path();
        if meta.is_file()
            && meta.modified().is_ok_and(|m| m < cutoff)
            && keep != Some(path.as_path())
            && std::fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// [`remove_older_than`] in every user's cache under `data_dir`.
fn sweep(data_dir: &Path, max_age: Duration) -> usize {
    let Ok(users) = std::fs::read_dir(data_dir) else { return 0 };
    users
        .flatten()
        .filter(|u| u.file_name().to_str().is_some_and(crate::db::pool::valid_user_hash))
        .map(|u| remove_older_than(&u.path().join(CACHE_DIR), max_age, None))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "a1b2c3";

    #[test]
    fn only_files_that_start_like_their_format_are_sent() {
        let zip = b"PK\x03\x04rest";
        let ole = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0];
        for ext in ["docx", "xlsx", "xlsm", "xltx", "xltm", "pptx", "odt", "ods", "odp"] {
            assert!(looks_like(ext, zip), "{ext}");
            assert!(!looks_like(ext, &ole), "{ext}");
            assert!(!looks_like(ext, b"<html><script>"), "{ext}");
        }
        for ext in ["doc", "xls", "ppt"] {
            assert!(looks_like(ext, &ole), "{ext}");
            assert!(!looks_like(ext, zip), "{ext}");
        }
        assert!(looks_like("doc", b"{\\rtf1\\ansi"));
        assert!(!looks_like("xls", b"{\\rtf1"));
        assert!(looks_like("rtf", b"{\\rtf1"));
        assert!(!looks_like("rtf", b"<html>"));
        // A fake .odt that is not a ZIP, a .rtf that does not start {\rtf.
        assert!(!looks_like("odt", b"<html><body>not a document</body></html>"));
        assert!(!looks_like("odt", b"{\\rtf1 an rtf named odt"));
        assert!(!looks_like("odt", b""));
        assert!(!looks_like("rtf", b" {\\rtf1 leading space"));
        assert!(!looks_like("rtf", b"PK\x03\x04"));
        assert!(!looks_like("rtf", &ole));
        assert!(!looks_like("rtf", b""));
        // An HTML file named .doc (LibreOffice would read it as HTML).
        assert!(!looks_like("doc", b"<html><body>hi</body></html>"));
        assert!(!looks_like("doc", b""));
        assert!(!looks_like("pdf", b"%PDF-"));
    }

    #[test]
    fn a_user_has_at_most_two_previews_in_progress() {
        let p = OfficePreview::new("http://x", "/tmp", 1, Duration::from_secs(1), 0, 1).unwrap();
        let a = p.begin("aa").unwrap();
        let _b = p.begin("aa").unwrap();
        assert!(p.begin("aa").is_none());
        // Others are not held up.
        let _c = p.begin("bb").unwrap();
        drop(a);
        assert!(p.begin("aa").is_some());
    }

    #[tokio::test]
    async fn the_cache_path_needs_a_real_user_hash() {
        let p = OfficePreview::new("http://127.0.0.1:9", "/tmp", 1, Duration::from_secs(1), 0, 1).unwrap();
        assert!(p.cache_path("../etc", "docx", b"x").is_none());
        assert!(p.cache_path("", "docx", b"x").is_none());
        assert_eq!(p.pdf("../x", "docx", b"x", || true).await, Err(ConvertError::Failed("invalid user".into())));
    }

    #[test]
    fn old_previews_are_removed_whatever_the_size() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join(USER).join(CACHE_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now();
        for (name, age_days) in [("old.pdf", 31u64), ("new.pdf", 29), ("kept.pdf", 40)] {
            let p = dir.join(name);
            std::fs::write(&p, b"%PDF-").unwrap();
            let f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            f.set_modified(now - Duration::from_secs(age_days * 24 * 3600)).unwrap();
        }
        evict(&dir, u64::MAX, &dir.join("kept.pdf"));
        assert!(!dir.join("old.pdf").exists());
        assert!(dir.join("new.pdf").exists());
        assert!(dir.join("kept.pdf").exists());
        // The daily sweep over all users (and nothing outside user directories).
        std::fs::create_dir_all(data.path().join("not-a-user").join(CACHE_DIR)).unwrap();
        let stray = data.path().join("not-a-user").join(CACHE_DIR).join("x.pdf");
        std::fs::write(&stray, b"%PDF-").unwrap();
        std::fs::OpenOptions::new().append(true).open(&stray).unwrap().set_modified(now - Duration::from_secs(90 * 24 * 3600)).unwrap();
        assert_eq!(sweep(data.path(), MAX_AGE), 1);
        assert!(!dir.join("kept.pdf").exists());
        assert!(dir.join("new.pdf").exists());
        assert!(stray.exists());
    }

    /// A fake converter answering `reply` after `delay`; its URL and hit count.
    async fn fake(reply: (u16, &'static str), delay: Duration) -> (String, Arc<AtomicUsize>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let app = axum::Router::new().route(
            "/forms/libreoffice/convert",
            axum::routing::post(move || {
                let h = h.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(delay).await;
                    (axum::http::StatusCode::from_u16(reply.0).unwrap(), reply.1)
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

    #[tokio::test]
    async fn a_file_that_failed_is_not_sent_again_for_a_while() {
        let (url, hits) = fake((422, "bad"), Duration::ZERO).await;
        let dir = tempfile::tempdir().unwrap();
        let p = OfficePreview::new(&url, dir.path().to_str().unwrap(), 1024, Duration::from_secs(5), 1 << 20, 1).unwrap();
        for _ in 0..3 {
            assert_eq!(p.pdf(USER, "docx", b"broken", || true).await, Err(ConvertError::Unreadable(422)));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // Another file, or the same one for another user, is sent.
        assert!(p.pdf(USER, "docx", b"other", || true).await.is_err());
        assert!(p.pdf("d4e5f6", "docx", b"broken", || true).await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 3);

        // Timeouts count too; an unreachable converter does not.
        let (slow, slow_hits) = fake((200, "%PDF-1.7"), Duration::from_secs(3)).await;
        let p = OfficePreview::new(&slow, dir.path().to_str().unwrap(), 1024, Duration::from_secs(1), 1 << 20, 1).unwrap();
        assert_eq!(p.pdf(USER, "docx", b"slow", || true).await, Err(ConvertError::Timeout));
        assert_eq!(p.pdf(USER, "docx", b"slow", || true).await, Err(ConvertError::Timeout));
        assert_eq!(slow_hits.load(Ordering::SeqCst), 1);
        let (down, down_hits) = fake((503, "busy"), Duration::ZERO).await;
        let p = OfficePreview::new(&down, dir.path().to_str().unwrap(), 1024, Duration::from_secs(1), 1 << 20, 1).unwrap();
        assert!(matches!(p.pdf(USER, "docx", b"x", || true).await, Err(ConvertError::Down(_))));
        assert!(matches!(p.pdf(USER, "docx", b"x", || true).await, Err(ConvertError::Down(_))));
        assert_eq!(down_hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn one_users_slow_files_leave_a_slot_for_the_others() {
        let (url, hits) = fake((200, "%PDF-1.7"), Duration::from_millis(600)).await;
        let dir = tempfile::tempdir().unwrap();
        // Two slots (the default): one user gets one of them at a time.
        let p = Arc::new(OfficePreview::new(&url, dir.path().to_str().unwrap(), 1024, Duration::from_secs(10), 1 << 20, 2).unwrap());
        assert_eq!(p.per_user_slots, 1);
        let t0 = Instant::now();
        let mut slow = Vec::new();
        for i in 0..2u8 {
            let p = p.clone();
            slow.push(tokio::spawn(async move {
                p.pdf(USER, "xlsx", &[i], || true).await.unwrap();
                t0.elapsed()
            }));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Another user is not held up by them.
        p.pdf("d4e5f6", "docx", b"other", || true).await.unwrap();
        assert!(t0.elapsed() < Duration::from_millis(900), "{:?}", t0.elapsed());
        // The user's second waited for the first.
        let mut done: Vec<Duration> = Vec::new();
        for t in slow {
            done.push(t.await.unwrap());
        }
        done.sort();
        assert!(done[1] >= Duration::from_millis(1150), "{done:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        // Nothing kept per user afterwards.
        assert!(p.user_slots.lock().unwrap().is_empty());
        assert_eq!(p.waiting.load(Ordering::SeqCst), 0);
        // More slots, more for one user: all but one.
        let p = OfficePreview::new(&url, dir.path().to_str().unwrap(), 1024, Duration::from_secs(10), 1 << 20, 4).unwrap();
        assert_eq!(p.per_user_slots, 3);
        let p = OfficePreview::new(&url, dir.path().to_str().unwrap(), 1024, Duration::from_secs(10), 1 << 20, 1).unwrap();
        assert_eq!(p.per_user_slots, 1);
    }

    #[tokio::test]
    async fn a_full_wait_queue_answers_busy_at_once() {
        let (url, hits) = fake((200, "%PDF-1.7"), Duration::from_millis(500)).await;
        let dir = tempfile::tempdir().unwrap();
        let p = Arc::new(OfficePreview::new(&url, dir.path().to_str().unwrap(), 1024, Duration::from_secs(10), 1 << 20, 1).unwrap());
        assert_eq!(p.max_waiting, 8);
        let mut tasks = Vec::new();
        // One converting, eight waiting.
        for i in 0..9u8 {
            let p = p.clone();
            tasks.push(tokio::spawn(async move { p.pdf(USER, "docx", &[i], || true).await }));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let started = Instant::now();
        assert_eq!(p.pdf(USER, "docx", b"tenth", || true).await, Err(ConvertError::Busy));
        assert!(started.elapsed() < Duration::from_millis(200));
        for t in tasks {
            assert!(t.await.unwrap().is_ok());
        }
        assert_eq!(hits.load(Ordering::SeqCst), 9);
        assert_eq!(p.waiting.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn office_types_need_type_and_name_to_agree() {
        let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        assert_eq!(office_extension(docx, Some("Report.DOCX")), Some("docx"));
        assert_eq!(office_extension(docx, None), Some("docx"));
        assert_eq!(office_extension(docx, Some("report")), Some("docx"));
        // The name decides between office types (a .docx labelled msword).
        assert_eq!(office_extension("application/msword", Some("report.docx")), Some("docx"));
        // An office type with a foreign extension is refused.
        assert_eq!(office_extension(docx, Some("setup.exe")), None);
        // Generic types go by the name.
        assert_eq!(office_extension("application/octet-stream", Some("budget.xlsx")), Some("xlsx"));
        assert_eq!(office_extension("application/octet-stream; name=x", Some("slides.odp")), Some("odp"));
        assert_eq!(office_extension("application/octet-stream", Some("tool.exe")), None);
        assert_eq!(office_extension("application/octet-stream", None), None);
        // A non-office type is never sent, whatever the name.
        assert_eq!(office_extension("image/png", Some("photo.docx")), None);
        assert_eq!(office_extension("text/csv", Some("data.csv")), None);
        assert_eq!(office_extension("text/plain", Some("notes.txt")), None);
        assert_eq!(office_extension("text/rtf", Some("letter.rtf")), Some("rtf"));
        assert_eq!(office_extension("application/vnd.ms-excel", Some("old.xls")), Some("xls"));
        assert_eq!(office_extension("application/vnd.ms-powerpoint", Some("old.ppt")), Some("ppt"));
        assert_eq!(office_extension("application/vnd.oasis.opendocument.text", Some(".odt")), Some("odt"));
        // Macro-enabled workbooks and templates, their types in any case.
        assert_eq!(office_extension("application/vnd.ms-excel.sheet.macroEnabled.12", Some("Model.xlsm")), Some("xlsm"));
        assert_eq!(office_extension("application/vnd.ms-excel.template.macroEnabled.12", None), Some("xltm"));
        assert_eq!(office_extension("application/octet-stream", Some("form.xltx")), Some("xltx"));
        assert_eq!(office_extension("application/vnd.ms-excel.sheet.macroenabled.12", Some("run.exe")), None);
    }

    #[test]
    fn eviction_removes_the_least_recently_viewed_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        for (i, name) in ["a.pdf", "b.pdf", "c.pdf"].iter().enumerate() {
            let p = dir.path().join(name);
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            let f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            f.set_modified(now - Duration::from_secs(100 - i as u64 * 10)).unwrap();
        }
        // a.pdf is the oldest but was just written: b.pdf goes instead.
        evict(dir.path(), 250, &dir.path().join("a.pdf"));
        assert!(dir.path().join("a.pdf").exists());
        assert!(!dir.path().join("b.pdf").exists());
        assert!(dir.path().join("c.pdf").exists());
        evict(dir.path(), 1000, &dir.path().join("x.pdf"));
        assert!(dir.path().join("c.pdf").exists());
    }

    #[test]
    fn bad_urls_are_refused() {
        assert!(OfficePreview::new("ftp://x", "/tmp", 1, Duration::from_secs(1), 0, 1).is_err());
        assert!(OfficePreview::new("not a url", "/tmp", 1, Duration::from_secs(1), 0, 1).is_err());
        let p = OfficePreview::new("http://gotenberg:3000/base", "/tmp", 1, Duration::from_secs(1), 0, 1).unwrap();
        assert_eq!(p.endpoint.as_ref().unwrap().as_str(), "http://gotenberg:3000/base/forms/libreoffice/convert");
    }

    #[tokio::test]
    async fn conversions_wait_for_a_free_slot_and_the_same_file_is_converted_once() {
        let (now, max, hits) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (n, m, h) = (now.clone(), max.clone(), hits.clone());
        let app = axum::Router::new().route(
            "/forms/libreoffice/convert",
            axum::routing::post(move || {
                let (n, m, h) = (n.clone(), m.clone(), h.clone());
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    let c = n.fetch_add(1, Ordering::SeqCst) + 1;
                    m.fetch_max(c, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    n.fetch_sub(1, Ordering::SeqCst);
                    "%PDF-1.7 ok"
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let dir = tempfile::tempdir().unwrap();
        let p = Arc::new(OfficePreview::new(&format!("http://{addr}"), dir.path().to_str().unwrap(), 1024, Duration::from_secs(5), 1024 * 1024, 1).unwrap());
        let mut tasks = Vec::new();
        for i in 0..3u8 {
            let p = p.clone();
            tasks.push(tokio::spawn(async move { p.pdf(USER, "docx", &[i], || true).await }));
        }
        // The same bytes three times: converted once, then from the cache.
        for _ in 0..3 {
            let p = p.clone();
            tasks.push(tokio::spawn(async move { p.pdf(USER, "docx", b"same", || true).await }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap().unwrap(), b"%PDF-1.7 ok");
        }
        assert_eq!(max.load(Ordering::SeqCst), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 4);
        // Not cached when the user is being deleted.
        p.pdf(USER, "docx", b"new", || false).await.unwrap();
        assert_eq!(std::fs::read_dir(dir.path().join(USER).join(CACHE_DIR)).unwrap().count(), 4);
    }

    #[tokio::test]
    async fn cache_only_serves_cached_pdfs_and_never_converts() {
        let dir = tempfile::tempdir().unwrap();
        let p = Arc::new(OfficePreview::cache_only(dir.path().to_str().unwrap(), 1024));
        assert!(p.is_cache_only());
        // A PDF put there earlier (the demo seed) is served.
        let path = p.cache_path(USER, "docx", b"seeded").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"%PDF-1.7 seeded").unwrap();
        assert_eq!(p.pdf(USER, "docx", b"seeded", || true).await.unwrap(), b"%PDF-1.7 seeded");
        // A miss is NotCached (the route's download fallback), every time,
        // and nothing is written.
        for _ in 0..2 {
            assert_eq!(p.pdf(USER, "docx", b"other", || true).await, Err(ConvertError::NotCached));
        }
        assert_eq!(p.pdf(USER, "xlsx", b"seeded", || true).await, Err(ConvertError::NotCached));
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        // Old cached PDFs stay: the cache is only read (the demo restores its
        // snapshot with the seed's times).
        let f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(90 * 24 * 3600)).unwrap();
        p.spawn_age_sweep();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(path.exists());
    }

    fn config_with(data_dir: &str, converter: &str, cache_only: bool, demo: bool) -> AppConfig {
        let mut config: AppConfig = figment::Figment::new()
            .merge(("imap_host", "dovecot"))
            .merge(("data_dir", data_dir))
            .merge(("office_converter_url", converter))
            .merge(("office_preview_cache_only", cache_only))
            .extract()
            .unwrap();
        config.demo = figment::Figment::new().merge(("mode", demo)).extract().unwrap();
        config.apply_demo_mode();
        config
    }

    #[tokio::test]
    async fn cache_only_and_demo_mode_never_contact_the_converter() {
        // Answers with a PDF, so any request that reached it would succeed:
        // the test fails on its hit count, not on an error.
        let (url, hits) = fake((200, "%PDF-1.7 converted"), Duration::ZERO).await;
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_str().unwrap();

        // Cache-only with a converter URL set: the URL is not used.
        let p = OfficePreview::from_config(&config_with(data_dir, &url, true, false)).expect("cache-only previews are on");
        assert!(p.is_cache_only());
        assert_eq!(p.pdf(USER, "docx", b"a", || true).await, Err(ConvertError::NotCached));

        // DEMO_MODE: the converter URL is dropped; cache-only still serves
        // (and is reported as the `office_preview` capability).
        let demo = config_with(data_dir, &url, true, true);
        assert!(demo.office_converter_url.is_none() && demo.office_preview_cache_only);
        let p = OfficePreview::from_config(&demo).expect("cache-only previews in the demo");
        assert!(p.is_cache_only());
        assert!(crate::routes::health::capabilities(&demo, false, true).contains(&"office_preview"));
        let path = p.cache_path(USER, "docx", b"seeded").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"%PDF-1.7 seeded").unwrap();
        assert_eq!(p.pdf(USER, "docx", b"seeded", || true).await.unwrap(), b"%PDF-1.7 seeded");
        assert_eq!(p.pdf(USER, "docx", b"b", || true).await, Err(ConvertError::NotCached));
        // DEMO_MODE without cache-only: no previews at all.
        assert!(OfficePreview::from_config(&config_with(data_dir, &url, false, true)).is_none());

        assert_eq!(hits.load(Ordering::SeqCst), 0, "the converter was contacted");
        // The fake works: outside the demo, without cache-only, it is used.
        let p = OfficePreview::from_config(&config_with(data_dir, &url, false, false)).unwrap();
        assert!(!p.is_cache_only());
        assert_eq!(p.pdf(USER, "docx", b"c", || true).await.unwrap(), b"%PDF-1.7 converted");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    fn both(gotenberg: &str, cli: &str, dir: &std::path::Path, timeout: Duration) -> OfficePreview {
        OfficePreview::new(gotenberg, dir.to_str().unwrap(), 1024, timeout, 1 << 20, 2).unwrap().with_cli(cli).unwrap()
    }

    #[tokio::test]
    async fn word_odt_rtf_powerpoint_and_spreadsheets_go_to_the_cli_and_the_rest_to_gotenberg() {
        let (gotenberg, g_hits) = fake((200, "%PDF-1.7 gotenberg"), Duration::ZERO).await;
        let (cli, c_hits) = fake((200, "%PDF-1.7 cli"), Duration::ZERO).await;
        let dir = tempfile::tempdir().unwrap();
        let p = both(&gotenberg, &cli, dir.path(), Duration::from_secs(5));
        let to_cli = ["docx", "doc", "odt", "rtf", "pptx", "ppt", "xlsx", "xlsm", "xltx", "xltm"];
        for ext in to_cli {
            assert_eq!(p.pdf(USER, ext, ext.as_bytes(), || true).await.unwrap(), b"%PDF-1.7 cli", "{ext}");
        }
        // ods too: Gotenberg first (it keeps the styles and page setup).
        for ext in ["xls", "ods", "odp"] {
            assert_eq!(p.pdf(USER, ext, ext.as_bytes(), || true).await.unwrap(), b"%PDF-1.7 gotenberg", "{ext}");
        }
        assert_eq!((c_hits.load(Ordering::SeqCst), g_hits.load(Ordering::SeqCst)), (to_cli.len(), 3));
        // The same cache, whichever made it.
        assert_eq!(p.pdf(USER, "docx", b"docx", || true).await.unwrap(), b"%PDF-1.7 cli");
        assert_eq!(c_hits.load(Ordering::SeqCst), to_cli.len());
    }

    #[tokio::test]
    async fn a_cli_failure_falls_back_to_gotenberg() {
        let dir = tempfile::tempdir().unwrap();
        let (gotenberg, g_hits) = fake((200, "%PDF-1.7 gotenberg"), Duration::ZERO).await;
        for reply in [(422, "cannot read"), (503, "busy"), (500, "crashed"), (200, "not a pdf")] {
            let (cli, c_hits) = fake(reply, Duration::ZERO).await;
            let p = both(&gotenberg, &cli, dir.path(), Duration::from_secs(5));
            let data = format!("{reply:?}");
            assert_eq!(p.pdf(USER, "docx", data.as_bytes(), || true).await.unwrap(), b"%PDF-1.7 gotenberg", "{reply:?}");
            assert_eq!(c_hits.load(Ordering::SeqCst), 1);
        }
        assert_eq!(g_hits.load(Ordering::SeqCst), 4);
        // The same for OpenDocument text, RTF and spreadsheets (the converter
        // refuses an .odt whose mimetype entry is not first with a 400, and
        // a spreadsheet that prints to too many pages with a 422).
        for ext in ["odt", "rtf", "xlsx", "xlsm"] {
            let (cli, c_hits) = fake((400, "the file does not start like its format"), Duration::ZERO).await;
            let p = both(&gotenberg, &cli, dir.path(), Duration::from_secs(5));
            assert_eq!(p.pdf(USER, ext, ext.as_bytes(), || true).await.unwrap(), b"%PDF-1.7 gotenberg", "{ext}");
            assert_eq!(c_hits.load(Ordering::SeqCst), 1);
        }
        assert_eq!(g_hits.load(Ordering::SeqCst), 8);
        // An unreachable CLI too.
        let p = both(&gotenberg, "http://127.0.0.1:9", dir.path(), Duration::from_secs(5));
        assert_eq!(p.pdf(USER, "pptx", b"unreachable", || true).await.unwrap(), b"%PDF-1.7 gotenberg");
        // A slow CLI gets half the time, Gotenberg the rest.
        let (slow, _) = fake((200, "%PDF-1.7 late"), Duration::from_secs(3)).await;
        let p = both(&gotenberg, &slow, dir.path(), Duration::from_secs(2));
        let started = Instant::now();
        assert_eq!(p.pdf(USER, "docx", b"slow", || true).await.unwrap(), b"%PDF-1.7 gotenberg");
        assert!(started.elapsed() < Duration::from_millis(1900), "{:?}", started.elapsed());
        // Both fail: Gotenberg's answer, remembered as the file's failure.
        let (bad_cli, _) = fake((422, "no"), Duration::ZERO).await;
        let (bad_gotenberg, bg_hits) = fake((422, "no"), Duration::ZERO).await;
        let p = both(&bad_gotenberg, &bad_cli, dir.path(), Duration::from_secs(5));
        assert_eq!(p.pdf(USER, "docx", b"broken both", || true).await, Err(ConvertError::Unreadable(422)));
        assert_eq!(p.pdf(USER, "docx", b"broken both", || true).await, Err(ConvertError::Unreadable(422)));
        assert_eq!(bg_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_converter_that_does_not_take_a_format_is_not_the_files_fault() {
        let dir = tempfile::tempdir().unwrap();
        // rave-office 0.18: no spreadsheets, refused with a 400 "only ...".
        let old = "only doc, docx, odt, rtf, ppt and pptx";
        for reply in [(400, old), (415, "only doc, docx")] {
            // Each round its own data directory (nothing cached from the last).
            let dir = tempfile::tempdir().unwrap();
            // With Gotenberg: its preview, and the CLI is skipped for that format meanwhile.
            let (cli, c_hits) = fake(reply, Duration::ZERO).await;
            let (gotenberg, g_hits) = fake((200, "%PDF-1.7 gotenberg"), Duration::ZERO).await;
            let p = both(&gotenberg, &cli, dir.path(), Duration::from_secs(5));
            assert_eq!(p.pdf(USER, "xlsx", b"one", || true).await.unwrap(), b"%PDF-1.7 gotenberg", "{reply:?}");
            assert_eq!(p.pdf(USER, "xlsx", b"two", || true).await.unwrap(), b"%PDF-1.7 gotenberg", "{reply:?}");
            assert_eq!((c_hits.load(Ordering::SeqCst), g_hits.load(Ordering::SeqCst)), (1, 2), "{reply:?}");
            // Other formats still go to the CLI.
            let _ = p.pdf(USER, "docx", b"word", || true).await;
            assert_eq!(c_hits.load(Ordering::SeqCst), 2, "{reply:?}");

            // The CLI alone: no preview (the client offers the download), and
            // nothing remembered against the file.
            let (cli, c_hits) = fake(reply, Duration::ZERO).await;
            let mut config = config_with(dir.path().to_str().unwrap(), "", false, false);
            config.office_converter_url = None;
            config.office_cli_url = Some(cli);
            let p = OfficePreview::from_config(&config).unwrap();
            assert_eq!(p.pdf(USER, "xlsx", b"three", || true).await, Err(ConvertError::Unsupported), "{reply:?}");
            let path = p.cache_path(USER, "xlsx", b"three").unwrap();
            assert!(p.failed_recently(&path).is_none());
            assert!(!p.handles("xlsx") && p.handles("docx"));
            assert_eq!(p.pdf(USER, "xlsx", b"three", || true).await, Err(ConvertError::Unsupported));
            assert_eq!(c_hits.load(Ordering::SeqCst), 1, "{reply:?}");
        }
        // A 400 for the file itself stays the file's.
        let (cli, _) = fake((400, "the file does not start like its format"), Duration::ZERO).await;
        let mut config = config_with(dir.path().to_str().unwrap(), "", false, false);
        config.office_converter_url = None;
        config.office_cli_url = Some(cli);
        let p = OfficePreview::from_config(&config).unwrap();
        assert_eq!(p.pdf(USER, "xlsx", b"four", || true).await, Err(ConvertError::Unreadable(400)));
        assert!(p.handles("xlsx"));
    }

    #[tokio::test]
    async fn an_ods_goes_to_gotenberg_first_and_to_the_cli_when_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (cli, c_hits) = fake((200, "%PDF-1.7 cli"), Duration::ZERO).await;
        let (gotenberg, g_hits) = fake((200, "%PDF-1.7 gotenberg"), Duration::ZERO).await;
        let p = both(&gotenberg, &cli, dir.path(), Duration::from_secs(5));
        assert_eq!(p.pdf(USER, "ods", b"sheet one", || true).await.unwrap(), b"%PDF-1.7 gotenberg");
        assert_eq!((g_hits.load(Ordering::SeqCst), c_hits.load(Ordering::SeqCst)), (1, 0));
        // Gotenberg cannot read it (or is down): the CLI's preview.
        let (bad_gotenberg, bg_hits) = fake((422, "no"), Duration::ZERO).await;
        let p = both(&bad_gotenberg, &cli, dir.path(), Duration::from_secs(5));
        assert_eq!(p.pdf(USER, "ods", b"sheet two", || true).await.unwrap(), b"%PDF-1.7 cli");
        assert_eq!((bg_hits.load(Ordering::SeqCst), c_hits.load(Ordering::SeqCst)), (1, 1));
        let p = both("http://127.0.0.1:9", &cli, dir.path(), Duration::from_secs(5));
        assert_eq!(p.pdf(USER, "ods", b"sheet three", || true).await.unwrap(), b"%PDF-1.7 cli");
        assert_eq!(c_hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn the_cli_alone_converts_word_odt_rtf_powerpoint_and_spreadsheets_only() {
        let (cli, hits) = fake((200, "%PDF-1.7 cli"), Duration::ZERO).await;
        let dir = tempfile::tempdir().unwrap();
        let mut config = config_with(dir.path().to_str().unwrap(), "", false, false);
        config.office_converter_url = None;
        config.office_cli_url = Some(cli);
        let p = OfficePreview::from_config(&config).expect("previews with the CLI alone");
        assert!(p.handles("docx") && p.handles("ppt") && p.handles("odt") && p.handles("rtf"));
        assert!(p.handles("xlsx") && p.handles("xlsm") && p.handles("ods"));
        assert!(!p.handles("xls") && !p.handles("odp"));
        assert_eq!(p.pdf(USER, "docx", b"a", || true).await.unwrap(), b"%PDF-1.7 cli");
        assert_eq!(p.pdf(USER, "xlsx", b"c", || true).await.unwrap(), b"%PDF-1.7 cli");
        assert_eq!(p.pdf(USER, "ods", b"d", || true).await.unwrap(), b"%PDF-1.7 cli");
        assert_eq!(p.pdf(USER, "xls", b"b", || true).await, Err(ConvertError::Unsupported));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        // A bad CLI URL next to Gotenberg leaves Gotenberg doing everything.
        config.office_converter_url = Some("http://gotenberg:3000".into());
        config.office_cli_url = Some("ftp://office".into());
        let p = OfficePreview::from_config(&config).unwrap();
        assert!(p.cli.is_none() && p.handles("xlsx") && p.handles("docx"));
        // Neither: off.
        config.office_converter_url = None;
        config.office_cli_url = Some("  ".into());
        assert!(OfficePreview::from_config(&config).is_none());
        // DEMO_MODE never converts with the CLI either.
        let mut demo = config_with(dir.path().to_str().unwrap(), "", true, true);
        demo.office_cli_url = Some("http://office-convert:3000".into());
        demo.apply_demo_mode();
        assert!(demo.office_cli_url.is_none());
    }

    /// Against a real Gotenberg: `RAVE_GOTENBERG_URL=http://127.0.0.1:3000
    /// RAVE_OFFICE_SAMPLES=<dir with .docx/.odt/.xlsx/...> cargo test -- --ignored real_gotenberg`.
    #[tokio::test]
    #[ignore]
    async fn real_gotenberg() {
        let url = std::env::var("RAVE_GOTENBERG_URL").expect("RAVE_GOTENBERG_URL");
        let samples = std::env::var("RAVE_OFFICE_SAMPLES").expect("RAVE_OFFICE_SAMPLES");
        let dir = tempfile::tempdir().unwrap();
        let p = OfficePreview::new(&url, dir.path().to_str().unwrap(), 25 << 20, Duration::from_secs(60), 500 << 20, 2).unwrap();
        let mut converted = 0;
        for entry in std::fs::read_dir(samples).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(ext) = office_extension("application/octet-stream", Some(&name)) else { continue };
            let data = std::fs::read(entry.path()).unwrap();
            let started = std::time::Instant::now();
            let pdf = p.pdf(USER, ext, &data, || true).await.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(pdf.starts_with(b"%PDF-"));
            let again = std::time::Instant::now();
            assert_eq!(p.pdf(USER, ext, &data, || true).await.unwrap(), pdf);
            println!("{name}: {} bytes of PDF in {:?}, cached hit in {:?}", pdf.len(), started.elapsed(), again.elapsed());
            converted += 1;
        }
        assert!(converted > 0);
    }
}
