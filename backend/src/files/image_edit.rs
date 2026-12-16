//! Quick edits of a picture (issue #107): rotate, flip, resize and crop,
//! done here with the `image` crate on a file of My files (a new version)
//! or a mail attachment saved to Files (a copy). The picture is turned
//! upright by its EXIF orientation first, as browsers show it.
//!
//! Drawing (#121): the browser draws the marks (pen, arrows, shapes, text)
//! on a transparent PNG the size of the picture at that step, laid over it
//! here ([`ImageOp::Overlay`]); a box that hides personal details is
//! [`ImageOp::Pixelate`], done here on the picture's own pixels, so what was
//! under it is not in the saved file. As with every edit, the file is
//! written anew without its metadata (EXIF, GPS).
//!
//! Decoding is guarded: the format comes from the content, the header's
//! dimensions are checked before any pixel is decoded ([`MAX_PIXELS`],
//! [`MAX_SIDE`]), the decoder's allocations are capped, and only
//! [`MAX_RUNNING`] edits run at once on the server, so a hostile picture
//! cannot take the server's memory.
//!
//! JPEG stays JPEG (quality [`JPEG_QUALITY`]), PNG, WebP (lossless) and TIFF
//! stay what they were. A GIF is saved as PNG (an animation would keep only
//! its first frame), as a new file next to the original.

use std::io::Cursor;
use std::sync::LazyLock;

use base64::Engine;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};
use serde::Deserialize;

/// The most pixels a picture to edit may have (a 50-megapixel photo).
pub const MAX_PIXELS: u64 = 50_000_000;
/// The longest side a picture to edit may have.
pub const MAX_SIDE: u32 = 30_000;
/// Steps in one edit at most.
pub const MAX_OPS: usize = 100;
/// The largest overlay of drawn marks, as PNG bytes (base64 in the request).
pub const MAX_OVERLAY_BYTES: usize = 24 << 20;
/// The largest request body of an edit: overlays in base64 and the rest.
pub const REQUEST_LIMIT: usize = MAX_OVERLAY_BYTES / 3 * 4 + (1 << 20);
/// A pixelated box's blocks: the picture's long side over this, at least
/// [`MIN_BLOCK`] pixels (the browser's preview uses the same).
pub const BLOCKS_PER_LONG_SIDE: f64 = 64.0;
/// The smallest block of a pixelated box, in pixels.
pub const MIN_BLOCK: u32 = 4;
/// The smallest side a resize or crop leaves.
const MIN_SIDE: u32 = 1;
/// JPEG quality of a saved edit.
pub const JPEG_QUALITY: u8 = 90;
/// Edits decoding at once on the server.
pub const MAX_RUNNING: usize = 2;

static RUNNING: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(MAX_RUNNING));

/// One step, applied in order to the result of the one before.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum ImageOp {
    /// A quarter turn anticlockwise.
    RotateLeft,
    /// A quarter turn clockwise.
    RotateRight,
    /// Mirrored left to right.
    FlipHorizontal,
    /// Mirrored top to bottom.
    FlipVertical,
    /// Smaller, keeping the proportions: the longest side at most
    /// `max_side` pixels, or `percent` (1–100) of the size. Never larger.
    Resize {
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        max_side: Option<u32>,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        percent: Option<f64>,
    },
    /// The part kept, as fractions (0–1) of the picture as it is at this
    /// step: left, top, width, height.
    Crop { x: f64, y: f64, width: f64, height: f64 },
    /// A box (fractions as [`ImageOp::Crop`]) made of coarse blocks, each the
    /// average of the pixels under it, to hide what is there (#121).
    Pixelate { x: f64, y: f64, width: f64, height: f64 },
    /// Marks drawn in the browser (#121): a PNG (base64) with transparency,
    /// laid over the picture as it is at this step (scaled to its size).
    Overlay { png: String },
}

