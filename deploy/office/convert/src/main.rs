//! rave-office-convert: Word, OpenDocument text, RTF and PowerPoint files to
//! PDF with ArtCraft's command-line tools (`wordcraft-cli`, `deckcraft-cli`),
//! behind the same
//! route as Gotenberg's LibreOffice one, so Rave's office previews
//! (`OFFICE_CLI_URL`) call it the way they call Gotenberg:
//!
//! ```text
//! POST /forms/libreoffice/convert     multipart/form-data, one part "files"
//!                                     with filename "document.<ext>"
//!   200 application/pdf               the PDF
//!   400                               not a form, not one file, a format it does not take
//!   413                               larger than CONVERT_MAX_MB
//!   422                               the CLI could not read the file
//!   503 (Retry-After)                 CONVERT_CONCURRENCY conversions already running
//!   504                               the CLI took longer than CONVERT_TIMEOUT_SECS
//! GET  /health                        200 "ok"
//! ```
//!
//! The file is untrusted: it is written under a fresh directory in
//! CONVERT_TMP (a tmpfs in the stack) under a fixed name, only when its first
//! bytes match its format; the CLI runs with an empty environment, that
//! directory as its home and working directory, no stdin, a time limit (then
//! it and its process group are killed), and the directory goes when the
//! request ends. The container has no network (see the stack's
//! compose.editors.yml). One request per connection; at most
//! [`MAX_CONNECTIONS`] connections are served at a time, the rest are closed.
//!
//! `rave-office-convert --healthcheck [port]` asks the running server's
//! `/health` (for the container's health check, as the image has no curl;
//! `--healthcheck 8080` asks the editors' nginx).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Connections served at the same time (each on its own thread).
const MAX_CONNECTIONS: usize = 32;
/// Largest request head (request line and headers).
const MAX_HEAD: usize = 16 * 1024;
/// Largest PDF handed back.
const MAX_PDF: u64 = 60 * 1024 * 1024;
/// How long a read from the client may stall.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
struct Config {
    port: u16,
    max_bytes: u64,
    timeout: Duration,
    concurrency: usize,
    wordcraft: PathBuf,
    deckcraft: PathBuf,
    tmp: PathBuf,
}

impl Config {
    fn from_env() -> Self {
        let num = |name: &str, default: u64| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(default);
        let path = |name: &str, default: &str| PathBuf::from(std::env::var(name).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string()));
        Config {
            port: num("CONVERT_PORT", 3000) as u16,
            max_bytes: num("CONVERT_MAX_MB", 30).max(1) * 1024 * 1024,
            timeout: Duration::from_secs(num("CONVERT_TIMEOUT_SECS", 60).max(1)),
            concurrency: num("CONVERT_CONCURRENCY", 2).max(1) as usize,
            wordcraft: path("WORDCRAFT_CLI", "/opt/artcraft/bin/wordcraft-cli"),
            deckcraft: path("DECKCRAFT_CLI", "/opt/artcraft/bin/deckcraft-cli"),
            tmp: path("CONVERT_TMP", "/tmp"),
        }
    }

    /// The CLI that converts `ext`, when it is one this server takes.
    fn cli_for(&self, ext: &str) -> Option<&Path> {
        match ext {
            "docx" | "doc" | "odt" | "rtf" => Some(&self.wordcraft),
            "pptx" | "ppt" => Some(&self.deckcraft),
            _ => None,
        }
    }
}

fn main() -> ExitCode {
    let config = Config::from_env();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--healthcheck") {
        // Another port: the editors' nginx in the same image (`--healthcheck 8080`).
        let port = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(config.port);
        return match healthcheck(port) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("unhealthy: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let listener = match TcpListener::bind(("0.0.0.0", config.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on port {}: {e}", config.port);
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "rave-office-convert on :{} (max {} MB, {} s, {} at a time)",
        config.port,
        config.max_bytes / 1024 / 1024,
        config.timeout.as_secs(),
        config.concurrency
    );
    serve(listener, Arc::new(config));
    ExitCode::SUCCESS
}

