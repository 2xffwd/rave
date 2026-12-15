//! Images to grey pages: PNG, JPEG, WebP, TIFF (every page; CCITT G3/G4
//! fax pages through hayro-ccitt), JPEG 2000 (`super::jpx`) and HEIC/HEIF
//! (`super::heif`, feature `heic`), and the bi-level codecs PDF scans use
//! (CCITT, JBIG2). Everything here runs in the OCR worker process, on
//! untrusted data: sizes are checked before anything large is allocated.

use std::io::Cursor;

use super::gray::{Gray, MAX_DECODE_PIXELS, cmyk_luma, luma};

/// Why an input gave no pages.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Not a format the OCR reads (GIF, HEIC in a build without the `heic`
    /// feature, ...).
    Unsupported(String),
    /// Damaged, truncated or over the size limits.
    Invalid(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Unsupported(what) => write!(f, "unsupported: {what}"),
            DecodeError::Invalid(what) => write!(f, "unreadable: {what}"),
        }
    }
}

pub(crate) fn invalid(e: impl std::fmt::Display) -> DecodeError {
    DecodeError::Invalid(e.to_string())
}

/// Width and height within the limits.
pub fn check_size(width: u64, height: u64) -> Result<(), DecodeError> {
    if width == 0 || height == 0 {
        return Err(DecodeError::Invalid("empty image".into()));
    }
    if width > 100_000 || height > 100_000 || width * height > MAX_DECODE_PIXELS {
        return Err(DecodeError::Invalid(format!("{width}x{height} is over the size limit")));
    }
    Ok(())
}

/// The format of an image file, from its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
    Tiff,
    /// HEIC/HEIF (HEVC-coded): `super::heif`.
    Heif,
    /// JPEG 2000 (JP2 file or raw codestream): `super::jpx`.
    Jpeg2000,
}

pub fn sniff(data: &[u8]) -> Option<ImageFormat> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(ImageFormat::Jpeg)
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") || data.starts_with(b"II+\0") || data.starts_with(b"MM\0+") {
        Some(ImageFormat::Tiff)
    } else if super::heif::is_heif(data) {
        Some(ImageFormat::Heif)
    } else if super::jpx::is_jpx(data) {
        Some(ImageFormat::Jpeg2000)
    } else {
        None
    }
}

/// The pages of an image file (one, or one per TIFF page, up to `max_pages`),
/// each passed to `page` as soon as it is decoded. The format comes from the
/// data, not the declared type.
pub fn image_pages(data: &[u8], max_pages: usize, page: &mut dyn FnMut(Gray) -> bool) -> Result<usize, DecodeError> {
    match sniff(data) {
        Some(ImageFormat::Tiff) => tiff_pages(data, max_pages, page),
        Some(format) => {
            let g = single_image(data, format)?;
            page(g);
            Ok(1)
        }
        None => Err(DecodeError::Unsupported("not a PNG, JPEG, WebP, TIFF, JPEG 2000 or HEIC image".into())),
    }
}

/// A PNG, JPEG, WebP, JPEG 2000 or HEIC image (also a JPEG from a PDF's
/// DCTDecode).
pub fn single_image(data: &[u8], format: ImageFormat) -> Result<Gray, DecodeError> {
    let format = match format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Webp => image::ImageFormat::WebP,
        ImageFormat::Tiff => image::ImageFormat::Tiff,
        ImageFormat::Heif => {
            // On one core, as Tesseract.
            let g = super::heif::decode(data, MAX_DECODE_PIXELS, 1)?.into_luma8();
            let (width, height) = g.dimensions();
            return Ok(Gray { width, height, data: g.into_raw() });
        }
        ImageFormat::Jpeg2000 => return super::jpx::to_gray(data),
    };
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(100_000);
    limits.max_image_height = Some(100_000);
    // Room for the decoded image in RGBA at the pixel limit.
    limits.max_alloc = Some(MAX_DECODE_PIXELS * 4 + (16 << 20));
    reader.limits(limits);
    let (w, h) = reader.into_dimensions().map_err(invalid)?;
    check_size(u64::from(w), u64::from(h))?;
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_PIXELS * 4 + (16 << 20));
    reader.limits(limits);
    let img = reader.decode().map_err(invalid)?;
    let g = img.into_luma8();
    let (width, height) = g.dimensions();
    Ok(Gray { width, height, data: g.into_raw() })
}

