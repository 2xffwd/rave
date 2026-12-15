//! HEIC/HEIF photos (iPhone photos), cargo feature `heic`: zune-heic, and
//! heic-rs for what zune-heic does not decode (10-bit pictures). Both are
//! pure Rust. Like everything under `ocr`, this runs in the worker process
//! (`worker`), never in the server: the decoders see untrusted data, and the
//! worker's limits on memory and CPU time hold whatever they do. The size is
//! checked from the file's headers before any pixel is decoded.
//!
//! The pictures come out upright: the rotation, mirroring and cropping the
//! file stores (`irot`, `imir`, `clap`) are applied by the decoders. (In
//! HEIF these, not the EXIF orientation, say how a picture is shown.)

use image::DynamicImage;

use super::decode::DecodeError;

/// The HEIF brands of HEVC-coded pictures (`ftyp` major or compatible
/// brands). `mif1`/`msf1` alone also start AVIF files, which are not read.
const HEVC_BRANDS: [&[u8; 4]; 8] = [b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs"];

/// Whether `data` starts like a HEIC file: an `ftyp` box naming one of the
/// HEVC brands.
pub fn is_heif(data: &[u8]) -> bool {
    if data.len() < 16 || &data[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    // The major brand, then (after the minor version) the compatible ones.
    let end = size.clamp(16, 4096).min(data.len());
    let brand = |b: &[u8; 4]| HEVC_BRANDS.contains(&b);
    let (brands, _) = data[8..end].as_chunks::<4>();
    // brands[0] the major brand, brands[1] the minor version.
    brands.iter().enumerate().any(|(i, b)| i != 1 && brand(b))
}

/// Decode a HEIC/HEIF picture (8-bit RGB, RGBA, grey or grey with alpha),
/// upright, at most `max_pixels` pixels and 100 000 pixels a side. `threads`:
/// the decoders' threads (1 in the OCR, which reads on one core).
#[cfg(feature = "heic")]
pub fn decode(data: &[u8], max_pixels: u64, threads: u8) -> Result<DynamicImage, DecodeError> {
    // A decoder that panics on a damaged file has met a damaged file: the
    // worker says so (unreadable) instead of dying (a failure, tried again).
    std::panic::catch_unwind(|| decode_unguarded(data, max_pixels, threads))
        .unwrap_or_else(|_| Err(DecodeError::Invalid("HEIC: the decoder gave up on this file".into())))
}

#[cfg(feature = "heic")]
fn decode_unguarded(data: &[u8], max_pixels: u64, threads: u8) -> Result<DynamicImage, DecodeError> {
    match zune(data, max_pixels, threads) {
        Err(Zune::Unsupported(why)) => heic_rs(data, max_pixels).map_err(|e| match e {
            DecodeError::Unsupported(e) => DecodeError::Unsupported(format!("{why}; heic-rs: {e}")),
            e => e,
        }),
        Err(Zune::Failed(e)) => Err(e),
        Ok(img) => Ok(img),
    }
}

#[cfg(not(feature = "heic"))]
pub fn decode(_data: &[u8], _max_pixels: u64, _threads: u8) -> Result<DynamicImage, DecodeError> {
    Err(DecodeError::Unsupported("this build of Rave has no HEIC decoder (cargo feature `heic`)".into()))
}

/// Whether this build decodes HEIC/HEIF.
pub const fn available() -> bool {
    cfg!(feature = "heic")
}

/// A HEIC/HEIF picture as a JPEG of at most `max_side` pixels on the long
/// side (made smaller, never larger), upright, without alpha. Decoded on
/// two threads: someone is waiting for it.
pub fn to_jpeg(data: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, DecodeError> {
    let img = decode(data, super::gray::MAX_DECODE_PIXELS, 2)?;
    let max_side = max_side.max(1);
    let img = if img.width() > max_side || img.height() > max_side { img.thumbnail(max_side, max_side) } else { img };
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
    DynamicImage::ImageRgb8(img.into_rgb8()).write_with_encoder(enc).map_err(|e| DecodeError::Invalid(format!("JPEG: {e}")))?;
    Ok(out)
}

#[cfg(feature = "heic")]
enum Zune {
    /// What zune-heic does not decode (a bit depth over 8): heic-rs may.
    Unsupported(String),
    Failed(DecodeError),
}

#[cfg(feature = "heic")]
fn zune(data: &[u8], max_pixels: u64, threads: u8) -> Result<DynamicImage, Zune> {
    use zune_heic::HeicErrors;
    use zune_heic::zune_core::bytestream::ZCursor;
    use zune_heic::zune_core::colorspace::ColorSpace;
    use zune_heic::zune_core::options::DecoderOptions;

    let failed = |e: HeicErrors| match e {
        // "Invalid or not supported by this decoder (e.g. a bit depth above 8)".
        HeicErrors::NalErrors(n @ zune_heic::NalError::ParameterOutOfRange { .. }) => Zune::Unsupported(format!("zune-heic: {n}")),
        e => Zune::Failed(DecodeError::Invalid(format!("HEIC: {e}"))),
    };
    let options = DecoderOptions::default()
        .set_max_width(100_000)
        .set_max_height(100_000)
        .set_num_threads(threads.max(1))
        // The image data is read into memory: no more than the file.
        .set_hevc_max_mdat_size(data.len());
    let mut d = zune_heic::HeifDecoder::new_with_options(ZCursor::new(data), options);
    d.decode_headers().map_err(failed)?;
    let (w, h) = (d.width().unwrap_or(0) as u64, d.height().unwrap_or(0) as u64);
    check(w, h, max_pixels).map_err(Zune::Failed)?;
    let colorspace = d.colorspace();
    let pixels = d.decode().map_err(failed)?;
    let (w, h) = (w as u32, h as u32);
    let bad = || Zune::Failed(DecodeError::Invalid("HEIC: decoded size differs from the header".into()));
    Ok(match colorspace {
        Some(ColorSpace::RGB) => DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, pixels).ok_or_else(bad)?),
        Some(ColorSpace::RGBA) => DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, pixels).ok_or_else(bad)?),
        Some(ColorSpace::Luma) => DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, pixels).ok_or_else(bad)?),
        Some(ColorSpace::LumaA) => DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(w, h, pixels).ok_or_else(bad)?),
        other => return Err(Zune::Unsupported(format!("zune-heic: colour space {other:?}"))),
    })
}

