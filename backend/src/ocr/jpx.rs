//! JPEG 2000: the JPXDecode images of scanned PDF pages, and JP2/J2K files
//! (for the OCR, the thumbnails of Files and the JPEG preview: browsers no
//! longer show JPEG 2000). Decoded with hayro-jpeg2000 (pure Rust, MIT or
//! Apache-2.0, unsafe code forbidden; the crate is already in the build as
//! the PDF renderer's JPEG 2000 decoder). Like everything under `ocr` this
//! runs in the worker process, never in the server: the worker's limits on
//! memory and CPU time hold whatever the decoder does.
//!
//! The decoder keeps every sample of the image as a 32-bit float while it
//! works, so the limit here is on samples (pixels times channels), not only
//! on pixels. A picture over it is decoded at a lower resolution level
//! (JPEG 2000 stores halves, quarters, ... of the picture), which is
//! plenty for the OCR and for a preview: a 600 dpi colour A4 scan comes out
//! at 300 dpi.

use image::{DynamicImage, GrayImage, RgbImage};

use super::decode::DecodeError;
use super::gray::{Gray, MAX_DECODE_PIXELS, cmyk_luma};
use hayro_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image};

/// Samples (pixels times channels) decoded at most: about 256 MB of floats
/// in the decoder, well under the worker's default memory limit.
pub const MAX_SAMPLES: u64 = 64_000_000;

/// The JP2 file signature box.
const JP2_MAGIC: &[u8] = b"\x00\x00\x00\x0C\x6A\x50\x20\x20\x0D\x0A\x87\x0A";
/// A raw codestream (J2K, J2C): SOC then SIZ.
const CODESTREAM_MAGIC: &[u8] = b"\xFF\x4F\xFF\x51";

/// Whether `data` starts like a JPEG 2000 file (JP2/JPX container or raw
/// codestream).
pub fn is_jpx(data: &[u8]) -> bool {
    data.starts_with(JP2_MAGIC) || data.starts_with(CODESTREAM_MAGIC)
}

