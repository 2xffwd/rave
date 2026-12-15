//! The legacy binary Office files (Word, Excel and PowerPoint 97–2003):
//! OLE compound files, read with cfb. Best effort:
//! - .doc: the text through the piece table (Word 97 and later), fields'
//!   instructions left out. Word 6/95 files are not read.
//! - .xls: BIFF8 (Excel 97 and later) and BIFF5/7 (Excel 5/95): sheet
//!   names, shared strings and inline strings, numbers and cached formula
//!   results.
//! - .ppt: the text atoms of the slides and notes (masters left out).
//!
//! Encrypted files are not read. Unread files go to Tika when it is set up.

use std::io::{Cursor, Read};

use super::{Fail, Out};

/// Bytes read from one stream, at most (a stream cannot really be larger
/// than the file; this only bounds a damaged sector chain).
const MAX_STREAM: u64 = 64 << 20;

fn open(data: &[u8]) -> Result<cfb::CompoundFile<Cursor<&[u8]>>, Fail> {
    cfb::CompoundFile::open(Cursor::new(data)).map_err(|e| Fail::bad(format!("OLE: {e}")))
}

fn stream(file: &mut cfb::CompoundFile<Cursor<&[u8]>>, name: &str) -> Result<Option<Vec<u8>>, Fail> {
    if !file.is_stream(name) {
        return Ok(None);
    }
    let mut s = file.open_stream(name).map_err(|e| Fail::bad(format!("{name}: {e}")))?;
    let mut buf = Vec::new();
    (&mut s).take(MAX_STREAM).read_to_end(&mut buf).map_err(|e| Fail::bad(format!("{name}: {e}")))?;
    Ok(Some(buf))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn utf16(b: &[u8]) -> impl Iterator<Item = char> + '_ {
    char::decode_utf16(b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c))).map(|c| c.unwrap_or('\u{FFFD}'))
}

fn latin1(b: &[u8]) -> impl Iterator<Item = char> + '_ {
    b.iter().map(|&c| c as char)
}

// ---------------------------------------------------------------------------
// Word
// ---------------------------------------------------------------------------

/// Word's text: paragraphs, cells and fields (only their results).
struct WordText<'o> {
    out: &'o mut Out,
    /// Open fields; `true` while in a field's instructions.
    fields: Vec<bool>,
}

impl WordText<'_> {
    fn ch(&mut self, c: char) {
        match c {
            '\u{13}' => {
                if self.fields.len() < 64 {
                    self.fields.push(true);
                }
            }
            '\u{14}' => {
                if let Some(f) = self.fields.last_mut() {
                    *f = false;
                }
            }
            '\u{15}' => {
                self.fields.pop();
            }
            _ if self.fields.last() == Some(&true) => {}
            '\r' | '\u{0B}' | '\u{0C}' | '\u{0E}' => self.out.newline(),
            '\u{07}' => self.out.ch('\t'),
            '\u{1E}' => self.out.ch('-'),
            '\u{A0}' => self.out.ch(' '),
            '\u{1F}' => {}
            c if c.is_control() && c != '\t' => {}
            c => self.out.ch(c),
        }
    }
}