fn healthcheck(port: u16) -> io::Result<()> {
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3))?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut reply = String::new();
    s.read_to_string(&mut reply)?;
    if reply.starts_with("HTTP/1.1 200") { Ok(()) } else { Err(io::Error::other(reply.lines().next().unwrap_or("no answer").to_string())) }
}

/// Shared between the connections.
struct State {
    config: Arc<Config>,
    connections: AtomicUsize,
    converting: AtomicUsize,
    counter: AtomicU64,
}

fn serve(listener: TcpListener, config: Arc<Config>) {
    let state = Arc::new(State { config, connections: AtomicUsize::new(0), converting: AtomicUsize::new(0), counter: AtomicU64::new(0) });
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if state.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            state.connections.fetch_sub(1, Ordering::SeqCst);
            drop(stream);
            continue;
        }
        let state = state.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &state);
            state.connections.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// A response: status, extra headers, body.
struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn text(status: u16, text: &str) -> Self {
        Reply { status, headers: vec![("Content-Type", "text/plain; charset=utf-8".into())], body: format!("{text}\n").into_bytes() }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

fn write_reply(mut stream: &TcpStream, reply: &Reply) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n", reply.status, reason(reply.status), reply.body.len());
    for (k, v) in &reply.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&reply.body)?;
    stream.flush()
}

/// The request line and the headers this server reads.
#[derive(Debug, Default, PartialEq)]
struct Head {
    method: String,
    path: String,
    content_length: Option<u64>,
    content_type: String,
    chunked: bool,
}

/// Parse a request head (without the blank line).
fn parse_head(raw: &str) -> Option<Head> {
    let mut lines = raw.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, version) = (first.next()?, first.next()?, first.next()?);
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    let mut head = Head { method: method.to_string(), path: target.split('?').next().unwrap_or("").to_string(), ..Head::default() };
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => head.content_length = Some(value.parse().ok()?),
            "content-type" => head.content_type = value.to_string(),
            "transfer-encoding" => head.chunked = !value.eq_ignore_ascii_case("identity"),
            _ => {}
        }
    }
    Some(head)
}

/// Read the request head: up to the blank line, at most [`MAX_HEAD`] bytes.
fn read_head(reader: &mut BufReader<&TcpStream>) -> io::Result<Option<String>> {
    let mut raw = Vec::new();
    loop {
        let mut line = Vec::new();
        let n = reader.by_ref().take((MAX_HEAD - raw.len()) as u64 + 1).read_until(b'\n', &mut line)?;
        if n == 0 || raw.len() + n > MAX_HEAD {
            return Ok(None);
        }
        if line == b"\r\n" || line == b"\n" {
            break;
        }
        raw.extend_from_slice(&line);
    }
    Ok(String::from_utf8(raw).ok().map(|s| s.trim_end().to_string()))
}

fn handle(stream: TcpStream, state: &State) -> io::Result<()> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    let started = Instant::now();
    let mut reader = BufReader::new(&stream);
    let Some(head) = read_head(&mut reader)?.as_deref().and_then(parse_head) else {
        return write_reply(&stream, &Reply::text(400, "bad request"));
    };
    let (reply, what) = route(&head, &mut reader, state);
    if head.path != "/health" {
        eprintln!("{} {} {} {} ms{}", head.method, head.path, reply.status, started.elapsed().as_millis(), what.map(|w| format!(" {w}")).unwrap_or_default());
    }
    drop(reader);
    write_reply(&stream, &reply)
}

/// The reply, and what was converted (for the log: format and size, never content or names).
fn route(head: &Head, body: &mut impl Read, state: &State) -> (Reply, Option<String>) {
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/health") => (Reply::text(200, "ok"), None),
        (_, "/health") => (Reply::text(405, "GET only"), None),
        ("POST", "/forms/libreoffice/convert") => convert_request(head, body, state),
        (_, "/forms/libreoffice/convert") => (Reply::text(405, "POST only"), None),
        _ => (Reply::text(404, "not found"), None),
    }
}

