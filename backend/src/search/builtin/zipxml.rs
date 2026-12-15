//! OOXML (docx, xlsx, pptx) and OpenDocument: a zip of XML parts. The zip
//! is checked before it is opened (entry count), and every part is inflated
//! through a cap (per part and in all), so a zip bomb ends as a short read.
//! The XML is streamed with quick-xml: no DTD is read and no entity is
//! expanded except the five predefined ones and character references.

use std::io::{BufRead, BufReader, Cursor, Read};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use super::{Fail, Out};

/// Entries a document may have (a large deck with its media has a few
/// thousand).
pub(crate) const MAX_ENTRIES: usize = 10_000;
/// Inflated bytes read from one part, at most.
const MAX_PART_BYTES: u64 = 64 << 20;
/// Inflated bytes read from the whole file, at most.
const MAX_TOTAL_BYTES: u64 = 256 << 20;
/// Shared strings (xlsx) kept, at most.
const MAX_SHARED_STRINGS: usize = 1_000_000;

/// A zip of XML parts, with what is left of the inflate budget.
struct Zip<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    left: u64,
}

/// The entry count in the end-of-central-directory record, read before the
/// zip crate reads the directory (which it keeps in memory).
fn entry_count(data: &[u8]) -> Option<usize> {
    const EOCD: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    let from = data.len().saturating_sub(22 + 65_535);
    let at = (from..=data.len().saturating_sub(22)).rev().find(|&i| data[i..].starts_with(&EOCD))?;
    let total = u16::from_le_bytes([data[at + 10], data[at + 11]]);
    Some(total as usize)
}

impl<'a> Zip<'a> {
    fn open(data: &'a [u8]) -> Result<Self, Fail> {
        Self::open_capped(data, MAX_TOTAL_BYTES)
    }

    fn open_capped(data: &'a [u8], total: u64) -> Result<Self, Fail> {
        match entry_count(data) {
            None => return Err(Fail::bad("not a zip file")),
            // 0xFFFF: ZIP64, which no office file of a mail-attachment size needs.
            Some(n) if n > MAX_ENTRIES => return Err(Fail::bad(format!("zip with {n} entries"))),
            Some(_) => {}
        }
        let archive = ZipArchive::new(Cursor::new(data)).map_err(|e| Fail::bad(format!("zip: {e}")))?;
        if archive.len() > MAX_ENTRIES {
            return Err(Fail::bad("zip with too many entries"));
        }
        Ok(Self { archive, left: total })
    }

    fn names(&self) -> Vec<String> {
        self.archive.file_names().filter_map(|n| n.ok().map(|n| n.into_owned())).collect()
    }

    fn has(&self, name: &str) -> bool {
        self.archive.index_for_name(name).is_some()
    }

    /// Read one part through `f`, inflated up to the caps.
    fn with_part<T>(&mut self, name: &str, f: impl FnOnce(&mut dyn BufRead) -> T) -> Result<T, Fail> {
        let cap = self.left.min(MAX_PART_BYTES);
        let entry = self.archive.by_name(name).map_err(|e| Fail::bad(format!("{name}: {e}")))?;
        if entry.encrypted() {
            return Err(Fail::bad("encrypted"));
        }
        let mut counted = Counted { inner: entry.take(cap), read: 0 };
        let result = f(&mut BufReader::new(&mut counted));
        self.left = self.left.saturating_sub(counted.read);
        Ok(result)
    }
}

/// A reader that counts what went through it.
struct Counted<R> {
    inner: R,
    read: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        Ok(n)
    }
}

/// Which text of an XML part is wanted, by local element name.
#[derive(Default)]
struct Rules<'r> {
    /// Text only inside these elements (`None`: all text).
    text_in: Option<&'r [&'r str]>,
    /// Elements whose whole subtree is left out.
    skip: &'r [&'r str],
    /// A line break after these.
    lines: &'r [&'r str],
    /// A line break before these (a footnote inside a paragraph).
    opens: &'r [&'r str],
    /// A tab after these (table cells).
    cells: &'r [&'r str],
    /// Empty elements that stand for a tab.
    tabs: &'r [&'r str],
    /// Empty elements that stand for a line break.
    breaks: &'r [&'r str],
    /// Empty elements that stand for spaces (ODF `text:s`, count in `c`).
    spaces: &'r [&'r str],
}