pub fn doc(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let mut file = open(data)?;
    let word = stream(&mut file, "WordDocument")?.ok_or_else(|| Fail::bad("no WordDocument stream"))?;
    if u16_at(&word, 0) != Some(0xA5EC) {
        return Err(Fail::bad("not a Word document"));
    }
    let flags = u16_at(&word, 0x0A).unwrap_or(0);
    if flags & 0x0100 != 0 {
        return Err(Fail::bad("encrypted"));
    }
    if u16_at(&word, 2).unwrap_or(0) < 101 {
        return Err(Fail::bad("Word 6/95 document"));
    }
    // The FIB: base (32 bytes), then the u16 and u32 arrays, then the
    // FC/LCB pairs; fcClx/lcbClx is pair 33.
    let csw = u16_at(&word, 32).ok_or_else(|| Fail::bad("short FIB"))? as usize;
    let at = 34 + csw * 2;
    let cslw = u16_at(&word, at).ok_or_else(|| Fail::bad("short FIB"))? as usize;
    let at = at + 2 + cslw * 4;
    let pairs = u16_at(&word, at).ok_or_else(|| Fail::bad("short FIB"))? as usize;
    if pairs <= 33 {
        return Err(Fail::bad("no piece table"));
    }
    let clx_at = at + 2 + 33 * 8;
    let (fc_clx, lcb_clx) = (u32_at(&word, clx_at).unwrap_or(0) as usize, u32_at(&word, clx_at + 4).unwrap_or(0) as usize);
    let table_name = if flags & 0x0200 != 0 { "1Table" } else { "0Table" };
    let table = stream(&mut file, table_name)?.ok_or_else(|| Fail::bad("no table stream"))?;
    let clx = table.get(fc_clx..fc_clx.saturating_add(lcb_clx)).ok_or_else(|| Fail::bad("piece table out of range"))?;
    // Skip the Prc (formatting) entries to the Pcdt.
    let mut i = 0;
    while clx.get(i) == Some(&0x01) {
        let cb = u16_at(clx, i + 1).ok_or_else(|| Fail::bad("bad Clx"))? as usize;
        i += 3 + cb;
    }
    if clx.get(i) != Some(&0x02) {
        return Err(Fail::bad("bad Clx"));
    }
    let lcb = u32_at(clx, i + 1).ok_or_else(|| Fail::bad("bad Pcdt"))? as usize;
    let plc = clx.get(i + 5..(i + 5).saturating_add(lcb)).ok_or_else(|| Fail::bad("bad Pcdt"))?;
    if plc.len() < 16 {
        return Ok(());
    }
    let n = (plc.len() - 4) / 12;
    let mut text = WordText { out, fields: Vec::new() };
    for k in 0..n {
        text.out.check()?;
        if text.out.full() {
            break;
        }
        let (Some(start), Some(end)) = (u32_at(plc, k * 4), u32_at(plc, (k + 1) * 4)) else { break };
        let count = end.saturating_sub(start) as usize;
        let Some(fc) = u32_at(plc, (n + 1) * 4 + k * 8 + 2) else { break };
        let offset = (fc & 0x3FFF_FFFF) as usize;
        if fc & 0x4000_0000 != 0 {
            // 8-bit characters (Windows-1252) at fc / 2.
            let from = offset / 2;
            let Some(bytes) = word.get(from..from.saturating_add(count).min(word.len())) else { continue };
            let (s, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            for c in s.chars() {
                text.ch(c);
            }
        } else {
            let Some(bytes) = word.get(offset..offset.saturating_add(count * 2).min(word.len())) else { continue };
            for c in utf16(bytes) {
                text.ch(c);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Excel
// ---------------------------------------------------------------------------

/// The bytes of one record and the CONTINUE records after it, read as one
/// with the boundaries kept: a string's characters that run into the next
/// CONTINUE start there with a fresh flags byte.
struct Segments<'a> {
    segs: Vec<&'a [u8]>,
    seg: usize,
    pos: usize,
}

impl<'a> Segments<'a> {
    fn byte(&mut self) -> Option<u8> {
        loop {
            let s = self.segs.get(self.seg)?;
            if let Some(&b) = s.get(self.pos) {
                self.pos += 1;
                return Some(b);
            }
            self.seg += 1;
            self.pos = 0;
        }
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes([self.byte()?, self.byte()?]))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes([self.byte()?, self.byte()?, self.byte()?, self.byte()?]))
    }
    fn skip(&mut self, mut n: usize) -> Option<()> {
        while n > 0 {
            let s = self.segs.get(self.seg)?;
            let here = (s.len() - self.pos.min(s.len())).min(n);
            if here == 0 {
                self.seg += 1;
                self.pos = 0;
                continue;
            }
            self.pos += here;
            n -= here;
        }
        Some(())
    }
    /// `count` characters, 16-bit when `wide`; at a CONTINUE boundary the
    /// next record's first byte says which.
    fn chars(&mut self, count: usize, mut wide: bool, into: &mut String) -> Option<()> {
        let mut left = count;
        while left > 0 {
            let s = self.segs.get(self.seg)?;
            if self.pos >= s.len() {
                self.seg += 1;
                self.pos = 0;
                wide = self.segs.get(self.seg)?.first()? & 1 != 0;
                self.pos = 1;
                continue;
            }
            let width = if wide { 2 } else { 1 };
            let take = ((s.len() - self.pos) / width).min(left);
            if take == 0 {
                // An odd byte at the end: damaged.
                return None;
            }
            let bytes = &s[self.pos..self.pos + take * width];
            if wide { into.extend(utf16(bytes)) } else { into.extend(latin1(bytes)) }
            self.pos += take * width;
            left -= take;
        }
        Some(())
    }
}

/// One XLUnicodeRichExtendedString (the SST's strings).
fn rich_string(s: &mut Segments<'_>, room: usize) -> Option<String> {
    let cch = s.u16()? as usize;
    let flags = s.byte()?;
    let runs = if flags & 0x08 != 0 { s.u16()? as usize } else { 0 };
    let ext = if flags & 0x04 != 0 { s.u32()? as usize } else { 0 };
    let mut text = String::new();
    s.chars(cch, flags & 0x01 != 0, &mut text)?;
    s.skip(runs * 4)?;
    s.skip(ext)?;
    if text.len() > room {
        text.clear();
    }
    Some(text)
}

/// An XLUnicodeString (u16 count) or ShortXLUnicodeString (u8 count) in one record.
fn plain_string(b: &[u8], short: bool) -> Option<String> {
    let (cch, at) = if short { (*b.first()? as usize, 1) } else { (u16_at(b, 0)? as usize, 2) };
    let flags = *b.get(at)?;
    let body = &b[at + 1..];
    Some(if flags & 0x01 != 0 {
        utf16(body.get(..(cch * 2).min(body.len() & !1))?).collect()
    } else {
        latin1(body.get(..cch.min(body.len()))?).collect()
    })
}

pub(crate) fn number(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 { format!("{}", v as i64) } else { format!("{v}") }
}

fn rk(rk: u32) -> f64 {
    let v = if rk & 0x02 != 0 { f64::from((rk as i32) >> 2) } else { f64::from_bits(u64::from(rk & 0xFFFF_FFFC) << 32) };
    if rk & 0x01 != 0 { v / 100.0 } else { v }
}

/// Cells of a sheet: a tab between them, a line per row.
struct Cells<'o> {
    out: &'o mut Out,
    row: Option<u16>,
}

impl Cells<'_> {
    fn cell(&mut self, row: u16, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        match self.row {
            Some(r) if r == row => self.out.ch('\t'),
            Some(_) => self.out.newline(),
            None => {}
        }
        self.row = Some(row);
        self.out.push(text);
    }
    fn end(&mut self) {
        self.row = None;
        self.out.blank_line();
    }
}

