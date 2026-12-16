//! rave-office-convert: Word, OpenDocument text, RTF, PowerPoint, Excel and
//! OpenDocument spreadsheet files to PDF with ArtCraft's command-line tools
//! (`wordcraft-cli`, `deckcraft-cli`, `gridcraft-cli`), behind the same
//! route as Gotenberg's LibreOffice one, so Rave's office previews
//! (`OFFICE_CLI_URL`) call it the way they call Gotenberg:
//!
//! ```text
//! POST /forms/libreoffice/convert     multipart/form-data, one part "files"
//!                                     with filename "document.<ext>"
//!   200 application/pdf               the PDF
//!   400                               not a form, not one file, not starting like its format
//!   415                               a format it does not take (0.18's answered 400 "only ...")
//!   413                               larger than CONVERT_MAX_MB
//!   422                               the CLI could not read the file, or a
//!                                     spreadsheet prints to more than CONVERT_MAX_PAGES
//!   503 (Retry-After)                 CONVERT_CONCURRENCY conversions already running
//!   504                               the CLI took longer than CONVERT_TIMEOUT_SECS
//! GET  /health                        200 "ok"
//! ```
//!
//! The file is untrusted: it is written under a fresh directory in
//! CONVERT_TMP (a tmpfs in the stack) under a fixed name, only when its first
//! bytes match its format; the CLI runs with an empty environment, that
//! directory as its home and working directory, no stdin, a time limit (then
//! it and its process group are killed, as they are when the client hangs up
//! before the PDF is ready), and the directory goes when the request ends. Spreadsheets print every visible sheet with its own page
//! setup (print areas, scaling, orientation), as Excel's "print entire
//! workbook" does; their page count is asked for before the PDF is drawn, and
//! more than CONVERT_MAX_PAGES stops the CLI. The container has no network (see the stack's
//! compose.editors.yml). One request per connection; at most
//! [`MAX_CONNECTIONS`] connections are served at a time, the rest are closed.
//!
//! `rave-office-convert --healthcheck [port]` asks the running server's
//! `/health` (for the container's health check, as the image has no curl;
//! `--healthcheck 8080` asks the editors' nginx).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Connections served at the same time (each on its own thread).
const MAX_CONNECTIONS: usize = 32;
/// Largest request head (request line and headers).
const MAX_HEAD: usize = 16 * 1024;
/// Largest PDF handed back: what Rave takes (`MAX_PDF_BYTES` in
/// backend/src/office_preview.rs); a larger one would only be refused there.
const MAX_PDF: u64 = 50 * 1024 * 1024;
/// How much of the end of the CLI's error output is read for the log.
const STDERR_TAIL: u64 = 16 * 1024;
/// How long a read from the client may stall.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the whole body may take to arrive.
const BODY_DEADLINE: Duration = Duration::from_secs(60);
/// After an answer given before the body was read (503, 413): how much of
/// the rest is read and dropped, and for how long, so that the client sees
/// the answer rather than a reset.
const DRAIN_MAX: u64 = 1024 * 1024;
const DRAIN_TIME: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
struct Config {
    /// The address to listen on (`CONVERT_HOST`): all of them in the
    /// container, `127.0.0.1` where Rave runs beside it on one host.
    host: IpAddr,
    port: u16,
    max_bytes: u64,
    timeout: Duration,
    concurrency: usize,
    wordcraft: PathBuf,
    deckcraft: PathBuf,
    gridcraft: PathBuf,
    /// Most pages a spreadsheet may print to (GridCraft stops at 2000 itself).
    max_pages: u64,
    tmp: PathBuf,
    /// Worker threads a CLI may start (`CONVERT_CLI_THREADS`, as
    /// RAYON_NUM_THREADS): deckcraft-cli otherwise starts one per CPU of the
    /// host, which on a big host runs into the 128 processes and threads the
    /// stack, the AIO and the LXC unit allow.
    cli_threads: u64,
}

