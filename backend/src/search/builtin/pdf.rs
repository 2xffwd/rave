//! A PDF's text layer: hayro-interpret runs each page's content (and its
//! annotations, so filled-in form fields count) and hands over the glyphs it
//! draws, with their Unicode text (ToUnicode maps, the font's encoding and
//! glyph names, CID fonts) and where they are. Text comes in the order the
//! page draws it, as with Tika (PDFBox without sorting): a jump to another
//! line starts a new line, a gap wider than a fraction of the font size
//! becomes a space. Invisible text (the OCR layer of a scanned PDF) counts.
//!
//! Scanned pages without a text layer are the built-in OCR's
//! (`crate::ocr::pdf`).
//!
//! Runs only in the worker process (`ocr-worker --kind pdf-text`, see
//! `super::PdfWorker`), never in the server: hayro has no limit on the bytes
//! it inflates (hayro-syntax 0.10 has no hook for one) nor on the operators a
//! page runs, so the worker's memory and CPU limits and the server's kill on
//! timeout are what bound a hostile file. On top of those, every callback of
//! the device looks at the deadline and unwinds the interpreter once it has
//! passed ([`DeadlinePassed`], caught by `super::pdf_text`).

use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::{LoadPdfError, Pdf};
use hayro_interpret::kurbo::{Affine, BezPath, Point, Rect};
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask,
    interpret_page,
};

use super::{Fail, Out};

/// Pages read, at most (as the OCR's page walk).
const MAX_PAGES: usize = 2000;

/// The panic payload that stops the interpreter at the deadline.
pub(crate) struct DeadlinePassed;

pub fn read(data: &[u8], out: &mut Out) -> Result<(), Fail> {
    let pdf = Pdf::new(data.to_vec()).map_err(|e| match e {
        LoadPdfError::Decryption(_) => Fail::bad("encrypted PDF"),
        LoadPdfError::Invalid => Fail::bad("not a readable PDF"),
    })?;
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings::default();
    for page in pdf.pages().iter().take(MAX_PAGES) {
        if out.full() {
            break;
        }
        if std::time::Instant::now() >= out.deadline() {
            return Err(Fail::Timeout);
        }
        let mut context = Context::new(Affine::IDENTITY, Rect::new(0.0, 0.0, 1.0, 1.0), &cache, pdf.xref(), settings.clone());
        let deadline = out.deadline();
        let mut device = TextDevice { out: &mut *out, last: None, deadline, calls: 0 };
        interpret_page(page, &mut context, &mut device);
        out.blank_line();
    }
    Ok(())
}

/// Where the last glyph ended: its baseline origin, the point after it, and
/// the font size, in page space.
#[derive(Clone, Copy)]
struct Last {
    origin: Point,
    end: Point,
    size: f64,
}

/// The letters of a typographic ligature (ﬁ, ﬂ, ...), as search needs them.
pub(crate) fn ligature(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{FB00}' => "ff",
        '\u{FB01}' => "fi",
        '\u{FB02}' => "fl",
        '\u{FB03}' => "ffi",
        '\u{FB04}' => "ffl",
        '\u{FB05}' | '\u{FB06}' => "st",
        _ => return None,
    })
}

struct TextDevice<'o> {
    out: &'o mut Out,
    last: Option<Last>,
    deadline: std::time::Instant,
    calls: u32,
}

impl TextDevice<'_> {
    /// Called from every callback: past the deadline, unwind out of
    /// hayro (which would otherwise run the page to its end, however long).
    fn tick(&mut self) {
        self.calls = self.calls.wrapping_add(1);
        if self.calls & 15 == 1 && std::time::Instant::now() >= self.deadline {
            std::panic::panic_any(DeadlinePassed);
        }
    }

    fn glyph(&mut self, transform: Affine, glyph: &Glyph<'_>) {
        self.tick();
        if self.out.full() {
            return;
        }
        let text = match glyph.as_unicode() {
            Some(BfString::Char(c)) => c.to_string(),
            Some(BfString::String(s)) => s,
            None => return,
        };
        // Glyph space is 1/1000 of text space: the unit vector's length is
        // the font size / 1000, and the advance is in the same units.
        let c = transform.as_coeffs();
        let scale = (c[2] * c[2] + c[3] * c[3]).sqrt().max((c[0] * c[0] + c[1] * c[1]).sqrt());
        let size = scale * 1000.0;
        let origin = transform * Point::ZERO;
        let advance = match glyph {
            Glyph::Outline(o) => o.advance_width().map(f64::from).unwrap_or(500.0),
            Glyph::Type3(t) => t.advance_width().map(f64::from).unwrap_or(500.0),
        };
        let end = transform * Point::new(advance, 0.0);
        if let Some(last) = self.last {
            let em = last.size.max(size).max(1.0);
            // The direction of writing (rotated text keeps working).
            let (dx, dy) = (last.end.x - last.origin.x, last.end.y - last.origin.y);
            let len = (dx * dx + dy * dy).sqrt();
            let (ux, uy) = if len > 1e-6 { (dx / len, dy / len) } else { (1.0, 0.0) };
            let (gx, gy) = (origin.x - last.end.x, origin.y - last.end.y);
            // Along the line, and across it.
            let along = gx * ux + gy * uy;
            let across = -gx * uy + gy * ux;
            let starts_with_space = text.starts_with(char::is_whitespace);
            if across.abs() > 0.6 * em {
                self.out.newline();
            } else if (along > 0.2 * em || along < -2.0 * em) && !starts_with_space && !self.out.text().ends_with(char::is_whitespace) {
                self.out.ch(' ');
            }
        }
        for ch in text.chars() {
            match ligature(ch) {
                Some(letters) => self.out.push(letters),
                None => self.out.ch(ch),
            }
        }
        self.last = Some(Last { origin, end, size });
    }
}

impl<'a> Device<'a> for TextDevice<'_> {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {
        self.tick();
    }
    fn push_clip_path(&mut self, _: &ClipPath) {
        self.tick();
    }
    fn push_clip_rect(&mut self, _: &Rect) {
        self.tick();
    }
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {
        self.tick();
    }
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        self.tick();
        for glyph in run.glyphs() {
            self.glyph(props.transform * glyph.transform(), glyph);
        }
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {
        self.tick();
    }
    fn pop_clip(&mut self) {
        self.tick();
    }
    fn pop_transparency_group(&mut self) {
        self.tick();
    }
    fn draw_rect(&mut self, _: &Rect, _: DrawProps<'a>, _: &DrawMode) {
        self.tick();
    }
    fn begin_marked_content(&mut self, _: &[u8], _: Option<&hayro_interpret::hayro_syntax::object::Dict<'_>>) {
        self.tick();
    }
    fn end_marked_content(&mut self) {
        self.tick();
    }
}
