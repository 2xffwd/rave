//! Attachment text read by Rave itself, without Tika: PDF text layers,
//! OOXML (docx, xlsx, pptx), OpenDocument, RTF, the legacy binary Office
//! files (doc, xls, ppt, best effort), plain text, CSV, HTML and attached
//! messages. See `search::extract` for who reads what, and
//! docs/attachment-search.md.
//!
//! Every file is untrusted. The limits:
//! - size: `EXTRACT_MAX_BYTES` (default `TIKA_MAX_BYTES`, 20 MB);
//! - time: `EXTRACT_TIMEOUT_SECS` (default 30 s), checked as the parsers go,
//!   and the caller stops waiting then whatever the parser does;
//! - output: the caller's limit (`MAX_TEXT_PER_MESSAGE`); parsers stop once
//!   they have enough;
//! - zip: at most `zipxml::MAX_ENTRIES` entries, and a cap on the bytes
//!   inflated per entry and in all (zip bombs);
//! - XML: streamed (quick-xml), no DTDs, no entity expansion beyond the five
//!   predefined ones and character references, no recursion;
//! - at most `SLOTS` files at a time, each in a blocking thread; a panic in
//!   a parser is caught and the file counted as unreadable.

mod ole;
mod pdf;
mod rtf;
mod text;
mod zipxml;

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;

use crate::config::AppConfig;

/// Bump when the extractors read more than before: attachments that gave no
/// text are then read again (see `Extractor::extractor_key`).
pub const VERSION: u32 = 1;

/// Files read at the same time, at most (each in a blocking thread).
const SLOTS: usize = 2;

/// Attached messages inside attached messages are read this deep.
const MAX_DEPTH: u8 = 2;

/// What a file is, for the built-in extractors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Docx,
    Xlsx,
    Pptx,
    /// Any OpenDocument file (odt, ods, odp, odg and their templates).
    Odf,
    Rtf,
    Doc,
    Xls,
    Ppt,
    Text,
    Html,
    /// An attached e-mail (.eml).
    Message,
}

/// The kind of a file of this (effective) content type, when Rave reads it.
pub fn kind_of(content_type: &str) -> Option<Kind> {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let kind = match ct.as_str() {
        "application/pdf" | "application/x-pdf" => Kind::Pdf,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
        | "application/vnd.ms-word.document.macroenabled.12"
        | "application/vnd.ms-word.template.macroenabled.12" => Kind::Docx,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.template"
        | "application/vnd.ms-excel.sheet.macroenabled.12"
        | "application/vnd.ms-excel.template.macroenabled.12" => Kind::Xlsx,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "application/vnd.openxmlformats-officedocument.presentationml.slideshow"
        | "application/vnd.openxmlformats-officedocument.presentationml.template"
        | "application/vnd.ms-powerpoint.presentation.macroenabled.12"
        | "application/vnd.ms-powerpoint.slideshow.macroenabled.12"
        | "application/vnd.ms-powerpoint.template.macroenabled.12" => Kind::Pptx,
        "application/rtf" | "text/rtf" | "application/x-rtf" | "text/richtext" => Kind::Rtf,
        "application/msword" => Kind::Doc,
        "application/vnd.ms-excel" | "application/msexcel" | "application/x-msexcel" => Kind::Xls,
        "application/vnd.ms-powerpoint" | "application/mspowerpoint" => Kind::Ppt,
        "text/plain" | "text/csv" | "text/tab-separated-values" | "text/calendar" | "text/vcard" | "text/x-vcard" | "text/markdown" => {
            Kind::Text
        }
        "text/html" | "application/xhtml+xml" => Kind::Html,
        "message/rfc822" => Kind::Message,
        _ if ct.starts_with("application/vnd.oasis.opendocument.") && !ct.ends_with("-flat-xml") => Kind::Odf,
        _ => return None,
    };
    Some(kind)
}