fn convert_request(head: &Head, body: &mut impl Read, state: &State) -> (Reply, Option<String>) {
    let config = &state.config;
    if head.chunked {
        return (Reply::text(411, "send Content-Length"), None);
    }
    let Some(len) = head.content_length else {
        return (Reply::text(411, "send Content-Length"), None);
    };
    // The form around the file adds a few hundred bytes.
    if len > config.max_bytes + 64 * 1024 {
        return (Reply::text(413, "too large"), None);
    }
    let Some(boundary) = boundary_of(&head.content_type) else {
        return (Reply::text(400, "not multipart/form-data"), None);
    };
    let mut data = Vec::with_capacity(len as usize);
    if body.take(len).read_to_end(&mut data).is_err() || data.len() as u64 != len {
        return (Reply::text(400, "the body ended early"), None);
    }
    let parts = parse_multipart(&data, &boundary);
    let files: Vec<&Part> = parts.iter().filter(|p| p.filename.is_some()).collect();
    let [file] = files.as_slice() else {
        return (Reply::text(400, "send one file"), None);
    };
    let content = &data[file.start..file.end];
    let ext = file.filename.as_deref().and_then(extension).unwrap_or_default();
    let what = Some(format!("{ext} {} bytes", content.len()));
    let Some(cli) = config.cli_for(&ext) else {
        return (Reply::text(400, "only doc, docx, odt, rtf, ppt and pptx"), what);
    };
    if content.len() as u64 > config.max_bytes {
        return (Reply::text(413, "too large"), what);
    }
    if !looks_like(&ext, content) {
        return (Reply::text(400, "the file does not start like its format"), what);
    }
    // A conversion slot, or 503 at once (Rave then asks Gotenberg).
    if state.converting.fetch_add(1, Ordering::SeqCst) >= config.concurrency {
        state.converting.fetch_sub(1, Ordering::SeqCst);
        let mut r = Reply::text(503, "busy");
        r.headers.push(("Retry-After", "5".into()));
        return (r, what);
    }
    let n = state.counter.fetch_add(1, Ordering::SeqCst);
    let result = convert(config, cli, &ext, content, n);
    state.converting.fetch_sub(1, Ordering::SeqCst);
    let reply = match result {
        Ok(pdf) => Reply { status: 200, headers: vec![("Content-Type", "application/pdf".into())], body: pdf },
        Err(ConvertFailure::Timeout) => Reply::text(504, "the conversion took too long"),
        Err(ConvertFailure::Unreadable(msg)) => {
            eprintln!("  {ext}: {msg}");
            Reply::text(422, "the file could not be converted")
        }
        Err(ConvertFailure::Internal(msg)) => {
            eprintln!("  {ext}: {msg}");
            Reply::text(500, "conversion failed")
        }
    };
    (reply, what)
}

/// The `boundary` parameter of a `multipart/form-data` content type.
fn boundary_of(content_type: &str) -> Option<String> {
    let mut params = content_type.split(';');
    if !params.next()?.trim().eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    params.find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim().eq_ignore_ascii_case("boundary").then(|| v.trim().trim_matches('"').to_string())
    }).filter(|b| !b.is_empty() && b.len() <= 200)
}

