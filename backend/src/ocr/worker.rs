//! `rav-email-server ocr-worker`: reads one image or PDF from stdin and
//! writes the text Tesseract finds to stdout, page by page. Rave runs it as
//! a child process with resource limits (`super::Ocr::extract`), so a
//! hostile file that crashes a decoder or Tesseract, or eats memory, takes
//! down only the worker.
//!
//! Arguments: `--kind image|pdf --tessdata DIR --langs swe+eng
//! --max-pages N --budget-secs N`. Exit status: 0 with the text (possibly
//! none), `EXIT_UNREADABLE` when the file cannot be read (not an image,
//! damaged, encrypted), `EXIT_CONFIG` when Tesseract cannot start (language
//! data missing). Diagnostics go to stderr, never document text.
//!
//! `--kind pdf-text --limit BYTES --budget-ms N`: the text layer of the PDF
//! on stdin (`crate::search::builtin::pdf_text`), at most `BYTES` of it, on
//! stdout. Exit status: 0 with the text (what was read when the budget ran
//! out with text in hand included), `EXIT_UNREADABLE` (encrypted, damaged,
//! not a PDF), `EXIT_TIMEOUT` (out of time with no text). Over the memory
//! limit (`RLIMIT_AS`) an allocation fails and the worker aborts (SIGABRT);
//! over the CPU limit the kernel ends it (SIGXCPU, SIGKILL).
//!
//! `--kind jpeg|pdf-jpeg`: see `run_jpeg`.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use super::decode::{self, DecodeError};
use super::gray::Gray;
use super::pdf;

pub const EXIT_UNREADABLE: i32 = 65;
/// Out of time (`--kind pdf-text`), nothing read.
pub const EXIT_TIMEOUT: i32 = 75;
pub const EXIT_CONFIG: i32 = 78;
/// Text a `pdf-text` worker writes, at most, whatever is asked.
const MAX_TEXT_LIMIT: usize = 16 << 20;

/// Reads the text of a page (Tesseract; a fake in tests).
pub trait PageReader {
    fn read(&mut self, page: &Gray) -> String;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Pdf,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub kind: Kind,
    /// Pages (TIFF pages, scanned PDF pages) read at most.
    pub max_pages: usize,
    /// No new page is started after this long; what was read is kept.
    pub budget: Duration,
}

/// What `serve` did.
#[derive(Debug, PartialEq, Eq)]
pub enum Served {
    /// Pages read (0: nothing to read, such as a PDF with a text layer).
    Pages(usize),
    Unreadable(String),
    Config(String),
}

/// Decode `data`, read each page with the reader `make` gives (made only
/// when there is a page to read) and write the texts to `out`, a blank
/// line between pages.
pub fn serve<R: PageReader>(data: &[u8], opts: &Options, make: impl FnOnce() -> Result<R, String>, out: &mut dyn Write) -> Served {
    let started = Instant::now();
    let mut reader: Option<R> = None;
    let mut make = Some(make);
    let mut pages = 0usize;
    let mut failed: Option<String> = None;
    // One page: read it, write it. False stops (out of time, no reader).
    let mut page = |g: Gray| -> bool {
        if reader.is_none() {
            match (make.take().expect("made once"))() {
                Ok(r) => reader = Some(r),
                Err(e) => {
                    failed = Some(e);
                    return false;
                }
            }
        }
        let text = reader.as_mut().expect("made").read(&g.limited());
        let text = text.trim();
        if !text.is_empty() {
            let sep: &[u8] = if pages > 0 { b"\n\n" } else { b"" };
            let _ = out.write_all(sep).and_then(|_| out.write_all(text.as_bytes())).and_then(|_| out.flush());
        }
        pages += 1;
        started.elapsed() < opts.budget
    };
    let result = match opts.kind {
        Kind::Image => decode::image_pages(data, opts.max_pages, &mut page).map(|_| ()),
        Kind::Pdf => pdf_pages(data, opts.max_pages, &mut page),
    };
    if let Some(e) = failed {
        return Served::Config(e);
    }
    match result {
        Ok(()) => Served::Pages(pages),
        Err(e) if pages == 0 => Served::Unreadable(e.to_string()),
        Err(_) => Served::Pages(pages),
    }
}

