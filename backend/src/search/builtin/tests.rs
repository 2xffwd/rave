//! The parity corpus: small documents in `testdata/extract/` (written by an
//! office suite from the same generic content) and files made here, each
//! compared with the text expected from it. Plus the limits: zip bombs,
//! entity expansion, deep nesting, damaged and encrypted files.

use std::time::{Duration, Instant};

use super::*;

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/extract").join(name);
    let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    if name.ends_with(".gz") {
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&data[..]), &mut out).unwrap();
        out
    } else {
        data
    }
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

/// The text of a file, read in this process (PDFs as the worker reads them).
fn text_of(kind: Kind, data: &[u8]) -> String {
    let text = if kind == Kind::Pdf { pdf_text(data, 1 << 20, later()) } else { read(kind, data, 1 << 20, later(), 0) };
    text.unwrap_or_else(|e| panic!("{kind:?}: {e:?}"))
}

/// Whitespace-insensitive: the words in order.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A zip of these entries (deflated).
pub(crate) fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        w.start_file(*name, options).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// A docx whose body is `body` (the inside of `<w:body>`).
pub(crate) fn docx_with(body: &str) -> Vec<u8> {
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
    );
    make_zip(&[("[Content_Types].xml", b"<Types/>"), ("word/document.xml", doc.as_bytes())])
}

// --- The corpus -------------------------------------------------------------------

/// The document every word processor fixture was written from.
const DOCUMENT: &[&str] = &[
    "Quarterly report",
    "The budget for the garden project was approved.",
    "Räksmörgås, crème brûlée and naïve façade: åäö ÅÄÖ é ü ß.",
    "Apples Oranges Pears Plums",
    "Visit the example site for the delivery schedule.",
    "Footnote about the invoice numbers.",
    "Header line of the quarterly report",
    "Footer: Example Corp confidential",
];

/// Every part of the document is there, each once, and nothing else but
/// `extra` words (footnote numbers).
fn has_document(name: &str, text: &str, extra: &[&str]) {
    let mut rest = format!(" {} ", words(text));
    for part in DOCUMENT {
        let part = format!(" {part} ");
        assert!(rest.contains(&part), "{name}: {part:?} missing in {text:?}");
        assert_eq!(rest.matches(&part).count(), 1, "{name}: {part:?} more than once in {text:?}");
        rest = rest.replacen(&part, " ", 1);
    }
    let left: Vec<&str> = rest.split_whitespace().filter(|w| !extra.contains(w)).collect();
    assert!(left.is_empty(), "{name}: unexpected {left:?}");
}

#[test]
fn word_processor_files() {
    has_document("docx", &text_of(Kind::Docx, &fixture("sample.docx")), &[]);
    has_document("doc", &text_of(Kind::Doc, &fixture("sample.doc")), &[]);
    has_document("rtf", &text_of(Kind::Rtf, &fixture("sample.rtf")), &[]);
    has_document("odt", &text_of(Kind::Odf, &fixture("sample.odt")), &[]);
    // The PDF prints the footnote's number in the text and at the footnote.
    let pdf = text_of(Kind::Pdf, &fixture("sample.pdf")).replace("approved.1", "approved. 1");
    has_document("pdf", &pdf, &["1"]);
}

#[test]
fn word_processor_layout() {
    // Paragraphs on lines of their own.
    let docx = text_of(Kind::Docx, &fixture("sample.docx"));
    assert!(docx.lines().any(|l| l == "Quarterly report"), "{docx}");
    let odt = text_of(Kind::Odf, &fixture("sample.odt"));
    assert!(odt.lines().any(|l| l == "Footnote about the invoice numbers."), "{odt}");
    let pdf = text_of(Kind::Pdf, &fixture("sample.pdf"));
    assert!(pdf.lines().any(|l| l == "Räksmörgås, crème brûlée and naïve façade: åäö ÅÄÖ é ü ß."), "{pdf}");
}

