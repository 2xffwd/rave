//! Notes made from things outside the notebook: a mail saved as a note (or
//! added to one, `crate::routes::notebook_capture`), and the Inbox where
//! captured notes land (a mail saved as a note, a share from the phone).
//!
//! A mail becomes Markdown with a short header (who it is from, when, and a
//! link back to it by its Message-ID, `mid:` as RFC 2392 writes it, so the
//! link still finds the mail after it was moved). Its HTML is read as
//! `html_md::convert_mail` reads it; a plain text mail is made paragraphs.
//! The pictures it carries itself (`cid:`) become the note's attachments,
//! and its attached files too when asked. Pictures it loads from the web are
//! left out: most are trackers, and a note would load them each time it is
//! shown.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};

use super::db::{self, NewNote, R};
use super::html_md::{self, Resolve};

/// `notebook_meta` key of the Inbox note.
pub const INBOX_KEY: &str = "inbox_root";
/// The Inbox's title when none is given (the web sends it in the user's language).
pub const INBOX: &str = "Inbox";
/// Most parts (pictures and files) one mail brings into a note.
pub const MAX_PARTS: usize = 100;

/// The Inbox: the note `notebook_meta` names, else a note labelled `inbox`
/// (Trilium's own inbox, imported), else a new note at the top with this
/// title. Returns it and whether it was made.
pub fn inbox(conn: &Connection, title: &str, by: &str, now: i64) -> R<(String, bool)> {
    db::tx(conn, |c| {
        let live = |id: &str| db::get(c, id).is_ok_and(|n| n.trashed_at.is_none());
        let kept: Option<String> = c.query_row("SELECT value FROM notebook_meta WHERE key = ?1", [INBOX_KEY], |r| r.get(0)).optional()?;
        if let Some(id) = kept.filter(|id| live(id)) {
            return Ok((id, false));
        }
        let labelled: Option<String> = c
            .query_row(
                "SELECT a.note_id FROM note_attributes a JOIN notes n ON n.id = a.note_id
                 WHERE a.kind = 'label' AND a.name = 'inbox' AND n.trashed_at IS NULL ORDER BY a.id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = labelled {
            db::set_meta(c, INBOX_KEY, &id)?;
            return Ok((id, false));
        }
        let n = db::create(c, &NewNote { title: title.to_string(), by: by.to_string(), ..Default::default() }, now)?;
        db::set_meta(c, INBOX_KEY, &n.id)?;
        Ok((n.id, true))
    })
}

/// The words of a mail's header in the note, in the user's language (the web
/// sends them; agents get English).
#[derive(Debug, Clone)]
pub struct MailLabels {
    pub from: String,
    pub date: String,
    pub open: String,
    pub untitled: String,
}

impl Default for MailLabels {
    fn default() -> Self {
        Self { from: "From".into(), date: "Date".into(), open: "Open the email".into(), untitled: "(no subject)".into() }
    }
}

/// A part of the mail kept as an attachment of the note, under the id the
/// Markdown names.
#[derive(Debug, Clone, PartialEq)]
pub struct MailPart {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// One attachment of the mail as the IMAP client gives it.
#[derive(Debug, Clone, Copy)]
pub struct MailAttachment<'a> {
    pub name: Option<&'a str>,
    pub mime: &'a str,
    pub content_id: Option<&'a str>,
    pub data: &'a [u8],
}

/// What a mail gives a note.
#[derive(Debug, Clone, PartialEq)]
pub struct MailNote {
    pub title: String,
    /// From, date and the link back, as Markdown lines.
    pub header: String,
    /// The message and its files, as Markdown.
    pub body: String,
    pub parts: Vec<MailPart>,
}

impl MailNote {
    /// The body of a new note made of it.
    pub fn as_note(&self) -> String {
        join(&[&self.header, &self.body])
    }

    /// A section added to a note: the subject as a heading over the rest.
    pub fn as_section(&self) -> String {
        join(&[&format!("## {}", html_md::escape(&self.title)), &self.header, &self.body])
    }
}

fn join(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    format!("{}\n", parts.join("\n\n"))
}

/// The mail to read: its headers as the IMAP server gives them, its HTML
/// and text bodies and its attachments.
#[derive(Debug, Clone, Copy)]
pub struct Mail<'a> {
    pub raw_headers: &'a str,
    pub html: Option<&'a str>,
    pub text: Option<&'a str>,
    pub attachments: &'a [MailAttachment<'a>],
}