#[cfg(feature = "heic")]
fn heic_rs(data: &[u8], max_pixels: u64) -> Result<DynamicImage, DecodeError> {
    let err = |e: heic_rs::Error| match e {
        heic_rs::Error::Unsupported(what) => DecodeError::Unsupported(format!("HEIC: {what}")),
        e => DecodeError::Invalid(format!("HEIC: {e}")),
    };
    let info = heic_rs::probe(data).map_err(err)?;
    check(u64::from(info.width), u64::from(info.height), max_pixels)?;
    let layout = if info.has_alpha { heic_rs::PixelLayout::Rgba8 } else { heic_rs::PixelLayout::Rgb8 };
    let options = heic_rs::DecodeOptions::default().with_layout(layout).with_max_pixels(Some(max_pixels)).with_threads(Some(1));
    let img = heic_rs::decode(data, &options).map_err(err)?;
    let bad = || DecodeError::Invalid("HEIC: decoded size differs from the header".into());
    Ok(match img.layout {
        heic_rs::PixelLayout::Rgba8 => DynamicImage::ImageRgba8(image::RgbaImage::from_raw(img.width, img.height, img.data).ok_or_else(bad)?),
        _ => DynamicImage::ImageRgb8(image::RgbImage::from_raw(img.width, img.height, img.data).ok_or_else(bad)?),
    })
}