#[test]
fn spreadsheets() {
    let all = "Budget 2026 Suppliers Item Amount Lawn mower 4711 Smörgåsbord 12.5 Example Garden Supplies Lawn mower";
    assert_eq!(words(&text_of(Kind::Xlsx, &fixture("sample.xlsx"))), all);
    assert_eq!(words(&text_of(Kind::Xls, &fixture("sample.xls"))), all);
    // OpenDocument gives the cells as shown (the suite's locale wrote 12,5),
    // without the sheet names.
    assert_eq!(words(&text_of(Kind::Odf, &fixture("sample.ods"))), "Item Amount Lawn mower 4711 Smörgåsbord 12,5 Example Garden Supplies Lawn mower");
    // A row per line, cells apart.
    let xlsx = text_of(Kind::Xlsx, &fixture("sample.xlsx"));
    assert!(xlsx.lines().any(|l| l == "Lawn mower 4711"), "{xlsx}");
}

#[test]
fn presentations() {
    let slides = "Roadmap for the garden project Plant the hedge in spring Build the greenhouse in summer Second slide: blåbärssylt and coffee";
    let note = "Speaker note: mention the watering budget.";
    assert_eq!(words(&text_of(Kind::Pptx, &fixture("slides.pptx"))), format!("{slides} {note}"));
    assert_eq!(words(&text_of(Kind::Ppt, &fixture("slides.ppt.gz"))), format!("{slides} {note}"));
    // OpenDocument keeps a slide's notes with the slide.
    let odp = words(&text_of(Kind::Odf, &fixture("slides.odp")));
    assert_eq!(odp, "Roadmap for the garden project Plant the hedge in spring Build the greenhouse in summer Speaker note: mention the watering budget. Second slide: blåbärssylt and coffee");
}

#[test]
fn pdf_standard_fonts() {
    // Helvetica, not embedded, WinAnsiEncoding (octal escapes for ä and ö);
    // a second text object to the right on the first line.
    let text = text_of(Kind::Pdf, &fixture("standard-font.pdf"));
    assert_eq!(words(&text), "Invoice number 4711 for Example Second line äö Column two");
    assert!(text.lines().any(|l| l == "Second line äö"), "{text}");
}