#[derive(Debug, PartialEq)]
pub enum EditError {
    /// Not a picture this server reads (HEIC, SVG, broken data).
    Unsupported,
    /// Larger than [`MAX_PIXELS`] / [`MAX_SIDE`].
    TooLarge,
    /// A step that makes no sense (no steps, a crop outside the picture).
    BadOps(String),
    /// The picture could not be decoded or written.
    Failed(String),
}

/// What an edit made.
#[derive(Debug)]
pub struct Edited {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
    /// Written in another format than the original's (GIF as PNG): a new
    /// file next to it, not a version.
    pub converted: bool,
}

impl Edited {
    pub fn mime(&self) -> &'static str {
        self.format.to_mime_type()
    }

    pub fn extension(&self) -> &'static str {
        match self.format {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Png => "png",
            ImageFormat::WebP => "webp",
            ImageFormat::Tiff => "tif",
            _ => "png",
        }
    }
}

/// The steps checked before any decoding (so a bad request costs nothing).
pub fn check_ops(ops: &[ImageOp]) -> Result<(), EditError> {
    if ops.is_empty() {
        return Err(EditError::BadOps("No steps".into()));
    }
    if ops.len() > MAX_OPS {
        return Err(EditError::BadOps(format!("At most {MAX_OPS} steps")));
    }
    for op in ops {
        match *op {
            ImageOp::Resize { max_side, percent } => match (max_side, percent) {
                (Some(m), None) if m >= MIN_SIDE => {}
                (None, Some(p)) if p.is_finite() && p > 0.0 && p <= 100.0 => {}
                _ => return Err(EditError::BadOps("A resize takes max_side (pixels) or percent (1-100)".into())),
            },
            ImageOp::Crop { x, y, width, height } | ImageOp::Pixelate { x, y, width, height } => {
                let ok = [x, y, width, height].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    && width > 0.0
                    && height > 0.0
                    && x + width <= 1.0 + 1e-6
                    && y + height <= 1.0 + 1e-6;
                if !ok {
                    return Err(EditError::BadOps("A crop or pixelated box is fractions of the picture, inside it".into()));
                }
            }
            ImageOp::Overlay { ref png } if png.is_empty() || png.len() > MAX_OVERLAY_BYTES / 3 * 4 + 4 => {
                return Err(EditError::BadOps(format!("An overlay is a PNG of at most {} MB", MAX_OVERLAY_BYTES >> 20)));
            }
            _ => {}
        }
    }
    Ok(())
}

fn limits(max_side: u32, max_pixels: u64) -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(max_side);
    l.max_image_height = Some(max_side);
    // 8-bit RGBA at the pixel limit and some room for the decoder (a
    // 16-bit picture gets half the pixels).
    l.max_alloc = Some(max_pixels * 4 + (64 << 20).min(max_pixels * 4));
    l
}

fn decode_error(e: image::ImageError) -> EditError {
    match e {
        image::ImageError::Limits(_) => EditError::TooLarge,
        image::ImageError::Unsupported(_) => EditError::Unsupported,
        e => EditError::Failed(e.to_string()),
    }
}

/// Decode `data` (any size up to the limits), upright by its EXIF orientation.
pub fn decode(data: &[u8]) -> Result<(DynamicImage, ImageFormat), EditError> {
    decode_within(data, MAX_SIDE, MAX_PIXELS)
}

/// [`decode`] with limits of the caller's: at most `max_side` pixels a side
/// and `max_pixels` in all, checked from the header before any pixel is
/// decoded ([`EditError::TooLarge`] otherwise), and the decoder's
/// allocations capped to match.
pub fn decode_within(data: &[u8], max_side: u32, max_pixels: u64) -> Result<(DynamicImage, ImageFormat), EditError> {
    let reader = ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|e| EditError::Failed(e.to_string()))?;
    let format = match reader.format() {
        Some(f @ (ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Tiff | ImageFormat::Gif)) => f,
        _ => return Err(EditError::Unsupported),
    };
    let mut reader = reader;
    reader.limits(limits(max_side, max_pixels));
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(EditError::Failed("The picture is empty".into()));
    }
    if w > max_side || h > max_side || u64::from(w) * u64::from(h) > max_pixels {
        return Err(EditError::TooLarge);
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    img.apply_orientation(orientation);
    Ok((img, format))
}

