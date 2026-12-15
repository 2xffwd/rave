//! Plain text (and CSV, iCalendar, vCard, Markdown), HTML and attached
//! messages.

use encoding_rs::Encoding;
use mail_parser::MimeHeaders;

use super::{Fail, Kind, MAX_DEPTH, Out, kind_of};

/// Bytes as text: a byte-order mark decides, then UTF-8 when it is valid,
/// then `fallback` (Windows-1252 unless an HTML file names its charset).
fn decode(data: &[u8], fallback: &'static Encoding) -> String {
    if let Some((encoding, bom)) = Encoding::for_bom(data) {
        return encoding.decode_without_bom_handling(&data[bom..]).0.into_owned();
    }
    match std::str::from_utf8(data) {
        Ok(s) => s.to_string(),
        Err(_) => fallback.decode_without_bom_handling(data).0.into_owned(),
    }
}

/// Text with NUL bytes or many control characters is not text.
fn looks_binary(text: &str) -> bool {
    let sample: Vec<char> = text.chars().take(4096).collect();
    let odd = sample.iter().filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{0C}')).count();
    sample.contains(&'\0') || odd * 20 > sample.len().max(1)
}

pub fn plain(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let text = decode(data, encoding_rs::WINDOWS_1252);
    if looks_binary(&text) {
        return Err(Fail::bad("not text"));
    }
    out.push(&text);
    Ok(())
}

/// The charset an HTML file names in its first bytes (`<meta charset>`).
fn html_charset(data: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]).to_ascii_lowercase();
    let at = head.find("charset=")? + 8;
    let name: String = head[at..].trim_start_matches(['"', '\'']).chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
    Encoding::for_label(name.as_bytes())
}

pub fn html(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let text = decode(data, html_charset(data).unwrap_or(encoding_rs::WINDOWS_1252));
    out.push(&crate::snippet::html_to_text(&text));
    Ok(())
}

/// An attached message: its subject, sender and text, then the text of its
/// own attachments that Rave reads (not images: no OCR in here), two
/// levels deep at most.
pub fn message(data: &[u8], out: &mut Out, depth: u8) -> Result<(), Fail> {
    let Some(msg) = mail_parser::MessageParser::default().parse(data) else { return Err(Fail::bad("not a message")) };
    if let Some(subject) = msg.subject() {
        out.push(subject);
        out.newline();
    }
    if let Some(from) = msg.from().and_then(|a| a.first()) {
        if let Some(name) = from.name() {
            out.push(name);
            out.ch(' ');
        }
        if let Some(address) = from.address() {
            out.push(address);
        }
        out.newline();
    }
    let body = match msg.body_text(0) {
        Some(t) if !t.trim().is_empty() => t.into_owned(),
        _ => msg.body_html(0).map(|h| crate::snippet::html_to_text(&h)).unwrap_or_default(),
    };
    out.push(&body);
    if depth >= MAX_DEPTH {
        return Ok(());
    }
    for part in msg.attachments() {
        out.check()?;
        if out.full() {
            break;
        }
        let ct = part.content_type().map(|ct| match ct.subtype() {
            Some(sub) => format!("{}/{}", ct.ctype(), sub),
            None => ct.ctype().to_string(),
        });
        let ct = crate::search::tika::effective_type(ct.as_deref().unwrap_or(""), part.attachment_name());
        let Some(kind) = kind_of(&ct) else { continue };
        let room = out.cap.saturating_sub(out.buf.len());
        if room < 64 {
            break;
        }
        let contents = part.contents();
        let read = match kind {
            // A nested message in a message/rfc822 part is parsed already.
            Kind::Message => match part.message() {
                Some(m) => super::read(kind, m.raw_message(), room, out.deadline(), depth + 1),
                None => super::read(kind, contents, room, out.deadline(), depth + 1),
            },
            _ => super::read(kind, contents, room, out.deadline(), depth + 1),
        };
        match read {
            Ok(text) if !text.is_empty() => {
                out.blank_line();
                if let Some(name) = part.attachment_name() {
                    out.push(name);
                    out.newline();
                }
                out.push(&text);
            }
            Err(Fail::Timeout) => return Err(Fail::Timeout),
            _ => {}
        }
    }
    Ok(())
}