/// Why the built-in extractors gave no text.
#[derive(Debug, PartialEq, Eq)]
pub enum Fail {
    /// The file cannot be read (damaged, encrypted, not what its type says,
    /// over a limit): trying again will not help.
    Unreadable(String),
    /// Out of time.
    Timeout,
}

impl Fail {
    pub(crate) fn bad(why: impl Into<String>) -> Self {
        Fail::Unreadable(why.into())
    }
}

/// Where the text goes: up to a cap of raw bytes (whitespace is squeezed and
/// the text cut to the caller's limit afterwards), and the deadline.
pub(crate) struct Out {
    buf: String,
    cap: usize,
    deadline: Instant,
    ticks: u32,
}

impl Out {
    pub(crate) fn new(limit: usize, deadline: Instant) -> Self {
        // Room for the whitespace `truncate_text` squeezes out later.
        let cap = limit.saturating_mul(2).saturating_add(1024);
        Self { buf: String::with_capacity(limit.min(64 * 1024)), cap, deadline, ticks: 0 }
    }

    /// Enough text: the parsers stop.
    pub(crate) fn full(&self) -> bool {
        self.buf.len() >= self.cap
    }

    pub(crate) fn push(&mut self, s: &str) {
        let room = self.cap.saturating_sub(self.buf.len());
        if s.len() <= room {
            self.buf.push_str(s);
        } else {
            let mut cut = room;
            while cut > 0 && !s.is_char_boundary(cut) {
                cut -= 1;
            }
            self.buf.push_str(&s[..cut]);
            // Mark it full even when the cut left a byte or two.
            self.cap = self.buf.len();
        }
    }

    pub(crate) fn ch(&mut self, c: char) {
        if !self.full() {
            // Control characters other than layout ones are dropped.
            if c.is_control() && !matches!(c, '\n' | '\t') {
                self.buf.push(' ');
            } else {
                self.buf.push(c);
            }
        }
    }

    /// A line break, unless the text already ends with one.
    pub(crate) fn newline(&mut self) {
        if !self.buf.is_empty() && !self.buf.ends_with('\n') {
            self.ch('\n');
        }
    }

    /// A separator between two parts of the file.
    pub(crate) fn blank_line(&mut self) {
        if !self.buf.is_empty() && !self.buf.ends_with("\n\n") {
            self.newline();
            self.ch('\n');
        }
    }

    /// Time left? Cheap enough to call per element or per glyph.
    pub(crate) fn check(&mut self) -> Result<(), Fail> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks & 255 == 1 && Instant::now() >= self.deadline {
            return Err(Fail::Timeout);
        }
        Ok(())
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.buf.trim().is_empty()
    }

    pub(crate) fn text(&self) -> &str {
        &self.buf
    }

    fn into_text(self) -> String {
        self.buf
    }
}

/// The built-in extractors and their limits.
pub struct Builtin {
    pub max_bytes: u64,
    pub timeout: Duration,
    slots: Arc<Semaphore>,
}

impl Builtin {
    pub fn new(max_bytes: u64, timeout: Duration) -> Self {
        Self { max_bytes, timeout, slots: Arc::new(Semaphore::new(SLOTS)) }
    }

    pub fn from_config(config: &AppConfig) -> Self {
        Self::new(config.extract_max_bytes(), Duration::from_secs(config.extract_timeout_secs.unwrap_or(30).max(1)))
    }

    /// Whether a file of this (effective) type and size is read here.
    pub fn allows(&self, content_type: &str, size: u64) -> bool {
        size > 0 && size <= self.max_bytes && kind_of(content_type).is_some()
    }

    /// What decides which attachments give text (see `Extractor::extractor_key`).
    pub fn key(&self) -> String {
        format!("builtin_text={VERSION};text_max={}", self.max_bytes)
    }