#[test]
fn spreadsheet_values() {
    let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1"><v>0.98026851377699997</v></c><c r="B1" t="b"><v>1</v></c><c r="C1" t="e"><v>#DIV/0!</v></c><c r="D1" t="inlineStr"><is><t>inline &amp; text</t></is></c><c r="E1" t="str"><v>formula text</v></c></row></sheetData></worksheet>"#;
    let file = make_zip(&[("xl/workbook.xml", br#"<workbook><sheets><sheet name="Data"/></sheets></workbook>"#), ("xl/worksheets/sheet1.xml", sheet.as_bytes())]);
    assert_eq!(words(&text_of(Kind::Xlsx, &file)), "Data 0.980268513777 TRUE inline & text formula text");
}

#[test]
fn pdf_ligatures_are_letters() {
    assert_eq!(pdf::ligature('\u{FB01}'), Some("fi"));
    assert_eq!(pdf::ligature('f'), None);
}

#[test]
fn plain_text_in_its_encodings() {
    assert_eq!(text_of(Kind::Text, "Grüße från Malmö\r\nline two".as_bytes()), "Grüße från Malmö\nline two");
    // Windows-1252 (not UTF-8).
    assert_eq!(text_of(Kind::Text, b"Gr\xfc\xdfe fr\xe5n Malm\xf6"), "Grüße från Malmö");
    // UTF-16 with a byte-order mark.
    let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("Smörgås".encode_utf16().flat_map(|c| c.to_le_bytes())).collect();
    assert_eq!(text_of(Kind::Text, &utf16), "Smörgås");
    assert_eq!(text_of(Kind::Text, b"name,amount\n\"Lawn mower, red\",4711\n"), "name,amount\n\"Lawn mower, red\",4711");
    assert!(matches!(read(Kind::Text, b"\x00\x01\x02binary\x00\x00", 100, later(), 0), Err(Fail::Unreadable(_))));
}

#[test]
fn html_without_markup() {
    let html = "<html><head><title>T</title><style>p { color: red }</style><script>var secret = 1;</script></head>\
                <body><h1>Delivery&nbsp;schedule</h1><p>Plant the <b>hedge</b> &amp; water it.</p></body></html>";
    let text = text_of(Kind::Html, html.as_bytes());
    assert!(text.contains("Delivery schedule") && text.contains("Plant the hedge & water it."), "{text}");
    assert!(!text.contains("color") && !text.contains("secret") && !text.contains('<'), "{text}");
    // Its charset named in a meta tag.
    assert!(text_of(Kind::Html, b"<meta charset=\"iso-8859-1\"><p>Malm\xf6</p>").contains("Malmö"));
}

#[test]
fn attached_message_with_its_attachments() {
    use base64::Engine;
    let docx = base64::engine::general_purpose::STANDARD.encode(docx_with("<w:p><w:r><w:t>Text inside the attached document</w:t></w:r></w:p>"));
    let eml = format!(
        "From: Alice <alice@example.com>\r\nTo: bob@example.com\r\nSubject: Garden plans\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
         The plan is attached.\r\n--b\r\nContent-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document; name=\"plan.docx\"\r\n\
         Content-Disposition: attachment; filename=\"plan.docx\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{docx}\r\n--b--\r\n"
    );
    let text = text_of(Kind::Message, eml.as_bytes());
    for part in ["Garden plans", "Alice alice@example.com", "The plan is attached.", "plan.docx", "Text inside the attached document"] {
        assert!(text.contains(part), "{part:?} in {text:?}");
    }
    // At the depth limit the attachments are left out.
    let shallow = read(Kind::Message, eml.as_bytes(), 1 << 20, later(), MAX_DEPTH).unwrap();
    assert!(shallow.contains("The plan is attached.") && !shallow.contains("Text inside"), "{shallow}");
}

#[test]
fn rtf_encodings_and_skipped_parts() {
    let rtf = br#"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Arial;}}{\colortbl;\red0\green0\blue0;}{\*\generator Some Writer;}
{\info{\title Not this}}\f0 Malm\'f6 \u8364? and \u-3913? done\par
{\field{\*\fldinst HYPERLINK "https://www.example.com"}{\fldrslt the link}}\par
{\pict\pngblip 89504e47}\tab cell\cell end}"#;
    let text = text_of(Kind::Rtf, rtf);
    assert_eq!(words(&text), "Malmö € and \u{F0B7} done the link cell end");
    assert!(matches!(read(Kind::Rtf, b"not rtf at all", 100, later(), 0), Err(Fail::Unreadable(_))));
}

// --- Limits and hostile files ------------------------------------------------------

#[test]
fn xml_entities_are_not_expanded() {
    // "Billion laughs": the DTD's entities stay unexpanded (and unknown).
    let doc = r#"<?xml version="1.0"?><!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;"><!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">]>
<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>before &lol3; after &amp; &#xE4;</w:t></w:r></w:p></w:body></w:document>"#;
    let file = make_zip(&[("word/document.xml", doc.as_bytes())]);
    assert_eq!(text_of(Kind::Docx, &file), "before after & ä");
    // An external entity is not fetched or read either.
    let doc = r#"<?xml version="1.0"?><!DOCTYPE d [<!ENTITY x SYSTEM "file:///etc/passwd">]><w:document xmlns:w="w"><w:body><w:p><w:r><w:t>a&x;b</w:t></w:r></w:p></w:body></w:document>"#;
    assert_eq!(text_of(Kind::Docx, &make_zip(&[("word/document.xml", doc.as_bytes())])), "ab");
}

#[test]
fn deep_nesting_is_no_problem() {
    let depth = 200_000;
    let body = format!("{}<w:t>deep</w:t>{}", "<w:sdt>".repeat(depth), "</w:sdt>".repeat(depth));
    assert_eq!(text_of(Kind::Docx, &docx_with(&body)), "deep");
    let rtf = format!("{{\\rtf1 {}deep{} shallow}}", "{".repeat(depth), "}".repeat(depth));
    assert_eq!(text_of(Kind::Rtf, rtf.as_bytes()), "shallow");
}

#[test]
fn zip_bombs_end_as_a_short_read() {
    // 8 MB of empty paragraphs between two words, read with a 1 MB budget:
    // the first word is kept, the rest is never inflated.
    let body = format!("<w:p><w:r><w:t>before</w:t></w:r></w:p>{}<w:p><w:r><w:t>after</w:t></w:r></w:p>", "<w:p/>".repeat(8 << 20 >> 6 << 3));
    let file = docx_with(&body);
    assert!(file.len() < 200_000, "a small file: {}", file.len());
    let mut out = Out::new(1 << 20, later());
    zipxml::docx_capped(&file, &mut out, 1 << 20).unwrap();
    assert_eq!(words(out.text()), "before");
    // With the normal budget it is read to the end.
    assert_eq!(words(&text_of(Kind::Docx, &file)), "before after");
}

#[test]
fn too_many_zip_entries() {
    let names: Vec<String> = (0..zipxml::MAX_ENTRIES + 1).map(|i| format!("x/{i}")).collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    let file = make_zip(&entries);
    assert!(matches!(read(Kind::Docx, &file, 100, later(), 0), Err(Fail::Unreadable(e)) if e.contains("entries")));
}

#[test]
fn damaged_and_wrong_files_are_unreadable() {
    for kind in [Kind::Docx, Kind::Xlsx, Kind::Pptx, Kind::Odf, Kind::Doc, Kind::Xls, Kind::Ppt] {
        assert!(matches!(read(kind, b"this is not that kind of file", 100, later(), 0), Err(Fail::Unreadable(_))), "{kind:?}");
        assert!(matches!(read(kind, b"", 100, later(), 0), Err(Fail::Unreadable(_))), "{kind:?}");
    }
    for data in [&b"this is not that kind of file"[..], b""] {
        assert!(matches!(pdf_text(data, 100, later()), Err(Fail::Unreadable(_))));
    }
    // A docx cut in half (no central directory).
    let docx = fixture("sample.docx");
    assert!(read(Kind::Docx, &docx[..docx.len() / 2], 100, later(), 0).is_err());
    // A PDF cut short still gives what it can, or says it cannot.
    let pdf = fixture("sample.pdf");
    let _ = pdf_text(&pdf[..pdf.len() / 2], 100, later());
    // Never in this process outside the worker.
    assert!(matches!(read(Kind::Pdf, &pdf, 100, later(), 0), Err(Fail::Unreadable(_))));
    // An xlsx is not a docx.
    assert!(matches!(read(Kind::Docx, &fixture("sample.xlsx"), 100, later(), 0), Err(Fail::Unreadable(_))));
    // Garbage inside the parts of a real zip.
    let junk = make_zip(&[("word/document.xml", &[0xFF, 0xFE, 0x00, 0x3C, 0x80][..])]);
    assert!(read(Kind::Docx, &junk, 100, later(), 0).is_err());
}

#[test]
fn encrypted_files_are_unreadable() {
    // A Word file with the "encrypted" flag set in its FIB.
    let mut doc = fixture("sample.doc");
    let mut file = cfb::CompoundFile::open(std::io::Cursor::new(&mut doc)).unwrap();
    let mut word = Vec::new();
    std::io::Read::read_to_end(&mut file.open_stream("WordDocument").unwrap(), &mut word).unwrap();
    word[0x0B] |= 0x01;
    std::io::Write::write_all(&mut file.create_stream("WordDocument").unwrap(), &word).unwrap();
    file.flush().unwrap();
    drop(file);
    assert_eq!(read(Kind::Doc, &doc, 100, later(), 0), Err(Fail::Unreadable("encrypted".into())));
}

#[test]
fn output_is_capped_and_time_is_limited() {
    let body = "<w:p><w:r><w:t>word </w:t></w:r></w:p>".repeat(20_000);
    let text = read(Kind::Docx, &docx_with(&body), 1000, later(), 0).unwrap();
    assert!(text.len() <= 1000 && text.starts_with("word"), "{}", text.len());
    // Out of time before it starts: nothing read.
    assert_eq!(read(Kind::Docx, &docx_with(&body), 1000, Instant::now() - Duration::from_secs(1), 0), Err(Fail::Timeout));
}

#[tokio::test]
async fn builtin_limits() {
    let b = Builtin::new(100_000, Duration::from_secs(5));
    let docx = docx_with("<w:p><w:r><w:t>hello</w:t></w:r></w:p>");
    assert!(b.allows("application/vnd.openxmlformats-officedocument.wordprocessingml.document", docx.len() as u64));
    assert!(!b.allows("application/vnd.openxmlformats-officedocument.wordprocessingml.document", 100_001), "over EXTRACT_MAX_BYTES");
    assert!(!b.allows("application/zip", 10) && !b.allows("image/png", 10) && !b.allows("application/pdf", 0));
    assert!(!b.allows("application/vnd.ms-excel.sheet.binary.macroenabled.12", 10), "xlsb is Tika's");
    assert_eq!(b.extract(&docx, "application/vnd.openxmlformats-officedocument.wordprocessingml.document", 100, None).await.unwrap(), "hello");
    assert!(matches!(b.extract(b"junk", "application/msword", 100, None).await, Err(BuiltinError::Unreadable(_))));
    // The deadline passed while waiting for a slot.
    let full = Builtin::new(100_000, Duration::from_secs(5));
    let _taken = (full.slots.clone().acquire_owned().await.unwrap(), full.slots.clone().acquire_owned().await.unwrap());
    let soon = Instant::now() + Duration::from_millis(50);
    assert_eq!(full.extract(&docx, "application/msword", 100, Some(soon)).await, Err(BuiltinError::Busy));
}

#[test]
fn kinds() {
    assert_eq!(kind_of("Application/PDF; name=x.pdf"), Some(Kind::Pdf));
    assert_eq!(kind_of("application/vnd.ms-word.document.macroEnabled.12"), Some(Kind::Docx));
    assert_eq!(kind_of("application/vnd.openxmlformats-officedocument.presentationml.slideshow"), Some(Kind::Pptx));
    assert_eq!(kind_of("application/vnd.oasis.opendocument.graphics"), Some(Kind::Odf));
    assert_eq!(kind_of("application/vnd.oasis.opendocument.text-flat-xml"), None);
    assert_eq!(kind_of("text/csv"), Some(Kind::Text));
    assert_eq!(kind_of("message/rfc822"), Some(Kind::Message));
    for none in ["image/jpeg", "application/zip", "application/octet-stream", "", "application/vnd.ms-excel.sheet.binary.macroenabled.12"] {
        assert_eq!(kind_of(none), None, "{none}");
    }
}

// --- PDFs: read in the worker process ---------------------------------------------

/// Where the tests take the PDF worker from, when not from the build:
/// the path of a `rav-email-server` binary.
pub(crate) const SERVER_BIN_ENV: &str = "RAVE_TEST_SERVER_BIN";

/// The server binary, which is the PDF worker (`ocr-worker --kind
/// pdf-text`) as in production, where the server runs `/proc/self/exe`.
/// Under `cargo test` that would be this test binary (libtest, not the
/// server's `main`), so the tests run the real one: `RAVE_TEST_SERVER_BIN`
/// when set, else the one `cargo test` builds for the integration tests, in
/// target/<profile> a few levels above this test binary. (Unit tests of a
/// binary crate get no `CARGO_BIN_EXE_`, and `cargo test --bin` does not
/// build the binary.)
///
/// Checked once by reading a PDF's text layer with it, so a test never
/// quietly gets no PDF text: `Err` says why there is no worker (none
/// built); a binary that is there but does not read the PDF (a stale build
/// from before the worker, a broken one) is a failure, not a skip.
pub(crate) fn server_bin() -> Result<std::path::PathBuf, String> {
    static BIN: std::sync::OnceLock<Result<std::path::PathBuf, String>> = std::sync::OnceLock::new();
    BIN.get_or_init(find_server_bin).clone()
}

fn find_server_bin() -> Result<std::path::PathBuf, String> {
    let bin = match std::env::var_os(SERVER_BIN_ENV) {
        Some(path) => {
            let path = std::path::PathBuf::from(path);
            if !path.is_file() {
                panic!("{SERVER_BIN_ENV}={} is not a file", path.display());
            }
            path
        }
        None => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            match exe.ancestors().skip(1).map(|d| d.join("rav-email-server")).find(|b| b.is_file()) {
                Some(bin) => bin,
                None => {
                    return Err(format!(
                        "no rav-email-server binary above {}: run the whole `cargo test` (which builds it for the integration tests), \
                         `cargo build` first, or set {SERVER_BIN_ENV}",
                        exe.display()
                    ));
                }
            }
        }
    };
    let pdf = fixture("standard-font.pdf");
    let run = (|| {
        use std::io::Write;
        let mut child = std::process::Command::new(&bin)
            .args(["ocr-worker", "--kind", "pdf-text", "--limit", "4096", "--budget-ms", "60000"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        let _ = child.stdin.take().expect("stdin").write_all(&pdf);
        child.wait_with_output()
    })();
    match run {
        Ok(out) if out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Invoice number 4711") => Ok(bin),
        Ok(out) => panic!(
            "{} does not read PDF text as the worker (a stale or broken build? rebuild it): {}, stdout {:?}, stderr {:?}",
            bin.display(),
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
        Err(e) => panic!("{} does not run: {e}", bin.display()),
    }
}

/// The real PDF worker with `memory_bytes` of address space; `None`
/// without the server binary (see [`server_bin`]).
pub(crate) fn pdf_worker(memory_bytes: u64) -> Option<PdfWorker> {
    server_bin().ok().map(|bin| PdfWorker::new(bin, Vec::new(), memory_bytes))
}

/// The real PDF worker, for tests that need PDF text: they fail, saying
/// why, without the server binary.
pub(crate) fn require_pdf_worker(memory_bytes: u64) -> PdfWorker {
    PdfWorker::new(server_bin().unwrap_or_else(|why| panic!("this test reads PDF text in the worker, the server binary: {why}")), Vec::new(), memory_bytes)
}

/// Peak resident memory of this process, bytes.
fn peak_rss() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kb = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap().trim().trim_end_matches("kB").trim().parse::<u64>().unwrap();
    kb * 1024
}

/// A one-page PDF whose page content is `content` (already encoded with
/// `filters`), with `resources` and the `extra` objects.
pub(crate) fn pdf_page(content: Vec<u8>, filters: &[&str], resources: Option<lopdf::Dictionary>, extra: Vec<(lopdf::ObjectId, lopdf::Object)>) -> Vec<u8> {
    use lopdf::{Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    for (id, o) in extra {
        doc.objects.insert(id, o);
    }
    let pages_id = doc.new_object_id();
    let mut sd = dictionary! {};
    if !filters.is_empty() {
        sd.set("Filter", Object::Array(filters.iter().map(|f| Object::Name(f.as_bytes().to_vec())).collect()));
    }
    let content = doc.add_object(Stream::new(sd, content).with_compression(false));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
    };
    if let Some(r) = resources {
        page.set("Resources", r);
    }
    let page = doc.add_object(page);
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 }));
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Raw deflate of `mib` MiB of spaces, made without compressing them all:
/// one MiB compressed up to a sync flush (a block that refers only to
/// itself, ending on a byte boundary), repeated, then a final empty block.
fn deflated_spaces(mib: usize) -> Vec<u8> {
    let mut c = flate2::Compress::new(flate2::Compression::best(), false);
    let mut block = Vec::with_capacity(256 * 1024);
    c.compress_vec(&vec![b' '; 1 << 20], &mut block, flate2::FlushCompress::Sync).unwrap();
    assert_eq!(c.total_in(), 1 << 20);
    let mut out = Vec::with_capacity(block.len() * mib + 2);
    for _ in 0..mib {
        out.extend_from_slice(&block);
    }
    // BFINAL, fixed Huffman codes, end of block.
    out.extend_from_slice(&[0x03, 0x00]);
    out
}

/// A PDF whose page content is `mib` MiB of spaces, deflated twice: a few
/// KB of file that inflates to `mib` MiB.
pub(crate) fn flate_bomb(mib: usize) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(&deflated_spaces(mib)).unwrap();
    pdf_page(e.finish().unwrap(), &["FlateDecode", "FlateDecode"], None, Vec::new())
}

