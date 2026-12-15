//! Built-in OCR for the search index (cargo feature `ocr`): Tesseract reads
//! images (JPEG, PNG, WebP, TIFF, JPEG 2000, and HEIC/HEIF with the feature `heic`) and the scanned pages of PDFs (pages
//! without a text layer: JPEG, CCITT G3/G4, JBIG2, JPEG 2000 and raw images), without a
//! Tika server. See docs/attachment-search.md.
//!
//! Each file is read by a separate `rav-email-server ocr-worker` process
//! (`worker`) with limits on memory, CPU time, wall time and open files, at
//! most `OCR_CONCURRENCY` at a time, so a hostile image cannot crash Rave or
//! starve it. The decoding (`decode`, `pdf`) is plain Rust and is compiled
//! (and tested) without the feature; only the worker's Tesseract (`tess`)
//! needs it.

pub mod decode;
pub mod gray;
pub mod heif;
pub mod jpx;
pub mod langs;
// Used by the worker's Tesseract (feature `ocr`); tested without it.
#[cfg_attr(not(feature = "ocr"), allow(dead_code))]
pub mod merge;
pub mod pdf;
pub mod pdf_thumb;
pub mod psd;
pub mod render;
#[cfg(feature = "ocr")]
mod tess;
pub mod video;
pub mod worker;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::config::AppConfig;
use worker::Kind;

/// Raise when the pipeline changes enough that attachments read before
/// should be read again (it is part of `Ocr::key`).
const PIPELINE_VERSION: u32 = 1;

/// The end of `Ocr::key` in a build that reads HEIC/HEIF. Coming on its own
/// (an upgrade), only the attachments of those types are read again
/// (`adds_only_heic`), not every attachment that gave no text.
pub const HEIC_KEY: &str = ";heic=1";

/// Whether the extractor key `key` differs from `known` only in reading
/// HEIC/HEIF too (`HEIC_KEY` added).
pub fn adds_only_heic(known: &str, key: &str) -> bool {
    key.strip_suffix(HEIC_KEY) == Some(known)
}

/// Where the language data is looked for when `OCR_TESSDATA` is not set:
/// the Docker image's, then the release tarball's (next to `bin/`).
pub const IMAGE_TESSDATA: &str = "/usr/share/rave/tessdata";

/// Why a file gave no text.
#[derive(Debug, PartialEq, Eq)]
pub enum OcrError {
    /// The worker cannot read the file (not an image, damaged, encrypted):
    /// trying again will not help.
    Unreadable(String),
    /// Over `OCR_TIMEOUT_SECS`.
    Timeout,
    /// The worker failed (crashed, killed at its memory limit, could not
    /// start): worth another try later.
    Failed(String),
    /// No worker slot came free in time (other files were being read): the
    /// file was not tried at all.
    Busy,
}

impl std::fmt::Display for OcrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OcrError::Unreadable(e) => write!(f, "OCR cannot read the file: {e}"),
            OcrError::Timeout => write!(f, "OCR timed out"),
            OcrError::Failed(e) => write!(f, "OCR failed: {e}"),
            OcrError::Busy => write!(f, "OCR busy with other files"),
        }
    }
}

/// The built-in OCR and its limits.
pub struct Ocr {
    /// The worker: this binary (`/proc/self/exe`, which stays valid when an
    /// upgrade replaces the file) and its arguments before ours.
    program: PathBuf,
    program_args: Vec<String>,
    pub tessdata: PathBuf,
    /// Tesseract's language list, `eng+swe`: `OCR_LANGS`, or derived from
    /// the users' interface languages (`langs`) and updated as they change.
    langs: std::sync::RwLock<String>,
    /// `OCR_LANGS` was set: the list is not derived.
    pub explicit_langs: bool,
    slots: tokio::sync::Semaphore,
    pub concurrency: usize,
    /// Wall time for one file; the worker stops starting pages at 3/4 of it.
    pub timeout: Duration,
    memory_bytes: u64,
    pub max_pages: u32,
    /// Largest file read.
    pub max_bytes: u64,
    /// JPEG, PNG and WebP images smaller than this are not read (logos,
    /// signatures); TIFFs always are (fax pages are small).
    pub min_image_bytes: u64,
}