/// The scanned pages of a PDF, each page's images decoded and passed on.
fn pdf_pages(data: &[u8], max_pages: usize, page: &mut dyn FnMut(Gray) -> bool) -> Result<(), DecodeError> {
    let doc = pdf::load(data)?;
    let mut first_error = None;
    let mut any = false;
    'pages: for p in pdf::scanned_pages(&doc, max_pages) {
        for image in &p.images {
            match pdf::decode_image(&doc, image) {
                Ok(g) => {
                    any = true;
                    if !page(g.rotated(p.rotate)) {
                        break 'pages;
                    }
                }
                Err(e) => {
                    eprintln!("page {}: {e}", p.number);
                    first_error.get_or_insert(e);
                }
            }
        }
    }
    match first_error {
        Some(e) if !any => Err(e),
        _ => Ok(()),
    }
}

/// The `ocr-worker` subcommand. Returns the exit status.
pub fn run(args: &[String]) -> i32 {
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str);
    if let Some(kind @ ("jpeg" | "pdf-jpeg")) = arg("--kind") {
        let max_side = arg("--max-side").and_then(|v| v.parse().ok()).unwrap_or(super::render::PREVIEW_SIDE);
        let quality = arg("--quality").and_then(|v| v.parse().ok()).unwrap_or(super::render::PREVIEW_QUALITY);
        return run_jpeg(kind == "pdf-jpeg", max_side, quality);
    }
    if arg("--kind") == Some("pdf-text") {
        let limit = arg("--limit").and_then(|v| v.parse().ok()).unwrap_or(1 << 20);
        let budget = Duration::from_millis(arg("--budget-ms").and_then(|v| v.parse().ok()).unwrap_or(30_000));
        return run_pdf_text(limit, budget);
    }
    let kind = match arg("--kind") {
        Some("pdf") => Kind::Pdf,
        _ => Kind::Image,
    };
    let opts = Options {
        kind,
        max_pages: arg("--max-pages").and_then(|v| v.parse().ok()).unwrap_or(20),
        budget: Duration::from_secs(arg("--budget-secs").and_then(|v| v.parse().ok()).unwrap_or(60)),
    };
    let mut data = Vec::new();
    if let Err(e) = std::io::stdin().lock().read_to_end(&mut data) {
        eprintln!("reading the input: {e}");
        return 1;
    }
    let tessdata = arg("--tessdata").unwrap_or("/usr/share/rave/tessdata").to_string();
    let langs = arg("--langs").unwrap_or("eng").to_string();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match serve(&data, &opts, || make_reader(&tessdata, &langs), &mut out) {
        Served::Pages(_) => 0,
        Served::Unreadable(e) => {
            eprintln!("{e}");
            EXIT_UNREADABLE
        }
        Served::Config(e) => {
            eprintln!("{e}");
            EXIT_CONFIG
        }
    }
}

/// `--kind pdf-text`: a PDF on stdin, its text layer on stdout.
fn run_pdf_text(limit: usize, budget: Duration) -> i32 {
    use crate::search::builtin::{self, Fail};
    // The reader stops at the deadline by unwinding: not worth a message.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !builtin::is_deadline_panic(info.payload()) {
            hook(info);
        }
    }));
    let mut data = Vec::new();
    if let Err(e) = std::io::stdin().lock().read_to_end(&mut data) {
        eprintln!("reading the input: {e}");
        return 1;
    }
    let deadline = Instant::now() + budget;
    match builtin::pdf_text(&data, limit.min(MAX_TEXT_LIMIT), deadline) {
        Ok(text) => match std::io::stdout().lock().write_all(text.as_bytes()) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("writing the text: {e}");
                1
            }
        },
        Err(Fail::Timeout) => {
            eprintln!("out of time");
            EXIT_TIMEOUT
        }
        Err(Fail::Unreadable(e)) => {
            eprintln!("{e}");
            EXIT_UNREADABLE
        }
    }
}