/// A PDF of nested Form XObjects, `levels` deep, each drawing the one below
/// ten times, a rectangle at the bottom: 10^levels operators to run from a
/// file of a few KB, and no glyph among them.
pub(crate) fn nested_forms(levels: u32) -> Vec<u8> {
    use lopdf::{Object, Stream, dictionary};
    let id = |n: u32| (1000 + n, 0u16);
    let bbox = || vec![0.into(), 0.into(), 10.into(), 10.into()];
    let mut extra = vec![(id(0), Object::Stream(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => bbox() }, b"0 0 1 1 re f".to_vec())))];
    for n in 1..=levels {
        let res = dictionary! { "XObject" => dictionary! { "X" => Object::Reference(id(n - 1)) } };
        let form = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => bbox(), "Resources" => res };
        extra.push((id(n), Object::Stream(Stream::new(form, "/X Do ".repeat(10).into_bytes()))));
    }
    let res = dictionary! { "XObject" => dictionary! { "X" => Object::Reference(id(levels)) } };
    pdf_page(b"/X Do".to_vec(), &[], Some(res), extra)
}

const PDF: &str = "application/pdf";
const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

#[test]
fn the_bomb_files_are_what_they_say() {
    let mut spaces = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(&deflated_spaces(3)[..]), &mut spaces).unwrap();
    assert!(spaces.len() == 3 << 20 && spaces.iter().all(|b| *b == b' '));
    let bomb = flate_bomb(4096);
    assert!(bomb.len() < 64 * 1024, "4 GiB of content in a small file: {} bytes", bomb.len());
    assert!(nested_forms(12).len() < 8 * 1024);
}

