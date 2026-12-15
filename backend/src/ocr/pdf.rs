//! Scanned pages of a PDF: the pages without a text layer, and the images
//! on them, decoded to grey. A scanner's PDF holds one image per page (or a
//! few strips); the image filters scanners use are read here: DCTDecode
//! (JPEG), FlateDecode/LZW and raw samples, CCITTFaxDecode (G3/G4, black and
//! white office scanners), JBIG2Decode and JPXDecode (JPEG 2000, `super::jpx`).
//!
//! Pages are not rendered: text drawn as vector paths, or images composed
//! with masks, are read as their images are.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::decode::{self, CcittParams, DecodeError, ImageFormat, check_size, invalid};
use super::gray::{Gray, cmyk_luma, luma};

/// Pages looked at, at most (a huge PDF is not walked to its end).
const MAX_PAGES_SCANNED: usize = 2000;
/// A page whose text operators show fewer bytes than this has no real text
/// layer (a scanner's page number or stamp on top of the scan).
const MIN_TEXT_BYTES: usize = 40;
/// Images smaller than this (pixels, either side) are logos, not scans.
const MIN_IMAGE_SIDE: u64 = 64;
const MIN_IMAGE_PIXELS: u64 = 150_000;
/// Images read per page at most (scanners that write strips).
const MAX_IMAGES_PER_PAGE: usize = 8;
/// Form XObjects followed this deep.
const MAX_FORM_DEPTH: usize = 4;
/// Decoded size of one content or image stream, at most.
const MAX_STREAM_BYTES: usize = 256 << 20;

/// A page to OCR: its number (from 1), its /Rotate and its images.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedPage {
    pub number: u32,
    pub rotate: i64,
    pub images: Vec<ImageRef>,
}

/// An image on a page: an image XObject, or an inline image (`BI ... EI`).
#[derive(Debug, Clone, PartialEq)]
pub enum ImageRef {
    Object(ObjectId),
    Inline(Box<Stream>),
}

pub fn load(data: &[u8]) -> Result<Document, DecodeError> {
    let options = lopdf::LoadOptions { max_decompressed_size: Some(MAX_STREAM_BYTES), ..Default::default() };
    match Document::load_mem_with_options(data, options) {
        Ok(doc) => Ok(doc),
        Err(lopdf::Error::Decryption(_)) | Err(lopdf::Error::InvalidPassword) => Err(DecodeError::Unsupported("encrypted PDF".into())),
        Err(e) => Err(invalid(format!("PDF: {e}"))),
    }
}

/// The pages without a text layer that have an image worth reading, up to
/// `max_pages` of them.
pub fn scanned_pages(doc: &Document, max_pages: usize) -> Vec<ScannedPage> {
    let mut out = Vec::new();
    for (number, page_id) in doc.get_pages().into_iter().take(MAX_PAGES_SCANNED) {
        if out.len() >= max_pages {
            break;
        }
        let Ok(content) = doc.get_page_content_with_limit(page_id, MAX_STREAM_BYTES) else { continue };
        let Ok(content) = lopdf::content::Content::decode(&content) else { continue };
        let mut walk = Walk { doc, text_bytes: 0, images: Vec::new(), seen_forms: HashSet::new() };
        let resources = page_resources(doc, page_id);
        walk.operations(&content.operations, &resources, 0);
        if walk.text_bytes >= MIN_TEXT_BYTES || walk.images.is_empty() {
            continue;
        }
        let rotate = inherited(doc, page_id, b"Rotate").and_then(|o| o.as_i64().ok()).unwrap_or(0);
        out.push(ScannedPage { number, rotate, images: walk.images });
    }
    out
}

/// A page's resources, nearest first (inherited from the page tree).
fn page_resources(doc: &Document, page_id: ObjectId) -> Vec<Dictionary> {
    let Ok((inline, ids)) = doc.get_page_resources(page_id) else { return Vec::new() };
    inline.into_iter().cloned().chain(ids.into_iter().filter_map(|id| doc.get_dictionary(id).ok().cloned())).collect()
}