static GLOBAL: OnceLock<Option<Arc<Ocr>>> = OnceLock::new();

/// Set up from the config: on in a build with the `ocr` feature unless
/// `OCR_ENABLED=false`, and only with language data for every language in
/// `OCR_LANGS`. Logs why when it stays off.
pub fn init(config: &AppConfig) -> Option<Arc<Ocr>> {
    GLOBAL.get_or_init(|| setup(config).map(Arc::new)).clone()
}

fn setup(config: &AppConfig) -> Option<Ocr> {
    if !cfg!(feature = "ocr") || !config.ocr_enabled {
        return None;
    }
    let explicit = config.ocr_langs.as_deref().map(str::trim).filter(|l| !l.is_empty());
    // Derived lists start with English, so its data must be there.
    let langs = explicit.map_or_else(|| "eng".to_string(), normalize_langs);
    let Some(tessdata) = find_tessdata(config.ocr_tessdata.as_deref(), &langs) else {
        tracing::warn!(
            langs = %langs,
            "Built-in OCR is off: no language data for OCR_LANGS (OCR_TESSDATA, {IMAGE_TESSDATA} or share/rave/tessdata next to the binary); \
             see docs/attachment-search.md"
        );
        return None;
    };
    let mut ocr = Ocr::new(PathBuf::from("/proc/self/exe"), vec![], tessdata, langs, config);
    ocr.explicit_langs = explicit.is_some();
    if !ocr.explicit_langs
        && let Some(advice) = std::env::var("TIKA_OCR_LANGS").ok().and_then(|t| tika_langs_advice(&t, |l| ocr.has_language(l)))
    {
        tracing::warn!("{advice}");
    }
    tracing::info!(
        langs = %ocr.langs(), derived = !ocr.explicit_langs, tessdata = %ocr.tessdata.display(), concurrency = ocr.concurrency,
        timeout_secs = ocr.timeout.as_secs(), max_pages = ocr.max_pages,
        "Built-in OCR reads images and scanned PDF pages for search"
    );
    Some(ocr)
}

/// An upgrade from OCR in Tika: its `TIKA_OCR_LANGS` (`pol+eng`) no longer
/// counts, and without `OCR_LANGS` the built-in OCR reads only English and
/// the users' interface languages. What to do to keep reading the old list,
/// with how to add the languages that have no data here (`has`); `None` when
/// the old list is empty.
fn tika_langs_advice(tika_langs: &str, has: impl Fn(&str) -> bool) -> Option<String> {
    let langs = normalize_langs(tika_langs);
    if tika_langs.trim().is_empty() {
        return None;
    }
    // Tesseract's script and orientation data, not a language.
    let list: Vec<&str> = langs.split('+').filter(|l| *l != "osd").collect();
    let missing: Vec<&str> = list.iter().copied().filter(|l| !has(l)).collect();
    let mut out = format!(
        "TIKA_OCR_LANGS={tika_langs} is no longer used: the built-in OCR reads English and the users' interface languages. \
         To keep reading {}, set OCR_LANGS={}",
        list.join(", "),
        list.join("+")
    );
    if !missing.is_empty() {
        out.push_str(&format!(
            ", with language data for {} (not in this image): a directory with Rave's languages (scripts/fetch-tessdata.sh DIR) \
             and the tessdata_fast file of each of these ({}), mounted, and OCR_TESSDATA set to it; see docs/attachment-search.md, \"Other languages\"",
            missing.join(", "),
            missing.iter().map(|l| format!("{l}.traineddata")).collect::<Vec<_>>().join(", ")
        ));
    }
    Some(out)
}

