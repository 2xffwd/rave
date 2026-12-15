//! Thumbnails of pictures for the grid view of Files (issue #108): at most
//! [`SIZE`] pixels on the long side, upright by the EXIF orientation, made
//! with the `image` crate on first view and kept per blob (so per version:
//! a new version is a new blob) under `files/thumbs`, removed with the blob
//! (`store::remove_blobs`, `store::sweep_orphans`).
//!
//! Decoding goes through [`image_edit::decode`] (format from the content,
//! dimensions checked before any pixel, capped allocations), at most
//! [`MAX_RUNNING`] at once on the server. HEIC/HEIF pictures (iPhone
//! photos, cargo feature `heic`) and the first page of PDFs are decoded by
//! the OCR worker process instead ([`crate::ocr::render`]), never in the
//! server. A picture without alpha is kept as JPEG, one with alpha as PNG,
//! a PDF page as JPEG on white. A file that cannot be made smaller (or a
//! PDF that is encrypted, damaged or over the page limits) is remembered
//! as an empty file, so it is not decoded again on every view; a worker
//! that failed or ran out of time leaves nothing, so the next view tries
//! again.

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
/// Thumbnails being made at once on the server.
pub const MAX_RUNNING: usize = 2;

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

/// The thumbnail of the blob at `blob` (of `size` bytes), from the cache at
/// `cached` or made and kept there. `None`: the blob is no picture or PDF
/// this server reads, too large, or broken.
pub async fn get_or_make(blob: &Path, size: u64, cached: &Path) -> std::io::Result<Option<Thumb>> {
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    if size > MAX_BYTES {
        return Ok(None);
    }
    let _permit = RUNNING.acquire().await.map_err(std::io::Error::other)?;
    // Made by another request while this one waited.
    if let Some(t) = read_cached(cached).await? {
        return Ok(t);
    }
    let data = tokio::fs::read(blob).await?;
    if render::is_heif(&data) {
        if !render::available() {
            return Ok(None);
        }
        return in_worker(render::heic_to_jpeg(&data, SIZE, JPEG_QUALITY).await, "HEIC picture", cached).await;
    }
    if pdf_thumb::is_pdf(&data) {
        return in_worker(render::pdf_to_jpeg(&data, SIZE, JPEG_QUALITY).await, "PDF", cached).await;
    }
    let made = tokio::task::spawn_blocking(move || make(&data)).await.map_err(std::io::Error::other)?;
    let thumb = made.ok();
    write_cached(cached, thumb.as_ref().map_or(&[][..], |t| &t.bytes)).await;
    Ok(thumb)
}

/// The thumbnail the worker made of a HEIC/HEIF picture or a PDF (`what`).
/// A file it cannot read is remembered as none; a worker that failed (out
/// of time or memory) or a build without HEIC remembers nothing, so it is
/// tried again.
async fn in_worker(made: Result<Vec<u8>, OcrError>, what: &str, cached: &Path) -> std::io::Result<Option<Thumb>> {
    match made {
        Ok(bytes) => {
            write_cached(cached, &bytes).await;
            Ok(Some(Thumb { mime: "image/jpeg", bytes }))
        }
        Err(OcrError::Unreadable(e)) => {
            tracing::debug!(error = %e, "Files: a {what} has no thumbnail");
            write_cached(cached, &[]).await;
            Ok(None)
        }
        Err(e) => {
            tracing::warn!(error = %e, "Files: the thumbnail of a {what} could not be made");
            Ok(None)
        }
    }
}

/// `Some(None)`: remembered as no thumbnail; `None`: not made yet.
async fn read_cached(path: &Path) -> std::io::Result<Option<Option<Thumb>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) if bytes.is_empty() => Ok(Some(None)),
        Ok(bytes) => Ok(Some(Some(Thumb { mime: mime_of(&bytes), bytes }))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Keep a thumbnail (written aside and renamed, so a reader never sees half
/// of one). A failure only means it is made again next time.
async fn write_cached(path: &Path, bytes: &[u8]) {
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
mod tests {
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
    fn fake_worker() -> &'static [u8] {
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
        let got = get_or_make(&blob, 1, &cached).await.unwrap();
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
        let t = get_or_make(&pdf, 1, &cached).await.unwrap().unwrap();
        assert_eq!((t.mime, &t.bytes[..]), ("image/jpeg", jpeg));
        assert_eq!(std::fs::read(&cached).unwrap(), jpeg);
        std::fs::remove_file(&pdf).unwrap();
        assert_eq!(get_or_make(&pdf, 1, &cached).await.unwrap(), Some(t));

        // Unreadable (encrypted, damaged, over the limits): remembered as none.
        let broken = file("broken", b"%PDF-1.7 broken");
        let none = dir.path().join("thumbs/cd/broken");
        assert_eq!(get_or_make(&broken, 15, &none).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);

        // The worker died (memory, time): nothing kept, the next view tries again.
        let crash = file("crash", b"%PDF-1.7 crash");
        let later = dir.path().join("thumbs/ef/crash");
        assert_eq!(get_or_make(&crash, 14, &later).await.unwrap(), None);
        assert!(!later.exists());
    }

    #[tokio::test]
    async fn thumbnails_are_cached_and_failures_remembered() {
        let dir = tempfile::TempDir::new().unwrap();
        let blob = dir.path().join("blob");
        let cached = dir.path().join("thumbs/ab/blob");
        std::fs::write(&blob, picture(600, 300, false, ImageFormat::Jpeg)).unwrap();
        let first = get_or_make(&blob, 1, &cached).await.unwrap().unwrap();
        assert!(cached.is_file());
        // The cache answers even when the blob is gone.
        std::fs::remove_file(&blob).unwrap();
        assert_eq!(get_or_make(&blob, 1, &cached).await.unwrap(), Some(first));

        let text = dir.path().join("text");
        let none = dir.path().join("thumbs/cd/text");
        std::fs::write(&text, b"not a picture").unwrap();
        assert_eq!(get_or_make(&text, 13, &none).await.unwrap(), None);
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0);
        assert_eq!(get_or_make(&text, 13, &none).await.unwrap(), None);

        // Too large: not read at all.
        assert_eq!(get_or_make(&dir.path().join("missing"), MAX_BYTES + 1, &dir.path().join("thumbs/ef/x")).await.unwrap(), None);
    }
}