/// A page attribute, from the page or the nearest ancestor that has it.
fn inherited<'a>(doc: &'a Document, page_id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut node = doc.get_dictionary(page_id).ok()?;
    for _ in 0..32 {
        if let Ok(v) = node.get(key) {
            return doc.dereference(v).ok().map(|(_, o)| o);
        }
        node = doc.get_dictionary(node.get(b"Parent").ok()?.as_reference().ok()?).ok()?;
    }
    None
}

struct Walk<'a> {
    doc: &'a Document,
    text_bytes: usize,
    images: Vec<ImageRef>,
    seen_forms: HashSet<ObjectId>,
}

impl Walk<'_> {
    fn operations(&mut self, ops: &[lopdf::content::Operation], resources: &[Dictionary], depth: usize) {
        for op in ops {
            match (op.operator.as_str(), op.operands.as_slice()) {
                ("Tj" | "'", [.., Object::String(s, _)]) => self.text_bytes += s.len(),
                ("\"", [.., Object::String(s, _)]) => self.text_bytes += s.len(),
                ("TJ", [Object::Array(parts)]) => {
                    self.text_bytes += parts.iter().map(|p| if let Object::String(s, _) = p { s.len() } else { 0 }).sum::<usize>();
                }
                ("BI", [Object::Stream(s)]) => {
                    if self.images.len() < MAX_IMAGES_PER_PAGE && big_enough(&s.dict, self.doc) {
                        self.images.push(ImageRef::Inline(Box::new(s.clone())));
                    }
                }
                ("Do", [Object::Name(name)]) => self.xobject(name, resources, depth),
                _ => {}
            }
        }
    }

    fn xobject(&mut self, name: &[u8], resources: &[Dictionary], depth: usize) {
        let Some(id) = resources.iter().find_map(|r| {
            let xobjects = deref(self.doc, r.get(b"XObject").ok()?)?.as_dict().ok()?;
            xobjects.get(name).ok()?.as_reference().ok()
        }) else {
            return;
        };
        let Ok(Object::Stream(stream)) = self.doc.get_object(id) else { return };
        match stream.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Image") => {
                let seen = self.images.iter().any(|i| *i == ImageRef::Object(id));
                if !seen && self.images.len() < MAX_IMAGES_PER_PAGE && big_enough(&stream.dict, self.doc) {
                    self.images.push(ImageRef::Object(id));
                }
            }
            Ok(b"Form") if depth < MAX_FORM_DEPTH && self.seen_forms.insert(id) => {
                let Ok(content) = stream.decompressed_content_with_limit(MAX_STREAM_BYTES) else { return };
                let Ok(content) = lopdf::content::Content::decode(&content) else { return };
                // The form's own resources first, then the page's.
                let mut inner: Vec<Dictionary> =
                    stream.dict.get(b"Resources").ok().and_then(|r| deref(self.doc, r)).and_then(|r| r.as_dict().ok()).cloned().into_iter().collect();
                inner.extend(resources.iter().cloned());
                self.operations(&content.operations, &inner, depth + 1);
            }
            _ => {}
        }
    }
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Object> {
    doc.dereference(o).ok().map(|(_, o)| o)
}

/// An image dictionary entry, under its full or its inline-image name.
fn entry<'a>(doc: &'a Document, dict: &'a Dictionary, full: &[u8], short: &[u8]) -> Option<&'a Object> {
    dict.get(full).or_else(|_| dict.get(short)).ok().and_then(|o| deref(doc, o))
}

fn int(doc: &Document, dict: &Dictionary, full: &[u8], short: &[u8]) -> Option<i64> {
    entry(doc, dict, full, short).and_then(|o| o.as_i64().ok())
}

fn big_enough(dict: &Dictionary, doc: &Document) -> bool {
    let (w, h) = (int(doc, dict, b"Width", b"W").unwrap_or(0), int(doc, dict, b"Height", b"H").unwrap_or(0));
    let (w, h) = (w.max(0) as u64, h.max(0) as u64);
    w >= MIN_IMAGE_SIDE && h >= MIN_IMAGE_SIDE && w * h >= MIN_IMAGE_PIXELS
}

