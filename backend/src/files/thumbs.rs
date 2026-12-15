//! Thumbnails for the grid view of Files (issue #108), the rows and tiles
//! of its Mail attachments place (#115, kept as [`super::mail_thumbs`]
//! says; [`Source::Bytes`]) and anything else that shows files as tiles: at most [`SIZE`] pixels on the long side, made
//! on first view and kept per blob (so per version: a new version is a new
//! blob) under `files/thumbs`, removed with the blob (`store::remove_blobs`,
//! `store::sweep_orphans`). [`thumbnail`] makes one of a file on disk or of
//! bytes in memory (a mail attachment), by its type and name.
//!
//! - Pictures: the `image` crate, upright by the EXIF orientation, decoded
//!   through [`image_edit::decode`] (format from the content, dimensions
//!   checked before any pixel, capped allocations), at most [`MAX_RUNNING`]
//!   at once on the server. Kept as JPEG, or PNG with alpha.
//! - HEIC/HEIF pictures (iPhone photos, cargo feature `heic`) and the first
//!   page of PDFs: the OCR worker process ([`crate::ocr::render`], one
//!   worker per user and two in all, apart from the plain pictures' limit,
//!   so these never wait behind a PDF), never in the server. JPEG; a PDF
//!   page on white.
//! - Photoshop files (PSD/PSB): the composite image Photoshop stores, read
//!   by the worker as HEIC pictures are, the layers left out before (so
//!   only the flat picture counts against the size limit). A file saved
//!   without "Maximize compatibility" has none, and keeps its icon.
//! - JPEG 2000 files (JP2, J2K): read by the worker as HEIC pictures are,
//!   in every build.
//! - Office documents (issue #114, what the preview converts): converted to
//!   PDF by the office converter through the preview's own cache
//!   ([`crate::office_preview`], so opening the preview later does not
//!   convert again, and a preview already opened gives the thumbnail
//!   without a conversion), then page 1 as for a PDF. One conversion per
//!   user and [`MAX_OFFICE_RUNNING`] in all for thumbnails. Without a
//!   converter for the type: no thumbnail, and nothing remembered (one may
//!   be configured later). The converter busy (its wait queue full): an
//!   error [`is_busy`] knows, so the routes answer 503 with `Retry-After`
//!   ([`BUSY_RETRY_AFTER`]) and the browser asks again, where a 415 would
//!   keep the icon until the page is reloaded.
//! - Videos (MP4, QuickTime, WebM, Matroska): a frame by ffmpeg
//!   ([`crate::ocr::video`]) in a worker slot, where ffmpeg is installed;
//!   otherwise no thumbnail, and nothing remembered.
//!
//! A file that cannot be made smaller (not a picture, a PDF that is
//! encrypted, damaged or over the page limits, a document the converter
//! cannot read, no video ffmpeg reads) is remembered as an empty file, so it
//! is not tried again on every view; so is one the worker or the converter
//! failed on (out of time or memory, the converter unreachable or failing)
//! [`MAX_WORKER_TRIES`] times, counted in a file next to it.

use std::io::Cursor;
use std::path::Path;
use std::sync::LazyLock;

use image::{DynamicImage, ImageFormat};

use super::image_edit::{self, EditError};
use crate::ocr::{OcrError, pdf_thumb, render, video};
use crate::office_preview::{ConvertError, OfficePreview, looks_like, office_extension};

/// The long side of a thumbnail, pixels.
pub const SIZE: u32 = 256;
/// JPEG quality of a thumbnail.
const JPEG_QUALITY: u8 = 80;
/// Pictures larger than this (bytes) get no thumbnail.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Plain pictures being made into thumbnails at once on the server.
pub const MAX_RUNNING: usize = 2;
/// Worker or converter failures (time, memory, the converter unreachable)
/// after which a file has no thumbnail.
pub const MAX_WORKER_TRIES: u8 = 2;
/// Seconds the routes ask the browser to wait (`Retry-After`) when the
/// office converter is busy.
pub const BUSY_RETRY_AFTER: &str = "5";

/// The office converter is busy: no thumbnail now, but one may come later.
/// Carried in a `std::io::Error` (see [`is_busy`]).
#[derive(Debug)]
pub struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("office converter busy")
    }
}

impl std::error::Error for Busy {}

/// Whether an error of [`thumbnail`] means "busy, ask again later" rather
/// than a failure.
pub fn is_busy(e: &std::io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<Busy>())
}

/// Office documents being converted for thumbnails at once (one per user).
pub const MAX_OFFICE_RUNNING: usize = 2;

static RUNNING: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(MAX_RUNNING));
static OFFICE_RUNNING: LazyLock<render::UserGate> = LazyLock::new(|| render::UserGate::new(MAX_OFFICE_RUNNING));