/// How the note is made: with the mail's files, the times in this offset
/// from UTC (minutes east; `None`: as the mail says), the header's words.
#[derive(Debug, Clone, Default)]
pub struct MailOptions {
    pub files: bool,
    pub utc_offset: Option<i32>,
    pub labels: MailLabels,
}

/// A `mid:` link to a mail by its Message-ID (angle brackets or not).
pub fn mid_link(message_id: &str) -> Option<String> {
    let id = message_id.trim().trim_start_matches('<').trim_end_matches('>').trim();
    if id.is_empty() || id.len() > 998 {
        return None;
    }
    let mut out = String::from("mid:");
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || b"@.-_~!$&'*+=".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Some(out)
}

/// The Message-ID (`<...>`, as the mail cache keeps it) a `mid:` link names.
pub fn message_id_of_link(link: &str) -> Option<String> {
    let rest = link.trim();
    let rest = rest.strip_prefix("mid:").unwrap_or(rest);
    let rest = rest.split(['/', '?', '#']).next().unwrap_or("");
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let id = String::from_utf8(out).ok()?;
    let id = id.trim().trim_start_matches('<').trim_end_matches('>').trim();
    (!id.is_empty() && id.len() <= 998 && !id.chars().any(|c| c.is_control() || c.is_whitespace())).then(|| format!("<{id}>"))
}

/// A plain text mail as HTML paragraphs (its line breaks kept), for the
/// same conversion as an HTML mail.
fn text_html(text: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let text = text.replace("\r\n", "\n");
    text.split("\n\n")
        .map(|p| p.trim_matches('\n'))
        .filter(|p| !p.trim().is_empty())
        .map(|p| format!("<p>{}</p>", p.lines().map(esc).collect::<Vec<_>>().join("<br>")))
        .collect()
}

/// Links of the mail (web and mail addresses only) and its own pictures.
struct MailResolve<'a> {
    /// Content-ID (without brackets, lower case) → the attachment id.
    cids: &'a HashMap<String, String>,
    used: Vec<String>,
}

impl Resolve for MailResolve<'_> {
    fn link(&mut self, href: &str) -> Option<String> {
        let h = href.trim();
        let l = h.to_ascii_lowercase();
        ((l.starts_with("https://") || l.starts_with("http://") || l.starts_with("mailto:")) && !h.chars().any(char::is_control)).then(|| h.to_string())
    }
    fn image(&mut self, src: &str) -> Option<String> {
        let cid = src.trim().get(4..).filter(|_| src.trim().get(..4).is_some_and(|p| p.eq_ignore_ascii_case("cid:")))?;
        let cid = message_id_of_link(cid).map(|c| c.trim_start_matches('<').trim_end_matches('>').to_ascii_lowercase())?;
        let id = self.cids.get(&cid)?;
        if !self.used.contains(id) {
            self.used.push(id.clone());
        }
        Some(format!("attachment:{id}"))
    }
}

/// A file name for a part: its own (cleaned), else one from its type.
fn part_name(name: Option<&str>, mime: &str, n: usize) -> String {
    let ext = match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        "text/calendar" => "ics",
        _ => "bin",
    };
    crate::files::names::sanitize(name.unwrap_or(""), &format!("part-{n}.{ext}"))
}

fn is_picture(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
}

/// A mail's date as the note shows it.
fn date_text(raw_headers: &str, utc_offset: Option<i32>) -> Option<String> {
    let raw = format!("{}\r\n\r\n", raw_headers.trim_end());
    let parsed = mail_parser::MessageParser::default().parse_headers(raw.as_bytes())?;
    let d = parsed.date()?;
    let ts = d.to_timestamp();
    let own = (d.tz_hour as i32 * 60 + d.tz_minute as i32) * if d.tz_before_gmt { -1 } else { 1 };
    let offset = chrono::FixedOffset::east_opt(utc_offset.unwrap_or(own).clamp(-18 * 60, 18 * 60) * 60)?;
    let at = chrono::DateTime::from_timestamp(ts, 0)?.with_timezone(&offset);
    Some(at.format("%Y-%m-%d %H:%M").to_string())
}

