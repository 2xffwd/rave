//! Thumbnails of pictures for the grid view of Files (issue #108) and the
//! rows and tiles of its Mail attachments place (#115, kept as
//! [`super::mail_thumbs`] says; [`Source::Bytes`]): at most
//! [`SIZE`] pixels on the long side, upright by the EXIF orientation, made
//! with the `image` crate on first view and kept per blob (so per version:
//! a new version is a new blob) under `files/thumbs`, removed with the blob
//! (`store::remove_blobs`, `store::sweep_orphans`).
//!
//! Decoding goes through [`image_edit::decode`] (format from the content,
//! dimensions checked before any pixel, capped allocations), at most
//! [`MAX_RUNNING`] at once on the server. HEIC/HEIF pictures (iPhone
//! photos, cargo feature `heic`) and the first page of PDFs are decoded by
//! the OCR worker process instead ([`crate::ocr::render`], one worker per
//! user and two in all, apart from the plain pictures' limit, so these never
//! wait behind a PDF), never in the server. A picture without alpha is kept
//! as JPEG, one with alpha as PNG, a PDF page as JPEG on white. A file that
//! cannot be made smaller (or a PDF that is encrypted, damaged or over the
//! page limits) is remembered as an empty file, so it is not decoded again
//! on every view; so is one the worker failed on (out of time or memory)
//! [`MAX_WORKER_TRIES`] times, counted in a file next to it.

use std::io::Cursor;
use std::path::Path;
use std::sync::LazyLock;

use image::{DynamicImage, ImageFormat};

use super::image_edit::{self, EditError};
use crate::ocr::{OcrError, pdf_thumb, render};

/// The long side of a thumbnail, pixels.
pub const SIZE: u32 = 256;
/// JPEG quality of a thumbnail.
const JPEG_QUALITY: u8 = 80;
/// Pictures larger than this (bytes) get no thumbnail.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Plain pictures being made into thumbnails at once on the server.
pub const MAX_RUNNING: usize = 2;
/// Worker failures (time, memory) after which a file has no thumbnail.
pub const MAX_WORKER_TRIES: u8 = 2;

static RUNNING: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(MAX_RUNNING));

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

/// Where the file a thumbnail is made of comes from: a blob on disk (Files)
/// or bytes already in memory (a mail attachment, fetched from IMAP).
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    /// The blob at `path`, of `size` bytes.
    Blob { path: &'a Path, size: u64 },
    Bytes(&'a [u8]),
}

impl Source<'_> {
    fn size(&self) -> u64 {
        match self {
            Source::Blob { size, .. } => *size,
            Source::Bytes(data) => data.len() as u64,
        }
    }

    /// Up to `n` bytes from the start.
    async fn head(&self, n: usize) -> std::io::Result<Vec<u8>> {
        match self {
            Source::Blob { path, .. } => read_head(path, n).await,
            Source::Bytes(data) => Ok(data[..data.len().min(n)].to_vec()),
        }
    }

    async fn read(&self) -> std::io::Result<Vec<u8>> {
        match self {
            Source::Blob { path, .. } => tokio::fs::read(path).await,
            Source::Bytes(data) => Ok(data.to_vec()),
        }
    }
}

/// The thumbnail of the blob at `blob` (of `size` bytes), from the cache at
/// `cached` or made and kept there, for `user` (the user hash: one worker
/// at a time each). `None`: the blob is no picture or PDF this server
/// reads, too large, or broken.
pub async fn get_or_make(user: &str, blob: &Path, size: u64, cached: &Path) -> std::io::Result<Option<Thumb>> {
    get_or_make_from(user, Source::Blob { path: blob, size }, cached).await
}