/// A thumbnail: its bytes and their type.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

/// The type of thumbnail bytes as written by [`make`].
fn mime_of(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" }
}

/// Make the thumbnail of picture bytes (blocking).
pub fn make(data: &[u8]) -> Result<Thumb, EditError> {
    let (img, _) = image_edit::decode(data)?;
    let small = if img.width() > SIZE || img.height() > SIZE { img.thumbnail(SIZE, SIZE) } else { img };
    let failed = |e: image::ImageError| EditError::Failed(e.to_string());
    let mut out = Cursor::new(Vec::new());
    if small.color().has_alpha() {
        DynamicImage::ImageRgba8(small.to_rgba8()).write_to(&mut out, ImageFormat::Png).map_err(failed)?;
    } else {
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
        DynamicImage::ImageRgb8(small.to_rgb8()).write_with_encoder(enc).map_err(failed)?;
    }
    let bytes = out.into_inner();
    Ok(Thumb { mime: mime_of(&bytes), bytes })
}

/// What a thumbnail is made of.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    /// A file on disk (a Files blob): read only as far as needed.
    File(&'a Path),
    /// Bytes in memory (a mail attachment, a chat file).
    #[allow(dead_code, reason = "for mail attachments and chat files (#115)")]
    Bytes(&'a [u8]),
}

impl Source<'_> {
    async fn size(&self) -> std::io::Result<u64> {
        match self {
            Source::File(p) => Ok(tokio::fs::metadata(p).await?.len()),
            Source::Bytes(b) => Ok(b.len() as u64),
        }
    }

    /// Up to `n` bytes from the start.
    async fn head(&self, n: usize) -> std::io::Result<Vec<u8>> {
        match self {
            Source::File(p) => read_head(p, n).await,
            Source::Bytes(b) => Ok(b[..b.len().min(n)].to_vec()),
        }
    }

    async fn read(&self) -> std::io::Result<std::borrow::Cow<'_, [u8]>> {
        match self {
            Source::File(p) => Ok(tokio::fs::read(p).await?.into()),
            Source::Bytes(b) => Ok((*b).into()),
        }
    }
}

/// Who a thumbnail is made for, and the converter it may use.
pub struct Maker<'a> {
    /// The user hash: one worker, and one office conversion, at a time each.
    pub user: &'a str,
    /// The office converter (`OFFICE_CLI_URL`, `OFFICE_CONVERTER_URL`);
    /// without it Office documents have no thumbnail.
    pub office: Option<&'a OfficePreview>,
    /// Whether a converted PDF may be kept in the preview cache (not while
    /// the user is being deleted).
    pub may_cache: &'a (dyn Fn() -> bool + Send + Sync),
}

/// The thumbnail of `source`, a file of type `mime` named `name`, from the
/// cache at `cached` or made and kept there. Office documents (by type and
/// name, as the preview takes them) go to the converter, videos (by name or
/// type) to ffmpeg, anything else is a picture or PDF by its content.
/// `None`: none (not a type with thumbnails, no converter or ffmpeg for it,
/// too large, broken; or, for now, the worker failed). The office converter
/// busy: an error [`is_busy`] knows (nothing remembered).
pub async fn thumbnail(maker: &Maker<'_>, source: Source<'_>, mime: &str, name: &str, cached: &Path) -> std::io::Result<Option<Thumb>> {
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    if let Some(ext) = office_extension(mime, Some(name)) {
        return office_thumb(maker, source, ext, cached).await;
    }
    if video::is_video(mime, Some(name)) {
        return video_thumb(maker.user, source, cached).await;
    }
    let size = source.size().await?;
    picture_or_pdf(maker.user, source, size, cached).await
}

/// Whether [`thumbnail`] may give one for a file of this type and name
/// (pictures and PDFs by their content: `kind` from `files::kinds`).
pub fn may_have(kind: &str, mime: &str, name: &str, office: Option<&OfficePreview>) -> bool {
    match office_extension(mime, Some(name)) {
        Some(ext) => office.is_some_and(|o| o.handles(ext)),
        None if video::is_video(mime, Some(name)) => video::available(),
        None => matches!(kind, "images" | "pdf"),
    }
}