/// `--kind jpeg`: a HEIC/HEIF picture, a PSD/PSB file (its composite) or a
/// JPEG 2000 file on stdin, a JPEG of it on stdout;
/// `--kind pdf-jpeg`: a PDF on stdin, its first page as a JPEG on stdout
/// (`super::render`).
fn run_jpeg(pdf: bool, max_side: u32, quality: u8) -> i32 {
    let mut data = Vec::new();
    if let Err(e) = std::io::stdin().lock().read_to_end(&mut data) {
        eprintln!("reading the input: {e}");
        return 1;
    }
    let made = if pdf {
        super::pdf_thumb::first_page_jpeg(&data, max_side, quality)
    } else if super::psd::is_psd(&data) {
        super::psd::to_jpeg(&data, max_side, quality)
    } else if super::jpx::is_jpx(&data) {
        super::jpx::to_jpeg(&data, max_side, quality)
    } else {
        super::heif::to_jpeg(&data, max_side, quality)
    };
    match made {
        Ok(jpeg) => match std::io::stdout().lock().write_all(&jpeg) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("writing the JPEG: {e}");
                1
            }
        },
        Err(e) => {
            // Not a picture (or PDF) the worker reads, damaged or too large.
            eprintln!("{e}");
            EXIT_UNREADABLE
        }
    }
}

#[cfg(feature = "ocr")]
fn make_reader(tessdata: &str, langs: &str) -> Result<impl PageReader, String> {
    struct Tess(super::tess::Engine);
    impl PageReader for Tess {
        fn read(&mut self, page: &Gray) -> String {
            self.0.read(page)
        }
    }
    super::tess::Engine::new(tessdata, langs).map(Tess).map_err(|e| e.0)
}

#[cfg(not(feature = "ocr"))]
fn make_reader(_tessdata: &str, _langs: &str) -> Result<NoOcr, String> {
    Err("this build of Rave has no OCR (cargo feature `ocr`)".into())
}

#[cfg(not(feature = "ocr"))]
pub struct NoOcr;