/// A JPEG 2000 image as 8-bit grey, RGB or CMYK samples, transparency on
/// white.
struct Decoded {
    width: u32,
    height: u32,
    channels: Channels,
    data: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Channels {
    Gray,
    Rgb,
    Cmyk,
}

impl Channels {
    fn count(self) -> usize {
        match self {
            Channels::Gray => 1,
            Channels::Rgb => 3,
            Channels::Cmyk => 4,
        }
    }
}

fn invalid(e: impl std::fmt::Display) -> DecodeError {
    DecodeError::Invalid(format!("JPEG 2000: {e}"))
}

/// Decode, at the highest resolution level within the limits. A decoder
/// that panics on a damaged file has met a damaged file: unreadable, not a
/// worker crash.
fn decode(data: &[u8]) -> Result<Decoded, DecodeError> {
    decode_within(data, Limits { samples: MAX_SAMPLES, pixels: MAX_DECODE_PIXELS })
}

#[derive(Clone, Copy)]
struct Limits {
    samples: u64,
    pixels: u64,
}

impl Limits {
    /// How many times over the limits `image` is, in area (1.0 or less: fits).
    fn over(self, image: &Image) -> f64 {
        let (w, h) = (f64::from(image.width()), f64::from(image.height()));
        let side = (w.max(h) / 100_000.0).powi(2);
        (w * h * f64::from(channels_of(image)) / self.samples as f64).max(w * h / self.pixels as f64).max(side)
    }
}

fn decode_within(data: &[u8], limits: Limits) -> Result<Decoded, DecodeError> {
    std::panic::catch_unwind(|| decode_unguarded(data, limits)).unwrap_or_else(|_| Err(invalid("the decoder gave up on this file")))
}

fn decode_unguarded(data: &[u8], limits: Limits) -> Result<Decoded, DecodeError> {
    let mut settings = DecodeSettings::default();
    let image = Image::new(data, &settings).map_err(invalid)?;
    if image.width() == 0 || image.height() == 0 {
        return Err(invalid("empty image"));
    }
    let over = limits.over(&image);
    let image = if over <= 1.0 {
        image
    } else {
        // Over the limits: a lower resolution level that fits (each level
        // halves both sides; the decoder takes the largest level at or over
        // the size asked for).
        let mut f = 1u32;
        while f64::from(f) * f64::from(f) < over && f < 1 << 16 {
            f *= 2;
        }
        settings.target_resolution = Some(((image.width() / f).max(1), (image.height() / f).max(1)));
        let smaller = Image::new(data, &settings).map_err(invalid)?;
        if limits.over(&smaller) > 1.0 {
            return Err(invalid(format!("{}x{} with {} channels is over the size limit", smaller.width(), smaller.height(), channels_of(&smaller))));
        }
        smaller
    };
    let channels = match image.color_space() {
        ColorSpace::Gray => Channels::Gray,
        ColorSpace::RGB => Channels::Rgb,
        ColorSpace::CMYK => Channels::Cmyk,
        ColorSpace::Icc { num_channels: 1, .. } | ColorSpace::Unknown { num_channels: 1 | 2 } => Channels::Gray,
        ColorSpace::Icc { num_channels: 3, .. } | ColorSpace::Unknown { num_channels: 3 } => Channels::Rgb,
        ColorSpace::Icc { num_channels: 4, .. } | ColorSpace::Unknown { num_channels: 4 } => Channels::Cmyk,
        other => return Err(DecodeError::Unsupported(format!("JPEG 2000 colour space {other:?}"))),
    };
    let stored = usize::from(image.color_space().num_channels()) + usize::from(image.has_alpha());
    let (width, height) = (image.width(), image.height());
    let mut ctx = DecoderContext::default();
    let decoded = image.decode(&mut ctx).map_err(invalid)?;
    let samples = decoded.data_u8().map_err(invalid)?;
    let pixels = width as usize * height as usize;
    if samples.len() != pixels * stored {
        return Err(invalid("decoded size differs from the header"));
    }
    let n = channels.count();
    let data = if stored == n {
        samples
    } else {
        // Alpha (or a second grey channel) last: on white, the rest dropped.
        let alpha = image.has_alpha();
        let mut out = Vec::with_capacity(pixels * n);
        for px in samples.chunks_exact(stored) {
            let a = if alpha { u32::from(px[stored - 1]) } else { 255 };
            for &v in &px[..n] {
                let on_white = match channels {
                    // CMYK ink on white paper: no ink where transparent.
                    Channels::Cmyk => u32::from(v) * a / 255,
                    _ => (u32::from(v) * a + 255 * (255 - a)) / 255,
                };
                out.push(on_white as u8);
            }
        }
        out
    };
    Ok(Decoded { width, height, channels, data })
}

/// The channels the decoder keeps for `image` (colour and alpha).
fn channels_of(image: &Image) -> u32 {
    u32::from(image.color_space().num_channels()) + u32::from(image.has_alpha())
}

/// A JPEG 2000 image (a JP2 file, a codestream, or a PDF's JPXDecode
/// stream) as grey, for the OCR.
pub fn to_gray(data: &[u8]) -> Result<Gray, DecodeError> {
    let d = decode(data)?;
    let gray = match d.channels {
        Channels::Gray => d.data,
        Channels::Rgb => d.data.as_chunks::<3>().0.iter().map(|p| super::gray::luma(p[0], p[1], p[2])).collect(),
        Channels::Cmyk => d.data.as_chunks::<4>().0.iter().map(|p| cmyk_luma(p[0], p[1], p[2], p[3])).collect(),
    };
    Ok(Gray { width: d.width, height: d.height, data: gray })
}

/// A JPEG 2000 file as a JPEG of at most `max_side` pixels on the long side
/// (made smaller, never larger), for thumbnails and previews.
pub fn to_jpeg(data: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, DecodeError> {
    let d = decode(data)?;
    let bad = || invalid("decoded size differs from the header");
    let img = match d.channels {
        Channels::Gray => DynamicImage::ImageLuma8(GrayImage::from_raw(d.width, d.height, d.data).ok_or_else(bad)?),
        Channels::Rgb => DynamicImage::ImageRgb8(RgbImage::from_raw(d.width, d.height, d.data).ok_or_else(bad)?),
        Channels::Cmyk => {
            let rgb = d.data.as_chunks::<4>().0.iter().flat_map(|p| cmyk_rgb(p[0], p[1], p[2], p[3])).collect();
            DynamicImage::ImageRgb8(RgbImage::from_raw(d.width, d.height, rgb).ok_or_else(bad)?)
        }
    };
    let max_side = max_side.max(1);
    let img = if img.width() > max_side || img.height() > max_side { img.thumbnail(max_side, max_side) } else { img };
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
    img.write_with_encoder(enc).map_err(|e| DecodeError::Invalid(format!("JPEG: {e}")))?;
    Ok(out)
}

/// CMYK to RGB without colour management.
fn cmyk_rgb(c: u8, m: u8, y: u8, k: u8) -> [u8; 3] {
    let ink = |v: u8| (u32::from(255 - v) * u32::from(255 - k) / 255) as u8;
    [ink(c), ink(m), ink(y)]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A file of testdata/jpx (see make.sh there).
    pub(crate) fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/jpx").join(name)).unwrap()
    }

    #[test]
    fn signatures() {
        assert!(is_jpx(&fixture("letter.jp2")));
        assert!(is_jpx(&fixture("halves.j2k")));
        assert!(!is_jpx(b"\xff\xd8\xff\xe0 a JPEG"));
        assert!(!is_jpx(b""));
    }

    #[test]
    fn grey_colour_and_transparent_pictures() {
        // The OCR page, grey and lossy: white paper, dark letters.
        let g = to_gray(&fixture("letter.jp2")).unwrap();
        assert_eq!((g.width, g.height), (1700, 700));
        let dark = g.data.iter().filter(|&&p| p < 96).count();
        assert!(g.data[0] > 240 && dark > 5000 && dark < g.data.len() / 4, "{dark} dark");
        // A raw codestream in colour: black, red (luma 76) and white.
        let g = to_gray(&fixture("halves.j2k")).unwrap();
        let at = |x: usize, y: usize| g.data[y * 64 + x];
        assert_eq!((g.width, g.height, at(10, 10), at(48, 4), at(48, 28)), (64, 32, 0, 76, 255));
        // Transparent black is white paper.
        let g = to_gray(&fixture("alpha.jp2")).unwrap();
        assert_eq!((g.data[16 * 32 + 4], g.data[16 * 32 + 28]), (0, 255));
        // As JPEG: made smaller, never larger.
        for (name, side, want) in [("letter.jp2", 340, (340, 140)), ("halves.j2k", 4096, (64, 32)), ("alpha.jp2", 16, (16, 16))] {
            let jpeg = to_jpeg(&fixture(name), side, 80).unwrap();
            let back = image::load_from_memory(&jpeg).unwrap();
            assert_eq!((back.width(), back.height()), want, "{name}");
        }
        let jpeg = image::load_from_memory(&to_jpeg(&fixture("halves.j2k"), 64, 95).unwrap()).unwrap().into_rgb8();
        let red = jpeg.get_pixel(48, 4);
        assert!(red[0] > 200 && red[1] < 60 && red[2] < 60, "{red:?}");
    }

    #[test]
    fn damaged_files_are_unreadable() {
        let jp2 = fixture("letter.jp2");
        for cut in [jp2.len() / 2, 200, 40, 12] {
            // A cut file gives what it has, or an error, never a panic.
            let _ = to_gray(&jp2[..cut]);
        }
        assert!(matches!(to_gray(&jp2[..12]), Err(DecodeError::Invalid(_))));
        assert!(matches!(to_gray(b"not a picture"), Err(DecodeError::Invalid(_))));
        // Bytes changed all through the file.
        for step in [7usize, 31, 101, 997] {
            let mut bad = jp2.clone();
            for i in (60..bad.len()).step_by(step) {
                bad[i] ^= 0x5a;
            }
            let _ = to_gray(&bad);
            let _ = to_jpeg(&bad, 100, 80);
        }
    }

    /// Over the limits, a lower resolution level is decoded (halves of
    /// both sides), or none when even the smallest is too large.
    #[test]
    fn large_pictures_come_at_a_lower_level() {
        let jp2 = fixture("letter.jp2");
        let px = 1700 * 700;
        let full = decode_within(&jp2, Limits { samples: px, pixels: px }).unwrap();
        assert_eq!((full.width, full.height), (1700, 700));
        let half = decode_within(&jp2, Limits { samples: px / 3, pixels: u64::MAX }).unwrap();
        assert_eq!((half.width, half.height, half.data.len()), (850, 350, 850 * 350));
        let quarter = decode_within(&jp2, Limits { samples: u64::MAX, pixels: px / 5 }).unwrap();
        assert_eq!((quarter.width, quarter.height), (425, 175));
        // Five levels below the full picture at most (OpenJPEG's default).
        assert!(decode_within(&jp2, Limits { samples: 10, pixels: 10 }).is_err());
        // A codestream whose header claims 200 000 x 200 000 pixels in one tile.
        let mut huge = fixture("halves.j2k");
        // SOC, then SIZ: FF51, Lsiz, Rsiz, Xsiz (byte 8), Ysiz (12), XOsiz, YOsiz, XTsiz (24), YTsiz (28).
        for at in [8, 12, 24, 28] {
            huge[at..at + 4].copy_from_slice(&200_000u32.to_be_bytes());
        }
        if let Ok(d) = decode(&huge) {
            assert!(u64::from(d.width) * u64::from(d.height) <= MAX_DECODE_PIXELS, "{}x{}", d.width, d.height);
        }
    }
}