/// The interpreter is stopped at the deadline even when the page draws no
/// text (every callback of the device looks), in the worker's own code.
#[test]
fn a_page_that_never_ends_is_stopped_at_the_deadline() {
    let started = Instant::now();
    let r = pdf_text(&nested_forms(12), 1 << 20, Instant::now() + Duration::from_secs(1));
    assert_eq!(r, Err(Fail::Timeout));
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    // With text in hand, the text is kept.
    let doc = fixture("standard-font.pdf");
    assert!(pdf_text(&doc, 1 << 20, later()).unwrap().starts_with("Invoice number 4711"));
}

#[tokio::test]
async fn pdfs_are_read_in_the_worker_and_give_the_same_text() {
    let b = Builtin::new(1 << 20, Duration::from_secs(20)).with_pdf_worker(Some(require_pdf_worker(1024 << 20)));
    assert!(b.allows(PDF, 10));
    for name in ["sample.pdf", "standard-font.pdf"] {
        let pdf = fixture(name);
        for limit in [1 << 20, 100] {
            assert_eq!(b.extract(&pdf, PDF, limit, None).await.unwrap(), pdf_text(&pdf, limit, later()).unwrap(), "{name}, limit {limit}");
        }
    }
    // Encrypted, damaged, not a PDF: unreadable, as in this process.
    let locked = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/pdf/locked.pdf")).unwrap();
    for data in [&locked[..], b"%PDF-1.7 broken", b"GIF89a"] {
        assert!(matches!(b.extract(data, PDF, 100, None).await, Err(BuiltinError::Unreadable(_))));
    }
    assert_eq!(b.slots.available_permits(), SLOTS);
}