/// One part of a form: its field name, file name, and where its content is in the body.
#[derive(Debug, PartialEq)]
struct Part {
    name: String,
    filename: Option<String>,
    start: usize,
    end: usize,
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() || needle.is_empty() {
        return None;
    }
    let first = needle[0];
    let mut i = from;
    while i + needle.len() <= hay.len() {
        i += hay[i..hay.len() - needle.len() + 1].iter().position(|&b| b == first)?;
        if &hay[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The parts of a `multipart/form-data` body (RFC 7578); stops at the
/// closing delimiter or at anything malformed.
fn parse_multipart(body: &[u8], boundary: &str) -> Vec<Part> {
    let open = format!("--{boundary}");
    let delim = format!("\r\n--{boundary}");
    let mut parts = Vec::new();
    // The first delimiter may be at the very start (no CRLF before it).
    let mut pos = if body.starts_with(open.as_bytes()) {
        open.len()
    } else {
        match find(body, delim.as_bytes(), 0) {
            Some(p) => p + delim.len(),
            None => return parts,
        }
    };
    loop {
        if body[pos..].starts_with(b"--") {
            return parts;
        }
        let Some(line_end) = find(body, b"\r\n", pos) else { return parts };
        let headers_start = line_end + 2;
        let Some(headers_end) = find(body, b"\r\n\r\n", headers_start) else { return parts };
        let headers = String::from_utf8_lossy(&body[headers_start..headers_end]);
        let start = headers_end + 4;
        let Some(end) = find(body, delim.as_bytes(), start) else { return parts };
        let mut name = String::new();
        let mut filename = None;
        for h in headers.split("\r\n") {
            let Some((k, v)) = h.split_once(':') else { continue };
            if k.trim().eq_ignore_ascii_case("content-disposition") {
                name = param(v, "name").unwrap_or_default();
                filename = param(v, "filename");
            }
        }
        parts.push(Part { name, filename, start, end });
        pos = end + delim.len();
    }
}

/// A `key="value"` parameter of a header value.
fn param(value: &str, key: &str) -> Option<String> {
    value.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    })
}

/// A file name's extension, lower case.
fn extension(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next()?;
    let (stem, ext) = base.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

/// Whether the bytes start like a file of that format (as Rave checks too):
/// OOXML is a ZIP, the old formats are OLE compound files, RTF starts
/// `{\rtf` (some mail programs name RTF `.doc`), and OpenDocument text is a
/// ZIP whose first entry is the stored `mimetype` naming it.
fn looks_like(ext: &str, data: &[u8]) -> bool {
    const ZIP: &[u8] = b"PK\x03\x04";
    const OLE: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    const RTF: &[u8] = b"{\\rtf";
    match ext {
        "docx" | "pptx" => data.starts_with(ZIP),
        "odt" => opendocument_type(data) == Some(b"application/vnd.oasis.opendocument.text".as_slice()),
        "doc" => data.starts_with(OLE) || data.starts_with(RTF),
        "rtf" => data.starts_with(RTF),
        "ppt" => data.starts_with(OLE),
        _ => false,
    }
}

/// The media type an OpenDocument file names in its first ZIP entry: the
/// file `mimetype`, stored uncompressed (as the OpenDocument standard puts
/// it). `None` when the bytes do not start that way; Rave then falls back to
/// Gotenberg, which reads less tidy files too.
fn opendocument_type(data: &[u8]) -> Option<&[u8]> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?) as usize);
    let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?) as usize);
    if !data.starts_with(b"PK\x03\x04") || u16_at(8)? != 0 {
        return None;
    }
    let (size, name_len, extra_len) = (u32_at(18)?, u16_at(26)?, u16_at(28)?);
    if data.get(30..30 + name_len)? != b"mimetype" || size == 0 || size > 100 {
        return None;
    }
    let start = 30 + name_len + extra_len;
    data.get(start..start + size)
}

#[derive(Debug, PartialEq)]
enum ConvertFailure {
    Timeout,
    Unreadable(String),
    Internal(String),
}

/// A directory removed when dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn random_suffix() -> String {
    let mut b = [0u8; 8];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
        b = t.to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Run `cli convert document.<ext> document.pdf` in a fresh directory.