/// `swe, eng` or `swe+eng` as Tesseract wants it: `swe+eng`.
pub fn normalize_langs(langs: &str) -> String {
    let list: Vec<&str> = langs.split(['+', ',', ' ']).map(str::trim).filter(|l| !l.is_empty()).collect();
    if list.is_empty() { "eng".to_string() } else { list.join("+") }
}

/// The first directory with a `<lang>.traineddata` for every language.
fn find_tessdata(configured: Option<&str>, langs: &str) -> Option<PathBuf> {
    let has_all = |dir: &Path| langs.split('+').all(|l| dir.join(format!("{l}.traineddata")).is_file());
    let mut candidates: Vec<PathBuf> = Vec::new();
    match configured.map(str::trim).filter(|d| !d.is_empty()) {
        // An explicit OCR_TESSDATA is the only place looked.
        Some(dir) => candidates.push(dir.into()),
        None => {
            candidates.push(IMAGE_TESSDATA.into());
            if let Ok(exe) = std::env::current_exe()
                && let Some(prefix) = exe.parent().and_then(Path::parent)
            {
                candidates.push(prefix.join("share/rave/tessdata"));
            }
        }
    }
    candidates.into_iter().find(|d| has_all(d))
}

/// Whether the extractor key `key` differs from `known` only in reading
/// fewer OCR languages (`langs=` a subset): then nothing that gave no text
/// before would give some now, and no re-check is needed.
pub fn drops_only_languages(known: &str, key: &str) -> bool {
    let split = |k: &str| {
        let mut langs = None;
        let rest: Vec<String> = k
            .split(';')
            .filter(|p| match p.strip_prefix("langs=") {
                Some(l) => {
                    langs = Some(l.to_string());
                    false
                }
                None => true,
            })
            .map(str::to_string)
            .collect();
        (rest, langs)
    };
    let ((rest_known, known_langs), (rest_key, key_langs)) = (split(known), split(key));
    match (known_langs, key_langs) {
        (Some(had), Some(has)) => rest_known == rest_key && has.split('+').all(|l| had.split('+').any(|h| h == l)),
        _ => false,
    }
}

/// What the built-in OCR reads, from the (effective) content type.
pub fn kind_of(content_type: &str) -> Option<Kind> {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match ct.as_str() {
        "application/pdf" => Some(Kind::Pdf),
        "image/jpeg" | "image/jpg" | "image/pjpeg" | "image/png" | "image/tiff" | "image/tif" | "image/webp" => Some(Kind::Image),
        // JPEG 2000: JP2 files and raw codestreams.
        "image/jp2" | "image/jpx" | "image/j2c" | "image/x-jp2" => Some(Kind::Image),
        "image/heic" | "image/heif" | "image/heic-sequence" | "image/heif-sequence" if heif::available() => Some(Kind::Image),
        _ => None,
    }
}

impl Ocr {
    pub fn new(program: PathBuf, program_args: Vec<String>, tessdata: PathBuf, langs: String, config: &AppConfig) -> Self {
        let concurrency = config.ocr_concurrency.clamp(1, 64);
        Self {
            program,
            program_args,
            tessdata,
            langs: std::sync::RwLock::new(langs),
            explicit_langs: true,
            slots: tokio::sync::Semaphore::new(concurrency),
            concurrency,
            timeout: Duration::from_secs(config.ocr_timeout_secs.max(5)),
            memory_bytes: config.ocr_memory_mb.max(128) << 20,
            max_pages: config.ocr_max_pages.max(1),
            max_bytes: config.ocr_max_bytes,
            min_image_bytes: config.ocr_min_image_bytes,
        }
    }