#[cfg(not(feature = "ocr"))]
impl PageReader for NoOcr {
    fn read(&mut self, _page: &Gray) -> String {
        String::new()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ocr::decode::tests::{bars, g4_tiff};
    use crate::ocr::pdf::tests::{jbig2_mmr, pdf_with_images};
    use lopdf::{Stream, dictionary};

    /// Reports each page's size and how much of it is dark.
    pub(crate) struct Fake;
    impl PageReader for Fake {
        fn read(&mut self, page: &Gray) -> String {
            format!("page {}x{} dark {:.2}", page.width, page.height, page.dark_share())
        }
    }

    fn opts(kind: Kind) -> Options {
        Options { kind, max_pages: 10, budget: Duration::from_secs(60) }
    }

    fn run_fake(data: &[u8], o: &Options) -> (Served, String) {
        let mut out = Vec::new();
        let served = serve(data, o, || Ok(Fake), &mut out);
        (served, String::from_utf8(out).unwrap())
    }

    #[test]
    fn tiff_pages_are_read_in_order() {
        let (served, text) = run_fake(&g4_tiff(&bars(320, 200), 3), &opts(Kind::Image));
        assert_eq!(served, Served::Pages(3));
        assert_eq!(text, ["page 320x200 dark 0.19"; 3].join("\n\n"));
        let (served, _) = run_fake(&g4_tiff(&bars(320, 200), 3), &Options { max_pages: 2, ..opts(Kind::Image) });
        assert_eq!(served, Served::Pages(2));
    }

    #[test]
    fn scanned_pdf_pages_with_ccitt_and_jbig2() {
        let page = bars(640, 400);
        let ccitt = Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 640, "Height" => 400, "ImageMask" => true,
                "Filter" => "CCITTFaxDecode", "DecodeParms" => dictionary! { "K" => -1, "Columns" => 640 } },
            crate::ocr::decode::tests::g4(&page),
        );
        let jbig2 = Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 640, "Height" => 400, "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 1, "Filter" => "JBIG2Decode" },
            jbig2_mmr(&page),
        );
        let (served, text) = run_fake(&pdf_with_images(vec![ccitt, jbig2], None), &opts(Kind::Pdf));
        assert_eq!(served, Served::Pages(2));
        assert_eq!(text, "page 640x400 dark 0.19\n\npage 640x400 dark 0.19");
    }

    #[test]
    fn scanned_pdf_pages_with_jpeg_2000() {
        let (served, text) = run_fake(&crate::ocr::jpx::tests::fixture("letter.pdf"), &opts(Kind::Pdf));
        assert_eq!(served, Served::Pages(1));
        assert!(text.starts_with("page 1700x700 dark"), "{text}");
    }

    #[test]
    fn jpeg_2000_files_are_read() {
        let jp2 = crate::ocr::jpx::tests::fixture("letter.jp2");
        let (served, text) = run_fake(&jp2, &opts(Kind::Image));
        assert_eq!(served, Served::Pages(1));
        assert!(text.starts_with("page 1700x700 dark"), "{text}");
        // Black half and red quarter count as dark.
        let (served, text) = run_fake(&crate::ocr::jpx::tests::fixture("halves.j2k"), &opts(Kind::Image));
        assert_eq!((served, text.as_str()), (Served::Pages(1), "page 64x32 dark 0.75"));
        assert!(matches!(run_fake(&jp2[..200], &opts(Kind::Image)).0, Served::Unreadable(_)));
    }

    #[test]
    fn a_pdf_with_a_text_layer_needs_no_tesseract() {
        let img = Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 640, "Height" => 400, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 },
            bars(640, 400).data,
        );
        let pdf = pdf_with_images(vec![img], Some("Offert: this PDF has its own text layer, Tika reads it."));
        let mut out = Vec::new();
        let served = serve(&pdf, &opts(Kind::Pdf), || -> Result<Fake, String> { panic!("no page to read") }, &mut out);
        assert_eq!(served, Served::Pages(0));
        assert!(out.is_empty());
    }

    #[test]
    fn heic_photos_are_read() {
        let heic = crate::ocr::heif::tests::fixture("letter.heic");
        let (served, text) = run_fake(&heic, &opts(Kind::Image));
        if cfg!(feature = "heic") {
            assert_eq!(served, Served::Pages(1));
            assert!(text.starts_with("page 1700x700 dark"), "{text}");
        } else {
            assert!(matches!(served, Served::Unreadable(e) if e.contains("feature `heic`")));
        }
        // Damaged: unreadable, the worker carries on to say so.
        assert!(matches!(run_fake(&heic[..heic.len() / 2], &opts(Kind::Image)).0, Served::Unreadable(_)));
    }

    #[test]
    fn unreadable_input_and_missing_language_data() {
        assert!(matches!(run_fake(b"not an image", &opts(Kind::Image)).0, Served::Unreadable(_)));
        assert!(matches!(run_fake(b"%PDF-1.7 broken", &opts(Kind::Pdf)).0, Served::Unreadable(_)));
        let mut out = Vec::new();
        let served = serve(&g4_tiff(&bars(64, 64), 1), &opts(Kind::Image), || -> Result<Fake, String> { Err("no swe.traineddata".into()) }, &mut out);
        assert_eq!(served, Served::Config("no swe.traineddata".into()));
    }

    #[test]
    fn the_budget_stops_after_the_current_page() {
        let o = Options { budget: Duration::ZERO, ..opts(Kind::Image) };
        assert_eq!(run_fake(&g4_tiff(&bars(64, 64), 3), &o).0, Served::Pages(1));
    }
}

/// Real Tesseract on generated pages with Swedish text (testdata/ocr), in
/// each of the forms a scan arrives in. Needs the `ocr` feature and swe+eng
/// language data (`OCR_TESSDATA`, or the image's /usr/share/rave/tessdata);
/// without the data it says so and passes, unless `OCR_TESSDATA` is set.
#[cfg(all(test, feature = "ocr"))]
mod tesseract_tests {
    use super::*;
    use crate::ocr::decode::tests::{g4, g4_tiff};
    use crate::ocr::pdf::tests::{jbig2_mmr, pdf_with_images};
    use lopdf::{Stream, dictionary};