fn is(name: &str, list: &[&str]) -> bool {
    list.contains(&name)
}

/// The predefined entities and character references; anything else (an
/// entity a DTD would define) is dropped, never expanded.
fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            char::from_u32(code).filter(|c| *c != '\0')
        }
    }
}

fn xml_reader(input: &mut dyn BufRead) -> Reader<&mut dyn BufRead> {
    let mut reader = Reader::from_reader(input);
    let config = reader.config_mut();
    config.trim_text(false);
    config.expand_empty_elements = false;
    config.check_end_names = false;
    reader
}

/// Walk one XML part, writing the wanted text to `out`.
fn walk(input: &mut dyn BufRead, rules: &Rules<'_>, out: &mut Out) -> Result<(), Fail> {
    let mut reader = xml_reader(input);
    let mut buf = Vec::new();
    // Depth inside a skipped subtree, and inside text elements.
    let (mut skipping, mut inside) = (0u32, 0u32);
    loop {
        out.check()?;
        if out.full() {
            return Ok(());
        }
        buf.clear();
        let event = reader.read_event_into(&mut buf).map_err(|e| Fail::bad(format!("XML: {e}")))?;
        match event {
            Event::Start(e) => {
                let name = e.local_name();
                let name = name.as_ref();
                if skipping > 0 || is(name, rules.skip) {
                    skipping += 1;
                    continue;
                }
                if rules.text_in.is_some_and(|t| is(name, t)) {
                    inside += 1;
                }
                if is(name, rules.opens) {
                    out.newline();
                }
            }
            Event::End(e) => {
                let name = e.local_name();
                let name = name.as_ref();
                if skipping > 0 {
                    skipping -= 1;
                    continue;
                }
                if rules.text_in.is_some_and(|t| is(name, t)) {
                    inside = inside.saturating_sub(1);
                }
                if is(name, rules.lines) {
                    out.newline();
                } else if is(name, rules.cells) {
                    out.ch('\t');
                }
            }
            Event::Empty(e) if skipping == 0 => {
                let name = e.local_name();
                let name = name.as_ref();
                if is(name, rules.tabs) {
                    out.ch('\t');
                } else if is(name, rules.breaks) || is(name, rules.lines) {
                    out.newline();
                } else if is(name, rules.spaces) {
                    let n = attr(&e, "c").and_then(|c| c.parse::<usize>().ok()).unwrap_or(1).clamp(1, 16);
                    for _ in 0..n {
                        out.ch(' ');
                    }
                }
            }
            Event::Text(t) if skipping == 0 && (rules.text_in.is_none() || inside > 0) => out.push(&t.xml10_content()),
            Event::CData(t) if skipping == 0 && (rules.text_in.is_none() || inside > 0) => out.push(&t.xml10_content()),
            Event::GeneralRef(r) if skipping == 0 && (rules.text_in.is_none() || inside > 0) => {
                if let Some(c) = entity(&r) {
                    out.ch(c);
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// An attribute's value (by local name), unescaped as far as is safe.
fn attr(e: &BytesStart<'_>, local: &str) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == local).map(|a| {
        let raw = a.value.to_string();
        if raw.contains('&') { unescape(&raw) } else { raw }
    })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        match rest.find(';').filter(|&j| j <= 10) {
            Some(j) => {
                if let Some(c) = entity(&rest[..j]) {
                    out.push(c);
                }
                rest = &rest[j + 1..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

/// Read one part with `rules`, if the zip has it. An XML error after some
/// text keeps that text; parts after it are still read.
fn part(zip: &mut Zip<'_>, name: &str, rules: &Rules<'_>, out: &mut Out) -> Result<(), Fail> {
    if out.full() || !zip.has(name) {
        return Ok(());
    }
    out.blank_line();
    match zip.with_part(name, |r| walk(r, rules, out))? {
        Err(Fail::Unreadable(e)) if out.is_empty() => Err(Fail::Unreadable(e)),
        Err(Fail::Timeout) => Err(Fail::Timeout),
        _ => Ok(()),
    }
}

/// The parts named `<dir><stem><n>.xml`, in the order of `n`.
fn numbered(names: &[String], dir: &str, stem: &str) -> Vec<String> {
    let mut found: Vec<(u32, String)> = names
        .iter()
        .filter_map(|n| {
            let rest = n.strip_prefix(dir)?.strip_prefix(stem)?.strip_suffix(".xml")?;
            Some((rest.parse().ok()?, n.clone()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, n)| n).collect()
}

/// Left out in OOXML: the fallback copy of content (text boxes come twice),
/// field codes, deleted text, phonetic guides.
const OOXML_SKIP: &[&str] = &["Fallback", "instrText", "delText", "delInstrText", "rPh"];

pub fn docx(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    docx_capped(data, out, MAX_TOTAL_BYTES)
}

/// `docx` with another inflate budget (the tests' zip bombs).
pub(crate) fn docx_capped(data: &[u8], out: &mut Out, total: u64) -> Result<(), Fail> {
    let mut zip = Zip::open_capped(data, total)?;
    if !zip.has("word/document.xml") {
        return Err(Fail::bad("no word/document.xml"));
    }
    let rules = Rules {
        text_in: Some(&["t"]),
        skip: OOXML_SKIP,
        lines: &["p"],
        cells: &["tc"],
        tabs: &["tab", "ptab"],
        breaks: &["br", "cr"],
        ..Default::default()
    };
    let names = zip.names();
    part(&mut zip, "word/document.xml", &rules, out)?;
    for stem in ["header", "footer"] {
        for name in numbered(&names, "word/", stem) {
            part(&mut zip, &name, &rules, out)?;
        }
    }
    for name in ["word/footnotes.xml", "word/endnotes.xml", "word/comments.xml"] {
        part(&mut zip, name, &rules, out)?;
    }
    Ok(())
}

pub fn pptx(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let mut zip = Zip::open(data)?;
    let names = zip.names();
    let slides = numbered(&names, "ppt/slides/", "slide");
    if slides.is_empty() && !zip.has("ppt/presentation.xml") {
        return Err(Fail::bad("no ppt/presentation.xml"));
    }
    let rules = Rules {
        text_in: Some(&["t", "text"]),
        skip: OOXML_SKIP,
        lines: &["p", "cm"],
        cells: &["tc"],
        breaks: &["br"],
        ..Default::default()
    };
    for name in slides {
        part(&mut zip, &name, &rules, out)?;
    }
    for name in numbered(&names, "ppt/notesSlides/", "notesSlide") {
        part(&mut zip, &name, &rules, out)?;
    }
    for name in numbered(&names, "ppt/comments/", "comment") {
        part(&mut zip, &name, &rules, out)?;
    }
    for name in numbered(&names, "ppt/comments/", "modernComment_") {
        part(&mut zip, &name, &rules, out)?;
    }
    Ok(())
}

pub fn xlsx(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let mut zip = Zip::open(data)?;
    if !zip.has("xl/workbook.xml") {
        return Err(Fail::bad("no xl/workbook.xml"));
    }
    let names = zip.names();
    let shared = if zip.has("xl/sharedStrings.xml") {
        zip.with_part("xl/sharedStrings.xml", |r| shared_strings(r, out))??
    } else {
        Vec::new()
    };
    // The sheet names, as Tika gives them (a heading per sheet).
    zip.with_part("xl/workbook.xml", |r| sheet_names(r, out))??;
    let mut sheets = numbered(&names, "xl/worksheets/", "sheet");
    // Not numbered the usual way (written by other programs): all of them.
    if sheets.is_empty() {
        sheets = names.iter().filter(|n| n.starts_with("xl/worksheets/") && n.ends_with(".xml") && !n.contains("/_rels/")).cloned().collect();
    }
    for name in sheets {
        if out.full() {
            break;
        }
        out.blank_line();
        match zip.with_part(&name, |r| sheet(r, &shared, out))? {
            Err(Fail::Timeout) => return Err(Fail::Timeout),
            Err(Fail::Unreadable(e)) if out.is_empty() => return Err(Fail::Unreadable(e)),
            _ => {}
        }
    }
    let rules = Rules { text_in: Some(&["t"]), skip: OOXML_SKIP, lines: &["comment", "p"], ..Default::default() };
    for name in numbered(&names, "xl/", "comments") {
        part(&mut zip, &name, &rules, out)?;
    }
    Ok(())
}

/// xl/sharedStrings.xml: the text of each `si`, in order (the cells refer to
/// them by index). Past the output's room only empty strings are kept, so
/// the indexes stay right.
fn shared_strings(input: &mut dyn BufRead, out: &mut Out) -> Result<Vec<String>, Fail> {
    let mut reader = xml_reader(input);
    let mut buf = Vec::new();
    let mut strings: Vec<String> = Vec::new();
    let (mut current, mut in_si, mut in_t, mut skipping) = (String::new(), false, 0u32, 0u32);
    // Room for the text kept: what the output can still take.
    let mut room = out.cap.saturating_sub(out.buf.len());
    loop {
        out.check()?;
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            // Keep what was read; the cells after it show without text.
            Err(_) if !strings.is_empty() => break,
            Err(e) => return Err(Fail::bad(format!("XML: {e}"))),
        };
        match event {
            Event::Start(e) => match e.local_name().as_ref() {
                _ if skipping > 0 => skipping += 1,
                "rPh" => skipping = 1,
                "si" => {
                    in_si = true;
                    current.clear();
                }
                "t" if in_si => in_t += 1,
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                _ if skipping > 0 => skipping -= 1,
                "t" => in_t = in_t.saturating_sub(1),
                "si" => {
                    in_si = false;
                    let s = if current.len() <= room { std::mem::take(&mut current) } else { String::new() };
                    room = room.saturating_sub(s.len());
                    strings.push(s);
                    if strings.len() >= MAX_SHARED_STRINGS {
                        break;
                    }
                }
                _ => {}
            },
            Event::Empty(e) if e.local_name().as_ref() == "si" => strings.push(String::new()),
            Event::Text(t) if in_t > 0 && skipping == 0 && current.len() <= room => current.push_str(&t.xml10_content()),
            Event::CData(t) if in_t > 0 && skipping == 0 && current.len() <= room => current.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if in_t > 0 && skipping == 0 => {
                if let Some(c) = entity(&r) {
                    current.push(c);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

/// xl/workbook.xml: the sheet names, one per line.
fn sheet_names(input: &mut dyn BufRead, out: &mut Out) -> Result<(), Fail> {
    let mut reader = xml_reader(input);
    let mut buf = Vec::new();
    loop {
        out.check()?;
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == "sheet" => {
                if let Some(name) = attr(&e, "name") {
                    out.push(&name);
                    out.newline();
                }
            }
            Ok(Event::Eof) | Err(_) => return Ok(()),
            _ => {}
        }
        buf.clear();
    }
}

/// One worksheet: each row's cells, tab-separated, a row per line. Shared
/// strings come from `shared`, inline strings and values (numbers, formula
/// results) from the sheet; booleans and errors are left out.
fn sheet(input: &mut dyn BufRead, shared: &[String], out: &mut Out) -> Result<(), Fail> {
    let mut reader = xml_reader(input);
    let mut buf = Vec::new();
    let mut cell_type: Option<Vec<u8>> = None;
    let (mut in_v, mut in_t) = (false, 0u32);
    let mut value = String::new();
    let mut row_has = false;
    loop {
        out.check()?;
        if out.full() {
            return Ok(());
        }
        let event = reader.read_event_into(&mut buf).map_err(|e| Fail::bad(format!("XML: {e}")))?;
        match event {
            Event::Start(e) => match e.local_name().as_ref() {
                "c" => {
                    cell_type = Some(e.attributes().flatten().find(|a| a.key.local_name().as_ref() == "t").map(|a| a.value.as_bytes().to_vec()).unwrap_or_default());
                    value.clear();
                }
                "v" => in_v = true,
                "t" => in_t += 1,
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                "v" => in_v = false,
                "t" => in_t = in_t.saturating_sub(1),
                "c" => {
                    let t = cell_type.take().unwrap_or_default();
                    let v = value.trim();
                    let number;
                    let text: Option<&str> = match t.as_slice() {
                        b"s" => v.parse::<usize>().ok().and_then(|i| shared.get(i)).map(String::as_str),
                        b"b" => Some(if v == "1" { "TRUE" } else { "FALSE" }),
                        b"e" => None,
                        b"str" | b"inlineStr" => Some(v),
                        // Numbers as written ("0.98026851377699997"): the
                        // shortest form that reads back the same.
                        _ => match v.parse::<f64>() {
                            Ok(n) if n.is_finite() => {
                                number = super::ole::number(n);
                                Some(number.as_str())
                            }
                            _ => Some(v),
                        },
                    };
                    if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
                        if row_has {
                            out.ch('\t');
                        }
                        out.push(text);
                        row_has = true;
                    }
                }
                "row" => {
                    if row_has {
                        out.newline();
                    }
                    row_has = false;
                }
                _ => {}
            },
            Event::Text(t) if cell_type.is_some() && (in_v || in_t > 0) && value.len() < 32 * 1024 => value.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if cell_type.is_some() && (in_v || in_t > 0) => {
                if let Some(c) = entity(&r) {
                    value.push(c);
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
        buf.clear();
    }
}

/// OpenDocument (odt, ods, odp, odg, ...): content.xml, then the headers
/// and footers of the master pages in styles.xml.
pub fn odf(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let mut zip = Zip::open(data)?;
    if !zip.has("content.xml") {
        return Err(Fail::bad("no content.xml"));
    }
    let content = Rules {
        // Deleted text in tracked changes; the document's styles and
        // declarations hold no text worth searching; a footnote's number.
        skip: &["tracked-changes", "automatic-styles", "font-face-decls", "sequence-decls", "forms", "scripts", "note-citation"],
        lines: &["p", "h", "table-row", "frame", "note"],
        opens: &["note"],
        cells: &["table-cell"],
        tabs: &["tab"],
        breaks: &["line-break"],
        spaces: &["s"],
        ..Default::default()
    };
    part(&mut zip, "content.xml", &content, out)?;
    // A spreadsheet's headers and footers are only fields (sheet name, page).
    let spreadsheet = zip.has("mimetype") && zip.with_part("mimetype", |r| {
        let mut m = String::new();
        let _ = r.take(200).read_to_string(&mut m);
        m.contains("spreadsheet")
    })?;
    if !spreadsheet {
        let styles = Rules {
            text_in: Some(&["header", "footer", "header-first", "footer-first", "header-left", "footer-left"]),
            // Fields show placeholders here, not the values in the document.
            skip: &["page-number", "page-count", "date", "time", "sheet-name", "file-name", "chapter", "title", "subject", "author-name", "author-initials"],
            ..content
        };
        part(&mut zip, "styles.xml", &styles, out)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn entities_are_never_expanded() {
        assert_eq!(entity("amp"), Some('&'));
        assert_eq!(entity("#xE4"), Some('ä'));
        assert_eq!(entity("#228"), Some('ä'));
        assert_eq!(entity("lol9"), None);
        assert_eq!(entity("#0"), None);
        assert_eq!(unescape("a &amp; b &lol; &#x41;&"), "a & b  A&");
    }

    #[test]
    fn eocd_entry_count() {
        assert_eq!(entry_count(b"nothing"), None);
        let mut z = b"junk".to_vec();
        z.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 0x34, 0x12, 0x34, 0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(entry_count(&z), Some(0x1234));
    }
}