    /// The languages read now, `eng+swe`.
    pub fn langs(&self) -> String {
        self.langs.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Read with these languages from now on; true when that changed them.
    pub fn set_langs(&self, langs: &str) -> bool {
        let mut current = self.langs.write().unwrap_or_else(|e| e.into_inner());
        if *current == langs {
            return false;
        }
        *current = langs.to_string();
        true
    }

    /// Whether `<lang>.traineddata` is in the language data directory.
    pub fn has_language(&self, lang: &str) -> bool {
        self.tessdata.join(format!("{lang}.traineddata")).is_file()
    }

    /// Whether an attachment of this (effective) type and size is read.
    pub fn allows(&self, content_type: &str, size: u64) -> bool {
        let Some(kind) = kind_of(content_type) else { return false };
        let tiff = content_type.to_ascii_lowercase().contains("tif");
        size > 0 && size <= self.max_bytes && (kind == Kind::Pdf || tiff || size >= self.min_image_bytes)
    }

    /// What decides which attachments give text (see `Tika::extractor_key`).
    pub fn key(&self) -> String {
        let key = format!("builtin_ocr={PIPELINE_VERSION};langs={};max={};min_image={};pages={}", self.langs(), self.max_bytes, self.min_image_bytes, self.max_pages);
        if heif::available() { format!("{key}{HEIC_KEY}") } else { key }
    }

    /// The text of an image or of a PDF's scanned pages, at most `limit`
    /// bytes of it. Waits for a free worker slot.
    #[cfg(test)]
    pub async fn extract(&self, data: &[u8], content_type: &str, limit: usize) -> Result<String, OcrError> {
        self.extract_by(data, content_type, limit, None).await
    }

    /// `extract`, waiting for a worker slot only until `slot_deadline`
    /// (`OcrError::Busy` after it). The wait is not part of the file's time:
    /// `OCR_TIMEOUT_SECS` starts with the worker.
    pub async fn extract_by(&self, data: &[u8], content_type: &str, limit: usize, slot_deadline: Option<std::time::Instant>) -> Result<String, OcrError> {
        let Some(kind) = kind_of(content_type) else { return Err(OcrError::Unreadable(format!("type {content_type}"))) };
        let acquire = self.slots.acquire();
        let _slot = match slot_deadline {
            None => acquire.await,
            Some(at) => tokio::time::timeout_at(at.into(), acquire).await.map_err(|_| OcrError::Busy)?,
        }
        .map_err(|e| OcrError::Failed(e.to_string()))?;
        let text = self.run_worker(data, kind, limit).await?;
        Ok(crate::search::tika::truncate_text(&text, limit))
    }

    async fn run_worker(&self, data: &[u8], kind: Kind, limit: usize) -> Result<String, OcrError> {
        let budget = (self.timeout.as_secs() * 3 / 4).max(1);
        let mut args: Vec<std::ffi::OsString> = self.program_args.iter().map(Into::into).collect();
        args.push("ocr-worker".into());
        args.extend(["--kind", if kind == Kind::Pdf { "pdf" } else { "image" }].map(Into::into));
        args.push("--tessdata".into());
        args.push(self.tessdata.clone().into());
        args.extend(["--langs".into(), self.langs().into()]);
        args.extend(["--max-pages".into(), self.max_pages.to_string().into()]);
        args.extend(["--budget-secs".into(), budget.to_string().into()]);
        let limits = WorkerLimits { memory_bytes: self.memory_bytes, timeout: self.timeout };
        let run = run_limited(&self.program, &args, data, &limits, limit).await?;
        run.outcome(limit)?;
        Ok(String::from_utf8_lossy(&run.out).into_owned())
    }
}

/// Limits on a worker process (see `limit_child`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct WorkerLimits {
    /// Address space.
    pub memory_bytes: u64,
    /// Wall time; CPU time is this and 5 s.
    pub timeout: Duration,
}

/// What a worker process gave: its stdout, exit status and the start of
/// its stderr.
pub(crate) struct WorkerRun {
    pub out: Vec<u8>,
    status: std::process::ExitStatus,
    diag: String,
}

impl WorkerRun {
    /// The worker's exit status; `None` when a signal ended it.
    pub fn code(&self) -> Option<i32> {
        self.status.code()
    }

