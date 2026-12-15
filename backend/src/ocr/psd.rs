//! Photoshop files (PSD, and PSB, the large document format): the composite
//! image Photoshop stores after the layers, for the thumbnails of Files and
//! the JPEG preview (browsers do not show PSD). Like everything under `ocr`
//! this runs in the worker process (`worker`, `--kind jpeg`), never in the
//! server: the file is untrusted, and the worker's limits on memory and CPU
//! time hold whatever it does. Sizes are checked from the header before any
//! pixel is read, and every length in the file against what is left of it.
//!
//! Only the composite is read, never the layers: no layer is decoded, so a
//! file with thousands of layers costs no more than its flat picture. A file
//! saved without "Maximize compatibility" has no real composite (Photoshop
//! says so in its version info resource, 1057); it is unreadable here, as is
//! a colour mode other than bitmap, greyscale, indexed, duotone (shown as
//! grey), RGB and CMYK. Extra channels (alpha, spot colours, saved
//! selections) are left out: the picture is shown opaque.
//!
//! Own code rather than a crate: the `psd` crate (0.3) reads no PSB, parses
//! and keeps every layer before the composite can be had, and panics on some
//! damaged files; what is needed here is a header, a resource and one
//! RLE/ZIP-coded image.

use std::io::Read;

use image::{DynamicImage, RgbImage};

use super::decode::{DecodeError, check_size};
use super::gray::MAX_DECODE_PIXELS;

/// Whether `data` starts like a PSD or PSB file.
pub fn is_psd(data: &[u8]) -> bool {
    data.len() >= 6 && data.starts_with(b"8BPS") && matches!(data[4..6], [0, 1] | [0, 2])
}

fn bad(what: impl std::fmt::Display) -> DecodeError {
    DecodeError::Invalid(format!("PSD: {what}"))
}

/// A reader over the file that never reads past its end.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: u64) -> Result<&'a [u8], DecodeError> {
        let n = usize::try_from(n).map_err(|_| bad("a length over the file"))?;
        let end = self.at.checked_add(n).filter(|&e| e <= self.data.len()).ok_or_else(|| bad("cut short"))?;
        let s = &self.data[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, DecodeError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, DecodeError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64, DecodeError> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes(b.try_into().expect("8 bytes")))
    }
}

/// The colour modes read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Bitmap,
    Gray,
    Indexed,
    Rgb,
    Cmyk,
}

impl Mode {
    /// The channels that make the picture (the rest are extra).
    fn channels(self) -> usize {
        match self {
            Mode::Bitmap | Mode::Gray | Mode::Indexed => 1,
            Mode::Rgb => 3,
            Mode::Cmyk => 4,
        }
    }
}