    /// The text of one file, at most `limit` bytes of it. Waits for a free
    /// slot until `deadline` (`Busy` after it); once reading, the file has
    /// `timeout`, cut short by the deadline (`OutOfTime`).
    pub async fn extract(&self, data: &[u8], content_type: &str, limit: usize, deadline: Option<Instant>) -> Result<String, BuiltinError> {
        let Some(kind) = kind_of(content_type) else { return Err(BuiltinError::Unreadable(format!("type {content_type}"))) };
        let permit = match deadline {
            None => self.slots.clone().acquire_owned().await,
            Some(at) => match tokio::time::timeout_at(at.into(), self.slots.clone().acquire_owned()).await {
                Ok(p) => p,
                Err(_) => return Err(BuiltinError::Busy),
            },
        }
        .map_err(|_| BuiltinError::Unreadable("shutting down".into()))?;
        let own = Instant::now() + self.timeout;
        let (until, cut_by_deadline) = match deadline {
            Some(at) if at < own => (at, true),
            _ => (own, false),
        };
        let data = data.to_vec();
        let job = tokio::task::spawn_blocking(move || {
            // The permit goes with the thread: a parser that runs past the
            // timeout still holds its slot until it notices.
            let _permit = permit;
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(kind, &data, limit, until, 0)))
        });
        let late = || if cut_by_deadline { BuiltinError::OutOfTime } else { BuiltinError::Timeout };
        match tokio::time::timeout_at((until + Duration::from_millis(250)).into(), job).await {
            Err(_) => Err(late()),
            Ok(Err(e)) => Err(BuiltinError::Unreadable(format!("the reader stopped: {e}"))),
            Ok(Ok(Err(_panic))) => Err(BuiltinError::Unreadable("the reader failed on this file".into())),
            Ok(Ok(Ok(Err(Fail::Timeout)))) => Err(late()),
            Ok(Ok(Ok(Err(Fail::Unreadable(e))))) => Err(BuiltinError::Unreadable(e)),
            Ok(Ok(Ok(Ok(text)))) => Ok(text),
        }
    }
}

/// Why the built-in extractors gave no text (see `ExtractError`).
#[derive(Debug, PartialEq, Eq)]
pub enum BuiltinError {
    Unreadable(String),
    Timeout,
    /// The deadline passed while reading.
    OutOfTime,
    /// No free slot before the deadline.
    Busy,
}

/// Read one file in this thread: the text, whitespace squeezed, at most
/// `limit` bytes. `depth`: how deep inside attached messages.
pub(crate) fn read(kind: Kind, data: &[u8], limit: usize, deadline: Instant, depth: u8) -> Result<String, Fail> {
    let mut out = Out::new(limit, deadline);
    let result = match kind {
        Kind::Pdf => pdf::read(data, &mut out),
        Kind::Docx => zipxml::docx(data, &mut out),
        Kind::Xlsx => zipxml::xlsx(data, &mut out),
        Kind::Pptx => zipxml::pptx(data, &mut out),
        Kind::Odf => zipxml::odf(data, &mut out),
        Kind::Rtf => rtf::read(data, &mut out),
        Kind::Doc => ole::doc(data, &mut out),
        Kind::Xls => ole::xls(data, &mut out),
        Kind::Ppt => ole::ppt(data, &mut out),
        Kind::Text => text::plain(data, &mut out),
        Kind::Html => text::html(data, &mut out),
        Kind::Message => text::message(data, &mut out, depth),
    };
    match result {
        Ok(()) => {}
        // Ran out of time with text in hand: keep it (the rest of a long
        // file is lost, as with Tika's limits).
        Err(Fail::Timeout) if !out.is_empty() => {}
        // A damaged end after real text: keep what was read.
        Err(Fail::Unreadable(_)) if out.text().trim().len() >= 64 => {}
        Err(e) => return Err(e),
    }
    Ok(crate::search::tika::truncate_text(&out.into_text(), limit))
}

#[cfg(test)]
pub(crate) mod tests;