impl Config {
    fn from_env() -> Self {
        let num = |name: &str, default: u64| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(default);
        let path = |name: &str, default: &str| PathBuf::from(std::env::var(name).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string()));
        Config {
            host: listen_host(std::env::var("CONVERT_HOST").ok().as_deref()),
            port: num("CONVERT_PORT", 3000) as u16,
            max_bytes: num("CONVERT_MAX_MB", 30).max(1) * 1024 * 1024,
            timeout: Duration::from_secs(num("CONVERT_TIMEOUT_SECS", 60).max(1)),
            concurrency: num("CONVERT_CONCURRENCY", 2).max(1) as usize,
            wordcraft: path("WORDCRAFT_CLI", "/opt/artcraft/bin/wordcraft-cli"),
            deckcraft: path("DECKCRAFT_CLI", "/opt/artcraft/bin/deckcraft-cli"),
            gridcraft: path("GRIDCRAFT_CLI", "/opt/artcraft/bin/gridcraft-cli"),
            max_pages: num("CONVERT_MAX_PAGES", 1000).max(1),
            tmp: path("CONVERT_TMP", "/tmp"),
            cli_threads: num("CONVERT_CLI_THREADS", 2).clamp(1, 16),
        }
    }

    /// The CLI that converts `ext`, when it is one this server takes.
    fn cli_for(&self, ext: &str) -> Option<&Path> {
        match ext {
            "docx" | "doc" | "odt" | "rtf" => Some(&self.wordcraft),
            "pptx" | "ppt" => Some(&self.deckcraft),
            ext if is_spreadsheet(ext) => Some(&self.gridcraft),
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
        return match healthcheck(health_addr(config.host), port) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("unhealthy: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let listener = match TcpListener::bind((config.host, config.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {}:{}: {e}", config.host, config.port);
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "rave-office-convert on {}:{} (max {} MB, {} s, {} at a time)",
        config.host,
        config.port,
        config.max_bytes / 1024 / 1024,
        config.timeout.as_secs(),
        config.concurrency
    );
    serve(listener, Arc::new(config));
    ExitCode::SUCCESS
}

/// `CONVERT_HOST` as an address: unset or empty is all addresses
/// (`0.0.0.0`); anything that is not an IP address too, with a warning.
fn listen_host(value: Option<&str>) -> IpAddr {
    let all = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => all,
        Some(v) => v.trim_matches(['[', ']']).parse().unwrap_or_else(|_| {
            eprintln!("CONVERT_HOST={v} is not an IP address; listening on {all}");
            all
        }),
    }
}

/// Where the health check finds the server listening on `host`: loopback
/// when it listens on all addresses, else that address.
fn health_addr(host: IpAddr) -> IpAddr {
    match host {
        IpAddr::V4(a) if a.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(a) if a.is_unspecified() => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        a => a,
    }
}

fn healthcheck(host: IpAddr, port: u16) -> io::Result<()> {
    let mut s = TcpStream::connect_timeout(&(host, port).into(), Duration::from_secs(3))?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut reply = String::new();
    s.read_to_string(&mut reply)?;
    if reply.starts_with("HTTP/1.1 200") { Ok(()) } else { Err(io::Error::other(reply.lines().next().unwrap_or("no answer").to_string())) }
}

/// The spreadsheet formats `gridcraft-cli` converts: Excel workbooks and
/// templates (with or without macros, which GridCraft never runs) and
/// OpenDocument spreadsheets (their data only: GridCraft reads no styles or
/// page setup from them, so Rave asks Gotenberg first). Not `xls` (GridCraft's import drops the page
/// setup) or `csv` (no page setup to keep; Rave shows it as text).
fn is_spreadsheet(ext: &str) -> bool {
    matches!(ext, "xlsx" | "xlsm" | "xltx" | "xltm" | "ods")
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
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        499 => "Client Closed Request",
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
    let (reply, what) = route(&head, &mut reader, state, &|| hung_up(&stream));
    if head.path != "/health" {
        eprintln!("{} {} {} {} ms{}", head.method, head.path, reply.status, started.elapsed().as_millis(), what.map(|w| format!(" {w}")).unwrap_or_default());
    }
    drop(reader);
    write_reply(&stream, &reply)?;
    // The client may still be sending a body that was not read.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(DRAIN_TIME));
    let until = Instant::now() + DRAIN_TIME;
    let mut buf = [0u8; 16 * 1024];
    let mut drained = 0u64;
    while drained < DRAIN_MAX && Instant::now() < until {
        match (&stream).read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => drained += n as u64,
        }
    }
    Ok(())
}

/// Whether the client closed the connection (Rave gave up: its timeout, or
/// the browser went away). It sends nothing after the body, so a readable
/// socket with nothing to read is a hang-up.
fn hung_up(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut b = [0u8; 1];
    let gone = match stream.peek(&mut b) {
        Ok(0) => true,
        Ok(_) => false,
        Err(e) => !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted),
    };
    let _ = stream.set_nonblocking(false);
    gone
}