/// Decode one image of a page to grey.
pub fn decode_image(doc: &Document, image: &ImageRef) -> Result<Gray, DecodeError> {
    let stream = match image {
        ImageRef::Object(id) => match doc.get_object(*id) {
            Ok(Object::Stream(s)) => s,
            _ => return Err(invalid("image object missing")),
        },
        ImageRef::Inline(s) => s,
    };
    decode_stream(doc, stream)
}

fn filter_name(name: &[u8]) -> &[u8] {
    match name {
        b"AHx" => b"ASCIIHexDecode",
        b"A85" => b"ASCII85Decode",
        b"LZW" => b"LZWDecode",
        b"Fl" => b"FlateDecode",
        b"RL" => b"RunLengthDecode",
        b"CCF" => b"CCITTFaxDecode",
        b"DCT" => b"DCTDecode",
        other => other,
    }
}

pub(crate) fn decode_stream(doc: &Document, stream: &Stream) -> Result<Gray, DecodeError> {
    let dict = &stream.dict;
    let filters: Vec<Vec<u8>> = match entry(doc, dict, b"Filter", b"F") {
        Some(Object::Name(n)) => vec![filter_name(n).to_vec()],
        Some(Object::Array(a)) => a.iter().filter_map(|f| deref(doc, f)?.as_name().ok().map(|n| filter_name(n).to_vec())).collect(),
        _ => Vec::new(),
    };
    let params: Vec<Option<&Dictionary>> = match entry(doc, dict, b"DecodeParms", b"DP") {
        Some(Object::Dictionary(d)) => vec![Some(d)],
        Some(Object::Array(a)) => a.iter().map(|p| deref(doc, p).and_then(|p| p.as_dict().ok())).collect(),
        _ => Vec::new(),
    };
    let image_filter = filters.last().filter(|f| matches!(f.as_slice(), b"DCTDecode" | b"CCITTFaxDecode" | b"JBIG2Decode" | b"JPXDecode"));
    let general = filters.len() - usize::from(image_filter.is_some());
    // The general filters (Flate, LZW, ASCII85, ...) through lopdf, bounded.
    let data = if general == 0 {
        stream.content.clone()
    } else {
        let mut d = Dictionary::new();
        d.set("Filter", Object::Array(filters[..general].iter().map(|f| Object::Name(f.clone())).collect()));
        let ps: Vec<Object> = (0..general).map(|i| params.get(i).copied().flatten().map_or(Object::Null, |p| Object::Dictionary(p.clone()))).collect();
        d.set("DecodeParms", Object::Array(ps));
        Stream::new(d, stream.content.clone()).decompressed_content_with_limit(MAX_STREAM_BYTES).map_err(|e| invalid(format!("PDF image data: {e}")))?
    };
    let image_params = if image_filter.is_some() { params.get(general).copied().flatten() } else { None };
    let width = int(doc, dict, b"Width", b"W").unwrap_or(0).max(0) as u64;
    let height = int(doc, dict, b"Height", b"H").unwrap_or(0).max(0) as u64;
    let mask = matches!(entry(doc, dict, b"ImageMask", b"IM"), Some(Object::Boolean(true)));
    // A Decode array of [1 0] (one component) turns the samples around
    // (not in a JPEG 2000 image, where PDF says to ignore it).
    let decode_inverted = image_filter.is_none_or(|f| f.as_slice() != b"JPXDecode") && matches!(
        entry(doc, dict, b"Decode", b"D"),
        Some(Object::Array(a)) if a.len() >= 2 && a[0].as_float().unwrap_or(0.0) > a[1].as_float().unwrap_or(0.0)
    );
    let mut gray = match image_filter.map(Vec::as_slice) {
        Some(b"DCTDecode") => decode::single_image(&data, ImageFormat::Jpeg)?,
        // The colour space and bit depth are the codestream's own.
        Some(b"JPXDecode") => super::jpx::to_gray(&data)?,
        Some(b"CCITTFaxDecode") => {
            let p = |k: &[u8]| image_params.and_then(|d| d.get(k).ok()).and_then(|o| deref(doc, o));
            let flag = |k: &[u8], default: bool| match p(k) {
                Some(Object::Boolean(b)) => *b,
                _ => default,
            };
            let columns = p(b"Columns").and_then(|o| o.as_i64().ok()).unwrap_or(1728).clamp(1, 100_000) as u32;
            let rows = p(b"Rows").and_then(|o| o.as_i64().ok()).or(Some(height as i64)).unwrap_or(0).clamp(0, 100_000) as u32;
            let black_is_1 = flag(b"BlackIs1", false);
            let mut g = decode::ccitt(
                &data,
                CcittParams {
                    k: p(b"K").and_then(|o| o.as_i64().ok()).unwrap_or(0),
                    columns,
                    rows,
                    end_of_line: flag(b"EndOfLine", false),
                    byte_align: flag(b"EncodedByteAlign", false),
                    end_of_block: flag(b"EndOfBlock", true),
                },
            )?;
            // `ccitt` paints black runs 0, the sample value with BlackIs1 false;
            // with BlackIs1 the samples are the other way round.
            if black_is_1 {
                g.invert();
            }
            g
        }
        Some(b"JBIG2Decode") => {
            let globals = image_params
                .and_then(|d| d.get(b"JBIG2Globals").ok())
                .and_then(|o| o.as_reference().ok())
                .and_then(|id| doc.get_object(id).ok())
                .and_then(|o| o.as_stream().ok())
                .map(|s| s.decompressed_content_with_limit(MAX_STREAM_BYTES).unwrap_or_else(|_| s.content.clone()));
            // JBIG2's 1 bits are black, sample value 0 in PDF terms: `jbig2` paints them 0.
            decode::jbig2(&data, globals.as_deref())?
        }
        _ => raw_samples(doc, dict, &data, width, height, mask)?,
    };
    if decode_inverted {
        gray.invert();
    }
    // Bi-level images that come out mostly black are negatives.
    if mask || matches!(image_filter.map(Vec::as_slice), Some(b"CCITTFaxDecode" | b"JBIG2Decode")) {
        gray.fix_negative();
    }
    Ok(gray)
}