/// The steps on a decoded picture.
pub fn apply(mut img: DynamicImage, ops: &[ImageOp]) -> Result<DynamicImage, EditError> {
    for op in ops {
        img = match op {
            ImageOp::RotateLeft => img.rotate270(),
            ImageOp::RotateRight => img.rotate90(),
            ImageOp::FlipHorizontal => img.fliph(),
            ImageOp::FlipVertical => img.flipv(),
            &ImageOp::Resize { max_side, percent } => {
                let (w, h) = (img.width(), img.height());
                let long = w.max(h);
                let scale = match (max_side, percent) {
                    (Some(m), _) => f64::from(m) / f64::from(long),
                    (_, Some(p)) => p / 100.0,
                    _ => 1.0,
                };
                if scale >= 1.0 {
                    img
                } else {
                    let nw = ((f64::from(w) * scale).round() as u32).max(MIN_SIDE);
                    let nh = ((f64::from(h) * scale).round() as u32).max(MIN_SIDE);
                    img.resize_exact(nw, nh, image::imageops::FilterType::Lanczos3)
                }
            }
            &ImageOp::Crop { x, y, width, height } => {
                let (left, top, cw, ch) = pixel_box(&img, x, y, width, height);
                img.crop_imm(left, top, cw, ch)
            }
            &ImageOp::Pixelate { x, y, width, height } => {
                let (left, top, cw, ch) = pixel_box(&img, x, y, width, height);
                pixelate(img, left, top, cw, ch)
            }
            ImageOp::Overlay { png } => overlay(img, png)?,
        };
    }
    Ok(img)
}

/// A box of fractions in pixels of `img`: left, top, width, height (inside it, at least a pixel).
fn pixel_box(img: &DynamicImage, x: f64, y: f64, width: f64, height: f64) -> (u32, u32, u32, u32) {
    let (w, h) = (f64::from(img.width()), f64::from(img.height()));
    let left = ((x * w).round() as u32).min(img.width() - 1);
    let top = ((y * h).round() as u32).min(img.height() - 1);
    let cw = ((width * w).round() as u32).clamp(MIN_SIDE, img.width() - left);
    let ch = ((height * h).round() as u32).clamp(MIN_SIDE, img.height() - top);
    (left, top, cw, ch)
}

/// The side of a pixelated box's blocks on a `width`×`height` picture.
pub fn block_size(width: u32, height: u32) -> u32 {
    ((f64::from(width.max(height)) / BLOCKS_PER_LONG_SIDE).ceil() as u32).max(MIN_BLOCK)
}

/// The picture as 8-bit RGBA to draw on, and whether it had alpha (16-bit
/// and grey pictures become 8-bit colour: marks have colour).
fn to_canvas(img: DynamicImage) -> (RgbaImage, bool) {
    let alpha = img.color().has_alpha();
    let rgba = match img {
        DynamicImage::ImageRgba8(i) => i,
        other => other.to_rgba8(),
    };
    (rgba, alpha)
}

fn from_canvas(rgba: RgbaImage, alpha: bool) -> DynamicImage {
    let img = DynamicImage::ImageRgba8(rgba);
    if alpha { img } else { DynamicImage::ImageRgb8(img.to_rgb8()) }
}

/// The box's pixels replaced by blocks of their average (grid from the
/// picture's top left, so the blocks line up with the browser's preview).
/// Nothing of what was under a block but its average colour is left.
fn pixelate(img: DynamicImage, left: u32, top: u32, width: u32, height: u32) -> DynamicImage {
    let block = block_size(img.width(), img.height());
    let (mut c, alpha) = to_canvas(img);
    let (right, bottom) = (left + width, top + height);
    let mut by = top - top % block;
    while by < bottom {
        let (y0, y1) = (by.max(top), (by + block).min(bottom));
        let mut bx = left - left % block;
        while bx < right {
            let (x0, x1) = (bx.max(left), (bx + block).min(right));
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    for (s, v) in sum.iter_mut().zip(c.get_pixel(x, y).0) {
                        *s += u64::from(v);
                    }
                }
            }
            let n = u64::from((x1 - x0) * (y1 - y0));
            let avg = image::Rgba(sum.map(|s| ((s + n / 2) / n) as u8));
            for y in y0..y1 {
                for x in x0..x1 {
                    c.put_pixel(x, y, avg);
                }
            }
            bx += block;
        }
        by += block;
    }
    from_canvas(c, alpha)
}