/// CCITT fax coding: which variant, and how the rows are laid out.
#[derive(Debug, Clone, Copy)]
pub struct CcittParams {
    /// PDF's K: < 0 Group 4, 0 Group 3 one-dimensional, > 0 Group 3 two-dimensional.
    pub k: i64,
    pub columns: u32,
    /// 0: until the data (or an end-of-block code) ends.
    pub rows: u32,
    pub end_of_line: bool,
    pub byte_align: bool,
    pub end_of_block: bool,
}

/// Decode CCITT G3/G4 data into black (0) and white (255) rows: black
/// where the coding has black runs. Rows past `rows` (when given) are
/// dropped; missing rows stay white.
pub fn ccitt(data: &[u8], p: CcittParams) -> Result<Gray, DecodeError> {
    struct Rows {
        width: u32,
        max_rows: u32,
        data: Vec<u8>,
        rows: u32,
    }
    impl hayro_ccitt::Decoder for Rows {
        fn push_row(&mut self, changes: &[u32]) {
            if self.rows >= self.max_rows {
                return;
            }
            let w = self.width as usize;
            let start = self.data.len();
            self.data.resize(start + w, 255);
            let row = &mut self.data[start..];
            // Changes start from white: [w->b, b->w, w->b, ...].
            for pair in changes.chunks(2) {
                let from = (pair[0] as usize).min(w);
                let to = pair.get(1).map_or(w, |&e| (e as usize).min(w));
                if from < to {
                    row[from..to].fill(0);
                }
            }
            self.rows += 1;
        }
    }
    let columns = p.columns.max(1);
    let max_rows = if p.rows > 0 { p.rows } else { (MAX_DECODE_PIXELS / u64::from(columns)).min(100_000) as u32 };
    check_size(u64::from(columns), u64::from(max_rows.max(1)))?;
    let settings = hayro_ccitt::DecodeSettings {
        columns,
        rows: p.rows,
        end_of_block: p.end_of_block,
        end_of_line: p.end_of_line,
        rows_are_byte_aligned: p.byte_align,
        encoding: match p.k {
            k if k < 0 => hayro_ccitt::EncodingMode::Group4,
            0 => hayro_ccitt::EncodingMode::Group3_1D,
            _ => hayro_ccitt::EncodingMode::Group3_2D,
        },
        strict: false,
        cancel: None,
    };
    let mut rows = Rows { width: columns, max_rows, data: Vec::new(), rows: 0 };
    let decoded = hayro_ccitt::decode(data, &mut rows, &settings);
    // A damaged tail still leaves the rows before it.
    if rows.rows == 0 {
        return Err(DecodeError::Invalid(match decoded {
            Err(e) => format!("CCITT data: {e:?}"),
            Ok(_) => "CCITT data without rows".into(),
        }));
    }
    let mut height = rows.rows;
    if p.rows > 0 && height < p.rows {
        rows.data.resize(columns as usize * p.rows as usize, 255);
        height = p.rows;
    }
    Ok(Gray { width: columns, height, data: rows.data })
}

/// Decode a JBIG2 page embedded in a PDF (with the document's global
/// segments, if any) into black (0) and white (255).
pub fn jbig2(data: &[u8], globals: Option<&[u8]>) -> Result<Gray, DecodeError> {
    let settings = hayro_jbig2::DecodeSettings { strict: false, memory_limit: Some((MAX_DECODE_PIXELS as usize) * 2), cancel: None };
    let globals = match globals {
        Some(g) => Some(hayro_jbig2::Globals::new(g, &settings).map_err(|e| invalid(format!("JBIG2 globals: {e:?}")))?),
        None => None,
    };
    let page = hayro_jbig2::Page::new_embedded(data, globals.as_ref(), &settings).map_err(|e| invalid(format!("JBIG2: {e:?}")))?;
    check_size(u64::from(page.width()), u64::from(page.height()))?;
    let bitmap = page.decode().map_err(|e| invalid(format!("JBIG2: {e:?}")))?;
    let data = bitmap.data_u8().map_err(|_| invalid("JBIG2 decoding cancelled"))?;
    Ok(Gray { width: bitmap.width(), height: bitmap.height(), data })
}