/// Samples without an image codec (FlateDecode, LZW, none): 1 to 16 bits
/// per component, in DeviceGray, RGB, CMYK, ICCBased, Indexed, Separation or
/// Lab.
fn raw_samples(doc: &Document, dict: &Dictionary, data: &[u8], width: u64, height: u64, mask: bool) -> Result<Gray, DecodeError> {
    check_size(width, height)?;
    let (w, h) = (width as usize, height as usize);
    let bpc = if mask { 1 } else { int(doc, dict, b"BitsPerComponent", b"BPC").unwrap_or(8) };
    if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
        return Err(invalid(format!("{bpc} bits per component")));
    }
    let space = if mask { Space::Gray } else { color_space(doc, entry(doc, dict, b"ColorSpace", b"CS"), 0) };
    let comps = space.components();
    let row_bytes = (w * comps * bpc as usize).div_ceil(8);
    if data.len() < row_bytes * h / 2 {
        return Err(invalid("PDF image data too short"));
    }
    let max = (1u32 << bpc) - 1;
    let sample = |row: &[u8], i: usize| -> u32 {
        match bpc {
            8 => u32::from(row.get(i).copied().unwrap_or(255)),
            16 => u32::from(row.get(i * 2).copied().unwrap_or(255)),
            _ => {
                let bit = i * bpc as usize;
                let byte = row.get(bit / 8).copied().unwrap_or(0xff);
                (u32::from(byte) >> (8 - bpc as usize - bit % 8)) & max
            }
        }
    };
    // Samples scaled to 0..=255 (16 bits: the high byte, already 8 bits).
    let scale = |v: u32| -> u8 { if bpc == 16 || bpc == 8 { v as u8 } else { (v * 255 / max) as u8 } };
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let row = data.get(y * row_bytes..((y + 1) * row_bytes).min(data.len())).unwrap_or(&[]);
        for x in 0..w {
            let at = x * comps;
            let px = match &space {
                Space::Gray => scale(sample(row, at)),
                Space::Ink => 255 - scale(sample(row, at)),
                Space::Rgb => luma(scale(sample(row, at)), scale(sample(row, at + 1)), scale(sample(row, at + 2))),
                Space::Cmyk => cmyk_luma(scale(sample(row, at)), scale(sample(row, at + 1)), scale(sample(row, at + 2)), scale(sample(row, at + 3))),
                Space::Lab => scale(sample(row, at)),
                Space::Indexed(lookup) => lookup.get(sample(row, at) as usize).copied().unwrap_or(255),
            };
            out.push(px);
        }
    }
    Ok(Gray { width: w as u32, height: h as u32, data: out })
}

