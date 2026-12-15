//! `rav-email-server ocr-worker --kind pdf-jpeg` as the server runs it for
//! the Files thumbnails of PDFs: the PDF on stdin, its first page as a JPEG
//! on stdout, or exit 65 when the PDF cannot be shown.

use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::Instant;

fn worker(input: &[u8], max_side: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rav-email-server"))
        .args(["ocr-worker", "--kind", "pdf-jpeg", "--max-side", max_side, "--quality", "80"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A worker that gave up early closes its stdin: fine.
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/testdata/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The JPEG's width and height, from its SOF marker.
fn jpeg_size(jpeg: &[u8]) -> (u32, u32) {
    let mut i = 2;
    while i + 9 < jpeg.len() {
        let (marker, len) = (jpeg[i + 1], u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize);
        if (0xc0..=0xc3).contains(&marker) {
            let h = u16::from_be_bytes([jpeg[i + 5], jpeg[i + 6]]) as u32;
            let w = u16::from_be_bytes([jpeg[i + 7], jpeg[i + 8]]) as u32;
            return (w, h);
        }
        i += 2 + len;
    }
    panic!("no SOF in the JPEG");
}

/// `page.pdf` with another page size (same length, so the offsets hold).
fn resized(size: &str) -> Vec<u8> {
    let pdf = fixture("pdf/page.pdf");
    let at = pdf.windows(7).position(|w| w == b"595 842").unwrap();
    let mut out = pdf.clone();
    out[at..at + 7].copy_from_slice(size.as_bytes());
    out
}

#[test]
fn the_worker_renders_the_first_page_of_a_pdf() {
    let out = worker(&fixture("pdf/page.pdf"), "256");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.starts_with(&[0xff, 0xd8, 0xff]), "a JPEG");
    assert_eq!(jpeg_size(&out.stdout), (181, 256));
    assert_eq!(jpeg_size(&worker(&resized("842 595"), "256").stdout), (256, 181), "landscape");

    // A PDF with real text (the search's sample), timed.
    let sample = fixture("extract/sample.pdf");
    let started = Instant::now();
    let out = worker(&sample, "256");
    eprintln!("sample.pdf ({} bytes): first page in {:?}", sample.len(), started.elapsed());
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (w, h) = jpeg_size(&out.stdout);
    assert!(w.max(h) == 256 && w.min(h) > 100, "{w}x{h}");
}

#[test]
fn pdfs_that_cannot_be_shown_are_unreadable() {
    // A user password, damaged, not a PDF, a page over 200 inches.
    let pdf = fixture("pdf/page.pdf");
    for (what, data) in [
        ("encrypted", fixture("pdf/locked.pdf")),
        ("damaged", b"%PDF-1.7 broken".to_vec()),
        ("cut short", pdf[..40].to_vec()),
        ("not a PDF", b"GIF89a".to_vec()),
        ("oversized", resized("20000 9")),
    ] {
        let out = worker(&data, "256");
        assert_eq!(out.status.code(), Some(65), "{what}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stdout.is_empty(), "{what}");
    }
    // A larger image than allowed is never made.
    let out = worker(&pdf, "100000");
    assert!(out.status.success());
    assert_eq!(jpeg_size(&out.stdout).1, 1024);
}