async fn picture_or_pdf(user: &str, source: Source<'_>, size: u64, cached: &Path) -> std::io::Result<Option<Thumb>> {
    // What it is, from its first bytes (`pdf_thumb::is_pdf` looks at 1 KB).
    let head = source.head(1024).await?;
    if render::is_psd(&head) {
        return psd(user, source, cached).await;
    }
    if size > MAX_BYTES {
        return Ok(None);
    }
    if render::is_heif(&head) || render::is_jpx(&head) || pdf_thumb::is_pdf(&head) {
        let pdf = pdf_thumb::is_pdf(&head);
        if !pdf && !render::converts(&head) {
            return Ok(None);
        }
        let slot = render::slot(user).await.map_err(|e| std::io::Error::other(e.to_string()))?;
        // Made by another request while this one waited.
        if let Some(t) = read_cached(cached).await? {
            return Ok(t);
        }
        let data = source.read().await?;
        return if pdf {
            in_worker(render::pdf_to_jpeg_in(&slot, &data, SIZE, JPEG_QUALITY).await, "PDF", cached).await
        } else {
            in_worker(render::picture_to_jpeg_in(&slot, &data, SIZE, JPEG_QUALITY).await, "HEIC or JPEG 2000 picture", cached).await
        };
    }
    let _permit = RUNNING.acquire().await.map_err(std::io::Error::other)?;
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    let data = source.read().await?.into_owned();
    let made = tokio::task::spawn_blocking(move || make(&data)).await.map_err(std::io::Error::other)?;
    let thumb = made.ok();
    write_cached(cached, thumb.as_ref().map_or(&[][..], |t| &t.bytes)).await;
    Ok(thumb)
}

/// A Photoshop file: its composite by the worker, the layers left out
/// first (so a large layered file is fine when its flat picture is not
/// over the worker's size limit).
async fn psd(user: &str, source: Source<'_>, cached: &Path) -> std::io::Result<Option<Thumb>> {
    let slot = render::slot(user).await.map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    let flat = match without_layers(source).await {
        Ok(Some(flat)) => flat,
        // Too large even without its layers: none, not remembered.
        Ok(None) => return Ok(None),
        Err(e) => {
            tracing::debug!(error = %e, "Files: a PSD file has no thumbnail");
            write_cached(cached, &[]).await;
            return Ok(None);
        }
    };
    in_worker(render::picture_to_jpeg_in(&slot, &flat, SIZE, JPEG_QUALITY).await, "PSD picture", cached).await
}

/// A PSD/PSB file without its layers (`ocr::psd::without_layers`), at
/// most the worker's size limit.
pub async fn without_layers(source: Source<'_>) -> std::io::Result<Option<Vec<u8>>> {
    match source {
        Source::File(path) => {
            let path = path.to_path_buf();
            tokio::task::spawn_blocking(move || crate::ocr::psd::without_layers(&mut std::fs::File::open(path)?, render::MAX_BYTES))
                .await
                .map_err(std::io::Error::other)?
        }
        Source::Bytes(b) => crate::ocr::psd::without_layers(&mut std::io::Cursor::new(b), render::MAX_BYTES),
    }
}

/// An Office document (sent to the converter as `ext`): its PDF from the
/// preview's cache or the converter, then page 1 by the worker.
async fn office_thumb(maker: &Maker<'_>, source: Source<'_>, ext: &'static str, cached: &Path) -> std::io::Result<Option<Thumb>> {
    // No converter for the type: the icon, and nothing remembered.
    let Some(office) = maker.office.filter(|o| o.handles(ext)) else {
        return Ok(None);
    };
    let size = source.size().await?;
    if size == 0 || size > office.max_bytes {
        return Ok(None);
    }
    let _turn = OFFICE_RUNNING.enter(maker.user).await.map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    let data = source.read().await?;
    // The converter goes by the content, not the name: an HTML file named
    // .doc is not sent (as for the preview).
    if !looks_like(ext, &data) {
        write_cached(cached, &[]).await;
        return Ok(None);
    }
    let started = std::time::Instant::now();
    let pdf = match office.pdf(maker.user, ext, &data, || (maker.may_cache)()).await {
        Ok(pdf) => pdf,
        Err(ConvertError::Unreadable(status)) => {
            tracing::debug!(status, ext, "Files: an Office document has no thumbnail (the converter cannot read it)");
            write_cached(cached, &[]).await;
            let _ = tokio::fs::remove_file(tries_path(cached)).await;
            return Ok(None);
        }
        // Not now: the caller answers "try again later"; nothing remembered.
        Err(ConvertError::Busy) => {
            tracing::debug!(ext, "Files: Office thumbnail later (the converter is busy)");
            return Err(std::io::Error::other(Busy));
        }
        // Not from here (cache-only previews, no converter for the type):
        // none, and nothing remembered.
        Err(e @ (ConvertError::NotCached | ConvertError::Unsupported)) => {
            tracing::debug!(error = %e, ext, "Files: no Office thumbnail for now");
            return Ok(None);
        }
        // Unreachable, timed out, failed: tried again, up to the limit.
        Err(e) => return failed_try(cached, "Office document", &e.to_string()).await,
    };
    drop(data);
    let converted_ms = started.elapsed().as_millis() as u64;
    let slot = render::slot(maker.user).await.map_err(|e| std::io::Error::other(e.to_string()))?;
    let made = render::pdf_to_jpeg_in(&slot, &pdf, SIZE, JPEG_QUALITY).await;
    tracing::debug!(ext, converted_ms, ms = started.elapsed().as_millis() as u64, "Files: Office thumbnail");
    in_worker(made, "Office document", cached).await
}