/// The composite image of a PSD or PSB file, as 8-bit RGB, at most
/// `max_pixels` pixels.
pub fn composite(data: &[u8], max_pixels: u64) -> Result<DynamicImage, DecodeError> {
    let mut c = Cursor { data, at: 0 };
    if c.take(4)? != b"8BPS" {
        return Err(bad("not a Photoshop file"));
    }
    let psb = match c.u16()? {
        1 => false,
        2 => true,
        v => return Err(bad(format!("version {v}"))),
    };
    c.take(6)?;
    let channels = usize::from(c.u16()?);
    let (height, width) = (c.u32()?, c.u32()?);
    let depth = c.u16()?;
    let mode = match c.u16()? {
        0 => Mode::Bitmap,
        1 | 8 => Mode::Gray, // greyscale; duotone keeps its grey data
        2 => Mode::Indexed,
        3 => Mode::Rgb,
        4 => Mode::Cmyk,
        m => return Err(DecodeError::Unsupported(format!("PSD: colour mode {m}"))),
    };
    if !(1..=56).contains(&channels) || channels < mode.channels() {
        return Err(bad(format!("{channels} channels")));
    }
    if !matches!((mode, depth), (Mode::Bitmap, 1) | (Mode::Indexed, 8) | (Mode::Gray | Mode::Rgb | Mode::Cmyk, 8 | 16 | 32)) {
        return Err(DecodeError::Unsupported(format!("PSD: {depth} bits in {mode:?}")));
    }
    let (w, h) = (u64::from(width), u64::from(height));
    check_size(w, h)?;
    if w * h > max_pixels {
        return Err(bad(format!("{w}x{h} is over the size limit")));
    }
    let n = c.u32()?;
    let palette = c.take(u64::from(n))?;
    if mode == Mode::Indexed && palette.len() < 768 {
        return Err(bad("no colour table"));
    }
    let n = c.u32()?;
    let resources = c.take(u64::from(n))?;
    if !has_real_composite(resources) {
        return Err(bad("no composite image (saved without Maximize compatibility)"));
    }
    // The layers: skipped, never read.
    let layers = if psb { c.u64()? } else { u64::from(c.u32()?) };
    c.take(layers)?;

    let (width, height) = (width as usize, height as usize);
    let row_bytes = (width * usize::from(depth)).div_ceil(8);
    let wanted = mode.channels();
    let mut rgb = vec![0u8; width * height * 3];
    let mut sink = |ch: usize, y: usize, row: &[u8]| {
        let out = &mut rgb[y * width * 3..(y + 1) * width * 3];
        match mode {
            Mode::Bitmap => {
                for x in 0..width {
                    // 1 is black.
                    let v = if row[x / 8] & (0x80 >> (x % 8)) != 0 { 0 } else { 255 };
                    out[x * 3..x * 3 + 3].fill(v);
                }
            }
            Mode::Indexed => {
                for (x, &i) in row.iter().take(width).enumerate() {
                    let i = usize::from(i);
                    out[x * 3..x * 3 + 3].copy_from_slice(&[palette[i], palette[256 + i], palette[512 + i]]);
                }
            }
            Mode::Gray => {
                for x in 0..width {
                    out[x * 3..x * 3 + 3].fill(sample(row, x, depth));
                }
            }
            Mode::Rgb => {
                for x in 0..width {
                    out[x * 3 + ch] = sample(row, x, depth);
                }
            }
            // Stored as 255 minus the ink: C, M, Y go in as they are, K
            // then darkens them.
            Mode::Cmyk if ch < 3 => {
                for x in 0..width {
                    out[x * 3 + ch] = sample(row, x, depth);
                }
            }
            Mode::Cmyk => {
                for x in 0..width {
                    let k = u16::from(sample(row, x, depth));
                    for v in &mut out[x * 3..x * 3 + 3] {
                        *v = (u16::from(*v) * k / 255) as u8;
                    }
                }
            }
        }
    };

    let compression = c.u16()?;
    let rest = &data[c.at..];
    let mut row = vec![0u8; row_bytes];
    match compression {
        0 => {
            let mut c = Cursor { data: rest, at: 0 };
            for ch in 0..wanted {
                for y in 0..height {
                    sink(ch, y, c.take(row_bytes as u64)?);
                }
            }
        }
        1 => {
            // Every row's coded length first (all channels), then the rows.
            let mut c = Cursor { data: rest, at: 0 };
            let count_size: u64 = if psb { 4 } else { 2 };
            let counts = c.take(count_size * (channels * height) as u64)?;
            let mut data_at = Cursor { data: rest, at: c.at };
            for ch in 0..wanted {
                for y in 0..height {
                    let i = ch * height + y;
                    let n = if psb {
                        u64::from(u32::from_be_bytes(counts[i * 4..i * 4 + 4].try_into().expect("4 bytes")))
                    } else {
                        u64::from(u16::from_be_bytes([counts[i * 2], counts[i * 2 + 1]]))
                    };
                    unpack_bits(data_at.take(n)?, &mut row)?;
                    sink(ch, y, &row);
                }
            }
        }
        2 | 3 => {
            // ZIP: the channels one after the other in one stream; with
            // prediction (3), each sample a difference from the one before.
            if compression == 3 && depth == 32 {
                return Err(DecodeError::Unsupported("PSD: predicted 32-bit ZIP data".into()));
            }
            let mut z = flate2::read::ZlibDecoder::new(rest).take((row_bytes * height * wanted) as u64);
            for ch in 0..wanted {
                for y in 0..height {
                    z.read_exact(&mut row).map_err(|_| bad("ZIP data cut short or damaged"))?;
                    if compression == 3 {
                        undo_prediction(&mut row, depth);
                    }
                    sink(ch, y, &row);
                }
            }
        }
        m => return Err(bad(format!("compression {m}"))),
    }
    RgbImage::from_raw(width as u32, height as u32, rgb).map(DynamicImage::ImageRgb8).ok_or_else(|| bad("pixels"))
}