/// Review finding: a few KB of PDF inflated to gigabytes in the server
/// process. Now the worker dies at its memory limit; the server's own
/// memory does not move, and the slot comes back.
#[tokio::test]
async fn a_flate_bomb_stops_at_the_workers_memory_limit() {
    // The default OCR_MEMORY_MB (a debug build of the worker needs a few
    // hundred MB just to load).
    let b = Builtin::new(20 << 20, Duration::from_secs(60)).with_pdf_worker(Some(require_pdf_worker(1024 << 20)));
    let bomb = flate_bomb(4096);
    let before = peak_rss();
    let started = Instant::now();
    let r = b.extract(&bomb, PDF, 1 << 20, None).await;
    let (took, grew) = (started.elapsed(), peak_rss().saturating_sub(before));
    eprintln!("flate bomb, {} bytes (4 GiB inflated): {r:?} in {took:?}; this process grew {} MB at its peak", bomb.len(), grew >> 20);
    assert!(matches!(&r, Err(BuiltinError::Failed(e)) if e.contains("signal 6")), "an allocation over the limit aborts the worker: {r:?}");
    assert!(grew < 256 << 20, "the server's memory stays put: +{} MB", grew >> 20);
    assert_eq!(b.slots.available_permits(), SLOTS);
    // Through the extractor: a failure worth a few tries (then given up on),
    // not unreadable at once, nor a wait.
    let x = crate::search::extract::Extractor::new(Some(std::sync::Arc::new(b)), None, None);
    assert!(matches!(x.extract(&bomb, PDF, 1 << 20).await, Err(crate::search::extract::ExtractError::Failed(_))));
}