/// A video: a frame by ffmpeg, in a worker slot. Bytes are written to a
/// file next to the cache first (ffmpeg seeks in the file).
async fn video_thumb(user: &str, source: Source<'_>, cached: &Path) -> std::io::Result<Option<Thumb>> {
    if !video::available() {
        return Ok(None);
    }
    let slot = render::slot(user).await.map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    let started = std::time::Instant::now();
    let made = match source {
        Source::File(path) => video::frame_jpeg_in(&slot, path, SIZE).await,
        Source::Bytes(bytes) => {
            let tmp = TempFile::write(cached, bytes).await?;
            video::frame_jpeg_in(&slot, &tmp.0, SIZE).await
        }
    };
    tracing::debug!(ms = started.elapsed().as_millis() as u64, ok = made.is_ok(), "Files: video thumbnail");
    in_worker(made, "video", cached).await
}

/// A file next to the cache, removed when dropped.
struct TempFile(std::path::PathBuf);

impl TempFile {
    async fn write(cached: &Path, bytes: &[u8]) -> std::io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        use tokio::io::AsyncWriteExt;
        let dir = cached.parent().ok_or_else(|| std::io::Error::other("no directory"))?;
        tokio::fs::create_dir_all(dir).await?;
        let tmp = TempFile(dir.join(format!(".{}.in", uuid::Uuid::new_v4().simple())));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true).mode(0o600);
        let mut f = tokio::fs::OpenOptions::from(opts).open(&tmp.0).await?;
        f.write_all(bytes).await?;
        f.flush().await?;
        Ok(tmp)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Up to `n` bytes from the start of the file.
async fn read_head(path: &Path, n: usize) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await?;
    let mut head = Vec::with_capacity(n);
    file.take(n as u64).read_to_end(&mut head).await?;
    Ok(head)
}

/// The file counting the worker's failures on the thumbnail at `cached`.
pub fn tries_path(cached: &Path) -> std::path::PathBuf {
    let mut name = cached.file_name().unwrap_or_default().to_os_string();
    name.push(".tries");
    cached.with_file_name(name)
}

/// The thumbnail the worker made of a HEIC/HEIF picture, a PDF or a video (`what`).
/// A file it cannot read is remembered as none at once; one it failed on
/// (out of time or memory) after [`MAX_WORKER_TRIES`] failures, so a file
/// that always takes the worker's full time is not tried on every view.
async fn in_worker(made: Result<Vec<u8>, OcrError>, what: &str, cached: &Path) -> std::io::Result<Option<Thumb>> {
    let tries = tries_path(cached);
    match made {
        Ok(bytes) => {
            write_cached(cached, &bytes).await;
            let _ = tokio::fs::remove_file(&tries).await;
            Ok(Some(Thumb { mime: "image/jpeg", bytes }))
        }
        Err(OcrError::Unreadable(e)) => {
            tracing::debug!(error = %e, "Files: a {what} has no thumbnail");
            write_cached(cached, &[]).await;
            let _ = tokio::fs::remove_file(&tries).await;
            Ok(None)
        }
        Err(e) => failed_try(cached, what, &e.to_string()).await,
    }
}

/// A failure worth another try (the worker out of time or memory, the
/// converter unreachable or failing): counted next to `cached`, and after
/// [`MAX_WORKER_TRIES`] the file is remembered as having none.
async fn failed_try(cached: &Path, what: &str, error: &str) -> std::io::Result<Option<Thumb>> {
    let tries = tries_path(cached);
    let n = tokio::fs::read(&tries).await.ok().and_then(|b| b.first().copied()).unwrap_or(0).saturating_add(1);
    if n >= MAX_WORKER_TRIES {
        tracing::warn!(error, tries = n, "Files: the thumbnail of a {what} could not be made; not trying again");
        write_cached(cached, &[]).await;
        let _ = tokio::fs::remove_file(&tries).await;
    } else {
        tracing::warn!(error, "Files: the thumbnail of a {what} could not be made");
        write_cached(&tries, &[n]).await;
    }
    Ok(None)
}

