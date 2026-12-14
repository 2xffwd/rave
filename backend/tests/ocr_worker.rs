//! `rav-email-server ocr-worker` as the server runs it: a scanned page on
//! stdin, its text on stdout, nothing else of the server started. Needs the
//! `ocr` feature and swe+eng language data (`OCR_TESSDATA`, or the image's
//! /usr/share/rave/tessdata); without the data it says so and passes,
//! unless `OCR_TESSDATA` is set (as in CI).
#![cfg(feature = "ocr")]

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn the_worker_reads_a_page_from_stdin() {
    let tessdata = std::env::var("OCR_TESSDATA").unwrap_or_else(|_| "/usr/share/rave/tessdata".into());
    if !std::path::Path::new(&tessdata).join("swe.traineddata").is_file() {
        // CI sets OCR_TESSDATA: there the data must be found.
        assert!(std::env::var_os("OCR_TESSDATA").is_none(), "no language data in OCR_TESSDATA={tessdata}");
        eprintln!("skipped: no language data in {tessdata} (set OCR_TESSDATA)");
        return;
    }
    let page = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/ocr/letter.png")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rav-email-server"))
        .args(["ocr-worker", "--kind", "image", "--tessdata", &tessdata, "--langs", "swe+eng"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&page).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Kallelse till årsmöte") && text.contains("smörgås"), "{text}");

    // Not an image: the exit status says so.
    let mut child = Command::new(env!("CARGO_BIN_EXE_rav-email-server"))
        .args(["ocr-worker", "--kind", "image", "--tessdata", &tessdata, "--langs", "swe+eng"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"GIF89a not for OCR").unwrap();
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(65));
}