/// Review finding: a PDF that runs for ever held one of the two reader
/// slots for ever; two stopped all built-in reading on the server.
#[tokio::test]
async fn a_pdf_that_never_ends_is_stopped_and_its_slot_freed() {
    let b = Builtin::new(1 << 20, Duration::from_secs(2)).with_pdf_worker(Some(require_pdf_worker(1024 << 20)));
    let pdf = nested_forms(12);
    let started = Instant::now();
    let (r1, r2) = tokio::join!(b.extract(&pdf, PDF, 1 << 20, None), b.extract(&pdf, PDF, 1 << 20, None));
    eprintln!("two never-ending PDFs, {} bytes each, 2 s timeout: {r1:?}, {r2:?} after {:?}", pdf.len(), started.elapsed());
    assert_eq!((r1, r2), (Err(BuiltinError::Timeout), Err(BuiltinError::Timeout)));
    assert!(started.elapsed() < Duration::from_secs(8), "{:?}", started.elapsed());
    assert_eq!(b.slots.available_permits(), SLOTS, "both slots back");
    // The next file gets a slot at once.
    let docx = docx_with("<w:p><w:r><w:t>next</w:t></w:r></w:p>");
    assert_eq!(b.extract(&docx, DOCX, 100, Some(Instant::now() + Duration::from_secs(1))).await.unwrap(), "next");
    // Cut by the caller's deadline: out of time.
    assert_eq!(b.extract(&pdf, PDF, 100, Some(Instant::now() + Duration::from_millis(800))).await, Err(BuiltinError::OutOfTime));
}

