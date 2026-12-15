//! `rav-email-server ocr-worker --kind jpeg` with a JPEG 2000 file, as the
//! server runs it for the Files thumbnails and the JPEG preview: the JP2 or
//! J2K file on stdin, a JPEG on stdout, or exit 65 when the file cannot be
//! shown. In every build.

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

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/testdata/jpx/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn the_worker_turns_jpeg_2000_into_jpeg() {
    for name in ["letter.jp2", "halves.j2k", "alpha.jp2"] {
        let out = worker(&fixture(name), "256");
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stdout.starts_with(&[0xff, 0xd8, 0xff]), "{name}: a JPEG");
    }
}

#[test]
fn a_damaged_jpeg_2000_file_is_unreadable_not_a_crash() {
    let jp2 = fixture("letter.jp2");
    for cut in [12, 40, 200] {
        let out = worker(&jp2[..cut], "256");
        assert_eq!(out.status.code(), Some(65), "cut at {cut}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stdout.is_empty());
    }
}