/// The pages of a TIFF file. Fax-coded pages (compression 2, 3 and 4) go
/// through `ccitt` (the tiff crate only reads Group 4, and not every
/// variant), the rest through the tiff crate.
fn tiff_pages(data: &[u8], max_pages: usize, page: &mut dyn FnMut(Gray) -> bool) -> Result<usize, DecodeError> {
    use tiff::decoder::{Decoder, Limits};
    let mut limits = Limits::default();
    limits.decoding_buffer_size = (MAX_DECODE_PIXELS * 4) as usize;
    let mut dec = Decoder::new(Cursor::new(data)).map_err(invalid)?.with_limits(limits);
    let mut done = 0usize;
    let mut first_error = None;
    for index in 0..max_pages.max(1) {
        if index > 0 {
            if !dec.more_images() {
                break;
            }
            if let Err(e) = dec.next_image() {
                first_error.get_or_insert(invalid(e));
                break;
            }
        }
        match tiff_page(&mut dec, data) {
            Ok(g) => {
                done += 1;
                if !page(g) {
                    break;
                }
            }
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    match first_error {
        Some(e) if done == 0 => Err(e),
        _ => Ok(done),
    }
}

fn tiff_page(dec: &mut tiff::decoder::Decoder<Cursor<&[u8]>>, file: &[u8]) -> Result<Gray, DecodeError> {
    use tiff::ColorType;
    use tiff::decoder::DecodingResult;
    use tiff::tags::Tag;
    let (w, h) = dec.dimensions().map_err(invalid)?;
    check_size(u64::from(w), u64::from(h))?;
    let compression: u16 = dec.find_tag_unsigned(Tag::Compression).map_err(invalid)?.unwrap_or(1);
    if matches!(compression, 2..=4) {
        return tiff_fax_page(dec, file, w, h, compression);
    }
    let color = dec.colortype().map_err(invalid)?;
    let result = dec.read_image().map_err(invalid)?;
    let n = w as usize * h as usize;
    let gray = |samples: usize, f: &dyn Fn(&[u8]) -> u8, bytes: &[u8]| -> Result<Vec<u8>, DecodeError> {
        if bytes.len() < n * samples {
            return Err(DecodeError::Invalid("short TIFF page".into()));
        }
        Ok(bytes.chunks_exact(samples).take(n).map(f).collect())
    };
    let data = match (color, &result) {
        (ColorType::Gray(1), DecodingResult::U8(b)) => {
            // WhiteIsZero is already turned around by the tiff crate.
            return Ok(Gray::from_bits(w, h, b, false));
        }
        (ColorType::Gray(8), DecodingResult::U8(b)) => gray(1, &|p| p[0], b)?,
        (ColorType::Gray(16), DecodingResult::U16(b)) => b.iter().take(n).map(|v| (v >> 8) as u8).collect(),
        (ColorType::GrayA(8), DecodingResult::U8(b)) => gray(2, &|p| p[0], b)?,
        (ColorType::RGB(8), DecodingResult::U8(b)) => gray(3, &|p| luma(p[0], p[1], p[2]), b)?,
        (ColorType::RGBA(8), DecodingResult::U8(b)) => gray(4, &|p| luma(p[0], p[1], p[2]), b)?,
        (ColorType::CMYK(8), DecodingResult::U8(b)) => gray(4, &|p| cmyk_luma(p[0], p[1], p[2], p[3]), b)?,
        (ColorType::RGB(16), DecodingResult::U16(b)) => {
            b.as_chunks::<3>().0.iter().take(n).map(|p| luma((p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8)).collect()
        }
        (other, _) => return Err(DecodeError::Unsupported(format!("TIFF colour type {other:?}"))),
    };
    if data.len() < n {
        return Err(DecodeError::Invalid("short TIFF page".into()));
    }
    Ok(Gray { width: w, height: h, data })
}

/// A fax-coded TIFF page: its strips are read straight from the file and
/// decoded as one CCITT stream per strip.
fn tiff_fax_page(dec: &mut tiff::decoder::Decoder<Cursor<&[u8]>>, file: &[u8], w: u32, h: u32, compression: u16) -> Result<Gray, DecodeError> {
    use tiff::tags::Tag;
    let offsets = dec.get_tag_u64_vec(Tag::StripOffsets).map_err(invalid)?;
    let counts = dec.get_tag_u64_vec(Tag::StripByteCounts).map_err(invalid)?;
    let rows_per_strip = dec.find_tag_unsigned::<u32>(Tag::RowsPerStrip).map_err(invalid)?.unwrap_or(h).clamp(1, h);
    let fill_order: u16 = dec.find_tag_unsigned(Tag::FillOrder).map_err(invalid)?.unwrap_or(1);
    let photometric: u16 = dec.find_tag_unsigned(Tag::PhotometricInterpretation).map_err(invalid)?.unwrap_or(0);
    // T4Options (292) / T6Options (293): bit 0 two-dimensional, bit 2 fill bits (byte-aligned EOLs).
    let t4: u32 = dec.find_tag_unsigned(Tag::Unknown(292)).map_err(invalid)?.unwrap_or(0);
    let mut out = Gray::white(w, h);
    let mut y = 0u32;
    for (offset, count) in offsets.iter().zip(&counts) {
        if y >= h {
            break;
        }
        let (start, len) = (usize::try_from(*offset).map_err(invalid)?, usize::try_from(*count).map_err(invalid)?);
        let Some(strip) = file.get(start..start.saturating_add(len)) else {
            break;
        };
        let reversed: Vec<u8>;
        let strip = if fill_order == 2 {
            reversed = strip.iter().map(|b| b.reverse_bits()).collect();
            &reversed
        } else {
            strip
        };
        let rows = rows_per_strip.min(h - y);
        let params = match compression {
            // Modified Huffman: one-dimensional, every row byte-aligned, no EOLs.
            2 => CcittParams { k: 0, columns: w, rows, end_of_line: false, byte_align: true, end_of_block: false },
            3 => CcittParams {
                k: i64::from(t4 & 1),
                columns: w,
                rows,
                end_of_line: true,
                byte_align: t4 & 4 != 0,
                end_of_block: false,
            },
            _ => CcittParams { k: -1, columns: w, rows, end_of_line: false, byte_align: false, end_of_block: true },
        };
        let Ok(part) = ccitt(strip, params) else {
            break;
        };
        let at = y as usize * w as usize;
        let n = (part.height.min(h - y) as usize) * w as usize;
        out.data[at..at + n].copy_from_slice(&part.data[..n]);
        y += rows;
    }
    if y == 0 {
        return Err(DecodeError::Invalid("no readable fax strip".into()));
    }
    // PhotometricInterpretation 1 (BlackIsZero) on a fax page: the runs are the other way round.
    if photometric == 1 {
        out.invert();
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A test page: black bars (rows `y % 8 < 3`, columns `x % 16 < 8`).
    pub(crate) fn bars(w: u32, h: u32) -> Gray {
        let mut g = Gray::white(w, h);
        for y in 0..h {
            for x in 0..w {
                if y % 8 < 3 && x % 16 < 8 {
                    g.data[(y * w + x) as usize] = 0;
                }
            }
        }
        g
    }

    /// `g` (black and white) coded as CCITT Group 4 with the `fax` crate's encoder.
    pub(crate) fn g4(g: &Gray) -> Vec<u8> {
        use fax::{Color, VecWriter, encoder::Encoder};
        let mut enc = Encoder::new(VecWriter::new());
        for row in g.data.chunks(g.width as usize) {
            enc.encode_line(row.iter().map(|&p| if p < 128 { Color::Black } else { Color::White }), g.width as u16).unwrap();
        }
        enc.finish().unwrap().finish()
    }

    /// A one-page little-endian TIFF with Group 4 (compression 4) data.
    pub(crate) fn g4_tiff(g: &Gray, pages: usize) -> Vec<u8> {
        let strip = g4(g);
        let mut out = b"II*\0".to_vec();
        out.extend_from_slice(&8u32.to_le_bytes());
        for p in 0..pages {
            let ifd_at = out.len();
            let entries: Vec<(u16, u16, u32, u32)> = vec![
                (256, 4, 1, g.width),
                (257, 4, 1, g.height),
                (258, 3, 1, 1),
                (259, 3, 1, 4),
                (262, 3, 1, 0),
                (273, 4, 1, 0), // strip offset, patched below
                (277, 3, 1, 1),
                (278, 4, 1, g.height),
                (279, 4, 1, strip.len() as u32),
            ];
            let ifd_len = 2 + entries.len() * 12 + 4;
            let data_at = (ifd_at + ifd_len) as u32;
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            for (tag, ty, count, value) in entries {
                out.extend_from_slice(&tag.to_le_bytes());
                out.extend_from_slice(&ty.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
                let value = if tag == 273 { data_at } else { value };
                if ty == 3 {
                    out.extend_from_slice(&(value as u16).to_le_bytes());
                    out.extend_from_slice(&[0, 0]);
                } else {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
            let next = if p + 1 < pages { data_at + strip.len() as u32 } else { 0 };
            out.extend_from_slice(&next.to_le_bytes());
            out.extend_from_slice(&strip);
        }
        out
    }

    #[test]
    fn ccitt_group4_round_trip() {
        let page = bars(64, 24);
        let coded = g4(&page);
        let p = CcittParams { k: -1, columns: 64, rows: 24, end_of_line: false, byte_align: false, end_of_block: true };
        assert_eq!(ccitt(&coded, p).unwrap(), page);
        // Rows unknown (PDF without /Rows): decoded to the end of the data.
        let open = ccitt(&coded, CcittParams { rows: 0, ..p }).unwrap();
        assert_eq!(open.data[..page.data.len()], page.data[..]);
        assert!(ccitt(&[], p).is_err());
    }

    #[test]
    fn tiff_g4_multi_page() {
        let page = bars(96, 40);
        let file = g4_tiff(&page, 3);
        let mut got = Vec::new();
        assert_eq!(image_pages(&file, 10, &mut |g| { got.push(g); true }).unwrap(), 3);
        assert!(got.iter().all(|g| *g == page));
        // The page limit holds.
        assert_eq!(image_pages(&file, 2, &mut |_| true).unwrap(), 2);
    }

    #[test]
    fn png_and_jpeg() {
        let page = bars(80, 32);
        let img = image::GrayImage::from_raw(80, 32, page.data.clone()).unwrap();
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut got = Vec::new();
        image_pages(&png, 5, &mut |g| { got.push(g); true }).unwrap();
        assert_eq!(got, std::slice::from_ref(&page));
        let mut jpg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        assert_eq!(sniff(&jpg), Some(ImageFormat::Jpeg));
        let j = single_image(&jpg, ImageFormat::Jpeg).unwrap();
        assert_eq!((j.width, j.height), (80, 32));
        assert!(matches!(image_pages(b"GIF89a....", 1, &mut |_| true), Err(DecodeError::Unsupported(_))));
        assert!(image_pages(b"\x89PNG\r\n\x1a\nbroken", 1, &mut |_| true).is_err());
    }

    #[test]
    fn huge_dimensions_are_refused_before_decoding() {
        // A PNG header claiming 60000x60000.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&60000u32.to_be_bytes());
        png.extend_from_slice(&60000u32.to_be_bytes());
        png.extend_from_slice(&[8, 0, 0, 0, 0]);
        let crc = crc32(&png[12..]);
        png.extend_from_slice(&crc.to_be_bytes());
        assert!(matches!(single_image(&png, ImageFormat::Png), Err(DecodeError::Invalid(_))));
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
}