/// The server's side of the protocol, with a shell script as the worker.
#[tokio::test]
async fn the_pdf_worker_protocol() {
    let sh = |script: &str| PdfWorker::new("/bin/sh".into(), vec!["-c".into(), script.into(), "sh".into()], 256 << 20);
    let with = |script: &str, secs: u64| Builtin::new(1 << 20, Duration::from_secs(secs)).with_pdf_worker(Some(sh(script)));
    // Its arguments, and the text it writes.
    let b = with("cat > /dev/null; echo \"$*\"", 5);
    let args = b.extract(b"%PDF", PDF, 1000, None).await.unwrap();
    assert!(args.starts_with("ocr-worker --kind pdf-text --limit 1000 --budget-ms "), "{args}");
    // A worker that never ends is killed at the timeout and its slot freed.
    let b = with("sleep 30", 1);
    let started = Instant::now();
    assert_eq!(b.extract(b"%PDF", PDF, 100, None).await, Err(BuiltinError::Timeout));
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
    assert_eq!(b.slots.available_permits(), SLOTS);
    // Exit statuses.
    assert_eq!(with("echo encrypted >&2; exit 65", 5).extract(b"%PDF", PDF, 100, None).await, Err(BuiltinError::Unreadable("encrypted".into())));
    assert_eq!(with("exit 75", 5).extract(b"%PDF", PDF, 100, None).await, Err(BuiltinError::Timeout));
    assert!(matches!(with("kill -ABRT $$", 5).extract(b"%PDF", PDF, 100, None).await, Err(BuiltinError::Failed(_))));
    // Without a worker PDFs are not read here (Tika's, when there is one).
    let none = Builtin::new(1 << 20, Duration::from_secs(5));
    assert!(!none.allows(PDF, 10) && none.allows(DOCX, 10));
    assert_ne!(none.key(), b.key());
}

/// Measuring against Tika (issue #98): `RAVE_PARITY_DIR=<dir> cargo test
/// parity_dump -- --ignored --nocapture` writes `<file>.rave.txt` next to
/// each file there, and prints the time each took. Not run by default.
#[test]
#[ignore]
fn parity_dump() {
    let Ok(dir) = std::env::var("RAVE_PARITY_DIR") else { return };
    let mut paths: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name.ends_with(".txt") {
            continue;
        }
        let ct = crate::search::tika::effective_type("application/octet-stream", Some(&name));
        let Some(kind) = kind_of(&ct) else { continue };
        let data = std::fs::read(&path).unwrap();
        let started = Instant::now();
        let until = Instant::now() + Duration::from_secs(30);
        let limit = crate::search::attachments::MAX_TEXT_PER_MESSAGE;
        let result = if kind == Kind::Pdf { pdf_text(&data, limit, until) } else { read(kind, &data, limit, until, 0) };
        let ms = started.elapsed().as_millis();
        let (text, status) = match result {
            Ok(t) => (t, "ok".to_string()),
            Err(e) => (String::new(), format!("{e:?}")),
        };
        println!("{ms:>6} ms {:>8} bytes {status:<12} {name}", text.len());
        std::fs::write(format!("{}.rave.txt", path.display()), text).unwrap();
    }
}
