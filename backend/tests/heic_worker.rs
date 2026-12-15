//! `rav-email-server ocr-worker --kind jpeg` as the server runs it for
//! Files thumbnails and browser previews of HEIC/HEIF pictures: the picture
//! on stdin, a JPEG on stdout. Needs the `heic` feature.
#![cfg(feature = "heic")]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn worker(input: &[u8], max_side: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rav-email-server"))
        .args(["ocr-worker", "--kind", "jpeg", "--max-side", max_side, "--quality", "80"])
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

#[test]
fn the_worker_turns_heic_into_jpeg() {
    let heic = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/heic/letter.heic")).unwrap();
    let out = worker(&heic, "256");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.starts_with(&[0xff, 0xd8, 0xff]), "a JPEG");
    assert!(out.stdout.len() < 64 * 1024, "a thumbnail: {} bytes", out.stdout.len());

    // Not a HEIC picture, or a damaged one: the exit status says unreadable.
    assert_eq!(worker(b"GIF89a not a HEIC picture", "256").status.code(), Some(65));
    assert_eq!(worker(&heic[..heic.len() / 3], "256").status.code(), Some(65));
}