#[cfg(feature = "heic")]
fn check(w: u64, h: u64, max_pixels: u64) -> Result<(), DecodeError> {
    super::decode::check_size(w, h)?;
    if w * h > max_pixels {
        return Err(DecodeError::Invalid(format!("{w}x{h} is over the size limit")));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A HEIC test file (testdata/heic, made by its make.sh).
    pub(crate) fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/testdata/heic/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn heic_is_told_from_its_ftyp_brands() {
        for name in ["letter.heic", "rotated.heic", "tenbit.heic"] {
            assert!(is_heif(&fixture(name)), "{name}");
        }
        let ftyp = |major: &[u8; 4], compatible: &[&[u8; 4]]| {
            let mut b = Vec::new();
            b.extend_from_slice(&(16 + 4 * compatible.len() as u32).to_be_bytes());
            b.extend_from_slice(b"ftyp");
            b.extend_from_slice(major);
            b.extend_from_slice(&[0; 4]);
            for c in compatible {
                b.extend_from_slice(*c);
            }
            b.extend_from_slice(&[0; 16]);
            b
        };
        assert!(is_heif(&ftyp(b"mif1", &[b"mif1", b"heic"])), "HEIC listed as compatible");
        assert!(!is_heif(&ftyp(b"avif", &[b"mif1", b"avif"])), "AVIF");
        assert!(!is_heif(&ftyp(b"mif1", &[b"mif1", b"miaf"])), "no HEVC brand");
        assert!(!is_heif(&ftyp(b"isom", &[b"mp41"])), "MP4 video");
        assert!(!is_heif(b"\0\0\0\x18ftypheic"), "too short");
        assert!(!is_heif(b"not a picture at all, longer than sixteen bytes"));
    }

    #[cfg(not(feature = "heic"))]
    #[test]
    fn without_the_feature_heic_is_unsupported() {
        assert!(!available());
        assert!(matches!(decode(&fixture("letter.heic"), u64::MAX, 1), Err(DecodeError::Unsupported(_))));
    }

    #[cfg(feature = "heic")]
    #[test]
    fn a_tiled_photo_like_an_iphone_one() {
        let img = decode(&fixture("letter.heic"), 64_000_000, 1).unwrap();
        assert_eq!((img.width(), img.height()), (1700, 700));
        assert!(matches!(img, DynamicImage::ImageRgb8(_)));
        // The same picture on two threads.
        assert_eq!(decode(&fixture("letter.heic"), 64_000_000, 2).unwrap(), img);
    }

    #[cfg(feature = "heic")]
    #[test]
    fn crop_and_rotation_are_applied() {
        let img = decode(&fixture("rotated.heic"), 64_000_000, 1).unwrap().into_rgb8();
        assert_eq!(img.dimensions(), (32, 64), "64x32 turned a quarter clockwise");
        let near = |p: &image::Rgb<u8>, want: [u8; 3]| p.0.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 40);
        assert!(near(img.get_pixel(16, 16), [0, 0, 0]), "the left half (black) is on top: {:?}", img.get_pixel(16, 16));
        assert!(near(img.get_pixel(24, 48), [255, 0, 0]), "top right (red) is bottom right: {:?}", img.get_pixel(24, 48));
        assert!(near(img.get_pixel(6, 48), [255, 255, 255]), "bottom right (white) is bottom left: {:?}", img.get_pixel(6, 48));
    }

    #[cfg(feature = "heic")]
    #[test]
    fn ten_bit_pictures_go_to_heic_rs() {
        let data = fixture("tenbit.heic");
        assert!(matches!(zune(&data, 64_000_000, 1), Err(Zune::Unsupported(_))), "zune-heic reads 8 bits");
        let img = decode(&data, 64_000_000, 1).unwrap().into_rgb8();
        assert_eq!(img.dimensions(), (48, 32));
        let (top, bottom) = (img.get_pixel(24, 1), img.get_pixel(24, 30));
        assert!(top[0] > 200 && top[2] < 60, "red at the top: {top:?}");
        assert!(bottom[2] > 200 && bottom[0] < 60, "blue at the bottom: {bottom:?}");
    }

    #[cfg(feature = "heic")]
    #[test]
    fn jpeg_renditions_are_upright_and_no_larger_than_asked() {
        let jpeg = to_jpeg(&fixture("letter.heic"), 256, 80).unwrap();
        let img = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap();
        assert!(img.width() == 256 && (105..=106).contains(&img.height()), "{}x{}", img.width(), img.height());
        let jpeg = to_jpeg(&fixture("rotated.heic"), 4096, 85).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap().into_rgb8();
        assert_eq!(img.dimensions(), (32, 64), "small pictures keep their size, turned upright");
        assert!(img.get_pixel(16, 16).0.iter().all(|&c| c < 60), "black on top");
        assert!(matches!(to_jpeg(b"not a picture", 256, 80), Err(DecodeError::Invalid(_) | DecodeError::Unsupported(_))));
    }

    #[cfg(feature = "heic")]
    #[test]
    fn the_size_limit_holds_before_decoding() {
        // 1700x700 = 1.19 MP: refused from the headers, by both decoders.
        assert!(matches!(decode(&fixture("letter.heic"), 1_000_000, 1), Err(DecodeError::Invalid(e)) if e.contains("size limit")));
        assert!(matches!(decode(&fixture("tenbit.heic"), 1_000, 1), Err(DecodeError::Invalid(e)) if e.contains("size limit")));
    }

    #[cfg(feature = "heic")]
    #[test]
    fn damaged_files_are_errors_not_panics() {
        for name in ["letter.heic", "rotated.heic", "tenbit.heic"] {
            let data = fixture(name);
            // Cut short anywhere.
            let step = (data.len() / 97).max(1);
            for len in (0..data.len()).step_by(step) {
                // Unguarded: the decoders themselves must not panic.
                let _ = decode_unguarded(&data[..len], 64_000_000, 1);
            }
            // Bytes changed anywhere (a fixed pseudo-random walk).
            let mut seed = 0x2545_f491_4f6c_dd1du64;
            for _ in 0..300 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let mut bad = data.clone();
                let at = (seed as usize) % bad.len();
                bad[at] ^= (seed >> 32) as u8 | 1;
                let _ = decode_unguarded(&bad, 64_000_000, 1);
            }
        }
        assert!(decode(b"", 64_000_000, 1).is_err());
        assert!(decode(&[0u8; 64], 64_000_000, 1).is_err());
        assert!(decode(&fixture("letter.heic")[..20_000], 64_000_000, 1).is_err(), "half the tiles missing");
    }
}
