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

fn text_of(kind: Kind, data: &[u8]) -> String {
    read(kind, data, 1 << 20, later(), 0).unwrap_or_else(|e| panic!("{kind:?}: {e:?}"))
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
    for kind in [Kind::Docx, Kind::Xlsx, Kind::Pptx, Kind::Odf, Kind::Doc, Kind::Xls, Kind::Ppt, Kind::Pdf] {
        assert!(matches!(read(kind, b"this is not that kind of file", 100, later(), 0), Err(Fail::Unreadable(_))), "{kind:?}");
        assert!(matches!(read(kind, b"", 100, later(), 0), Err(Fail::Unreadable(_))), "{kind:?}");
    }
    // A docx cut in half (no central directory).
    let docx = fixture("sample.docx");
    assert!(read(Kind::Docx, &docx[..docx.len() / 2], 100, later(), 0).is_err());
    // A PDF cut short still gives what it can, or says it cannot.
    let pdf = fixture("sample.pdf");
    let _ = read(Kind::Pdf, &pdf[..pdf.len() / 2], 100, later(), 0);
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
        let result = read(kind, &data, crate::search::attachments::MAX_TEXT_PER_MESSAGE, Instant::now() + Duration::from_secs(30), 0);
        let ms = started.elapsed().as_millis();
        let (text, status) = match result {
            Ok(t) => (t, "ok".to_string()),
            Err(e) => (String::new(), format!("{e:?}")),
        };
        println!("{ms:>6} ms {:>8} bytes {status:<12} {name}", text.len());
        std::fs::write(format!("{}.rave.txt", path.display()), text).unwrap();
    }
}
