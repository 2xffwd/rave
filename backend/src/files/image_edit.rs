//! Quick edits of a picture (issue #107): rotate, flip, resize and crop,
//! done here with the `image` crate on a file of My files (a new version)
//! or a mail attachment saved to Files (a copy). The picture is turned
//! upright by its EXIF orientation first, as browsers show it.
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

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use serde::Deserialize;

/// The most pixels a picture to edit may have (a 50-megapixel photo).
pub const MAX_PIXELS: u64 = 50_000_000;
/// The longest side a picture to edit may have.
pub const MAX_SIDE: u32 = 30_000;
/// Steps in one edit at most.
pub const MAX_OPS: usize = 50;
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
            ImageOp::Crop { x, y, width, height } => {
                let ok = [x, y, width, height].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    && width > 0.0
                    && height > 0.0
                    && x + width <= 1.0 + 1e-6
                    && y + height <= 1.0 + 1e-6;
                if !ok {
                    return Err(EditError::BadOps("A crop is fractions of the picture, inside it".into()));
                }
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
        img = match *op {
            ImageOp::RotateLeft => img.rotate270(),
            ImageOp::RotateRight => img.rotate90(),
            ImageOp::FlipHorizontal => img.fliph(),
            ImageOp::FlipVertical => img.flipv(),
            ImageOp::Resize { max_side, percent } => {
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
            ImageOp::Crop { x, y, width, height } => {
                let (w, h) = (f64::from(img.width()), f64::from(img.height()));
                let left = ((x * w).round() as u32).min(img.width() - 1);
                let top = ((y * h).round() as u32).min(img.height() - 1);
                let cw = ((width * w).round() as u32).clamp(MIN_SIDE, img.width() - left);
                let ch = ((height * h).round() as u32).clamp(MIN_SIDE, img.height() - top);
                img.crop_imm(left, top, cw, ch)
            }
        };
    }
    Ok(img)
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