/// The reply, and what was converted (for the log: format and size, never content or names).
/// `gone` tells whether the client hung up meanwhile.
fn route(head: &Head, body: &mut BufReader<&TcpStream>, state: &State, gone: &dyn Fn() -> bool) -> (Reply, Option<String>) {
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/health") => (Reply::text(200, "ok"), None),
        (_, "/health") => (Reply::text(405, "GET only"), None),
        ("POST", "/forms/libreoffice/convert") => convert_request(head, body, state, gone),
        (_, "/forms/libreoffice/convert") => (Reply::text(405, "POST only"), None),
        _ => (Reply::text(404, "not found"), None),
    }
}

/// A conversion slot, given back when dropped.
struct Slot<'a>(&'a AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Read exactly `len` bytes of body within [`BODY_DEADLINE`] (each read
/// within [`READ_TIMEOUT`] too).
fn read_body(body: &mut BufReader<&TcpStream>, len: u64) -> Option<Vec<u8>> {
    let deadline = Instant::now() + BODY_DEADLINE;
    let mut data = Vec::with_capacity(len as usize);
    let mut buf = vec![0u8; 64 * 1024];
    while (data.len() as u64) < len {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || body.get_ref().set_read_timeout(Some(left.min(READ_TIMEOUT))).is_err() {
            return None;
        }
        let want = buf.len().min((len - data.len() as u64) as usize);
        match body.read(&mut buf[..want]) {
            Ok(0) => return None,
            Ok(n) => data.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(data)
}

fn convert_request(head: &Head, body: &mut BufReader<&TcpStream>, state: &State, gone: &dyn Fn() -> bool) -> (Reply, Option<String>) {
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
    // A conversion slot, or 503 at once (Rave then asks Gotenberg), before
    // the body is read: at most CONVERT_CONCURRENCY bodies in memory.
    if state.converting.fetch_add(1, Ordering::SeqCst) >= config.concurrency {
        state.converting.fetch_sub(1, Ordering::SeqCst);
        let mut r = Reply::text(503, "busy");
        r.headers.push(("Retry-After", "5".into()));
        return (r, None);
    }
    let _slot = Slot(&state.converting);
    let Some(data) = read_body(body, len) else {
        return (Reply::text(400, "the body ended early or took too long"), None);
    };
    let parts = parse_multipart(&data, &boundary);
    let files: Vec<&Part> = parts.iter().filter(|p| p.filename.is_some()).collect();
    let [file] = files.as_slice() else {
        return (Reply::text(400, "send one file"), None);
    };
    let content = &data[file.start..file.end];
    let ext = file.filename.as_deref().and_then(extension).unwrap_or_default();
    let what = Some(format!("{ext} {} bytes", content.len()));
    let Some(cli) = config.cli_for(&ext) else {
        return (Reply::text(415, "only doc, docx, odt, rtf, ppt, pptx, xlsx, xlsm, xltx, xltm and ods"), what);
    };
    if content.len() as u64 > config.max_bytes {
        return (Reply::text(413, "too large"), what);
    }
    if !looks_like(&ext, content) {
        return (Reply::text(400, "the file does not start like its format"), what);
    }
    let n = state.counter.fetch_add(1, Ordering::SeqCst);
    let result = convert(config, cli, &ext, content, n, gone);
    let reply = match result {
        Ok(pdf) => Reply { status: 200, headers: vec![("Content-Type", "application/pdf".into())], body: pdf },
        Err(ConvertFailure::Timeout) => Reply::text(504, "the conversion took too long"),
        // Only for the log: nobody reads it.
        Err(ConvertFailure::ClientGone) => Reply::text(499, "the client hung up"),
        Err(ConvertFailure::TooManyPages(n)) => {
            eprintln!("  {ext}: {n} pages, more than {}", config.max_pages);
            Reply::text(422, "the file prints to too many pages")
        }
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
/// `{\rtf` (some mail programs name RTF `.doc`), and OpenDocument files are
/// ZIPs whose first entry is the stored `mimetype` naming them. An Excel
/// workbook is a ZIP with its parts under `xl/` (a Word or PowerPoint file
/// renamed `.xlsx` is not sent).
fn looks_like(ext: &str, data: &[u8]) -> bool {
    const ZIP: &[u8] = b"PK\x03\x04";
    const OLE: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    const RTF: &[u8] = b"{\\rtf";
    match ext {
        "docx" | "pptx" => data.starts_with(ZIP),
        "odt" => opendocument_type(data) == Some(b"application/vnd.oasis.opendocument.text".as_slice()),
        "ods" => opendocument_type(data) == Some(b"application/vnd.oasis.opendocument.spreadsheet".as_slice()),
        "xlsx" | "xlsm" | "xltx" | "xltm" => data.starts_with(ZIP) && zip_names(data).is_some_and(|names| names.iter().any(|n| n.starts_with(b"xl/"))),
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

/// The entry names in a ZIP's central directory (which a reader such as
/// GridCraft's goes by), at most [`MAX_ZIP_NAMES`]; `None` when there is no
/// well-formed one.
fn zip_names(data: &[u8]) -> Option<Vec<&[u8]>> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?) as usize);
    let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?) as usize);
    // The end record: 22 bytes, then a comment of at most 64 KiB.
    let from = data.len().saturating_sub(22 + 0xFFFF);
    let eocd = (from..=data.len().checked_sub(22)?).rev().find(|&i| data[i..].starts_with(b"PK\x05\x06"))?;
    let (count, mut pos) = (u16_at(eocd + 10)?, u32_at(eocd + 16)?);
    let mut names = Vec::new();
    for _ in 0..count.min(MAX_ZIP_NAMES) {
        if !data.get(pos..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (name_len, extra_len, comment_len) = (u16_at(pos + 28)?, u16_at(pos + 30)?, u16_at(pos + 32)?);
        names.push(data.get(pos + 46..pos + 46 + name_len)?);
        pos += 46 + name_len + extra_len + comment_len;
    }
    Some(names)
}

/// Central directory entries [`zip_names`] reads at most.
const MAX_ZIP_NAMES: usize = 10_000;

#[derive(Debug, PartialEq)]
enum ConvertFailure {
    Timeout,
    /// The client hung up before the PDF was ready.
    ClientGone,
    TooManyPages(u64),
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

/// The CLI's arguments for `input`: `convert document.<ext> document.pdf`, or
/// for a spreadsheet a `gridcraft-cli run` that opens it read-only (a
/// workbook with a password to modify opens too), prints its page count
/// (the guard in [`convert`] reads it) and exports every sheet.
fn cli_args(ext: &str, input: &str) -> Vec<String> {
    if !is_spreadsheet(ext) {
        return vec!["convert".into(), input.into(), "document.pdf".into()];
    }
    vec![
        "run".into(),
        "--cmd".into(),
        format!(r#"file.open={{"path":"{input}","readOnly":true}}"#),
        "--cmd".into(),
        r#"file.printPreview={"sheets":"all","page":1}"#.into(),
        "--cmd".into(),
        r#"file.exportPdf={"path":"document.pdf","sheets":"all"}"#.into(),
    ]
}

/// The page count in a line `gridcraft-cli run` prints for
/// `file.printPreview`: `{"command":"file.printPreview","result":{"page":{..},"pages":N}}`.
fn preview_pages(line: &str) -> Option<u64> {
    if !line.starts_with(r#"{"command":"file.printPreview""#) {
        return None;
    }
    let rest = &line[line.rfind(r#""pages":"#)? + 8..];
    rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
}

#[cfg(unix)]
unsafe extern "C" {
    /// libc's kill(2): the images have no `kill` program, and none is needed.
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn prctl(option: i32, ...) -> i32;
    fn getppid() -> i32;
}

const SIGKILL: i32 = 9;
#[cfg(target_os = "linux")]
const PR_SET_PDEATHSIG: i32 = 1;
#[cfg(target_os = "linux")]
const ESRCH: i32 = 3;

/// Kill the CLI and whatever it started (its own process group, whose id is
/// the CLI's pid), then reap the CLI.
fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pgid) = i32::try_from(child.id())
        && pgid > 1
    {
        // SAFETY: kill(2) with a negative pid signals that process group;
        // it touches no memory of ours.
        unsafe { kill(-pgid, SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The CLI in `dir`: an empty environment but for HOME (`dir`), PATH, LANG
/// and RAYON_NUM_THREADS ([`Config::cli_threads`]), no stdin, a process group of its own (so a kill takes whatever it
/// started), and on Linux killed when the converter dies
/// (`PR_SET_PDEATHSIG`: a crashed converter, restarted by the AIO's
/// supervisor, leaves no CLI running without a deadline). The signal comes
/// when the thread that started it ends; that thread always waits for the
/// CLI or kills it first.
fn cli_command(cli: &Path, dir: &Path, threads: u64) -> Command {
    let mut cmd = Command::new(cli);
    cmd.current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("RAYON_NUM_THREADS", threads.to_string())
        .stdin(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as i32;
        // SAFETY: between fork and exec only prctl(2) and getppid(2), which
        // are async-signal-safe, and errors that do not allocate.
        unsafe {
            cmd.pre_exec(move || {
                if prctl(PR_SET_PDEATHSIG, SIGKILL as std::ffi::c_ulong) != 0 {
                    return Err(io::Error::last_os_error());
                }
                // The converter died before the line above: no signal will come.
                if getppid() != parent {
                    return Err(io::Error::from_raw_os_error(ESRCH));
                }
                Ok(())
            });
        }
    }
    cmd
}

/// The last `max` bytes of a file, as text (the CLI's error output can be
/// as large as the file size limit lets it).
fn read_tail(path: &Path, max: u64) -> String {
    use std::io::{Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if f.seek(SeekFrom::Start(len.saturating_sub(max))).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.take(max).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// Run the CLI ([`cli_args`]) in a fresh directory; stop it when `gone`
/// says the client hung up.
fn convert(config: &Config, cli: &Path, ext: &str, content: &[u8], n: u64, gone: &dyn Fn() -> bool) -> Result<Vec<u8>, ConvertFailure> {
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

    let spreadsheet = is_spreadsheet(ext);
    let mut cmd = cli_command(cli, &dir.0, config.cli_threads);
    cmd.args(cli_args(ext, &input))
        .stdout(if spreadsheet { Stdio::piped() } else { Stdio::null() })
        .stderr(errors);
    let mut child = cmd.spawn().map_err(|e| ConvertFailure::Internal(format!("{}: {e}", cli.display())))?;
    // A spreadsheet's page count, read from the CLI's output while it draws.
    let pages = child.stdout.take().map(|out| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out.take(1024 * 1024)).lines().map_while(Result::ok) {
                if let Some(n) = preview_pages(&line) {
                    let _ = tx.send(n);
                }
            }
        });
        rx
    });
    let deadline = Instant::now() + config.timeout;
    let mut page_count = None;
    let status = loop {
        if let Some(n) = pages.as_ref().and_then(|rx| rx.try_recv().ok()) {
            page_count = Some(n);
            if n > config.max_pages {
                kill_group(&mut child);
                return Err(ConvertFailure::TooManyPages(n));
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                kill_group(&mut child);
                return Err(ConvertFailure::Timeout);
            }
            Ok(None) if gone() => {
                kill_group(&mut child);
                return Err(ConvertFailure::ClientGone);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(ConvertFailure::Internal(format!("wait: {e}"))),
        }
    };
    if spreadsheet && status.success() {
        // The count may come in only now (the CLI was quicker than a poll).
        let n = page_count.or_else(|| pages.as_ref().and_then(|rx| rx.recv_timeout(Duration::from_secs(1)).ok()));
        match n {
            Some(n) if n > config.max_pages => return Err(ConvertFailure::TooManyPages(n)),
            Some(_) => {}
            None => return Err(ConvertFailure::Internal("no page count from gridcraft-cli".into())),
        }
    }
    if !status.success() {
        let err = read_tail(&dir.0.join("stderr.txt"), STDERR_TAIL);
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
    fn the_listen_address_comes_from_convert_host() {
        let all: IpAddr = "0.0.0.0".parse().unwrap();
        assert_eq!(listen_host(None), all);
        assert_eq!(listen_host(Some(" ")), all);
        assert_eq!(listen_host(Some("127.0.0.1")), "127.0.0.1".parse::<IpAddr>().unwrap());
        assert_eq!(listen_host(Some("[::1]")), "::1".parse::<IpAddr>().unwrap());
        assert_eq!(listen_host(Some("localhost")), all);
        assert_eq!(health_addr(all), "127.0.0.1".parse::<IpAddr>().unwrap());
        assert_eq!(health_addr("::".parse().unwrap()), "::1".parse::<IpAddr>().unwrap());
        assert_eq!(health_addr("10.0.0.5".parse().unwrap()), "10.0.0.5".parse::<IpAddr>().unwrap());
        // The server listens there, and the health check finds it.
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        let port = start(config(&dir));
        healthcheck(health_addr(listen_host(Some("127.0.0.1"))), port).unwrap();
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
        assert!(c.cli_for("pdf").is_none() && c.cli_for("csv").is_none());
        assert_eq!(c.cli_for("odt"), Some(c.wordcraft.as_path()));
        assert_eq!(c.cli_for("rtf"), Some(c.wordcraft.as_path()));
        for ext in ["xlsx", "xlsm", "xltx", "xltm", "ods"] {
            assert_eq!(c.cli_for(ext), Some(c.gridcraft.as_path()), "{ext}");
        }
        // xls loses its page setup in GridCraft, odp DeckCraft cannot read: Gotenberg's.
        assert!(c.cli_for("xls").is_none() && c.cli_for("odp").is_none());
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

    /// A minimal ZIP holding empty stored entries with these names (local
    /// headers, central directory, end record).
    fn zip(names: &[&str]) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for name in names {
            let offset = out.len() as u32;
            out.extend_from_slice(b"PK\x03\x04\x14\x00\x00\x00\x00\x00");
            out.extend_from_slice(&[0; 16]); // time, date, crc, sizes
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            central.extend_from_slice(b"PK\x01\x02\x14\x00\x14\x00\x00\x00\x00\x00");
            central.extend_from_slice(&[0; 16]);
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]); // extra, comment, disk, attributes
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06\x00\x00\x00\x00");
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn workbook() -> Vec<u8> {
        zip(&["[Content_Types].xml", "_rels/.rels", "xl/workbook.xml", "xl/worksheets/sheet1.xml"])
    }

    #[test]
    fn spreadsheets_are_sniffed() {
        for ext in ["xlsx", "xlsm", "xltx", "xltm"] {
            assert!(looks_like(ext, &workbook()), "{ext}");
            // A Word or PowerPoint file named .xlsx, a bare ZIP header, not a ZIP.
            assert!(!looks_like(ext, &zip(&["[Content_Types].xml", "word/document.xml"])), "{ext}");
            assert!(!looks_like(ext, &zip(&["[Content_Types].xml", "ppt/presentation.xml"])), "{ext}");
            assert!(!looks_like(ext, b"PK\x03\x04"), "{ext}");
            assert!(!looks_like(ext, b"<html>xl/workbook.xml</html>"), "{ext}");
        }
        // Cut short: the central directory is gone.
        let wb = workbook();
        assert!(!looks_like("xlsx", &wb[..wb.len() - 30]));
        // A comment after the end record is allowed.
        let mut commented = wb.clone();
        let n = commented.len();
        commented[n - 2..].copy_from_slice(&5u16.to_le_bytes());
        commented.extend_from_slice(b"hello");
        assert!(looks_like("xlsx", &commented));
        // The end record pointing past the data.
        let mut broken = wb.clone();
        let n = broken.len();
        broken[n - 6..n - 2].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(!looks_like("xlsx", &broken));
        assert!(looks_like("ods", &odf("application/vnd.oasis.opendocument.spreadsheet")));
        assert!(!looks_like("ods", &odf("application/vnd.oasis.opendocument.text")));
        assert!(!looks_like("ods", &odf("application/vnd.oasis.opendocument.spreadsheet-template")));
        assert!(!looks_like("ods", &workbook()));
        assert!(!looks_like("xls", &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]));
    }

    #[test]
    fn only_the_end_of_the_error_output_is_read() {
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        let p = dir.join("stderr.txt");
        std::fs::write(&p, format!("{}\nthe last line\n", "x".repeat(100_000))).unwrap();
        let tail = read_tail(&p, 64);
        assert_eq!(tail.len(), 64);
        assert!(tail.ends_with("the last line\n"));
        assert_eq!(read_tail(&dir.join("missing"), 64), "");
        std::fs::write(&p, "short").unwrap();
        assert_eq!(read_tail(&p, 64), "short");
        // Rave takes PDFs up to 50 MB: the converter hands back no larger.
        assert_eq!(MAX_PDF, 50 * 1024 * 1024);
    }

    #[test]
    fn spreadsheets_print_every_sheet_from_a_read_only_open() {
        assert_eq!(cli_args("docx", "document.docx"), ["convert", "document.docx", "document.pdf"]);
        let args = cli_args("xlsm", "document.xlsm");
        assert_eq!(args[0], "run");
        assert_eq!(args[2], r#"file.open={"path":"document.xlsm","readOnly":true}"#);
        assert!(args.iter().any(|a| a == r#"file.exportPdf={"path":"document.pdf","sheets":"all"}"#), "{args:?}");
        // The page count comes before the PDF is drawn.
        let preview = args.iter().position(|a| a.starts_with("file.printPreview=")).unwrap();
        let export = args.iter().position(|a| a.starts_with("file.exportPdf=")).unwrap();
        assert!(preview < export);
        assert_eq!(preview_pages(r#"{"command":"file.printPreview","result":{"page":{"page":1,"sheet":"\"pages\":9"},"pages":42}}"#), Some(42));
        assert_eq!(preview_pages(r#"{"command":"file.printPreview","result":{"pages":7,"page":{"page":1}}}"#), Some(7));
        assert_eq!(preview_pages(r#"{"command":"file.exportPdf","result":{"pages":3}}"#), None);
        assert_eq!(preview_pages("wrote document.pdf"), None);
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
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            max_bytes: 1024,
            timeout: Duration::from_secs(5),
            concurrency: 1,
            // Writes the PDF where it is told to, with what the environment held.
            wordcraft: script(dir, "wordcraft-cli", "[ \"$1\" = convert ] || exit 9\nprintf '%%PDF-1.7 from %s home=%s threads=%s env=%s' \"$2\" \"$HOME\" \"$RAYON_NUM_THREADS\" \"$(env | grep -c SECRET)\" > \"$3\""),
            deckcraft: script(dir, "deckcraft-cli", "echo 'cannot read this deck' >&2\nexit 3"),
            // Prints the page count its input names (an entry xl/pages-<n>, else 2), then
            // writes the PDF; a long one draws slowly.
            gridcraft: script(
                dir,
                "gridcraft-cli",
                concat!(
                    "[ \"$1\" = run ] || exit 9\n",
                    "n=$(grep -ao 'xl/pages-[0-9]*' document.* | head -n 1 | cut -d- -f2); n=${n:-2}\n",
                    "printf '{\"command\":\"file.printPreview\",\"result\":{\"page\":{\"page\":1},\"pages\":%s}}\\n' \"$n\"\n",
                    "[ \"$n\" -lt 100 ] || sleep 3\n",
                    "printf '%%PDF-1.7 sheets %s' \"$*\" > document.pdf"
                ),
            ),
            max_pages: 50,
            tmp,
            cli_threads: 2,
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
        assert!(text.contains(" threads=2 "), "the CLI's threads are capped: {text}");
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
        assert_eq!(post(port, &form("document.ods", &odf("application/vnd.oasis.opendocument.text"))).0, 400);
        // The CLI failed: 422.
        let (status, _) = post(port, &form("document.pptx", b"PK\x03\x04 deck"));
        assert_eq!(status, 422);
        // Not a format it takes, not its magic, too large, not one file.
        assert_eq!(post(port, &form("document.xlsx", b"PK\x03\x04")).0, 400);
        // A format it does not take: 415, so Rave knows it is not the file's fault.
        assert_eq!(post(port, &form("document.xls", &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])).0, 415);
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
    fn spreadsheets_go_to_gridcraft_with_a_page_limit() {
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        let mut c = config(&dir);
        c.max_bytes = 64 * 1024;
        let tmp = c.tmp.clone();
        let port = start(c);
        for (name, data) in [("Budget.xlsx", workbook()), ("m.XLSM", workbook()), ("t.xltx", workbook()), ("s.ods", odf("application/vnd.oasis.opendocument.spreadsheet"))] {
            let (status, body) = post(port, &form(name, &data));
            assert_eq!(status, 200, "{name}: {}", String::from_utf8_lossy(&body));
            let text = String::from_utf8_lossy(&body);
            assert!(text.starts_with("%PDF-1.7 sheets run --cmd file.open="), "{text}");
            assert!(text.contains(r#""sheets":"all""#), "{text}");
        }
        // Within the limit (50 here).
        let fifty = zip(&["[Content_Types].xml", "xl/workbook.xml", "xl/pages-50"]);
        assert_eq!(post(port, &form("document.xlsx", &fifty)).0, 200);
        // Over it: 422, quickly (the CLI is stopped before it draws).
        let t = Instant::now();
        let many = zip(&["[Content_Types].xml", "xl/workbook.xml", "xl/pages-51"]);
        assert_eq!(post(port, &form("document.xlsx", &many)).0, 422);
        let slow = zip(&["[Content_Types].xml", "xl/workbook.xml", "xl/pages-2000"]);
        assert_eq!(post(port, &form("document.xlsx", &slow)).0, 422);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        // A renamed document is not sent.
        assert_eq!(post(port, &form("document.xlsx", &zip(&["[Content_Types].xml", "word/document.xml"]))).0, 400);
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
    }

    /// Whether process `pid` is gone (or a zombie nobody reaped: the test
    /// may run as PID 1's child in a container without an init).
    fn dead(pid: &str) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => true,
            Ok(stat) => stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('Z')),
        }
    }

    fn wait_dead(pid: &str, within: Duration) -> bool {
        let t = Instant::now();
        while t.elapsed() < within {
            if dead(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        dead(pid)
    }

    /// A CLI that starts a grandchild (its pid in `<dir>/grandchild`) and
    /// waits; its own pid in `<dir>/cli`.
    fn forking_cli(dir: &Path) -> PathBuf {
        let d = dir.display();
        script(dir, "forking-cli", &format!("echo $$ > {d}/cli\nsleep 30 &\necho $! > {d}/grandchild\nwait"))
    }

    fn read_pid(dir: &Path, name: &str) -> String {
        let t = Instant::now();
        loop {
            if let Ok(p) = std::fs::read_to_string(dir.join(name))
                && !p.trim().is_empty()
            {
                return p.trim().to_string();
            }
            assert!(t.elapsed() < Duration::from_secs(5), "no {name} pid");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_cli_dies_with_the_converter() {
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        let cli = script(&dir, "long-cli", "exec sleep 30");
        // The thread that started it ends without waiting (as when the
        // converter crashes): the CLI gets SIGKILL.
        let d = dir.clone();
        let pid = std::thread::spawn(move || cli_command(&cli, &d, 2).spawn().unwrap().id()).join().unwrap();
        assert!(wait_dead(&pid.to_string(), Duration::from_secs(2)), "the CLI outlived its parent");
    }

    #[test]
    fn a_timeout_kills_what_the_cli_started_too() {
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        let mut c = config(&dir);
        c.timeout = Duration::from_millis(800);
        c.wordcraft = forking_cli(&dir);
        let port = start(c);
        assert_eq!(post(port, &form("document.docx", b"PK\x03\x04")).0, 504);
        assert!(wait_dead(&read_pid(&dir, "cli"), Duration::from_secs(2)));
        assert!(wait_dead(&read_pid(&dir, "grandchild"), Duration::from_secs(2)), "the process group was not killed");
    }

    #[test]
    fn a_client_that_hangs_up_stops_its_conversion_and_frees_the_slot() {
        let dir = std::env::temp_dir().join(format!("rave-convert-test-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempDir(dir.clone());
        let mut c = config(&dir);
        c.timeout = Duration::from_secs(30);
        c.wordcraft = forking_cli(&dir);
        c.deckcraft = script(&dir, "quick-cli", "printf '%%PDF-1.7 quick' > \"$3\"");
        let tmp = c.tmp.clone();
        let port = start(c);
        // Rave sends the file, then gives up (its own timeout) and closes.
        let body = form("document.docx", b"PK\x03\x04 slow");
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let head = format!(
            "POST /forms/libreoffice/convert HTTP/1.1\r\nHost: x\r\nContent-Type: multipart/form-data; boundary={BOUNDARY}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(&body).unwrap();
        let cli = read_pid(&dir, "cli");
        let grandchild = read_pid(&dir, "grandchild");
        // Its one slot is taken meanwhile.
        assert_eq!(post(port, &form("document.pptx", b"PK\x03\x04")).0, 503);
        let hung_up = Instant::now();
        drop(s);
        assert!(wait_dead(&cli, Duration::from_secs(2)) && wait_dead(&grandchild, Duration::from_secs(2)));
        assert!(hung_up.elapsed() < Duration::from_secs(2), "{:?}", hung_up.elapsed());
        // The slot is free again at once, not after CONVERT_TIMEOUT_SECS.
        let t = Instant::now();
        loop {
            let (status, body) = post(port, &form("document.pptx", b"PK\x03\x04"));
            if status == 200 {
                assert_eq!(body, b"%PDF-1.7 quick");
                break;
            }
            assert_eq!(status, 503);
            assert!(t.elapsed() < Duration::from_secs(2), "the slot stayed taken");
            std::thread::sleep(Duration::from_millis(50));
        }
        let t = Instant::now();
        while std::fs::read_dir(&tmp).unwrap().count() > 0 {
            assert!(t.elapsed() < Duration::from_secs(2), "temporary files left behind");
            std::thread::sleep(Duration::from_millis(20));
        }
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
        // ... before the body is read: a client that sends only the head
        // (its body would be buffered for nothing) gets it too.
        let t = Instant::now();
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("POST /forms/libreoffice/convert HTTP/1.1\r\nContent-Type: multipart/form-data; boundary={BOUNDARY}\r\nContent-Length: 900\r\n\r\n").as_bytes()).unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 503 "), "{reply}");
        assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
        let started = Instant::now();
        assert_eq!(slow.join().unwrap().0, 504);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
    }
}
