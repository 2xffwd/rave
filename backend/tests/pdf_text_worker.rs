//! `rav-email-server ocr-worker --kind pdf-text` as the server runs it for
//! the text layers of PDFs (`search::builtin::PdfWorker`): the PDF on stdin,
//! its text on stdout; exit 65 when it cannot be read, 75 when it ran out
//! of time with nothing read. Hostile files end in the worker: one that
//! never ends stops itself at its budget, one that inflates without end
//! dies at the address-space limit the server gives it.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use lopdf::{Document, Object, Stream, dictionary};

/// The worker with `args`, `input` on its stdin, at most `memory` bytes of
/// address space (as `ocr::limit_child` sets it).
fn worker(input: &[u8], args: &[&str], memory: Option<u64>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rav-email-server"));
    cmd.args(["ocr-worker", "--kind", "pdf-text"]).args(args).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(bytes) = memory {
        // SAFETY: only setrlimit between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                let lim = libc::rlimit { rlim_cur: bytes as libc::rlim_t, rlim_max: bytes as libc::rlim_t };
                if libc::setrlimit(libc::RLIMIT_AS, &lim) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().unwrap();
    // A worker that gave up early closes its stdin: fine.
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/testdata/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// A one-page PDF whose page content is `content`, encoded with `filters`.
fn pdf_page(content: Vec<u8>, filters: &[&str], resources: Option<lopdf::Dictionary>, extra: Vec<(lopdf::ObjectId, Object)>) -> Vec<u8> {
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

/// `mib` MiB of spaces as the page content, deflated twice (a few KB).
fn flate_bomb(mib: usize) -> Vec<u8> {
    let mut c = flate2::Compress::new(flate2::Compression::best(), false);
    let mut block = Vec::with_capacity(256 * 1024);
    c.compress_vec(&vec![b' '; 1 << 20], &mut block, flate2::FlushCompress::Sync).unwrap();
    let mut inner = block.repeat(mib);
    inner.extend_from_slice(&[0x03, 0x00]);
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(&inner).unwrap();
    pdf_page(e.finish().unwrap(), &["FlateDecode", "FlateDecode"], None, Vec::new())
}

/// Form XObjects 12 deep, each drawing the one below ten times.
fn nested_forms() -> Vec<u8> {
    let id = |n: u32| (1000 + n, 0u16);
    let bbox = || vec![0.into(), 0.into(), 10.into(), 10.into()];
    let mut extra = vec![(id(0), Object::Stream(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => bbox() }, b"0 0 1 1 re f".to_vec())))];
    for n in 1..=12 {
        let res = dictionary! { "XObject" => dictionary! { "X" => Object::Reference(id(n - 1)) } };
        let form = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => bbox(), "Resources" => res };
        extra.push((id(n), Object::Stream(Stream::new(form, "/X Do ".repeat(10).into_bytes()))));
    }
    let res = dictionary! { "XObject" => dictionary! { "X" => Object::Reference(id(12)) } };
    pdf_page(b"/X Do".to_vec(), &[], Some(res), extra)
}

#[test]
fn the_worker_writes_the_text_layer() {
    let out = worker(&fixture("extract/standard-font.pdf"), &["--limit", "100000", "--budget-ms", "30000"], None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.split_whitespace().collect::<Vec<_>>().join(" "), "Invoice number 4711 for Example Second line äö Column two");
    // Cut at the limit.
    let out = worker(&fixture("extract/sample.pdf"), &["--limit", "40", "--budget-ms", "30000"], None);
    assert!(out.status.success() && !out.stdout.is_empty() && out.stdout.len() <= 40, "{}", out.stdout.len());
}

#[test]
fn pdfs_that_cannot_be_read_are_unreadable() {
    let pdf = fixture("pdf/page.pdf");
    for (what, data) in [("encrypted", fixture("pdf/locked.pdf")), ("damaged", b"%PDF-1.7 broken".to_vec()), ("cut short", pdf[..40].to_vec()), ("not a PDF", b"GIF89a".to_vec())] {
        let out = worker(&data, &["--limit", "1000", "--budget-ms", "30000"], None);
        assert_eq!(out.status.code(), Some(65), "{what}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stdout.is_empty(), "{what}");
    }
}

#[test]
fn a_pdf_that_never_ends_stops_at_the_budget() {
    let started = Instant::now();
    let out = worker(&nested_forms(), &["--limit", "1000", "--budget-ms", "1000"], None);
    eprintln!("never-ending PDF: {:?} after {:?}", out.status, started.elapsed());
    assert_eq!(out.status.code(), Some(75), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(out.stderr.len() < 200, "no panic message: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_flate_bomb_dies_at_the_memory_limit() {
    use std::os::unix::process::ExitStatusExt;
    let bomb = flate_bomb(4096);
    let started = Instant::now();
    // The default OCR_MEMORY_MB (a debug build needs a few hundred MB to load).
    let out = worker(&bomb, &["--limit", "1000", "--budget-ms", "60000"], Some(1024 << 20));
    eprintln!("flate bomb ({} bytes, 4 GiB inflated) at 1024 MB: {:?} after {:?}", bomb.len(), out.status, started.elapsed());
    assert!(!out.status.success());
    assert_eq!(out.status.signal(), Some(libc::SIGABRT), "an allocation over the limit: {}", String::from_utf8_lossy(&out.stderr));
}
