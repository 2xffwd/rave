//! RTF: the text of the document, without the font, colour and style
//! tables, pictures, embedded objects and field instructions. Characters
//! come as `\uN` (Unicode) or `\'hh` (a byte in the document's code page,
//! `\ansicpgN`). Groups nest without recursion; past `MAX_DEPTH` the
//! content is skipped.

use encoding_rs::Encoding;

use super::{Fail, Out};

const MAX_DEPTH: usize = 512;

/// Destinations with no text for search.
const SKIP: &[&str] = &[
    "fonttbl", "colortbl", "stylesheet", "info", "pict", "objdata", "themedata", "colorschememapping", "datastore", "latentstyles",
    "listtable", "listoverridetable", "rsidtbl", "generator", "xmlnstbl", "mmathPr", "fldinst", "filetbl", "revtbl", "pgdsctbl",
    "listtext", "pntext", "pntxta", "pntxtb", "bkmkstart", "bkmkend", "nonshppict", "shpinst", "userprops", "wgrffmtfilter",
    "defchp", "defpap", "xmlopen", "passwordhash", "protusertbl", "template", "docvar", "keycode", "falt", "panose",
];

#[derive(Clone, Copy)]
struct State {
    skip: bool,
    /// Characters after `\uN` that stand in for it (`\ucN`).
    uc: u32,
}

/// The encoding of a Windows code page (`\ansicpg`), Windows-1252 when
/// unknown.
fn codepage(cp: i32) -> &'static Encoding {
    let label = match cp {
        874 => "windows-874",
        932 => "shift_jis",
        936 => "gbk",
        949 => "euc-kr",
        950 => "big5",
        1250..=1258 => return Encoding::for_label(format!("windows-{cp}").as_bytes()).unwrap_or(encoding_rs::WINDOWS_1252),
        10000 => "macintosh",
        20866 => "koi8-r",
        28591 => "iso-8859-1",
        65001 => "utf-8",
        _ => "windows-1252",
    };
    Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::WINDOWS_1252)
}

struct Text<'o> {
    out: &'o mut Out,
    /// Bytes in the code page, decoded together (a double-byte character
    /// comes as two `\'hh`).
    bytes: Vec<u8>,
    encoding: &'static Encoding,
}

impl Text<'_> {
    fn flush(&mut self) {
        if !self.bytes.is_empty() {
            let (text, _, _) = self.encoding.decode(&self.bytes);
            self.out.push(&text);
            self.bytes.clear();
        }
    }
    fn ch(&mut self, c: char) {
        self.flush();
        self.out.ch(c);
    }
}

pub fn read(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let start = data.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
    if !data[start..].starts_with(b"{\\rtf") {
        return Err(Fail::bad("not RTF"));
    }
    let mut text = Text { out, bytes: Vec::new(), encoding: encoding_rs::WINDOWS_1252 };
    let mut stack: Vec<State> = Vec::new();
    let mut state = State { skip: false, uc: 1 };
    // Characters still to drop after a `\uN`.
    let mut drop = 0u32;
    // Levels nested past MAX_DEPTH.
    let mut too_deep = 0usize;
    let mut i = start;
    while i < data.len() {
        text.out.check()?;
        if text.out.full() {
            break;
        }
        let b = data[i];
        match b {
            b'{' => {
                i += 1;
                if stack.len() >= MAX_DEPTH {
                    too_deep += 1;
                    state.skip = true;
                    continue;
                }
                stack.push(state);
                drop = 0;
            }
            b'}' => {
                i += 1;
                if too_deep > 0 {
                    too_deep -= 1;
                    continue;
                }
                text.flush();
                state = stack.pop().unwrap_or(state);
                drop = 0;
            }
            b'\\' => {
                i += 1;
                let Some(&c) = data.get(i) else { break };
                if c.is_ascii_alphabetic() {
                    let name_start = i;
                    while i < data.len() && data[i].is_ascii_alphabetic() && i - name_start < 32 {
                        i += 1;
                    }
                    let name = std::str::from_utf8(&data[name_start..i]).unwrap_or("");
                    let num_start = i;
                    if i < data.len() && data[i] == b'-' {
                        i += 1;
                    }
                    while i < data.len() && data[i].is_ascii_digit() && i - num_start < 11 {
                        i += 1;
                    }
                    let param: Option<i32> = std::str::from_utf8(&data[num_start..i]).ok().and_then(|n| n.parse().ok());
                    if i < data.len() && data[i] == b' ' {
                        i += 1;
                    }
                    if name == "bin" {
                        // Raw bytes follow: skip them whatever the state.
                        i = i.saturating_add(param.unwrap_or(0).max(0) as usize).min(data.len());
                        continue;
                    }
                    if SKIP.contains(&name) {
                        state.skip = true;
                        continue;
                    }
                    if name == "ansicpg" {
                        text.flush();
                        text.encoding = codepage(param.unwrap_or(1252));
                        continue;
                    }
                    if name == "uc" {
                        state.uc = param.unwrap_or(1).clamp(0, 8) as u32;
                        continue;
                    }
                    if state.skip {
                        continue;
                    }
                    if name == "u" {
                        if let Some(n) = param {
                            let code = if n < 0 { (n + 65536) as u32 } else { n as u32 };
                            text.flush();
                            // Surrogate pairs come as two `\u`.
                            if let Some(c) = char::from_u32(code) {
                                text.ch(c);
                            } else {
                                text.ch('\u{FFFD}');
                            }
                            drop = state.uc;
                        }
                        continue;
                    }
                    drop = drop.saturating_sub(1);
                    match name {
                        "par" | "line" | "sect" | "page" | "row" | "lbr" => {
                            text.flush();
                            text.out.newline();
                        }
                        "tab" | "cell" | "nestcell" => text.ch('\t'),
                        "emdash" => text.ch('—'),
                        "endash" => text.ch('–'),
                        "bullet" => text.ch('•'),
                        "lquote" => text.ch('‘'),
                        "rquote" => text.ch('’'),
                        "ldblquote" => text.ch('“'),
                        "rdblquote" => text.ch('”'),
                        "emspace" | "enspace" | "qmspace" => text.ch(' '),
                        _ => {}
                    }
                } else {
                    i += 1;
                    match c {
                        b'\'' => {
                            let hex = data.get(i..i + 2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                            i += 2;
                            if let Some(byte) = hex {
                                if drop > 0 {
                                    drop -= 1;
                                } else if !state.skip {
                                    text.bytes.push(byte);
                                }
                            }
                        }
                        // `{\*\dest ...}`: a destination a reader may ignore;
                        // footnotes (written so by some programs) are kept.
                        b'*' => {
                            if !data[i..].starts_with(b"\\footnote") {
                                state.skip = true;
                            }
                        }
                        _ if state.skip => {}
                        b'\\' | b'{' | b'}' => {
                            if drop > 0 {
                                drop -= 1;
                            } else {
                                text.ch(c as char);
                            }
                        }
                        b'~' => text.ch(' '),
                        b'_' => text.ch('-'),
                        b'\n' | b'\r' => {
                            text.flush();
                            text.out.newline();
                        }
                        _ => {}
                    }
                }
            }
            b'\r' | b'\n' => i += 1,
            _ => {
                i += 1;
                if state.skip {
                    continue;
                }
                if drop > 0 {
                    drop -= 1;
                    continue;
                }
                if b < 0x80 {
                    text.flush();
                    text.out.ch(b as char);
                } else {
                    text.bytes.push(b);
                }
            }
        }
    }
    text.flush();
    Ok(())
}