fn convert(config: &Config, cli: &Path, ext: &str, content: &[u8], n: u64) -> Result<Vec<u8>, ConvertFailure> {
    let dir = config.tmp.join(format!("rave-convert-{}-{n}-{}", std::process::id(), random_suffix()));
    std::fs::create_dir(&dir).map_err(|e| ConvertFailure::Internal(format!("temporary directory: {e}")))?;
    let dir = TempDir(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o700));
    }
    let input = format!("document.{ext}");
    std::fs::write(dir.0.join(&input), content).map_err(|e| ConvertFailure::Internal(format!("write: {e}")))?;
    let errors = std::fs::File::create(dir.0.join("stderr.txt")).map_err(|e| ConvertFailure::Internal(format!("stderr: {e}")))?;

    let mut cmd = Command::new(cli);
    cmd.args(["convert", &input, "document.pdf"])
        .current_dir(&dir.0)
        .env_clear()
        .env("HOME", &dir.0)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(errors);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so a timeout kills whatever it started.
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| ConvertFailure::Internal(format!("{}: {e}", cli.display())))?;
    let deadline = Instant::now() + config.timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", child.id())]).stderr(Stdio::null()).status();
                let _ = child.kill();
                let _ = child.wait();
                return Err(ConvertFailure::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(ConvertFailure::Internal(format!("wait: {e}"))),
        }
    };
    if !status.success() {
        let err = std::fs::read_to_string(dir.0.join("stderr.txt")).unwrap_or_default();
        let last: String = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(300).collect();
        return Err(ConvertFailure::Unreadable(format!("exit {}: {last}", status.code().unwrap_or(-1))));
    }
    let out = dir.0.join("document.pdf");
    let size = std::fs::metadata(&out).map(|m| m.len()).map_err(|_| ConvertFailure::Unreadable("no PDF written".into()))?;
    if size > MAX_PDF {
        return Err(ConvertFailure::Internal(format!("PDF of {size} bytes")));
    }
    let pdf = std::fs::read(&out).map_err(|e| ConvertFailure::Internal(format!("read: {e}")))?;
    if !pdf.starts_with(b"%PDF-") {
        return Err(ConvertFailure::Internal("not a PDF".into()));
    }
    Ok(pdf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDARY: &str = "rave-0123456789abcdef";

    fn form(filename: &str, content: &[u8]) -> Vec<u8> {
        let mut b = format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        b.extend_from_slice(content);
        b.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
        b
    }

    #[test]
    fn heads_and_boundaries() {
        let h = parse_head("POST /forms/libreoffice/convert?x=1 HTTP/1.1\r\nHost: office-convert\r\ncontent-length: 12\r\nContent-Type: multipart/form-data; boundary=\"abc\"").unwrap();
        assert_eq!((h.method.as_str(), h.path.as_str(), h.content_length), ("POST", "/forms/libreoffice/convert", Some(12)));
        assert_eq!(boundary_of(&h.content_type).as_deref(), Some("abc"));
        assert!(parse_head("POST / HTTP/1.1\r\nContent-Length: twelve").is_none());
        assert!(parse_head("GARBAGE").is_none());
        assert!(parse_head("POST / HTTP/1.1\r\nTransfer-Encoding: chunked").unwrap().chunked);
        assert_eq!(boundary_of("multipart/form-data; boundary=rave-1"), Some("rave-1".into()));
        assert_eq!(boundary_of("application/json"), None);
        assert_eq!(boundary_of("multipart/form-data"), None);
    }

    #[test]
    fn the_file_part_is_found_with_its_name() {
        let content = b"PK\x03\x04 with \r\n--rave-not-the-boundary inside";
        let body = form("document.docx", content);
        let parts = parse_multipart(&body, BOUNDARY);
        assert_eq!(parts.len(), 1);
        assert_eq!((parts[0].name.as_str(), parts[0].filename.as_deref()), ("files", Some("document.docx")));
        assert_eq!(&body[parts[0].start..parts[0].end], content);
        // Two fields, one of them text.
        let mut two = format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhello").into_bytes();
        two.extend_from_slice(b"\r\n");
        two.extend_from_slice(&form("Slides.PPTX", b"PK\x03\x04"));
        let parts = parse_multipart(&two, BOUNDARY);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].filename, None);
        assert_eq!(&two[parts[0].start..parts[0].end], b"hello");
        assert_eq!(parts[1].filename.as_deref().and_then(extension).as_deref(), Some("pptx"));
        // Cut short: nothing after the cut.
        assert!(parse_multipart(&body[..body.len() - 30], BOUNDARY).is_empty());
        assert!(parse_multipart(b"no form here", BOUNDARY).is_empty());
    }

    #[test]
    fn only_word_and_powerpoint_that_start_like_their_format() {
        let ole = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0];
        assert!(looks_like("docx", b"PK\x03\x04") && looks_like("pptx", b"PK\x03\x04"));
        assert!(looks_like("doc", &ole) && looks_like("ppt", &ole) && looks_like("doc", b"{\\rtf1"));
        assert!(!looks_like("docx", b"<html>") && !looks_like("ppt", b"{\\rtf1") && !looks_like("xlsx", b"PK\x03\x04"));
        let c = Config::from_env();
        assert!(c.cli_for("docx").is_some() && c.cli_for("ppt").is_some());
        assert!(c.cli_for("xlsx").is_none() && c.cli_for("pdf").is_none());
        assert_eq!(c.cli_for("odt"), Some(c.wordcraft.as_path()));
        assert_eq!(c.cli_for("rtf"), Some(c.wordcraft.as_path()));
        assert!(c.cli_for("ods").is_none() && c.cli_for("odp").is_none());
        assert_eq!(extension("../x/Report.DOCX").as_deref(), Some("docx"));
        assert_eq!(extension(".docx"), None);
    }

    /// The start of a ZIP whose first entry is a stored `mimetype` holding
    /// `mime` (as LibreOffice writes OpenDocument files).
    fn odf(mime: &str) -> Vec<u8> {
        let mut b = b"PK\x03\x04\x14\x00\x00\x08\x00\x00".to_vec();
        b.extend_from_slice(&[0; 8]); // time, date, crc
        b.extend_from_slice(&(mime.len() as u32).to_le_bytes());
        b.extend_from_slice(&(mime.len() as u32).to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(b"mimetype");
        b.extend_from_slice(mime.as_bytes());
        b.extend_from_slice(b"PK\x03\x04 next entry");
        b
    }

    #[test]
    fn opendocument_text_and_rtf_are_sniffed() {
        assert!(looks_like("odt", &odf("application/vnd.oasis.opendocument.text")));
        // Another OpenDocument type, or a text template, named .odt.
        assert!(!looks_like("odt", &odf("application/vnd.oasis.opendocument.spreadsheet")));
        assert!(!looks_like("odt", &odf("application/vnd.oasis.opendocument.text-template")));
        // A ZIP without the mimetype entry first (a .docx renamed .odt).
        let mut other = odf("application/vnd.oasis.opendocument.text");
        other[30..38].copy_from_slice(b"word/doc");
        assert!(!looks_like("odt", &other));
        // The mimetype entry compressed.
        let mut deflated = odf("application/vnd.oasis.opendocument.text");
        deflated[8] = 8;
        assert!(!looks_like("odt", &deflated));
        // Not a ZIP at all, or cut short.
        assert!(!looks_like("odt", b"<html><body>not a document</body></html>"));
        assert!(!looks_like("odt", b"{\\rtf1 an rtf named odt"));
        assert!(!looks_like("odt", &odf("application/vnd.oasis.opendocument.text")[..40]));
        assert!(!looks_like("odt", b"PK\x03\x04"));
        assert!(!looks_like("odt", b""));
        // RTF starts {\rtf; nothing else named .rtf is sent.
        assert!(looks_like("rtf", b"{\\rtf1\\ansi"));
        assert!(!looks_like("rtf", b"<html>{\\rtf1"));
        assert!(!looks_like("rtf", b" {\\rtf1"));
        assert!(!looks_like("rtf", b"PK\x03\x04"));
        assert!(!looks_like("rtf", b""));
    }

    /// A real file passes: `RAVE_ODF_SAMPLES=<dir with doc.odt> cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn a_real_odt_is_sniffed() {
        let dir = std::env::var("RAVE_ODF_SAMPLES").expect("RAVE_ODF_SAMPLES");
        let data = std::fs::read(Path::new(&dir).join("doc.odt")).unwrap();
        assert!(looks_like("odt", &data));
    }

    /// A stand-in CLI: a shell script.
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn start(config: Config) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || serve(listener, Arc::new(config)));
        port
    }

    fn post(port: u16, body: &[u8]) -> (u16, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let head = format!(
            "POST /forms/libreoffice/convert HTTP/1.1\r\nHost: x\r\nContent-Type: multipart/form-data; boundary={BOUNDARY}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(body).unwrap();
        let mut reply = Vec::new();
        s.read_to_end(&mut reply).unwrap();
        let split = find(&reply, b"\r\n\r\n", 0).unwrap();
        let status = String::from_utf8_lossy(&reply[9..12]).parse().unwrap();
        (status, reply[split + 4..].to_vec())
    }

    fn config(dir: &Path) -> Config {
        let tmp = dir.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        Config {
            port: 0,
            max_bytes: 1024,
            timeout: Duration::from_secs(5),
            concurrency: 1,
            // Writes the PDF where it is told to, with what the environment held.
            wordcraft: script(dir, "wordcraft-cli", "[ \"$1\" = convert ] || exit 9\nprintf '%%PDF-1.7 from %s home=%s env=%s' \"$2\" \"$HOME\" \"$(env | grep -c SECRET)\" > \"$3\""),
            deckcraft: script(dir, "deckcraft-cli", "echo 'cannot read this deck' >&2\nexit 3"),
            tmp,
        }
    }

    #[test]
    fn converts_with_the_cli_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        // SAFETY: tests in this module do not read SECRET concurrently in a way that matters.
        unsafe { std::env::set_var("SECRET_FOR_TEST", "1") };
        let c = config(&dir);
        let tmp = c.tmp.clone();
        let port = start(c);

        let (status, body) = post(port, &form("document.docx", b"PK\x03\x04 doc"));
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with("%PDF-1.7 from document.docx home="), "{text}");
        assert!(text.contains(&format!("home={}", tmp.display())), "{text}");
        assert!(text.ends_with("env=0"), "the environment is not passed on: {text}");
        // OpenDocument text and RTF go to wordcraft-cli too.
        let (status, body) = post(port, &form("document.odt", &odf("application/vnd.oasis.opendocument.text")));
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert!(String::from_utf8_lossy(&body).starts_with("%PDF-1.7 from document.odt "));
        let (status, body) = post(port, &form("document.rtf", b"{\\rtf1\\ansi hello}"));
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert!(String::from_utf8_lossy(&body).starts_with("%PDF-1.7 from document.rtf "));
        // ... only when they start like their format.
        assert_eq!(post(port, &form("document.odt", b"<html>not a zip</html>")).0, 400);
        assert_eq!(post(port, &form("document.rtf", b"<html>{\\rtf1</html>")).0, 400);
        assert_eq!(post(port, &form("document.ods", &odf("application/vnd.oasis.opendocument.spreadsheet"))).0, 400);
        // The CLI failed: 422.
        let (status, _) = post(port, &form("document.pptx", b"PK\x03\x04 deck"));
        assert_eq!(status, 422);
        // Not a format it takes, not its magic, too large, not one file.
        assert_eq!(post(port, &form("document.xlsx", b"PK\x03\x04")).0, 400);
        assert_eq!(post(port, &form("document.docx", b"<html>")).0, 400);
        assert_eq!(post(port, &form("document.docx", &[b'P'; 2048])).0, 413);
        assert_eq!(post(port, b"--x--").0, 400);
        // Nothing is left behind.
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
        // Health.
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(b"GET /health HTTP/1.1\r\n\r\n").unwrap();
        let mut r = String::new();
        s.read_to_string(&mut r).unwrap();
        assert!(r.starts_with("HTTP/1.1 200 OK") && r.ends_with("ok\n"), "{r}");
    }

    #[test]
    fn a_slow_cli_is_killed_and_others_wait_their_turn() {
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        let mut c = config(&dir);
        c.timeout = Duration::from_millis(600);
        c.wordcraft = script(&dir, "slow-cli", "sleep 30");
        let tmp = c.tmp.clone();
        let port = start(c);
        let slow = std::thread::spawn(move || post(port, &form("document.doc", b"{\\rtf1 slow")));
        std::thread::sleep(Duration::from_millis(200));
        // The one slot is taken: 503 at once.
        let t = Instant::now();
        assert_eq!(post(port, &form("document.docx", b"PK\x03\x04")).0, 503);
        assert!(t.elapsed() < Duration::from_millis(300));
        let started = Instant::now();
        assert_eq!(slow.join().unwrap().0, 504);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
    }
}