    /// The start of what the worker wrote to stderr.
    pub fn diag(&self) -> &str {
        &self.diag
    }

    /// Whether the worker did its work: exit 0, or stopped once its output
    /// was over `limit` bytes.
    pub fn outcome(&self, limit: usize) -> Result<(), OcrError> {
        use std::os::unix::process::ExitStatusExt;
        match (self.status.code(), self.status.signal()) {
            (Some(0), _) => Ok(()),
            _ if self.out.len() > limit => Ok(()),
            (Some(worker::EXIT_UNREADABLE), _) => Err(OcrError::Unreadable(self.diag.clone())),
            (Some(code), _) => Err(OcrError::Failed(format!("worker exit {code}: {}", self.diag))),
            (None, Some(sig)) => Err(OcrError::Failed(format!("worker killed by signal {sig} (memory or CPU limit, or a crash)"))),
            (None, None) => Err(OcrError::Failed("worker ended without a status".into())),
        }
    }
}

/// Run `program args` with `data` on its stdin, under `limits`, with
/// nothing of Rave's environment, and read its stdout (no more than a little
/// over `limit` bytes: then it is stopped).
pub(crate) async fn run_limited(program: &Path, args: &[std::ffi::OsString], data: &[u8], limits: &WorkerLimits, limit: usize) -> Result<WorkerRun, OcrError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        // Nothing of Rave's environment (secrets) reaches the worker.
        .env_clear()
        .env("OMP_THREAD_LIMIT", "1")
        .env("MALLOC_ARENA_MAX", "2")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let (memory, cpu) = (limits.memory_bytes, limits.timeout.as_secs() + 5);
    // SAFETY: only async-signal-safe system calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || limit_child(memory, cpu));
    }
    let mut child = cmd.spawn().map_err(|e| OcrError::Failed(format!("starting the OCR worker: {e}")))?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let input = data.to_vec();
    let feed = tokio::spawn(async move {
        // A worker that stops reading (it failed) closes the pipe: fine.
        let _ = stdin.write_all(&input).await;
    });
    let diag = tokio::spawn(async move {
        // The first 4 KB are kept; the rest is read and dropped, so that a
        // worker with much to say (a PDF of many bad images) never finds
        // its stderr closed and dies of it.
        let mut buf = Vec::new();
        let _ = (&mut stderr).take(4096).read_to_end(&mut buf).await;
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        String::from_utf8_lossy(&buf).trim().to_string()
    });
    let work = async {
        let mut out = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let n = stdout.read(&mut chunk).await.map_err(|e| OcrError::Failed(e.to_string()))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n]);
            if out.len() > limit + 4 {
                // Enough: the rest is not needed.
                let _ = child.start_kill();
                break;
            }
        }
        let status = child.wait().await.map_err(|e| OcrError::Failed(e.to_string()))?;
        Ok::<_, OcrError>((out, status))
    };
    let result = tokio::time::timeout(limits.timeout, work).await;
    feed.abort();
    let (out, status) = match result {
        Err(_) => return Err(OcrError::Timeout),
        Ok(r) => r?,
    };
    let diag = tokio::time::timeout(Duration::from_secs(1), diag).await.ok().and_then(Result::ok).unwrap_or_default();
    Ok(WorkerRun { out, status, diag })
}