/// Read a mail into a note's title, header and body, with the parts it keeps.
pub fn mail_note(mail: &Mail, opts: &MailOptions) -> MailNote {
    let raw = format!("{}\r\n\r\n", mail.raw_headers.trim_end());
    let headers = mail_parser::MessageParser::default().parse_headers(raw.as_bytes());
    let subject = headers.as_ref().and_then(|h| h.subject()).map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let title = if subject.is_empty() { opts.labels.untitled.clone() } else { subject.chars().take(super::MAX_TITLE).collect() };

    let mut header = Vec::new();
    if let Some(from) = headers.as_ref().and_then(|h| h.from()).and_then(|a| a.first()) {
        let addr = from.address().unwrap_or("").trim();
        let name = from.name().map(str::trim).filter(|n| !n.is_empty());
        let who = match (name, addr) {
            (_, a) if a.is_empty() || !a.bytes().all(|b| b.is_ascii_graphic() && !b"<>()[]\\".contains(&b)) => html_md::escape(name.unwrap_or(a)),
            (Some(n), a) => format!("[{}](mailto:{a})", html_md::escape(n)),
            (None, a) => format!("[{}](mailto:{a})", html_md::escape(a)),
        };
        if !who.is_empty() {
            header.push(format!("**{}:** {who}", html_md::escape(&opts.labels.from)));
        }
    }
    if let Some(date) = date_text(mail.raw_headers, opts.utc_offset) {
        header.push(format!("**{}:** {date}", html_md::escape(&opts.labels.date)));
    }
    if let Some(link) = headers.as_ref().and_then(|h| h.message_id()).and_then(mid_link) {
        header.push(format!("[{}]({link})", html_md::escape(&opts.labels.open)));
    }

    // Every part with content gets an id; those not used are dropped below.
    let parts: Vec<(String, &MailAttachment)> = mail.attachments.iter().filter(|a| !a.data.is_empty()).take(MAX_PARTS).map(|a| (super::new_id(), a)).collect();
    let cids: HashMap<String, String> = parts
        .iter()
        .filter_map(|(id, a)| a.content_id.map(|c| (c.trim().trim_start_matches('<').trim_end_matches('>').to_ascii_lowercase(), id.clone())))
        .collect();
    let mut resolve = MailResolve { cids: &cids, used: Vec::new() };
    let html = match (mail.html.filter(|h| !h.trim().is_empty()), mail.text) {
        (Some(h), _) => h.to_string(),
        (None, Some(t)) => text_html(t),
        (None, None) => String::new(),
    };
    let mut body = html_md::convert_mail(&html, &mut resolve).markdown.trim_end().to_string();
    let mut kept: Vec<String> = resolve.used;
    if opts.files {
        let mut files = Vec::new();
        for (i, (id, a)) in parts.iter().enumerate() {
            if kept.contains(id) {
                continue;
            }
            let mime = a.mime.to_ascii_lowercase();
            let name = part_name(a.name, &mime, i + 1);
            let label = html_md::escape(&name);
            files.push(if is_picture(&mime) { format!("![{label}](attachment:{id})") } else { format!("- [{label}](attachment:{id})") });
            kept.push(id.clone());
        }
        // Pictures each a paragraph; files one list.
        let (pictures, links): (Vec<String>, Vec<String>) = files.into_iter().partition(|f| f.starts_with('!'));
        let mut tail: Vec<String> = pictures;
        if !links.is_empty() {
            tail.push(links.join("\n"));
        }
        if !tail.is_empty() {
            body = join(&[&body, &tail.join("\n\n")]).trim_end().to_string();
        }
    }
    let parts = parts
        .into_iter()
        .enumerate()
        .filter(|(_, (id, _))| kept.contains(id))
        .map(|(i, (id, a))| {
            let mime = a.mime.to_ascii_lowercase();
            MailPart { id, name: part_name(a.name, &mime, i + 1), mime, data: a.data.to_vec() }
        })
        .collect();
    MailNote { title, header: header.join("\\\n"), body, parts }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADERS: &str = "From: Ann Example <ann@example.com>\r\nTo: bo@example.com\r\nSubject: Lunch *plans*\r\nDate: Tue, 15 Dec 2026 09:30:00 +0100\r\nMessage-ID: <abc/1@mail.example.com>";

    fn ids(s: &str) -> Vec<String> {
        let re = regex::Regex::new(r"attachment:([A-Za-z0-9]{12})").unwrap();
        re.captures_iter(s).map(|c| c[1].to_string()).collect()
    }

    #[test]
    fn mid_links_go_there_and_back() {
        let link = mid_link("<abc/1 x@mail.example.com>").unwrap();
        assert_eq!(link, "mid:abc%2F1%20x@mail.example.com");
        assert_eq!(message_id_of_link("mid:abc%2F1@mail.example.com").as_deref(), Some("<abc/1@mail.example.com>"));
        assert_eq!(message_id_of_link("mid:%3Cm1@example.com%3E").as_deref(), Some("<m1@example.com>"));
        assert_eq!(message_id_of_link("mid:"), None);
        assert_eq!(message_id_of_link("mid:a%2"), None);
        assert_eq!(message_id_of_link("mid:a%0Ab"), None);
        assert_eq!(mid_link("  "), None);
    }

    #[test]
    fn an_html_mail_with_its_own_picture_and_a_file() {
        let logo = MailAttachment { name: Some("logo.png"), mime: "image/png", content_id: Some("<Logo@x>"), data: b"png" };
        let pdf = MailAttachment { name: Some("menu.pdf"), mime: "application/pdf", content_id: None, data: b"pdf" };
        let empty = MailAttachment { name: Some("empty.txt"), mime: "text/plain", content_id: None, data: b"" };
        let atts = [logo, pdf, empty];
        let mail = Mail {
            raw_headers: HEADERS,
            html: Some("<p>Hi <a href=\"https://example.com/m\">menu</a> <a href=\"javascript:x\">bad</a></p><img src=\"cid:logo@x\" alt=\"Logo\"><img src=\"https://t.example/p.gif\">"),
            text: Some("ignored"),
            attachments: &atts,
        };
        let n = mail_note(&mail, &MailOptions { utc_offset: Some(0), ..Default::default() });
        assert_eq!(n.title, "Lunch *plans*");
        assert_eq!(n.header, "**From:** [Ann Example](mailto:ann@example.com)\\\n**Date:** 2026-12-15 08:30\\\n[Open the email](mid:abc%2F1@mail.example.com)");
        let logo_id = ids(&n.body)[0].clone();
        assert_eq!(n.body, format!("Hi [menu](https://example.com/m) bad\n\n![Logo](attachment:{logo_id})"));
        assert_eq!(n.parts, vec![MailPart { id: logo_id.clone(), name: "logo.png".into(), mime: "image/png".into(), data: b"png".to_vec() }]);
        assert!(n.as_note().starts_with("**From:**"));
        assert!(n.as_section().starts_with("## Lunch \\*plans\\*\n\n**From:**"));

        // With the files: the PDF as a link at the end.
        let n = mail_note(&mail, &MailOptions { files: true, ..Default::default() });
        assert!(n.header.contains("2026-12-15 09:30"), "the mail's own offset: {}", n.header);
        let found = ids(&n.body);
        assert_eq!(found.len(), 2);
        assert!(n.body.ends_with(&format!("- [menu.pdf](attachment:{})", found[1])), "{}", n.body);
        assert_eq!(n.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["logo.png", "menu.pdf"]);
    }

    #[test]
    fn a_plain_text_mail_keeps_its_lines_and_its_pictures_show() {
        let photo = MailAttachment { name: None, mime: "image/jpeg", content_id: None, data: b"jpg" };
        let atts = [photo];
        let mail = Mail { raw_headers: "Subject: \r\nFrom: bo@example.com", html: None, text: Some("Hello\r\nthere # 1\r\n\r\n# not a heading\n<b>x</b>"), attachments: &atts };
        let opts = MailOptions { files: true, labels: MailLabels { from: "Från".into(), untitled: "(inget ämne)".into(), ..Default::default() }, ..Default::default() };
        let n = mail_note(&mail, &opts);
        assert_eq!(n.title, "(inget ämne)");
        assert_eq!(n.header, "**Från:** [bo@example.com](mailto:bo@example.com)");
        let id = &n.parts[0].id;
        assert_eq!(n.body, format!("Hello\\\nthere # 1\n\n\\# not a heading\\\n\\<b>x\\</b>\n\n![part-1.jpg](attachment:{id})"));
    }

    #[test]
    fn the_inbox_is_made_once_and_trilium_s_is_used() {
        let conn = crate::db::pool::open_test_db();
        let (id, made) = inbox(&conn, "Inkorg", "web", 1).unwrap();
        assert!(made);
        assert_eq!(db::get(&conn, &id).unwrap().title, "Inkorg");
        assert_eq!(inbox(&conn, "Inbox", "web", 2).unwrap(), (id.clone(), false));
        // In the trash: a note labelled `inbox` (an import's) takes its place.
        db::trash(&conn, &id, 3).unwrap();
        let t = db::create(&conn, &NewNote { title: "Trilium inbox".into(), by: "import".into(), ..Default::default() }, 4).unwrap();
        db::set_label(&conn, &t.id, "inbox", Some("")).unwrap();
        assert_eq!(inbox(&conn, "Inbox", "web", 5).unwrap(), (t.id.clone(), false));
    }
}