/// Sample `x` of a row as 8 bits: the high byte of 16, a float of 32
/// clamped to 0..1.
fn sample(row: &[u8], x: usize, depth: u16) -> u8 {
    match depth {
        16 => row[x * 2],
        32 => {
            let f = f32::from_be_bytes(row[x * 4..x * 4 + 4].try_into().expect("4 bytes"));
            (f.clamp(0.0, 1.0) * 255.0).round() as u8
        }
        _ => row[x],
    }
}

/// PackBits into `row`, which it must fill exactly.
fn unpack_bits(mut src: &[u8], row: &mut [u8]) -> Result<(), DecodeError> {
    let mut at = 0;
    while at < row.len() {
        let (&n, rest) = src.split_first().ok_or_else(|| bad("RLE row cut short"))?;
        src = rest;
        let n = n as i8;
        if n >= 0 {
            let len = n as usize + 1;
            if src.len() < len || at + len > row.len() {
                return Err(bad("RLE run over the row"));
            }
            row[at..at + len].copy_from_slice(&src[..len]);
            src = &src[len..];
            at += len;
        } else if n != -128 {
            let len = (1 - isize::from(n)) as usize;
            let (&v, rest) = src.split_first().ok_or_else(|| bad("RLE row cut short"))?;
            src = rest;
            if at + len > row.len() {
                return Err(bad("RLE run over the row"));
            }
            row[at..at + len].fill(v);
            at += len;
        }
    }
    Ok(())
}

/// Undo ZIP-with-prediction's differences along a row (8 or 16 bits).
fn undo_prediction(row: &mut [u8], depth: u16) {
    if depth == 16 {
        let mut prev = 0u16;
        for s in row.as_chunks_mut::<2>().0 {
            prev = prev.wrapping_add(u16::from_be_bytes([s[0], s[1]]));
            s.copy_from_slice(&prev.to_be_bytes());
        }
    } else {
        for i in 1..row.len() {
            row[i] = row[i].wrapping_add(row[i - 1]);
        }
    }
}