pub fn xls(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let mut file = open(data)?;
    let book = match stream(&mut file, "Workbook")? {
        Some(b) => b,
        // Excel 5/95 (BIFF5/BIFF7).
        None => stream(&mut file, "Book")?.ok_or_else(|| Fail::bad("no Workbook stream"))?,
    };
    // The records, as (type, data).
    let mut records: Vec<(u16, &[u8])> = Vec::new();
    let mut at = 0usize;
    while at + 4 <= book.len() {
        let (typ, len) = (u16_at(&book, at).unwrap_or(0), u16_at(&book, at + 2).unwrap_or(0) as usize);
        let body = book.get(at + 4..(at + 4 + len).min(book.len())).unwrap_or(&[]);
        records.push((typ, body));
        at += 4 + len;
    }
    // BOF: BIFF8 is version 0x0600, BIFF5/7 0x0500 (8-bit strings in the
    // workbook's code page, no shared strings).
    let biff5 = match records.first() {
        Some((0x0809, b)) if u16_at(b, 0) == Some(0x0600) => false,
        Some((0x0809, b)) if u16_at(b, 0) == Some(0x0500) => true,
        _ => return Err(Fail::bad("not a BIFF5 or BIFF8 workbook")),
    };
    let mut codepage: &'static encoding_rs::Encoding = encoding_rs::WINDOWS_1252;
    // A BIFF5 string: a count (u8 or u16) and that many 8-bit characters.
    let ansi = |b: &[u8], short: bool, enc: &'static encoding_rs::Encoding| -> Option<String> {
        let (cch, at) = if short { (*b.first()? as usize, 1) } else { (u16_at(b, 0)? as usize, 2) };
        let body = b.get(at..)?;
        Some(enc.decode_without_bom_handling(body.get(..cch.min(body.len()))?).0.into_owned())
    };
    let mut sst: Vec<String> = Vec::new();
    let mut room = out.cap.saturating_sub(out.buf.len());
    let mut cells = Cells { out, row: None };
    let mut string_result_row: Option<u16> = None;
    let mut i = 0;
    let mut substreams = 0u32;
    while i < records.len() {
        cells.out.check()?;
        if cells.out.full() {
            break;
        }
        let (typ, body) = records[i];
        i += 1;
        match typ {
            // FILEPASS: encrypted.
            0x002F => return Err(Fail::bad("encrypted")),
            0x0809 => {
                substreams += 1;
                cells.row = None;
            }
            0x000A => cells.end(),
            // BOUNDSHEET: the sheet names, as headings at the top.
            // CODEPAGE (BIFF5: the 8-bit strings' code page).
            0x0042 if biff5 => {
                if let Some(enc) = u16_at(body, 0).and_then(codepage_encoding) {
                    codepage = enc;
                }
            }
            0x0085 if substreams == 1 => {
                let name = if biff5 { body.get(6..).and_then(|b| ansi(b, true, codepage)) } else { body.get(6..).and_then(|b| plain_string(b, true)) };
                if let Some(name) = name {
                    cells.out.push(&name);
                    cells.out.newline();
                }
            }
            0x00FC => {
                let mut segs = vec![body];
                while i < records.len() && records[i].0 == 0x003C {
                    segs.push(records[i].1);
                    i += 1;
                }
                let unique = u32_at(body, 4).unwrap_or(0) as usize;
                let mut s = Segments { segs, seg: 0, pos: 8 };
                for _ in 0..unique.min(1_000_000) {
                    match rich_string(&mut s, room) {
                        Some(text) => {
                            room = room.saturating_sub(text.len());
                            sst.push(text);
                        }
                        None => break,
                    }
                }
            }
            // LABELSST
            0x00FD => {
                if let (Some(row), Some(idx)) = (u16_at(body, 0), u32_at(body, 6))
                    && let Some(text) = sst.get(idx as usize)
                {
                    cells.cell(row, &text.clone());
                }
            }
            // LABEL, RSTRING
            0x0204 | 0x00D6 => {
                let text = if biff5 { body.get(6..).and_then(|b| ansi(b, false, codepage)) } else { body.get(6..).and_then(|b| plain_string(b, false)) };
                if let (Some(row), Some(text)) = (u16_at(body, 0), text) {
                    cells.cell(row, &text);
                }
            }
            // NUMBER
            0x0203 => {
                if let (Some(row), Some(bytes)) = (u16_at(body, 0), body.get(6..14)) {
                    let v = f64::from_le_bytes(bytes.try_into().unwrap_or([0; 8]));
                    cells.cell(row, &number(v));
                }
            }
            // RK
            0x027E => {
                if let (Some(row), Some(v)) = (u16_at(body, 0), u32_at(body, 6)) {
                    cells.cell(row, &number(rk(v)));
                }
            }
            // MULRK: several RK cells in one row.
            0x00BD => {
                if let Some(row) = u16_at(body, 0) {
                    let mut at = 4;
                    while at + 6 <= body.len().saturating_sub(2) {
                        if let Some(v) = u32_at(body, at + 2) {
                            cells.cell(row, &number(rk(v)));
                        }
                        at += 6;
                    }
                }
            }
            // FORMULA: a cached number, or a string in the STRING record after it.
            0x0006 => {
                if let (Some(row), Some(bytes)) = (u16_at(body, 0), body.get(6..14)) {
                    if bytes[6] == 0xFF && bytes[7] == 0xFF {
                        if bytes[0] == 0 {
                            string_result_row = Some(row);
                        }
                    } else {
                        let v = f64::from_le_bytes(bytes.try_into().unwrap_or([0; 8]));
                        cells.cell(row, &number(v));
                    }
                }
            }
            // STRING (a formula's text result)
            0x0207 => {
                let text = if biff5 { ansi(body, false, codepage) } else { plain_string(body, false) };
                if let (Some(row), Some(text)) = (string_result_row.take(), text) {
                    cells.cell(row, &text);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The encoding of a Windows code page number (BIFF5's CODEPAGE record).
fn codepage_encoding(cp: u16) -> Option<&'static encoding_rs::Encoding> {
    use encoding_rs as e;
    Some(match cp {
        874 => e::WINDOWS_874,
        932 => e::SHIFT_JIS,
        936 => e::GBK,
        949 => e::EUC_KR,
        950 => e::BIG5,
        1200 => e::UTF_16LE,
        1250 => e::WINDOWS_1250,
        1251 => e::WINDOWS_1251,
        1252 | 0x8001 => e::WINDOWS_1252,
        1253 => e::WINDOWS_1253,
        1254 => e::WINDOWS_1254,
        1255 => e::WINDOWS_1255,
        1256 => e::WINDOWS_1256,
        1257 => e::WINDOWS_1257,
        1258 => e::WINDOWS_1258,
        10000 | 0x8000 => e::MACINTOSH,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// PowerPoint
// ---------------------------------------------------------------------------

pub fn ppt(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let mut file = open(data)?;
    if file.is_stream("EncryptedSummary") {
        return Err(Fail::bad("encrypted"));
    }
    let doc = stream(&mut file, "PowerPoint Document")?.ok_or_else(|| Fail::bad("no PowerPoint Document stream"))?;
    let mut at = 0usize;
    while at + 8 <= doc.len() {
        out.check()?;
        if out.full() {
            break;
        }
        let ver_inst = u16_at(&doc, at).unwrap_or(0);
        let typ = u16_at(&doc, at + 2).unwrap_or(0);
        let len = u32_at(&doc, at + 4).unwrap_or(0) as usize;
        let body = at + 8;
        let end = body.saturating_add(len).min(doc.len());
        if ver_inst & 0x000F == 0x000F {
            // A container: step into it, except the masters (their
            // "Click to edit" placeholders) and embedded objects.
            at = if matches!(typ, 0x03F8 | 0x0FC1 | 0x1011) { end } else { body };
            continue;
        }
        match typ {
            // TextCharsAtom (UTF-16), TextBytesAtom (8-bit).
            0x0FA0 | 0x0FA8 => {
                let text: String = if typ == 0x0FA0 { utf16(&doc[body..end - ((end - body) % 2)]).collect() } else { latin1(&doc[body..end]).collect() };
                // "*": the placeholder of a slide number or date field.
                if text.trim() != "*" {
                    for c in text.chars() {
                        out.ch(if c == '\r' || c == '\u{0B}' { '\n' } else { c });
                    }
                    out.newline();
                }
            }
            _ => {}
        }
        at = end.max(body);
    }
    Ok(())
}