    fn tessdata() -> Option<String> {
        let dir = std::env::var("OCR_TESSDATA").unwrap_or_else(|_| crate::ocr::IMAGE_TESSDATA.to_string());
        let ok = ["swe", "eng"].iter().all(|l| std::path::Path::new(&dir).join(format!("{l}.traineddata")).is_file());
        // CI sets OCR_TESSDATA: there the data must be found.
        assert!(ok || std::env::var_os("OCR_TESSDATA").is_none(), "no swe+eng language data in OCR_TESSDATA={dir}");
        if !ok {
            eprintln!("skipped: no swe+eng language data in {dir} (set OCR_TESSDATA)");
        }
        ok.then_some(dir)
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/testdata/ocr/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// Share of the expected words (with repeats) found in `got`.
    fn recall(expected: &str, got: &str) -> f64 {
        let words = |t: &str| t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>();
        let mut have = std::collections::HashMap::<String, usize>::new();
        for w in words(got) {
            *have.entry(w).or_default() += 1;
        }
        let want = words(expected);
        let hit = want.iter().filter(|w| have.get_mut(*w).is_some_and(|n| if *n > 0 { *n -= 1; true } else { false })).count();
        hit as f64 / want.len() as f64
    }

    fn read(tessdata: &str, data: &[u8], kind: Kind) -> String {
        let mut out = Vec::new();
        let opts = Options { kind, max_pages: 5, budget: Duration::from_secs(60) };
        let served = serve(data, &opts, || make_reader(tessdata, "swe+eng"), &mut out);
        assert!(matches!(served, Served::Pages(n) if n > 0), "{served:?}");
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn swedish_pages_in_every_form() {
        let Some(tessdata) = tessdata() else { return };
        let letter = String::from_utf8(fixture("letter.txt")).unwrap();
        let receipt = String::from_utf8(fixture("receipt.txt")).unwrap();
        // A clean PNG, and a rotated, noisy JPEG (a phone photo of a receipt).
        for (file, text) in [("letter.png", &letter), ("receipt.jpg", &receipt)] {
            let got = read(&tessdata, &fixture(file), Kind::Image);
            assert!(recall(text, &got) >= 0.95, "{file}: {got}");
            for word in ["årsmöte", "smörgås", "Äpplen", "Ölglas", "välkommen"] {
                if text.contains(word) {
                    assert!(got.to_lowercase().contains(&word.to_lowercase()), "{file}: {word} missing in {got}");
                }
            }
        }
        // The letter as an iPhone photo (HEIC, in tiles).
        #[cfg(feature = "heic")]
        {
            let got = read(&tessdata, &crate::ocr::heif::tests::fixture("letter.heic"), Kind::Image);
            assert!(recall(&letter, &got) >= 0.95, "HEIC: {got}");
        }
        // The letter as an office scanner sends it: black and white, as a
        // G4 TIFF, a CCITT G4 PDF and a JBIG2 PDF.
        let mut page = crate::ocr::decode::single_image(&fixture("letter.png"), crate::ocr::decode::ImageFormat::Png).unwrap();
        for p in &mut page.data {
            *p = if *p < 160 { 0 } else { 255 };
        }
        let image = |filter: &str, data: Vec<u8>, extra: lopdf::Dictionary| {
            let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => page.width as i64, "Height" => page.height as i64,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1, "Filter" => filter };
            for (k, v) in extra.into_iter() {
                d.set(k, v);
            }
            Stream::new(d, data)
        };
        let ccitt = image("CCITTFaxDecode", g4(&page), dictionary! { "DecodeParms" => dictionary! { "K" => -1, "Columns" => page.width as i64 } });
        let jbig2 = image("JBIG2Decode", jbig2_mmr(&page), dictionary! {});
        for (form, data, kind) in [
            ("G4 TIFF", g4_tiff(&page, 2), Kind::Image),
            ("CCITT PDF", pdf_with_images(vec![ccitt], None), Kind::Pdf),
            ("JBIG2 PDF", pdf_with_images(vec![jbig2], None), Kind::Pdf),
            // Grey JPEG 2000, lossy (1:50), as img2pdf puts a JP2 file in a PDF.
            ("JPEG 2000 PDF", crate::ocr::jpx::tests::fixture("letter.pdf"), Kind::Pdf),
            ("JP2", crate::ocr::jpx::tests::fixture("letter.jp2"), Kind::Image),
        ] {
            let got = read(&tessdata, &data, kind);
            assert!(recall(&letter, &got) >= 0.95, "{form}: {got}");
        }
    }
}