/// Whether the image resources say there is a real composite: the version
/// info (1057) has `hasRealMergedData`; without that resource, as files
/// from other programs, there is taken to be one.
fn has_real_composite(resources: &[u8]) -> bool {
    let mut c = Cursor { data: resources, at: 0 };
    fn next<'a>(c: &mut Cursor<'a>) -> Result<(u16, &'a [u8]), DecodeError> {
        let sig = c.take(4)?;
        if sig != b"8BIM" {
            return Err(bad("resource"));
        }
        let id = c.u16()?;
        // A Pascal string, padded to an even length.
        let n = u64::from(c.u8()?);
        c.take(n + (n + 1) % 2)?;
        let size = u64::from(c.u32()?);
        let data = c.take(size)?;
        c.take(size % 2).ok();
        Ok((id, data))
    }
    while c.at < resources.len() {
        match next(&mut c) {
            Ok((1057, d)) => return d.get(4).is_none_or(|&b| b != 0),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    true
}

/// The file from `r` without its layers: the header, colour data and
/// resources, an empty layer section and the composite image, which is all
/// [`composite`] reads. Only lengths are read here (in the server, before
/// the file goes to the worker), so a large layered file costs no more than
/// its flat picture. `None`: not a PSD/PSB file, or what is left is over
/// `limit` bytes.
pub fn without_layers<R: std::io::Read + std::io::Seek>(r: &mut R, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::SeekFrom;
    let total = r.seek(SeekFrom::End(0))?;
    r.seek(SeekFrom::Start(0))?;
    let mut head = vec![0u8; 26];
    if r.read_exact(&mut head).is_err() || !is_psd(&head) {
        return Ok(None);
    }
    let psb = head[5] == 2;
    let mut len4 = [0u8; 4];
    // Colour mode data, then the image resources: kept.
    for _ in 0..2 {
        r.read_exact(&mut len4)?;
        let n = u64::from(u32::from_be_bytes(len4));
        if head.len() as u64 + 4 + n > limit {
            return Ok(None);
        }
        head.extend_from_slice(&len4);
        let start = head.len();
        head.resize(start + n as usize, 0);
        r.read_exact(&mut head[start..])?;
    }
    // The layers: skipped.
    let layers = if psb {
        let mut b = [0u8; 8];
        r.read_exact(&mut b)?;
        u64::from_be_bytes(b)
    } else {
        r.read_exact(&mut len4)?;
        u64::from(u32::from_be_bytes(len4))
    };
    let at = r.stream_position()?;
    let image_at = at.checked_add(layers).filter(|&a| a <= total).ok_or_else(|| std::io::Error::other("PSD: the layers run past the end"))?;
    let image = total - image_at;
    head.extend_from_slice(if psb { &[0u8; 8][..] } else { &[0u8; 4][..] });
    if head.len() as u64 + image > limit {
        return Ok(None);
    }
    r.seek(SeekFrom::Start(image_at))?;
    let start = head.len();
    head.resize(start + image as usize, 0);
    r.read_exact(&mut head[start..])?;
    Ok(Some(head))
}

/// A PSD or PSB file's composite as a JPEG of at most `max_side` pixels on
/// the long side (made smaller, never larger).
pub fn to_jpeg(data: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, DecodeError> {
    let img = composite(data, MAX_DECODE_PIXELS)?;
    let max_side = max_side.max(1);
    let img = if img.width() > max_side || img.height() > max_side { img.thumbnail(max_side, max_side) } else { img };
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
    img.write_with_encoder(enc).map_err(|e| bad(format!("JPEG: {e}")))?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PSD (or PSB) of `(w, h)` in `(mode, depth)` (3 RGB, 1 grey, 4 CMYK) at
    /// `depth` bits, its channels `planes` (each `h` rows of samples),
    /// RLE-coded when `rle`, with the version info resource saying
    /// `merged` when given.
    pub(crate) fn make(psb: bool, (w, h): (u32, u32), (mode, depth): (u16, u16), planes: &[Vec<u8>], rle: bool, merged: Option<bool>) -> Vec<u8> {
        let mut f = b"8BPS".to_vec();
        f.extend_from_slice(&(if psb { 2u16 } else { 1 }).to_be_bytes());
        f.extend_from_slice(&[0; 6]);
        f.extend_from_slice(&(planes.len() as u16).to_be_bytes());
        f.extend_from_slice(&h.to_be_bytes());
        f.extend_from_slice(&w.to_be_bytes());
        f.extend_from_slice(&depth.to_be_bytes());
        f.extend_from_slice(&mode.to_be_bytes());
        f.extend_from_slice(&0u32.to_be_bytes());
        let mut res = Vec::new();
        if let Some(m) = merged {
            res.extend_from_slice(b"8BIM");
            res.extend_from_slice(&1057u16.to_be_bytes());
            res.extend_from_slice(&[0, 0]);
            res.extend_from_slice(&5u32.to_be_bytes());
            res.extend_from_slice(&[0, 0, 0, 1, m as u8, 0]);
        }
        f.extend_from_slice(&(res.len() as u32).to_be_bytes());
        f.extend_from_slice(&res);
        // A layer section that must be skipped.
        let layers = [0xAAu8; 10];
        if psb {
            f.extend_from_slice(&(layers.len() as u64).to_be_bytes());
        } else {
            f.extend_from_slice(&(layers.len() as u32).to_be_bytes());
        }
        f.extend_from_slice(&layers);
        let row = (w as usize * depth as usize).div_ceil(8);
        if !rle {
            f.extend_from_slice(&0u16.to_be_bytes());
            planes.iter().for_each(|p| f.extend_from_slice(p));
            return f;
        }
        f.extend_from_slice(&1u16.to_be_bytes());
        // Each row as literal runs of up to 128 bytes.
        let pack = |r: &[u8]| r.chunks(128).flat_map(|c| std::iter::once((c.len() - 1) as u8).chain(c.iter().copied())).collect::<Vec<u8>>();
        let rows: Vec<Vec<u8>> = planes.iter().flat_map(|p| p.chunks(row).map(pack).collect::<Vec<_>>()).collect();
        for r in &rows {
            if psb {
                f.extend_from_slice(&(r.len() as u32).to_be_bytes());
            } else {
                f.extend_from_slice(&(r.len() as u16).to_be_bytes());
            }
        }
        rows.iter().for_each(|r| f.extend_from_slice(r));
        f
    }

    /// A 300x200 red RGB PSD with a blue left half, RLE-coded.
    pub(crate) fn red_and_blue() -> Vec<u8> {
        let (w, h) = (300usize, 200usize);
        let plane = |left: u8, right: u8| (0..w * h).map(|i| if i % w < w / 2 { left } else { right }).collect::<Vec<u8>>();
        make(false, (w as u32, h as u32), (3, 8), &[plane(0, 255), plane(0, 0), plane(255, 0)], true, Some(true))
    }

    pub(crate) fn fixture() -> Vec<u8> {
        std::fs::read(format!("{}/testdata/psd/red-blue.psd", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn the_fixture_with_repeat_runs_and_a_layer_section() {
        let img = composite(&fixture(), MAX_DECODE_PIXELS).unwrap().to_rgb8();
        assert_eq!((img.width(), img.height()), (64, 32));
        assert_eq!((img.get_pixel(0, 0).0, img.get_pixel(63, 31).0), ([0, 0, 255], [255, 0, 0]));
    }

    #[test]
    fn the_composite_of_an_rgb_psd() {
        let img = composite(&red_and_blue(), MAX_DECODE_PIXELS).unwrap().to_rgb8();
        assert_eq!((img.width(), img.height()), (300, 200));
        assert_eq!(img.get_pixel(10, 10).0, [0, 0, 255]);
        assert_eq!(img.get_pixel(290, 190).0, [255, 0, 0]);
        let jpeg = to_jpeg(&red_and_blue(), 256, 80).unwrap();
        let small = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((small.width(), small.height()), (256, 171));
    }

    #[test]
    fn the_layers_are_left_out_before_the_worker() {
        let psd = red_and_blue();
        let flat = without_layers(&mut std::io::Cursor::new(&psd), u64::MAX).unwrap().unwrap();
        // The 10 bytes of the test's layer section are gone, the picture is the same.
        assert_eq!(flat.len(), psd.len() - 10);
        assert_eq!(composite(&flat, MAX_DECODE_PIXELS).unwrap(), composite(&psd, MAX_DECODE_PIXELS).unwrap());
        let psb = make(true, (3, 2), (1, 8), &[vec![200; 6]], true, None);
        let flat = without_layers(&mut std::io::Cursor::new(&psb), u64::MAX).unwrap().unwrap();
        assert_eq!(composite(&flat, MAX_DECODE_PIXELS).unwrap().to_rgb8().get_pixel(2, 1).0, [200; 3]);
        // Over the limit, not a PSD, layers past the end.
        assert_eq!(without_layers(&mut std::io::Cursor::new(&psd), 100).unwrap(), None);
        assert_eq!(without_layers(&mut std::io::Cursor::new(b"GIF89a"), u64::MAX).unwrap(), None);
        let mut bad = psd.clone();
        let at = 26 + 4 + 4 + 18;
        bad[at..at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(without_layers(&mut std::io::Cursor::new(&bad), u64::MAX).is_err());
    }

    #[test]
    fn psb_grey_16_bit_cmyk_and_raw_data() {
        // PSB, 16-bit grey, raw: the high byte counts.
        let grey: Vec<u8> = (0..4 * 2).flat_map(|_| [0x80u8, 0x11]).collect();
        let img = composite(&make(true, (4, 2), (1, 16), &[grey], false, None), MAX_DECODE_PIXELS).unwrap().to_rgb8();
        assert_eq!(img.get_pixel(3, 1).0, [0x80; 3]);
        // PSB with RLE (32-bit row counts).
        let grey: Vec<u8> = vec![200; 6];
        let img = composite(&make(true, (3, 2), (1, 8), &[grey], true, None), MAX_DECODE_PIXELS).unwrap().to_rgb8();
        assert_eq!(img.get_pixel(2, 1).0, [200; 3]);
        // CMYK, stored as 255 minus the ink: no ink but full black is black; no ink at all white.
        let p = |v: u8| vec![v; 2];
        let img = composite(&make(false, (2, 1), (4, 8), &[p(255), p(255), p(255), vec![0, 255]], false, None), MAX_DECODE_PIXELS).unwrap().to_rgb8();
        assert_eq!((img.get_pixel(0, 0).0, img.get_pixel(1, 0).0), ([0; 3], [255; 3]));
        // An extra (alpha) channel is left out.
        let img = composite(&make(false, (1, 1), (3, 8), &[vec![10], vec![20], vec![30], vec![0]], false, None), MAX_DECODE_PIXELS).unwrap().to_rgb8();
        assert_eq!(img.get_pixel(0, 0).0, [10, 20, 30]);
    }

    #[test]
    fn no_composite_damaged_and_oversized_files_are_refused() {
        let p = |v: u8| vec![v; 4];
        // Saved without Maximize compatibility.
        assert!(
            matches!(composite(&make(false, (2, 2), (3, 8), &[p(1), p(2), p(3)], false, Some(false)), MAX_DECODE_PIXELS), Err(DecodeError::Invalid(e)) if e.contains("no composite"))
        );
        let good = red_and_blue();
        // Cut short anywhere: an error, never a panic.
        for cut in [0, 3, 10, 26, 40, 60, good.len() / 2, good.len() - 1] {
            assert!(composite(&good[..cut], MAX_DECODE_PIXELS).is_err(), "cut at {cut}");
        }
        // Bytes changed anywhere: no panic.
        for i in (0..good.len()).step_by(97) {
            let mut bad = good.clone();
            bad[i] ^= 0xff;
            let _ = composite(&bad, MAX_DECODE_PIXELS);
        }
        // Over the pixel limit: refused from the header.
        let mut huge = make(false, (1, 1), (3, 8), &[p(1), p(2), p(3)], false, None);
        huge[14..18].copy_from_slice(&30_000u32.to_be_bytes());
        huge[18..22].copy_from_slice(&30_000u32.to_be_bytes());
        assert!(composite(&huge, MAX_DECODE_PIXELS).is_err());
        assert!(composite(&make(false, (2, 2), (3, 8), &[p(1), p(2), p(3)], false, None), 3).is_err());
        // Lab: not read.
        assert!(matches!(composite(&make(false, (2, 2), (9, 8), &[p(1), p(2), p(3)], false, None), MAX_DECODE_PIXELS), Err(DecodeError::Unsupported(_))));
        assert!(is_psd(&good) && !is_psd(b"8BPS\x00\x03") && !is_psd(b"GIF89a"));
    }
}