/// [`get_or_make`] for any [`Source`]: the one place that decides how a
/// file becomes a thumbnail (in the server, or in the worker), so Files and
/// mail attachments get the same kinds, limits and remembered failures.
pub async fn get_or_make_from(user: &str, src: Source<'_>, cached: &Path) -> std::io::Result<Option<Thumb>> {
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    if src.size() > MAX_BYTES {
        return Ok(None);
    }
    // What it is, from its first bytes (`pdf_thumb::is_pdf` looks at 1 KB).
    let head = src.head(1024).await?;
    if render::is_heif(&head) || pdf_thumb::is_pdf(&head) {
        let pdf = !render::is_heif(&head);
        if !pdf && !render::available() {
            return Ok(None);
        }
        let slot = match render::slot(user).await {
            Ok(s) => s,
            Err(e) => return Err(std::io::Error::other(e.to_string())),
        };
        // Made by another request while this one waited.
        if let Some(t) = read_cached(cached).await? {
            return Ok(t);
        }
        let data = src.read().await?;
        return if pdf {
            in_worker(render::pdf_to_jpeg_in(&slot, &data, SIZE, JPEG_QUALITY).await, "PDF", cached).await
        } else {
            in_worker(render::heic_to_jpeg_in(&slot, &data, SIZE, JPEG_QUALITY).await, "HEIC picture", cached).await
        };
    }
    let _permit = RUNNING.acquire().await.map_err(std::io::Error::other)?;
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    let data = src.read().await?;
    let made = tokio::task::spawn_blocking(move || make(&data)).await.map_err(std::io::Error::other)?;
    let thumb = made.ok();
    write_cached(cached, thumb.as_ref().map_or(&[][..], |t| &t.bytes)).await;
    Ok(thumb)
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

/// The thumbnail the worker made of a HEIC/HEIF picture or a PDF (`what`).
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
        Err(e) => {
            let n = tokio::fs::read(&tries).await.ok().and_then(|b| b.first().copied()).unwrap_or(0).saturating_add(1);
            if n >= MAX_WORKER_TRIES {
                tracing::warn!(error = %e, tries = n, "Files: the thumbnail of a {what} could not be made; not trying again");
                write_cached(cached, &[]).await;
                let _ = tokio::fs::remove_file(&tries).await;
            } else {
                tracing::warn!(error = %e, "Files: the thumbnail of a {what} could not be made");
                write_cached(&tries, &[n]).await;
            }
            Ok(None)
        }
    }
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
        let got = get_or_make("u", &blob, 1, &cached).await.unwrap();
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
        let t = get_or_make("u", &pdf, 1, &cached).await.unwrap().unwrap();
        assert_eq!((t.mime, &t.bytes[..]), ("image/jpeg", jpeg));
        assert_eq!(std::fs::read(&cached).unwrap(), jpeg);
        std::fs::remove_file(&pdf).unwrap();
        assert_eq!(get_or_make("u", &pdf, 1, &cached).await.unwrap(), Some(t));

        // Unreadable (encrypted, damaged, over the limits): remembered as none.
        let broken = file("broken", b"%PDF-1.7 broken");
        let none = dir.path().join("thumbs/cd/broken");
        assert_eq!(get_or_make("u", &broken, 15, &none).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);

        // The worker died (memory, time): the next view tries again, but
        // after the second failure it is remembered as none.
        let crash = file("crash", b"%PDF-1.7 crash");
        let later = dir.path().join("thumbs/ef/crash");
        assert_eq!(get_or_make("u", &crash, 14, &later).await.unwrap(), None);
        assert!(!later.exists());
        assert_eq!(std::fs::read(tries_path(&later)).unwrap(), [1]);
        assert_eq!(get_or_make("u", &crash, 14, &later).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&later).unwrap().len(), 0, "remembered as none");
        assert!(!tries_path(&later).exists());
        // A success after one failure clears the count.
        let flaky = file("flaky", &crate::ocr::pdf_thumb::tests::fixture("page.pdf"));
        let made = dir.path().join("thumbs/12/flaky");
        std::fs::create_dir_all(made.parent().unwrap()).unwrap();
        std::fs::write(tries_path(&made), [1]).unwrap();
        assert!(get_or_make("u", &flaky, 1, &made).await.unwrap().is_some());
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
        let got = tokio::time::timeout(std::time::Duration::from_secs(10), get_or_make("busy-user", &blob, 1, &cached)).await;
        assert!(got.unwrap().unwrap().is_some());
        drop(busy);
    }

    #[tokio::test]
    async fn thumbnails_are_cached_and_failures_remembered() {
        let dir = tempfile::TempDir::new().unwrap();
        let blob = dir.path().join("blob");
        let cached = dir.path().join("thumbs/ab/blob");
        std::fs::write(&blob, picture(600, 300, false, ImageFormat::Jpeg)).unwrap();
        let first = get_or_make("u", &blob, 1, &cached).await.unwrap().unwrap();
        assert!(cached.is_file());
        // The cache answers even when the blob is gone.
        std::fs::remove_file(&blob).unwrap();
        assert_eq!(get_or_make("u", &blob, 1, &cached).await.unwrap(), Some(first));

        let text = dir.path().join("text");
        let none = dir.path().join("thumbs/cd/text");
        std::fs::write(&text, b"not a picture").unwrap();
        assert_eq!(get_or_make("u", &text, 13, &none).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);
        assert_eq!(get_or_make("u", &text, 13, &none).await.unwrap(), None);

        // Too large: not read at all.
        assert_eq!(get_or_make("u", &dir.path().join("missing"), MAX_BYTES + 1, &dir.path().join("thumbs/ef/x")).await.unwrap(), None);
    }
}