/// The marks (a PNG with transparency, base64) laid over the picture,
/// scaled to its size when the browser drew them smaller.
fn overlay(img: DynamicImage, png: &str) -> Result<DynamicImage, EditError> {
    let bad = |m: &str| EditError::BadOps(m.to_string());
    let data = base64::engine::general_purpose::STANDARD.decode(png.trim()).map_err(|_| bad("An overlay is a base64 PNG"))?;
    if data.len() > MAX_OVERLAY_BYTES {
        return Err(bad("The overlay is too large"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(&data), ImageFormat::Png);
    reader.limits(limits(MAX_SIDE, MAX_PIXELS));
    let marks = reader.decode().map_err(|e| match e {
        image::ImageError::Limits(_) => EditError::TooLarge,
        _ => bad("The overlay is not a PNG"),
    })?;
    if u64::from(marks.width()) * u64::from(marks.height()) > MAX_PIXELS {
        return Err(EditError::TooLarge);
    }
    let (w, h) = (img.width(), img.height());
    let marks = if (marks.width(), marks.height()) == (w, h) { marks.to_rgba8() } else { marks.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgba8() };
    let (mut c, alpha) = to_canvas(img);
    image::imageops::overlay(&mut c, &marks, 0, 0);
    Ok(from_canvas(c, alpha))
}

/// `img` in `format` (a GIF as PNG).
pub fn encode(img: &DynamicImage, format: ImageFormat) -> Result<(Vec<u8>, ImageFormat), EditError> {
    let failed = |e: image::ImageError| EditError::Failed(e.to_string());
    let mut out = Cursor::new(Vec::new());
    let written = match format {
        ImageFormat::Jpeg => {
            // JPEG has no alpha and no 16 bits.
            let rgb: DynamicImage = if img.color().has_color() { DynamicImage::ImageRgb8(img.to_rgb8()) } else { DynamicImage::ImageLuma8(img.to_luma8()) };
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
            rgb.write_with_encoder(enc).map_err(failed)?;
            ImageFormat::Jpeg
        }
        ImageFormat::WebP => {
            // The WebP encoder takes 8-bit RGB(A) only.
            let rgba = if img.color().has_alpha() { DynamicImage::ImageRgba8(img.to_rgba8()) } else { DynamicImage::ImageRgb8(img.to_rgb8()) };
            rgba.write_with_encoder(image::codecs::webp::WebPEncoder::new_lossless(&mut out)).map_err(failed)?;
            ImageFormat::WebP
        }
        ImageFormat::Tiff => {
            img.write_to(&mut out, ImageFormat::Tiff).map_err(failed)?;
            ImageFormat::Tiff
        }
        _ => {
            img.write_to(&mut out, ImageFormat::Png).map_err(failed)?;
            ImageFormat::Png
        }
    };
    Ok((out.into_inner(), written))
}

/// Decode, edit and encode (blocking: call on a blocking thread).
pub fn edit(data: &[u8], ops: &[ImageOp]) -> Result<Edited, EditError> {
    check_ops(ops)?;
    let (img, format) = decode(data)?;
    let img = apply(img, ops)?;
    let (bytes, written) = encode(&img, format)?;
    Ok(Edited { bytes, format: written, converted: written != format })
}

/// [`edit`] on a blocking thread, [`MAX_RUNNING`] at once on the server.
pub async fn edit_guarded(data: Vec<u8>, ops: Vec<ImageOp>) -> Result<Edited, EditError> {
    check_ops(&ops)?;
    let _permit = RUNNING.acquire().await.map_err(|e| EditError::Failed(e.to_string()))?;
    tokio::task::spawn_blocking(move || edit(&data, &ops)).await.map_err(|e| EditError::Failed(e.to_string()))?
}

/// The name of an edit saved in another format: `photo.gif` → `photo.png`.
pub fn converted_name(name: &str, ext: &str) -> String {
    let stem = match name.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s,
        _ => name,
    };
    format!("{stem}.{ext}")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::{GenericImageView, Rgb, RgbImage, Rgba, RgbaImage};

    /// 4×2: left half red, right half blue, top-left pixel green.
    fn sample() -> DynamicImage {
        let mut i = RgbImage::from_fn(4, 2, |x, _| if x < 2 { Rgb([255, 0, 0]) } else { Rgb([0, 0, 255]) });
        i.put_pixel(0, 0, Rgb([0, 255, 0]));
        DynamicImage::ImageRgb8(i)
    }

    fn png(img: &DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn px(img: &DynamicImage, x: u32, y: u32) -> [u8; 3] {
        img.to_rgb8().get_pixel(x, y).0
    }

    #[test]
    fn rotations_turn_the_picture_and_swap_its_sides() {
        let r = apply(sample(), &[ImageOp::RotateRight]).unwrap();
        assert_eq!((r.width(), r.height()), (2, 4));
        // Clockwise: the top-left corner goes to the top right.
        assert_eq!(px(&r, 1, 0), [0, 255, 0]);
        let l = apply(sample(), &[ImageOp::RotateLeft]).unwrap();
        assert_eq!((l.width(), l.height()), (2, 4));
        assert_eq!(px(&l, 0, 3), [0, 255, 0]);
        let back = apply(sample(), &[ImageOp::RotateLeft, ImageOp::RotateRight]).unwrap();
        assert_eq!(back.to_rgb8(), sample().to_rgb8());
    }

    #[test]
    fn flips_mirror_the_picture() {
        let h = apply(sample(), &[ImageOp::FlipHorizontal]).unwrap();
        assert_eq!(px(&h, 3, 0), [0, 255, 0]);
        assert_eq!(px(&h, 0, 1), [0, 0, 255]);
        let v = apply(sample(), &[ImageOp::FlipVertical]).unwrap();
        assert_eq!(px(&v, 0, 1), [0, 255, 0]);
    }

    #[test]
    fn resize_by_long_side_or_percent_and_never_larger() {
        let big = DynamicImage::ImageRgb8(RgbImage::new(400, 200));
        let r = apply(big.clone(), &[ImageOp::Resize { max_side: Some(100), percent: None }]).unwrap();
        assert_eq!((r.width(), r.height()), (100, 50));
        let r = apply(big.clone(), &[ImageOp::Resize { max_side: None, percent: Some(50.0) }]).unwrap();
        assert_eq!((r.width(), r.height()), (200, 100));
        let r = apply(big, &[ImageOp::Resize { max_side: Some(1600), percent: None }]).unwrap();
        assert_eq!((r.width(), r.height()), (400, 200));
    }

    #[test]
    fn crop_keeps_the_fraction_asked_for() {
        let c = apply(sample(), &[ImageOp::Crop { x: 0.5, y: 0.0, width: 0.5, height: 1.0 }]).unwrap();
        assert_eq!((c.width(), c.height()), (2, 2));
        assert_eq!(px(&c, 0, 0), [0, 0, 255]);
        let c = apply(sample(), &[ImageOp::Crop { x: 0.0, y: 0.0, width: 0.25, height: 0.5 }]).unwrap();
        assert_eq!((c.width(), c.height()), (1, 1));
        assert_eq!(px(&c, 0, 0), [0, 255, 0]);
    }

    #[test]
    fn chained_steps_apply_in_order() {
        // Rotate right (2×4, green top right), then keep the top half's
        // right column: the green pixel alone.
        let ops = [ImageOp::RotateRight, ImageOp::Crop { x: 0.5, y: 0.0, width: 0.5, height: 0.25 }, ImageOp::FlipVertical];
        let c = apply(sample(), &ops).unwrap();
        assert_eq!((c.width(), c.height()), (1, 1));
        assert_eq!(px(&c, 0, 0), [0, 255, 0]);
    }

    #[test]
    fn bad_steps_are_refused_before_decoding() {
        assert!(matches!(check_ops(&[]), Err(EditError::BadOps(_))));
        assert!(matches!(check_ops(&vec![ImageOp::FlipVertical; MAX_OPS + 1]), Err(EditError::BadOps(_))));
        for op in [
            ImageOp::Crop { x: 0.5, y: 0.0, width: 0.6, height: 1.0 },
            ImageOp::Crop { x: 0.0, y: 0.0, width: 0.0, height: 1.0 },
            ImageOp::Crop { x: f64::NAN, y: 0.0, width: 0.5, height: 0.5 },
            ImageOp::Resize { max_side: None, percent: None },
            ImageOp::Resize { max_side: Some(10), percent: Some(10.0) },
            ImageOp::Resize { max_side: None, percent: Some(150.0) },
            ImageOp::Resize { max_side: Some(0), percent: None },
        ] {
            assert!(matches!(check_ops(std::slice::from_ref(&op)), Err(EditError::BadOps(_))), "{op:?}");
        }
    }

    #[test]
    fn steps_come_from_json() {
        let ops: Vec<ImageOp> = serde_json::from_str(
            r#"[{"op":"rotate_left"},{"op":"flip_horizontal"},{"op":"resize","max_side":1600},{"op":"resize","percent":50},{"op":"crop","x":0.1,"y":0.2,"width":0.5,"height":0.5}]"#,
        )
        .unwrap();
        assert_eq!(ops.len(), 5);
        assert_eq!(ops[2], ImageOp::Resize { max_side: Some(1600), percent: None });
    }

    #[test]
    fn formats_are_kept_and_a_gif_becomes_png() {
        let img = sample();
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP, ImageFormat::Tiff] {
            let data = match format {
                ImageFormat::Png => png(&img),
                _ => encode(&img, format).unwrap().0,
            };
            let out = edit(&data, &[ImageOp::RotateRight]).unwrap();
            assert_eq!(out.format, format);
            assert!(!out.converted);
            assert_eq!(image::load_from_memory(&out.bytes).unwrap().dimensions(), (2, 4));
            assert_eq!(image::guess_format(&out.bytes).unwrap(), format);
        }
        let mut gif = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(3, 2, Rgba([10, 20, 30, 255]))).write_to(&mut gif, ImageFormat::Gif).unwrap();
        let out = edit(gif.get_ref(), &[ImageOp::FlipHorizontal]).unwrap();
        assert_eq!((out.format, out.converted, out.mime(), out.extension()), (ImageFormat::Png, true, "image/png", "png"));
        assert_eq!(image::guess_format(&out.bytes).unwrap(), ImageFormat::Png);
    }

    #[test]
    fn a_png_with_alpha_keeps_it() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(2, 2, Rgba([1, 2, 3, 128])));
        let out = edit(&png(&img), &[ImageOp::FlipVertical]).unwrap();
        let back = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!(back.to_rgba8().get_pixel(0, 0).0, [1, 2, 3, 128]);
    }

    /// A JPEG (`width`×`height`, left half dark) with an EXIF APP1 segment
    /// giving `orientation`.
    pub(crate) fn jpeg_with_orientation(width: u32, height: u32, orientation: u16) -> Vec<u8> {
        let img = DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, _| if x < width / 2 { Rgb([0, 0, 0]) } else { Rgb([255, 255, 255]) }));
        let (jpeg, _) = encode(&img, ImageFormat::Jpeg).unwrap();
        // Big-endian TIFF with one IFD entry: Orientation (0x0112), SHORT, 1.
        let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        tiff.extend_from_slice(&orientation.to_be_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = jpeg[..2].to_vec(); // SOI
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn exif_orientation_is_applied_first() {
        // Stored 8×4 with orientation 6 (turn right to show): shown 4×8,
        // the stored left (dark) half on top.
        let data = jpeg_with_orientation(8, 4, 6);
        let (img, _) = decode(&data).unwrap();
        assert_eq!((img.width(), img.height()), (4, 8));
        assert!(img.to_luma8().get_pixel(2, 1).0[0] < 60, "dark on top");
        assert!(img.to_luma8().get_pixel(2, 6).0[0] > 200, "light below");
        // Edits are on the upright picture; the output has no EXIF to turn it again.
        let out = edit(&data, &[ImageOp::Crop { x: 0.0, y: 0.0, width: 1.0, height: 0.5 }]).unwrap();
        let back = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!(back.dimensions(), (4, 4));
        assert!(back.to_luma8().get_pixel(2, 2).0[0] < 60);
    }

    fn b64(data: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(data)
    }

    /// 64×32, a one-pixel black and white checkerboard (text-like detail).
    fn checkerboard() -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(64, 32, |x, y| if (x + y) % 2 == 0 { Rgb([0, 0, 0]) } else { Rgb([255, 255, 255]) }))
    }

    #[test]
    fn pixelate_leaves_only_block_averages_inside_the_box() {
        assert_eq!(block_size(64, 32), MIN_BLOCK);
        assert_eq!(block_size(4000, 3000), 63);
        // The left half, saved as a PNG (lossless): every pixel in it is the
        // grey average of its block, the detail is gone; the right half is untouched.
        let out = edit(&png(&checkerboard()), &[ImageOp::Pixelate { x: 0.0, y: 0.0, width: 0.5, height: 1.0 }]).unwrap();
        let back = image::load_from_memory(&out.bytes).unwrap().to_rgb8();
        for y in 0..32 {
            for x in 0..32 {
                let p = back.get_pixel(x, y).0;
                assert!((126..=129).contains(&p[0]), "({x},{y}) = {p:?}");
            }
            for x in 32..64 {
                assert_eq!(back.get_pixel(x, y).0, checkerboard().to_rgb8().get_pixel(x, y).0);
            }
        }
        // Blocks are clipped to the box: a box from x = 2 leaves columns 0 and 1 alone.
        let p = apply(checkerboard(), &[ImageOp::Pixelate { x: 2.0 / 64.0, y: 0.0, width: 0.25, height: 0.5 }]).unwrap();
        assert_eq!(px(&p, 0, 0), [0, 0, 0]);
        assert_eq!(px(&p, 1, 0), [255, 255, 255]);
        assert_ne!(px(&p, 2, 0), [0, 0, 0]);
    }

    #[test]
    fn an_overlay_is_laid_over_the_picture_scaled_to_it() {
        // A transparent 4×2 with one opaque yellow pixel and one half-transparent white.
        let mut marks = RgbaImage::new(4, 2);
        marks.put_pixel(3, 1, Rgba([255, 255, 0, 255]));
        marks.put_pixel(0, 1, Rgba([255, 255, 255, 128]));
        let o = apply(sample(), &[ImageOp::Overlay { png: b64(&png(&DynamicImage::ImageRgba8(marks.clone()))) }]).unwrap();
        assert!(!o.color().has_alpha(), "an opaque picture stays opaque");
        assert_eq!(px(&o, 3, 1), [255, 255, 0]);
        assert_eq!(px(&o, 0, 0), [0, 255, 0], "transparent: unchanged");
        let half = px(&o, 0, 1);
        assert!(half[0] == 255 && (120..=135).contains(&half[1]), "blended: {half:?}");
        // Drawn at half the size: scaled up to the picture's.
        let big = DynamicImage::ImageRgb8(RgbImage::new(8, 4));
        let o = apply(big, &[ImageOp::Overlay { png: b64(&png(&DynamicImage::ImageRgba8(RgbaImage::from_pixel(4, 2, Rgba([0, 0, 255, 255]))))) }]).unwrap();
        assert_eq!((o.width(), o.height()), (8, 4));
        assert_eq!(px(&o, 7, 3), [0, 0, 255]);
        // A grey picture gets coloured marks.
        let grey = DynamicImage::ImageLuma8(image::GrayImage::new(4, 2));
        let o = apply(grey, &[ImageOp::Overlay { png: b64(&png(&DynamicImage::ImageRgba8(marks))) }]).unwrap();
        assert_eq!(px(&o, 3, 1), [255, 255, 0]);
    }

    #[test]
    fn marks_then_pixelate_hides_the_marks_too() {
        // Steps apply in order: a pixelated box over a mark hides the mark.
        let marks = RgbaImage::from_fn(64, 32, |x, _| if x == 5 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 0, 0]) });
        let ops = [ImageOp::Overlay { png: b64(&png(&DynamicImage::ImageRgba8(marks))) }, ImageOp::Pixelate { x: 0.0, y: 0.0, width: 0.25, height: 1.0 }];
        let p = apply(DynamicImage::ImageRgb8(RgbImage::new(64, 32)), &ops).unwrap();
        assert_ne!(px(&p, 5, 0), [255, 0, 0]);
        assert_eq!(px(&p, 4, 0), px(&p, 5, 0), "one block");
    }

    #[test]
    fn bad_overlays_are_refused() {
        assert!(matches!(check_ops(&[ImageOp::Overlay { png: String::new() }]), Err(EditError::BadOps(_))));
        assert!(matches!(check_ops(&[ImageOp::Overlay { png: "A".repeat(MAX_OVERLAY_BYTES / 3 * 4 + 8) }]), Err(EditError::BadOps(_))));
        assert!(matches!(apply(sample(), &[ImageOp::Overlay { png: "not base64!".into() }]), Err(EditError::BadOps(_))));
        let jpeg = encode(&sample(), ImageFormat::Jpeg).unwrap().0;
        assert!(matches!(apply(sample(), &[ImageOp::Overlay { png: b64(&jpeg) }]), Err(EditError::BadOps(_))));
        assert_eq!(apply(sample(), &[ImageOp::Overlay { png: b64(&png_claiming(40_000, 40_000)) }]).unwrap_err(), EditError::TooLarge);
        assert!(matches!(check_ops(&[ImageOp::Pixelate { x: 0.5, y: 0.5, width: 0.6, height: 0.1 }]), Err(EditError::BadOps(_))));
        let ops: Vec<ImageOp> = serde_json::from_str(r#"[{"op":"pixelate","x":0,"y":0,"width":0.5,"height":0.5},{"op":"overlay","png":"iVBO"}]"#).unwrap();
        assert!(matches!(ops[1], ImageOp::Overlay { .. }));
    }

    /// A PNG whose header claims `w`×`h`, with no pixel data to speak of.
    pub(crate) fn png_claiming(w: u32, h: u32) -> Vec<u8> {
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut c = kind.to_vec();
            c.extend_from_slice(data);
            out.extend_from_slice(&c);
            out.extend_from_slice(&crc32(&c).to_be_bytes());
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = [w.to_be_bytes(), h.to_be_bytes()].concat();
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn huge_dimensions_are_refused_before_decoding() {
        // Over the side limit, and under it but over the pixel limit.
        assert_eq!(decode(&png_claiming(40_000, 40_000)).unwrap_err(), EditError::TooLarge);
        assert_eq!(decode(&png_claiming(10_000, 10_000)).unwrap_err(), EditError::TooLarge);
        assert_eq!(edit(&png_claiming(10_000, 10_000), &[ImageOp::RotateLeft]).unwrap_err(), EditError::TooLarge);
    }

    #[test]
    fn what_is_not_a_picture_is_unsupported() {
        assert_eq!(decode(b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap_err(), EditError::Unsupported);
        assert_eq!(decode(b"").unwrap_err(), EditError::Unsupported);
    }

    #[test]
    fn converted_names() {
        assert_eq!(converted_name("anim.gif", "png"), "anim.png");
        assert_eq!(converted_name("noext", "png"), "noext.png");
        assert_eq!(converted_name(".gif", "png"), ".gif.png");
    }

    pub(crate) fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
}