/// `Some(None)`: remembered as no thumbnail; `None`: not made yet.
pub async fn read_cached(path: &Path) -> std::io::Result<Option<Option<Thumb>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) if bytes.is_empty() => Ok(Some(None)),
        Ok(bytes) => Ok(Some(Some(Thumb { mime: mime_of(&bytes), bytes }))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Keep a thumbnail (written aside and renamed, so a reader never sees half
/// of one). A failure only means it is made again next time.
pub async fn write_cached(path: &Path, bytes: &[u8]) {
    let Some(dir) = path.parent() else { return };
    if let Err(e) = tokio::fs::create_dir_all(dir).await {
        tracing::warn!(error = %e, "Files: could not make the thumbnail directory");
        return;
    }
    let tmp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    if tokio::fs::write(&tmp, bytes).await.is_ok() && tokio::fs::rename(&tmp, path).await.is_ok() {
        return;
    }
    let _ = tokio::fs::remove_file(&tmp).await;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A file's thumbnail as the grid asks for it, without an office
    /// converter (the size is the file's own: kept for the old calls).
    async fn thumb_of(user: &str, blob: &Path, _size: u64, cached: &Path) -> std::io::Result<Option<Thumb>> {
        thumbnail(&Maker { user, office: None, may_cache: &|| true }, Source::File(blob), "", "", cached).await
    }

    fn picture(w: u32, h: u32, alpha: bool, format: ImageFormat) -> Vec<u8> {
        let img = if alpha { DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(w, h, image::Rgba([255, 0, 0, 128]))) } else { DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([255, 0, 0]))) };
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn large_pictures_shrink_to_the_long_side_and_keep_their_shape() {
        let t = make(&picture(1024, 512, false, ImageFormat::Png)).unwrap();
        assert_eq!(t.mime, "image/jpeg");
        let img = image::load_from_memory(&t.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (SIZE, SIZE / 2));
    }

    #[test]
    fn small_pictures_stay_their_size_and_alpha_stays_png() {
        let t = make(&picture(40, 20, true, ImageFormat::Png)).unwrap();
        assert_eq!(t.mime, "image/png");
        let img = image::load_from_memory(&t.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (40, 20));
        assert!(img.color().has_alpha());
    }

    #[test]
    fn what_is_not_a_picture_is_refused() {
        assert!(matches!(make(b"hello"), Err(EditError::Unsupported)));
    }

    /// The worker, faked for all the tests here (it is set up once per test
    /// binary): input that starts with "%PDF-1.7 broken" is unreadable,
    /// "%PDF-1.7 crash" kills the worker, anything else gives the JPEG this
    /// returns. The real worker: tests/pdf_thumb_worker.rs.
    pub(crate) fn fake_worker() -> &'static [u8] {
        static JPEG: LazyLock<(tempfile::TempDir, Vec<u8>)> = LazyLock::new(|| {
            let dir = tempfile::TempDir::new().unwrap();
            let jpeg = picture(64, 48, false, ImageFormat::Jpeg);
            let path = dir.path().join("out.jpg");
            std::fs::write(&path, &jpeg).unwrap();
            let script = format!(
                "h=$(head -c 15); cat > /dev/null; case \"$h\" in '%PDF-1.7 broken') echo damaged >&2; exit 65;; '%PDF-1.7 crash') kill -9 $$;; esac; cat '{}'",
                path.display()
            );
            render::init_for_test("/bin/sh", &["-c", &script, "sh"]);
            (dir, jpeg)
        });
        &JPEG.1
    }

    #[tokio::test]
    async fn heic_thumbnails_come_from_the_worker() {
        let jpeg = fake_worker();
        let dir = tempfile::TempDir::new().unwrap();
        let blob = dir.path().join("blob");
        std::fs::write(&blob, crate::ocr::heif::tests::fixture("rotated.heic")).unwrap();
        let cached = dir.path().join("thumbs/ab/blob");
        let got = thumb_of("u", &blob, 1, &cached).await.unwrap();
        if render::available() {
            let t = got.unwrap();
            assert_eq!((t.mime, &t.bytes[..]), ("image/jpeg", jpeg));
            assert!(cached.is_file());
        } else {
            assert_eq!(got, None);
            assert!(!cached.exists(), "not remembered: a build with HEIC makes it");
        }
    }

    #[tokio::test]
    async fn pdf_thumbnails_come_from_the_worker_and_only_unreadable_ones_are_remembered() {
        let jpeg = fake_worker();
        let dir = tempfile::TempDir::new().unwrap();
        let file = |name: &str, data: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, data).unwrap();
            p
        };
        // Made and kept; the cache answers from then on.
        let pdf = file("pdf", &crate::ocr::pdf_thumb::tests::fixture("page.pdf"));
        let cached = dir.path().join("thumbs/ab/pdf");
        let t = thumb_of("u", &pdf, 1, &cached).await.unwrap().unwrap();
        assert_eq!((t.mime, &t.bytes[..]), ("image/jpeg", jpeg));
        assert_eq!(std::fs::read(&cached).unwrap(), jpeg);
        std::fs::remove_file(&pdf).unwrap();
        assert_eq!(thumb_of("u", &pdf, 1, &cached).await.unwrap(), Some(t));

        // Unreadable (encrypted, damaged, over the limits): remembered as none.
        let broken = file("broken", b"%PDF-1.7 broken");
        let none = dir.path().join("thumbs/cd/broken");
        assert_eq!(thumb_of("u", &broken, 15, &none).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);

        // The worker died (memory, time): the next view tries again, but
        // after the second failure it is remembered as none.
        let crash = file("crash", b"%PDF-1.7 crash");
        let later = dir.path().join("thumbs/ef/crash");
        assert_eq!(thumb_of("u", &crash, 14, &later).await.unwrap(), None);
        assert!(!later.exists());
        assert_eq!(std::fs::read(tries_path(&later)).unwrap(), [1]);
        assert_eq!(thumb_of("u", &crash, 14, &later).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&later).unwrap().len(), 0, "remembered as none");
        assert!(!tries_path(&later).exists());
        // A success after one failure clears the count.
        let flaky = file("flaky", &crate::ocr::pdf_thumb::tests::fixture("page.pdf"));
        let made = dir.path().join("thumbs/12/flaky");
        std::fs::create_dir_all(made.parent().unwrap()).unwrap();
        std::fs::write(tries_path(&made), [1]).unwrap();
        assert!(thumb_of("u", &flaky, 1, &made).await.unwrap().is_some());
        assert!(!tries_path(&made).exists());
    }

    /// A plain picture does not wait while the user's (or every) worker
    /// slot is taken by PDFs or HEIC pictures.
    #[tokio::test]
    async fn plain_pictures_do_not_wait_for_the_worker() {
        fake_worker();
        let busy = render::slot("busy-user").await.unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let blob = dir.path().join("blob");
        std::fs::write(&blob, picture(600, 300, false, ImageFormat::Png)).unwrap();
        let cached = dir.path().join("thumbs/ab/blob");
        let got = tokio::time::timeout(std::time::Duration::from_secs(10), thumb_of("busy-user", &blob, 1, &cached)).await;
        assert!(got.unwrap().unwrap().is_some());
        drop(busy);
    }

    #[tokio::test]
    async fn thumbnails_are_cached_and_failures_remembered() {
        let dir = tempfile::TempDir::new().unwrap();
        let blob = dir.path().join("blob");
        let cached = dir.path().join("thumbs/ab/blob");
        std::fs::write(&blob, picture(600, 300, false, ImageFormat::Jpeg)).unwrap();
        let first = thumb_of("u", &blob, 1, &cached).await.unwrap().unwrap();
        assert!(cached.is_file());
        // The cache answers even when the blob is gone.
        std::fs::remove_file(&blob).unwrap();
        assert_eq!(thumb_of("u", &blob, 1, &cached).await.unwrap(), Some(first));

        let text = dir.path().join("text");
        let none = dir.path().join("thumbs/cd/text");
        std::fs::write(&text, b"not a picture").unwrap();
        assert_eq!(thumb_of("u", &text, 13, &none).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);
        assert_eq!(thumb_of("u", &text, 13, &none).await.unwrap(), None);

        // Too large: not read at all (and not remembered).
        let large = dir.path().join("large");
        std::fs::File::create(&large).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(thumb_of("u", &large, MAX_BYTES + 1, &dir.path().join("thumbs/ef/x")).await.unwrap(), None);
        assert!(!dir.path().join("thumbs/ef/x").exists());
    }
    /// A stub office converter (`/forms/libreoffice/convert`) answering
    /// `status` and `body`; its URL and hit count.
    async fn converter(status: u16, body: Vec<u8>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let app = axum::Router::new().route(
            "/forms/libreoffice/convert",
            axum::routing::post(move || {
                let (h, body) = (h.clone(), body.clone());
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    (axum::http::StatusCode::from_u16(status).unwrap(), body)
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

    const USER: &str = "a1b2c3";
    const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

    fn office(url: &str, dir: &Path) -> OfficePreview {
        OfficePreview::new(url, dir.to_str().unwrap(), 1 << 20, std::time::Duration::from_secs(5), 1 << 20, 1).unwrap()
    }

    async fn office_thumb_of(p: Option<&OfficePreview>, data: &[u8], name: &str, cached: &Path) -> Option<Thumb> {
        thumbnail(&Maker { user: USER, office: p, may_cache: &|| true }, Source::Bytes(data), DOCX, name, cached).await.unwrap()
    }

    fn hits(h: &std::sync::atomic::AtomicUsize) -> usize {
        h.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn office_documents_go_through_the_converter_and_share_the_preview_cache() {
        let jpeg = fake_worker();
        let (url, n) = converter(200, crate::ocr::pdf_thumb::tests::fixture("page.pdf")).await;
        let dir = tempfile::TempDir::new().unwrap();
        let p = office(&url, dir.path());
        let doc = b"PK\x03\x04 a document".to_vec();
        let cached = dir.path().join("thumbs/ab/doc");
        let t0 = std::time::Instant::now();
        let t = office_thumb_of(Some(&p), &doc, "report.docx", &cached).await.unwrap();
        eprintln!("Office thumbnail through the stub converter in {} ms", t0.elapsed().as_millis());
        assert_eq!((t.mime, &t.bytes[..]), ("image/jpeg", jpeg));
        assert_eq!(std::fs::read(&cached).unwrap(), jpeg);
        assert_eq!(hits(&n), 1);
        // The PDF is in the preview's cache: the preview does not convert again.
        assert!(p.cache_path(USER, "docx", &doc).unwrap().is_file());
        assert!(p.pdf(USER, "docx", &doc, || true).await.unwrap().starts_with(b"%PDF-"));
        assert_eq!(hits(&n), 1);
        // And a document previewed first gets its thumbnail without a conversion.
        let other = b"PK\x03\x04 another document".to_vec();
        p.pdf(USER, "docx", &other, || true).await.unwrap();
        assert_eq!(hits(&n), 2);
        assert!(office_thumb_of(Some(&p), &other, "other.docx", &dir.path().join("thumbs/cd/other")).await.is_some());
        assert_eq!(hits(&n), 2);
        // A file of the same name that is no Office document: never sent, remembered as none.
        let html = dir.path().join("thumbs/ef/html");
        assert_eq!(office_thumb_of(Some(&p), b"<html>", "page.docx", &html).await, None);
        assert_eq!(std::fs::metadata(&html).unwrap().len(), 0);
        assert_eq!(hits(&n), 2);
    }

    #[tokio::test]
    async fn without_a_converter_office_documents_keep_their_icon_and_nothing_is_remembered() {
        fake_worker();
        let dir = tempfile::TempDir::new().unwrap();
        let cached = dir.path().join("thumbs/ab/doc");
        assert_eq!(office_thumb_of(None, b"PK\x03\x04 a document", "report.docx", &cached).await, None);
        assert!(!cached.exists() && !tries_path(&cached).exists(), "a converter configured later makes it");
        assert!(!may_have("docs", DOCX, "report.docx", None));
        // The type check the route makes first.
        let (url, n) = converter(200, b"%PDF-1.7".to_vec()).await;
        assert_eq!(hits(&n), 0);
        assert!(may_have("docs", DOCX, "report.docx", Some(&office(&url, dir.path()))));
        assert!(!may_have("other", "text/plain", "notes.txt", Some(&office(&url, dir.path()))));
    }

    #[tokio::test]
    async fn a_failing_converter_is_tried_twice_and_an_unreadable_document_once() {
        fake_worker();
        let dir = tempfile::TempDir::new().unwrap();
        // Unreachable (503): tried again on the next view, then remembered as none.
        let (down, down_hits) = converter(503, b"busy".to_vec()).await;
        let p = office(&down, dir.path());
        let cached = dir.path().join("thumbs/ab/down");
        let doc = b"PK\x03\x04 down";
        assert_eq!(office_thumb_of(Some(&p), doc, "a.docx", &cached).await, None);
        assert!(!cached.exists());
        assert_eq!(std::fs::read(tries_path(&cached)).unwrap(), [1]);
        assert_eq!(office_thumb_of(Some(&p), doc, "a.docx", &cached).await, None);
        assert_eq!(std::fs::metadata(&cached).unwrap().len(), 0, "remembered as none");
        assert!(!tries_path(&cached).exists());
        assert_eq!(office_thumb_of(Some(&p), doc, "a.docx", &cached).await, None);
        assert_eq!(hits(&down_hits), 2);
        // The converter cannot read it (422): remembered at once.
        let (bad, bad_hits) = converter(422, b"bad".to_vec()).await;
        let p = office(&bad, dir.path());
        let none = dir.path().join("thumbs/cd/bad");
        assert_eq!(office_thumb_of(Some(&p), b"PK\x03\x04 bad", "b.docx", &none).await, None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);
        assert!(!tries_path(&none).exists());
        assert_eq!(hits(&bad_hits), 1);
    }

    #[tokio::test]
    async fn a_busy_converter_is_an_error_to_retry_and_nothing_is_remembered() {
        fake_worker();
        let (url, n) = converter(200, crate::ocr::pdf_thumb::tests::fixture("page.pdf")).await;
        let dir = tempfile::TempDir::new().unwrap();
        let p = office(&url, dir.path());
        p.saturate_for_test();
        let cached = dir.path().join("thumbs/ab/busy");
        let maker = Maker { user: USER, office: Some(&p), may_cache: &|| true };
        let err = thumbnail(&maker, Source::Bytes(b"PK\x03\x04 busy"), DOCX, "busy.docx", &cached).await.unwrap_err();
        assert!(is_busy(&err), "{err}");
        assert!(!cached.exists() && !tries_path(&cached).exists(), "tried again when asked again");
        assert_eq!(hits(&n), 0);
        assert!(!is_busy(&std::io::Error::other("disk full")));
    }

    #[tokio::test]
    async fn videos_get_a_frame_only_where_ffmpeg_is() {
        fake_worker();
        let dir = tempfile::TempDir::new().unwrap();
        let maker = Maker { user: "u", office: None, may_cache: &|| true };
        if !video::available() {
            let blob = dir.path().join("blob");
            std::fs::write(&blob, b"not looked at").unwrap();
            let cached = dir.path().join("thumbs/ab/video");
            assert_eq!(thumbnail(&maker, Source::File(&blob), "video/mp4", "clip.mp4", &cached).await.unwrap(), None);
            assert!(!cached.exists(), "not remembered: installing ffmpeg makes it");
            assert!(!may_have("other", "video/mp4", "clip.mp4", None));
            eprintln!("skipped the frame: no ffmpeg on PATH");
            return;
        }
        assert!(may_have("other", "video/mp4", "clip.mp4", None));
        let (_clip_dir, clip) = video::tests::clip("mp4", 3).expect("a test clip");
        let cached = dir.path().join("thumbs/ab/video");
        let t0 = std::time::Instant::now();
        let t = thumbnail(&maker, Source::File(&clip), "video/mp4", "clip.mp4", &cached).await.unwrap().unwrap();
        eprintln!("video thumbnail in {} ms", t0.elapsed().as_millis());
        assert_eq!(t.mime, "image/jpeg");
        let img = image::load_from_memory(&t.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (SIZE, SIZE * 3 / 4));
        assert_eq!(std::fs::read(&cached).unwrap(), t.bytes);
        // From bytes (a mail attachment): through a file next to the cache, removed after.
        let bytes = std::fs::read(&clip).unwrap();
        let from_bytes = dir.path().join("thumbs/cd/video");
        assert!(thumbnail(&maker, Source::Bytes(&bytes), "application/octet-stream", "clip.mov", &from_bytes).await.unwrap().is_some());
        let left: Vec<_> = std::fs::read_dir(from_bytes.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("video")]);
        // No video at all: remembered as none at once.
        let junk = dir.path().join("thumbs/ef/junk");
        assert_eq!(thumbnail(&maker, Source::Bytes(b"no video"), "video/mp4", "junk.mp4", &junk).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&junk).unwrap().len(), 0);
    }
    #[tokio::test]
    async fn psd_files_go_to_the_worker_without_their_layers() {
        let jpeg = fake_worker();
        let dir = tempfile::TempDir::new().unwrap();
        let maker = Maker { user: "u", office: None, may_cache: &|| true };
        let psd = crate::ocr::psd::tests::fixture();
        let blob = dir.path().join("blob");
        std::fs::write(&blob, &psd).unwrap();
        let cached = dir.path().join("thumbs/ab/psd");
        let t = thumbnail(&maker, Source::File(&blob), "image/vnd.adobe.photoshop", "poster.psd", &cached).await.unwrap().unwrap();
        assert_eq!((t.mime, &t.bytes[..]), ("image/jpeg", jpeg));
        assert_eq!(std::fs::read(&cached).unwrap(), jpeg);
        // What the worker gets: the file less its 16 bytes of layers.
        let flat = without_layers(Source::Bytes(&psd)).await.unwrap().unwrap();
        assert_eq!(flat.len(), psd.len() - 16);
        // Layers that run past the end: damaged, remembered as none.
        let mut bad = psd.clone();
        bad[26 + 4 + 4 + 18..26 + 4 + 4 + 22].copy_from_slice(&u32::MAX.to_be_bytes());
        let none = dir.path().join("thumbs/cd/bad");
        assert_eq!(thumbnail(&maker, Source::Bytes(&bad), "image/vnd.adobe.photoshop", "bad.psd", &none).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);
    }
}