/// Run in the worker between fork and exec: memory (address space), CPU
/// time, no files written, few open files, low priority, gone when Rave is,
/// no privileges gained through exec (`PR_SET_NO_NEW_PRIVS`), first in line
/// for the OOM killer (`oom_score_adj` 1000: when Rave's container, or the
/// host, runs out of memory, a worker goes before the server), and, where the
/// kernel lets an unprivileged process have its own user and network
/// namespaces, no network. This limits what a crash in the image decoders
/// can do but is not a full sandbox: the worker still runs as Rave's user
/// and can read what Rave can (see docs/attachment-search.md).
fn limit_child(memory: u64, cpu_secs: u64) -> std::io::Result<()> {
    // First, while a descriptor can still be opened (the child shares all of
    // Rave's; under RLIMIT_NOFILE below none would be free). Best effort
    // (raising it needs no privilege; /proc may be missing): a worker over
    // the memory the container has left is the one the kernel ends, not the
    // server. open/write/close only (fork-safe).
    // SAFETY: plain system calls on this process.
    unsafe {
        let fd = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if fd >= 0 {
            libc::write(fd, b"1000".as_ptr().cast(), 4);
            libc::close(fd);
        }
    }
    let set = |resource, value: u64| {
        let lim = libc::rlimit { rlim_cur: value as libc::rlim_t, rlim_max: value as libc::rlim_t };
        // SAFETY: setrlimit with a valid struct.
        if unsafe { libc::setrlimit(resource, &lim) } != 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    };
    set(libc::RLIMIT_AS, memory)?;
    set(libc::RLIMIT_CPU, cpu_secs)?;
    set(libc::RLIMIT_FSIZE, 0)?;
    set(libc::RLIMIT_CORE, 0)?;
    set(libc::RLIMIT_NOFILE, 64)?;
    // SAFETY: plain system calls on this process.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        // Tied to the spawning thread: a tokio worker thread, which lives as
        // long as the runtime (spawn from async code, not spawn_blocking).
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // Best effort: refused in many containers (seccomp) and on hosts that
        // restrict unprivileged user namespaces; the worker then keeps the
        // network, as before.
        libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_old_tika_language_list_is_named_with_what_to_set() {
        let bundled = |l: &str| ["eng", "swe", "deu"].contains(&l);
        assert_eq!(super::tika_langs_advice("  ", bundled), None);
        let a = super::tika_langs_advice("swe+deu", bundled).unwrap();
        assert!(a.contains("set OCR_LANGS=swe+deu"), "{a}");
        assert!(!a.contains("not in this image"), "{a}");
        let a = super::tika_langs_advice("pol+eng+osd", bundled).unwrap();
        assert!(a.contains("set OCR_LANGS=pol+eng") && a.contains("language data for pol (not in this image)"), "{a}");
        assert!(a.contains("(pol.traineddata)") && a.contains("OCR_TESSDATA"), "{a}");
    }

    use super::*;

    fn config() -> AppConfig {
        figment::Figment::new().extract().unwrap()
    }

    /// An `Ocr` whose "worker" is a shell script (`$0`... are ignored).
    fn shell(script: &str, tweak: impl FnOnce(&mut AppConfig)) -> Ocr {
        let mut c = config();
        tweak(&mut c);
        Ocr::new("/bin/sh".into(), vec!["-c".into(), script.into(), "sh".into()], "/nonexistent".into(), "swe+eng".into(), &c)
    }

    #[test]
    fn defaults_and_what_is_read() {
        let c = config();
        assert!(c.ocr_enabled);
        assert_eq!((c.ocr_langs.as_deref(), c.ocr_concurrency, c.ocr_max_pages), (None, 1, 20));
        let o = shell("cat", |_| {});
        assert!(o.allows("application/pdf", 10));
        assert!(o.allows("image/tiff", 2000), "fax pages are small");
        assert!(o.allows("image/jpeg", 30 * 1024) && !o.allows("image/jpeg", 30 * 1024 - 1), "logos are not");
        assert!(o.allows("image/webp", 100_000) && o.allows("IMAGE/PNG; name=a.png", 100_000));
        assert!(!o.allows("image/gif", 100_000) && !o.allows("application/msword", 10));
        // HEIC/HEIF with the `heic` feature, with the floor of other photos.
        assert_eq!(o.allows("image/heic", 100_000) && o.allows("Image/HEIF", 100_000), cfg!(feature = "heic"));
        assert!(!o.allows("image/heic", 1000));
        // JPEG 2000 in every build.
        assert!(o.allows("image/jp2", 100_000) && o.allows("image/j2c", 100_000) && !o.allows("image/jp2", 1000));
        assert_eq!(o.key().ends_with(HEIC_KEY), cfg!(feature = "heic"));
        assert!(!o.allows("application/pdf", c.ocr_max_bytes + 1));
        assert_eq!(normalize_langs(" swe, eng "), "swe+eng");
        assert_eq!(normalize_langs(""), "eng");
        let swe = Ocr::new("/bin/sh".into(), vec![], "/x".into(), "swe".into(), &config());
        assert_ne!(o.key(), swe.key(), "OCR_LANGS reads attachments again");
        let key = swe.key();
        assert!(swe.set_langs("eng+swe") && !swe.set_langs("eng+swe"));
        assert_ne!(swe.key(), key, "so do derived languages that change");
        assert_eq!(swe.langs(), "eng+swe");
    }

    #[test]
    fn heic_coming_alone_is_told_apart() {
        assert!(adds_only_heic("tika=off;builtin_ocr=1;langs=eng", "tika=off;builtin_ocr=1;langs=eng;heic=1"));
        assert!(!adds_only_heic("tika=off;builtin_ocr=1;langs=eng", "tika=off;builtin_ocr=1;langs=eng+swe;heic=1"), "languages too");
        assert!(!adds_only_heic("tika=off;builtin_ocr=1;langs=eng;heic=1", "tika=off;builtin_ocr=1;langs=eng;heic=1"));
        assert!(!adds_only_heic("tika=off;builtin_ocr=1;langs=eng;heic=1", "tika=off;builtin_ocr=1;langs=eng"), "HEIC dropped");
    }

    #[test]
    fn only_dropped_languages_skip_the_recheck() {
        let o = shell("cat", |_| {});
        o.set_langs("eng+swe+deu");
        let known = format!("tika=off;{}", o.key());
        o.set_langs("eng+deu");
        assert!(drops_only_languages(&known, &format!("tika=off;{}", o.key())));
        o.set_langs("deu+eng+swe");
        assert!(drops_only_languages(&known, &format!("tika=off;{}", o.key())), "order does not matter");
        o.set_langs("eng+swe+fin");
        assert!(!drops_only_languages(&known, &format!("tika=off;{}", o.key())), "a language added");
        o.set_langs("eng");
        assert!(!drops_only_languages(&known, &format!("tika=on;{}", o.key())), "something else changed too");
        assert!(!drops_only_languages("tika=off", "tika=off"), "no OCR languages");
    }

    #[tokio::test]
    async fn worker_protocol() {
        // The worker's stdout is the text (here: the input echoed back).
        let o = shell("cat", |_| {});
        assert_eq!(o.extract(b"Faktura  nr 12\n\n\nBelopp", "image/png", 1000).await.unwrap(), "Faktura nr 12\n\nBelopp");
        assert_eq!(o.extract(&b"x".repeat(5000), "application/pdf", 100).await.unwrap().len(), 100, "cut at the limit");
        // Its arguments, and nothing of Rave's environment.
        let o = shell("echo \"$*\"; env | grep -c SECRET_FOR_TEST || true", |_| {});
        unsafe { std::env::set_var("SECRET_FOR_TEST", "1") };
        let got = o.extract(b"", "application/pdf", 1000).await.unwrap();
        assert!(got.starts_with("ocr-worker --kind pdf --tessdata /nonexistent --langs swe+eng --max-pages 20 --budget-secs 45"), "{got}");
        assert!(got.ends_with('0'), "{got}");
        // Exit statuses.
        let o = shell("echo 'not an image' >&2; exit 65", |_| {});
        assert_eq!(o.extract(b"x", "image/png", 100).await, Err(OcrError::Unreadable("not an image".into())));
        // Much on stderr: still read to the end, the text kept.
        let o = shell("i=0; while [ $i -lt 2000 ]; do echo 'page: no image decoder for this filter' >&2; i=$((i+1)); done; echo text", |_| {});
        assert_eq!(o.extract(b"x", "application/pdf", 100).await.unwrap(), "text");
        let o = shell("exit 78", |_| {});
        assert!(matches!(o.extract(b"x", "image/png", 100).await, Err(OcrError::Failed(_))));
        assert!(matches!(o.extract(b"x", "application/zip", 100).await, Err(OcrError::Unreadable(_))));
    }

    #[tokio::test]
    async fn limits() {
        // Wall time: killed, and Rave goes on.
        let o = shell("sleep 30", |c| c.ocr_timeout_secs = 5);
        let started = std::time::Instant::now();
        assert_eq!(o.extract(b"x", "image/png", 100).await, Err(OcrError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(8));
        // Memory: an allocation over OCR_MEMORY_MB fails in the worker.
        let o = shell("head -c 300000000 /dev/zero | { x=$(cat); echo got ${#x}; }", |c| c.ocr_memory_mb = 128);
        let r = o.extract(b"x", "image/png", 100).await;
        assert!(!matches!(&r, Ok(t) if t.contains("300000000")), "{r:?}");
        // No files written.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("out");
        let o = shell(&format!("echo hi > {}; echo done", file.display()), |_| {});
        let _ = o.extract(b"x", "image/png", 100).await;
        assert_eq!(std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0), 0);
        // No privileges gained through exec.
        let o = shell("grep NoNewPrivs /proc/self/status", |_| {});
        assert_eq!(o.extract(b"x", "image/png", 100).await.unwrap().split_whitespace().collect::<Vec<_>>(), ["NoNewPrivs:", "1"]);
        // First in line for the OOM killer, before the server.
        let o = shell("cat /proc/self/oom_score_adj", |_| {});
        assert_eq!(o.extract(b"x", "image/png", 100).await.unwrap().trim(), "1000");
    }

    #[tokio::test]
    async fn concurrency_is_bounded() {
        let o = Arc::new(shell("sleep 1; echo ok", |c| c.ocr_concurrency = 1));
        let started = std::time::Instant::now();
        let (a, b) = tokio::join!(o.extract(b"", "image/png", 10), o.extract(b"", "image/png", 10));
        assert_eq!((a.unwrap(), b.unwrap()), ("ok".into(), "ok".into()));
        assert!(started.elapsed() >= Duration::from_secs(2), "one after the other");
    }

    #[tokio::test]
    async fn waiting_for_a_slot_is_busy_not_a_timeout() {
        let o = Arc::new(shell("sleep 1; echo ok", |c| {
            c.ocr_concurrency = 1;
            c.ocr_timeout_secs = 5;
        }));
        let soon = std::time::Instant::now() + Duration::from_millis(200);
        let (a, b) = tokio::join!(o.extract(b"", "image/png", 10), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            o.extract_by(b"", "image/png", 10, Some(soon)).await
        });
        assert_eq!((a, b), (Ok("ok".into()), Err(OcrError::Busy)), "queued past its deadline: never tried");
        // A slot that comes free in time: the worker then gets its full
        // timeout, even past the deadline.
        let deadline = std::time::Instant::now() + Duration::from_millis(1500);
        let (a, b) = tokio::join!(o.extract(b"", "image/png", 10), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            o.extract_by(b"", "image/png", 10, Some(deadline)).await
        });
        assert_eq!((a, b), (Ok("ok".into()), Ok("ok".into())));
        assert!(std::time::Instant::now() > deadline, "ran past the deadline");
    }

    #[test]
    fn tessdata_is_found_where_every_language_is() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("swe.traineddata"), b"x").unwrap();
        let d = dir.path().to_str().unwrap();
        assert_eq!(find_tessdata(Some(d), "swe"), Some(dir.path().to_path_buf()));
        assert_eq!(find_tessdata(Some(d), "swe+eng"), None, "eng missing");
    }
}
