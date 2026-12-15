//! `rav-email-server ocr-worker --kind jpeg` with a Photoshop file, as the
//! server runs it for the Files thumbnails and the JPEG preview: the PSD on
//! stdin, its composite image as a JPEG on stdout, or exit 65 when the file
//! cannot be shown.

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

fn fixture() -> Vec<u8> {
    std::fs::read(format!("{}/testdata/psd/red-blue.psd", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn the_worker_gives_the_composite_of_a_psd() {
    let out = worker(&fixture(), "32");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.starts_with(&[0xff, 0xd8, 0xff]), "a JPEG");
}

#[test]
fn a_damaged_psd_is_unreadable_not_a_crash() {
    let psd = fixture();
    for cut in [10, 40, psd.len() / 2, psd.len() - 3] {
        let out = worker(&psd[..cut], "256");
        assert_eq!(out.status.code(), Some(65), "cut at {cut}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stdout.is_empty());
    }
}