enum Space {
    Gray,
    /// One component where 1 is full ink (Separation, DeviceN).
    Ink,
    Rgb,
    Cmyk,
    Lab,
    /// Palette entries already turned to grey.
    Indexed(Vec<u8>),
}

impl Space {
    fn components(&self) -> usize {
        match self {
            Space::Gray | Space::Ink | Space::Indexed(_) => 1,
            Space::Rgb | Space::Lab => 3,
            Space::Cmyk => 4,
        }
    }
}

fn color_space(doc: &Document, cs: Option<&Object>, depth: usize) -> Space {
    let Some(cs) = cs else { return Space::Gray };
    match cs {
        Object::Name(n) => match n.as_slice() {
            b"DeviceRGB" | b"RGB" | b"CalRGB" => Space::Rgb,
            b"DeviceCMYK" | b"CMYK" => Space::Cmyk,
            _ => Space::Gray,
        },
        Object::Array(a) if depth < 4 => {
            let kind = a.first().and_then(|o| deref(doc, o)).and_then(|o| o.as_name().ok()).unwrap_or(b"");
            match kind {
                b"ICCBased" => {
                    let n = a.get(1).and_then(|o| deref(doc, o)).and_then(|o| o.as_stream().ok()).and_then(|s| s.dict.get(b"N").ok()?.as_i64().ok());
                    match n {
                        Some(3) => Space::Rgb,
                        Some(4) => Space::Cmyk,
                        _ => Space::Gray,
                    }
                }
                b"CalRGB" => Space::Rgb,
                b"CalGray" => Space::Gray,
                b"Lab" => Space::Lab,
                b"Separation" | b"DeviceN" => Space::Ink,
                b"Indexed" | b"I" => {
                    let base = color_space(doc, a.get(1).and_then(|o| deref(doc, o)), depth + 1);
                    let lookup: Vec<u8> = match a.get(3).and_then(|o| deref(doc, o)) {
                        Some(Object::String(s, _)) => s.clone(),
                        Some(Object::Stream(s)) => s.decompressed_content_with_limit(1 << 20).unwrap_or_default(),
                        _ => Vec::new(),
                    };
                    let n = base.components();
                    let entries = lookup
                        .chunks_exact(n)
                        .map(|c| match base {
                            Space::Rgb => luma(c[0], c[1], c[2]),
                            Space::Cmyk => cmyk_luma(c[0], c[1], c[2], c[3]),
                            Space::Ink => 255 - c[0],
                            _ => c[0],
                        })
                        .collect();
                    Space::Indexed(entries)
                }
                _ => Space::Gray,
            }
        }
        _ => Space::Gray,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ocr::decode::tests::{bars, g4};
    use lopdf::dictionary;

    /// A one- or more-page PDF; each page shows the given image XObject
    /// (and text, when `text` is given).
    pub(crate) fn pdf_with_images(images: Vec<Stream>, text: Option<&str>) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let mut kids = Vec::new();
        for image in images {
            let image_id = doc.add_object(image);
            let mut ops = String::from("q 595 0 0 842 0 0 cm /Im0 Do Q\n");
            if let Some(t) = text {
                ops.push_str(&format!("BT /F1 12 Tf 50 800 Td ({t}) Tj ET\n"));
            }
            let content = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
            let page = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Contents" => content,
                "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => image_id }, "Font" => dictionary! { "F1" => font } },
            });
            kids.push(Object::Reference(page));
        }
        let count = kids.len() as i64;
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    fn image(w: u32, h: u32, extra: Dictionary, data: Vec<u8>) -> Stream {
        let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64 };
        for (k, v) in extra.into_iter() {
            d.set(k, v);
        }
        let mut s = Stream::new(d, data);
        s.allows_compression = false;
        s
    }

    fn first_page_image(pdf: &[u8]) -> Gray {
        let doc = load(pdf).unwrap();
        let pages = scanned_pages(&doc, 10);
        assert_eq!(pages.len(), 1, "{pages:?}");
        decode_image(&doc, &pages[0].images[0]).unwrap()
    }

    /// A JBIG2 embedded stream (no file header) holding `g` as one page:
    /// a page-information segment and an immediate lossless generic region
    /// coded with MMR, which is CCITT Group 4 (T.88 6.2.6).
    pub(crate) fn jbig2_mmr(g: &Gray) -> Vec<u8> {
        let mut out = Vec::new();
        let segment = |out: &mut Vec<u8>, number: u32, kind: u8, data: &[u8]| {
            out.extend_from_slice(&number.to_be_bytes());
            out.push(kind); // flags: type, page association 1 byte
            out.push(0); // no referred-to segments
            out.push(1); // page 1
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(data);
        };
        // Page information (type 48): width, height, resolution x/y, flags, striping.
        let mut info = Vec::new();
        info.extend_from_slice(&g.width.to_be_bytes());
        info.extend_from_slice(&g.height.to_be_bytes());
        info.extend_from_slice(&[0; 8]);
        info.push(0); // flags: default pixel 0 (white), OR
        info.extend_from_slice(&[0, 0]);
        segment(&mut out, 0, 48, &info);
        // Immediate lossless generic region (type 39): region info + flags (MMR) + data.
        let mut region = Vec::new();
        region.extend_from_slice(&g.width.to_be_bytes());
        region.extend_from_slice(&g.height.to_be_bytes());
        region.extend_from_slice(&[0; 8]); // x, y
        region.push(0); // external combination operator OR
        region.push(1); // generic region flags: MMR
        region.extend_from_slice(&g4(g));
        segment(&mut out, 1, 39, &region);
        // End of page (type 49).
        segment(&mut out, 2, 49, &[]);
        out
    }

    #[test]
    fn ccitt_g4_page() {
        let page = bars(640, 400);
        let pdf = pdf_with_images(
            vec![image(640, 400, dictionary! {
                "ImageMask" => true,
                "Filter" => "CCITTFaxDecode",
                "DecodeParms" => dictionary! { "K" => -1, "Columns" => 640, "Rows" => 400 },
            }, g4(&page))],
            None,
        );
        assert_eq!(first_page_image(&pdf), page);
        // BlackIs1 with a Decode of [1 0] comes back the same way.
        let pdf = pdf_with_images(
            vec![image(640, 400, dictionary! {
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1,
                "Decode" => vec![1.into(), 0.into()],
                "Filter" => vec!["CCITTFaxDecode".into()],
                "DecodeParms" => vec![dictionary! { "K" => -1, "Columns" => 640, "BlackIs1" => true }.into()],
            }, g4(&page))],
            None,
        );
        assert_eq!(first_page_image(&pdf), page);
    }

    #[test]
    fn jbig2_page() {
        let page = bars(640, 400);
        let pdf = pdf_with_images(
            vec![image(640, 400, dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1, "Filter" => "JBIG2Decode" }, jbig2_mmr(&page))],
            None,
        );
        assert_eq!(first_page_image(&pdf), page);
    }

    #[test]
    fn flate_dct_and_raw_pages() {
        let page = bars(640, 400);
        // FlateDecode, 8-bit grey.
        let mut flate = image(640, 400, dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, page.data.clone());
        flate.allows_compression = true;
        flate.compress().unwrap();
        assert_eq!(flate.dict.get(b"Filter").unwrap().as_name().unwrap(), b"FlateDecode");
        assert_eq!(first_page_image(&pdf_with_images(vec![flate], None)), page);
        // Raw 1-bit samples, 0 black.
        let mut bits = vec![0u8; 80 * 400];
        for y in 0..400 {
            for x in 0..640 {
                if page.data[y * 640 + x] == 255 {
                    bits[y * 80 + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        let raw = image(640, 400, dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1 }, bits);
        assert_eq!(first_page_image(&pdf_with_images(vec![raw], None)), page);
        // RGB samples.
        let rgb: Vec<u8> = page.data.iter().flat_map(|&p| [p, p, p]).collect();
        let raw = image(640, 400, dictionary! { "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 }, rgb);
        assert_eq!(first_page_image(&pdf_with_images(vec![raw], None)), page);
        // DCTDecode (JPEG): lossy, so only the size and the bars' darkness.
        let img = image::GrayImage::from_raw(640, 400, page.data.clone()).unwrap();
        let mut jpg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        let dct = image(640, 400, dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => "DCTDecode" }, jpg);
        let got = first_page_image(&pdf_with_images(vec![dct], None));
        assert_eq!((got.width, got.height), (640, 400));
        assert!(got.data[0] < 64 && got.data[640 * 5 + 2] > 192, "{} {}", got.data[0], got.data[640 * 5 + 2]);
        // JPXDecode (JPEG 2000), a raw codestream: lossless here.
        let j2k = crate::ocr::jpx::tests::fixture("halves.j2k");
        let jpx = image(640, 400, dictionary! { "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "JPXDecode" }, j2k.clone());
        let got = first_page_image(&pdf_with_images(vec![jpx], None));
        assert_eq!((got.width, got.height, got.data[10 * 64 + 10], got.data[4 * 64 + 48], got.data[28 * 64 + 48]), (64, 32, 0, 76, 255));
        // Its Decode array is ignored, as PDF says; damaged data is unreadable.
        let jpx = image(640, 400, dictionary! { "Decode" => vec![1.into(), 0.into()], "Filter" => "JPXDecode" }, j2k.clone());
        assert_eq!(first_page_image(&pdf_with_images(vec![jpx], None)).data[10 * 64 + 10], 0);
        let jpx = image(640, 400, dictionary! { "Filter" => "JPXDecode" }, vec![0; 100]);
        let doc = load(&pdf_with_images(vec![jpx], None)).unwrap();
        let pages = scanned_pages(&doc, 10);
        assert!(matches!(decode_image(&doc, &pages[0].images[0]), Err(DecodeError::Invalid(_))));
        // A JP2 file in a PDF as img2pdf writes it (testdata/jpx/letter.pdf).
        let got = first_page_image(&crate::ocr::jpx::tests::fixture("letter.pdf"));
        assert_eq!((got.width, got.height), (1700, 700));
    }

    #[test]
    fn only_pages_without_text_and_with_a_big_image() {
        let page = bars(640, 400);
        let img = || image(640, 400, dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, page.data.clone());
        // A page number does not make a text layer.
        let doc = load(&pdf_with_images(vec![img(), img(), img()], Some("1"))).unwrap();
        let pages = scanned_pages(&doc, 10);
        assert_eq!(pages.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(scanned_pages(&doc, 2).len(), 2, "max pages");
        // A real text layer (an OCR'd scan, a born-digital page).
        let doc = load(&pdf_with_images(vec![img()], Some("This page already has a text layer that Tika reads for us."))).unwrap();
        assert!(scanned_pages(&doc, 10).is_empty());
        // A logo is not a scan.
        let logo = image(120, 40, dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, vec![0; 4800]);
        let doc = load(&pdf_with_images(vec![logo], None)).unwrap();
        assert!(scanned_pages(&doc, 10).is_empty());
        assert!(load(b"%PDF-1.4 not really").is_err());
    }
}
