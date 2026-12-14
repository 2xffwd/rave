//! The other account's IMAP server: what fetching and cleanup need from it,
//! behind a trait so tests can use an in-memory server (`fake.rs`).
//!
//! The real connection resolves the host once, refuses ports and (unless
//! allowed) addresses the server admin did not allow, and checks the TLS
//! certificate strictly against the system's trusted roots (no "accept
//! invalid certificates"). STARTTLS is supported; plain IMAP only when the
//! admin set `FETCH_ALLOW_PLAIN_IMAP` (for test servers).

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset};
use futures::StreamExt;
use tokio::sync::Notify;

use super::FetchError;
use crate::error::ConnectError;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::guard::{Budget, Guarded};
use crate::imap::connection::ImapStream;

/// The connection to another account's server: every byte it sends goes
/// through the guard first (see `guard`).
type Stream = Guarded<ImapStream>;

/// How the connection is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// TLS from the first byte (port 993).
    Tls,
    /// Plain connection upgraded with STARTTLS (port 143).
    StartTls,
    /// No encryption: only with `FETCH_ALLOW_PLAIN_IMAP`, for test servers.
    Plain,
}

impl Security {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "tls" => Some(Security::Tls),
            "starttls" => Some(Security::StartTls),
            "plain" => Some(Security::Plain),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Security::Tls => "tls",
            Security::StartTls => "starttls",
            Security::Plain => "plain",
        }
    }
}

/// How to reach and log in to the other account.
#[derive(Clone)]
pub struct RemoteLogin {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
    /// The password, or the OAuth access token when `xoauth2` is set.
    pub password: String,
    /// Log in with SASL XOAUTH2 (Google, Microsoft) instead of LOGIN.
    pub xoauth2: bool,
}

/// SASL XOAUTH2: `user=<user>^Aauth=Bearer <token>^A^A`.
struct XOAuth2 {
    user: String,
    token: String,
}

impl async_imap::Authenticator for XOAuth2 {
    type Response = String;
    fn process(&mut self, _challenge: &[u8]) -> Self::Response {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

impl std::fmt::Debug for RemoteLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteLogin")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// A folder on the other server.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteFolder {
    pub name: String,
    /// LIST attributes, e.g. `\All`, `\Trash`, `\Junk`, `\Noselect`.
    pub attributes: Vec<String>,
    /// The hierarchy delimiter (`/`, `.`), when the server has one.
    pub delimiter: Option<String>,
}

impl RemoteFolder {
    pub fn has(&self, attr: &str) -> bool {
        self.attributes.iter().any(|a| a.eq_ignore_ascii_case(attr))
    }
}

/// What SELECT says about a folder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Selected {
    pub uid_validity: u32,
    pub uid_next: u32,
    pub exists: u32,
}

/// What fetching needs to know about a message before downloading it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteMeta {
    pub uid: u32,
    pub size: u32,
    pub internal_date: Option<DateTime<FixedOffset>>,
    pub flags: Vec<String>,
    /// With angle brackets, as Rave's cache keeps it.
    pub message_id: Option<String>,
    pub date: String,
    pub from: String,
    pub subject: String,
}

/// What the Gmail import needs to know about a message (X-GM-EXT-1).
#[derive(Debug, Clone, PartialEq)]
pub struct GmailMeta {
    pub meta: RemoteMeta,
    /// X-GM-MSGID: stable across labels, folders and renames.
    pub msgid: Option<u64>,
    /// X-GM-THRID: the conversation.
    pub thrid: Option<u64>,
    /// X-GM-LABELS as sent (system labels as `\Inbox`, user labels in
    /// modified UTF-7); `None` when they were not asked for.
    pub labels: Option<Vec<String>>,
}

/// Opens connections to other accounts.
#[async_trait]
pub trait RemoteConnector: Send + Sync {
    async fn connect(&self, login: &RemoteLogin) -> Result<Box<dyn RemoteSession>, FetchError>;
}

/// A logged-in connection to the other account.
#[async_trait]
pub trait RemoteSession: Send {
    async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>, FetchError>;
    /// Open a folder read-write.
    async fn select(&mut self, folder: &str) -> Result<Selected, FetchError>;
    /// UIDs above `last_uid` in the selected folder, ascending.
    async fn uids_after(&mut self, last_uid: u32) -> Result<Vec<u32>, FetchError>;
    /// UIDs of messages that arrived on or after this day (`SEARCH SINCE`), ascending.
    async fn uids_since(&mut self, day: chrono::NaiveDate) -> Result<Vec<u32>, FetchError>;
    /// UIDs of messages that arrived before this day (`SEARCH BEFORE`), ascending.
    async fn uids_before(&mut self, day: chrono::NaiveDate) -> Result<Vec<u32>, FetchError>;
    /// The `n` highest UIDs in the selected folder, ascending.
    async fn uids_latest(&mut self, n: usize) -> Result<Vec<u32>, FetchError> {
        let mut uids = self.uids_after(0).await?;
        Ok(uids.split_off(uids.len().saturating_sub(n)))
    }
    async fn fetch_meta(&mut self, uids: &[u32]) -> Result<Vec<RemoteMeta>, FetchError>;
    /// UIDs in the selected folder with this Message-ID (with `<>`), ascending.
    async fn search_message_id(&mut self, message_id: &str) -> Result<Vec<u32>, FetchError>;
    /// The whole message, without setting `\Seen`; `None` when it is longer
    /// than `max` bytes (only `max + 1` bytes are asked for).
    async fn fetch_raw(&mut self, uid: u32, max: u32) -> Result<Option<Vec<u8>>, FetchError>;
    /// Move messages of the selected folder to `folder`, touching no other
    /// message (see [`MoveSupport`]): UID MOVE, else COPY + `\Deleted` +
    /// UID EXPUNGE (UIDPLUS). A server with neither gets nothing moved
    /// ([`codes::MOVE_UNSUPPORTED`](super::codes::MOVE_UNSUPPORTED)): a plain
    /// EXPUNGE would also remove every other message someone marked
    /// `\Deleted` in the folder (Thunderbird and Outlook leave such).
    ///
    /// COPY + STORE + UID EXPUNGE is not atomic: cut off after the COPY, the
    /// original stays and a retry copies it again (a duplicate in the trash);
    /// cut off after the STORE, the original stays marked `\Deleted` (its
    /// copy is in the trash) until the retry expunges it by UID.
    async fn move_to(&mut self, uids: &[u32], folder: &str) -> Result<(), FetchError> {
        if uids.is_empty() {
            return Ok(());
        }
        match move_support(&self.capabilities().await?) {
            MoveSupport::Move => self.uid_move(uids, folder).await,
            MoveSupport::CopyAndUidExpunge => {
                self.uid_copy(uids, folder).await?;
                self.mark_deleted(uids).await?;
                self.uid_expunge(uids).await
            }
            MoveSupport::None => Err(move_unsupported()),
        }
    }
    /// UID MOVE (RFC 6851); only when the server offers MOVE.
    async fn uid_move(&mut self, uids: &[u32], folder: &str) -> Result<(), FetchError>;
    /// UID COPY.
    async fn uid_copy(&mut self, uids: &[u32], folder: &str) -> Result<(), FetchError>;
    /// UID STORE +FLAGS.SILENT (\Deleted).
    async fn mark_deleted(&mut self, uids: &[u32]) -> Result<(), FetchError>;
    /// UID EXPUNGE (RFC 4315, UIDPLUS): removes only these UIDs. There is
    /// deliberately no plain EXPUNGE here.
    async fn uid_expunge(&mut self, uids: &[u32]) -> Result<(), FetchError>;
    /// IDLE in the selected folder until the server reports a change (true),
    /// `timeout` passes or `wake` is notified (false). Servers without IDLE
    /// just wait.
    async fn idle(&mut self, timeout: Duration, wake: &Notify) -> Result<bool, FetchError>;
    async fn logout(&mut self);
    /// CAPABILITY (upper case).
    async fn capabilities(&mut self) -> Result<Vec<String>, FetchError> {
        Ok(Vec::new())
    }
    /// Open a folder read-only.
    async fn examine(&mut self, folder: &str) -> Result<Selected, FetchError> {
        self.select(folder).await
    }
    /// Meta, X-GM-MSGID, X-GM-THRID and (with `labels`) X-GM-LABELS of
    /// these UIDs, ascending. Gmail only.
    async fn fetch_gmail_meta(&mut self, _uids: &[u32], _labels: bool) -> Result<Vec<GmailMeta>, FetchError> {
        Err(FetchError::new(super::codes::PROTOCOL, "Not a Gmail server"))
    }
    /// `UID SEARCH <criteria>` in the selected folder, ascending. `criteria`
    /// is built by Rave only (UID sets, X-GM-RAW / X-GM-LABELS constants).
    async fn search_uids(&mut self, _criteria: &str) -> Result<Vec<u32>, FetchError> {
        Err(FetchError::new(super::codes::PROTOCOL, "Not supported"))
    }
    /// Storage the account uses (GETQUOTAROOT INBOX), in bytes; Gmail counts
    /// Drive and Photos in it too.
    async fn storage_used(&mut self) -> Result<Option<u64>, FetchError> {
        Ok(None)
    }
    /// The EMAILID (OBJECTID, RFC 8474) of these UIDs of the selected folder:
    /// the same for one message in every folder. Only when the server offers
    /// OBJECTID; empty otherwise.
    async fn fetch_object_ids(&mut self, _uids: &[u32]) -> Result<std::collections::HashMap<u32, String>, FetchError> {
        Ok(std::collections::HashMap::new())
    }
}

/// How a server can move messages without touching any other message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveSupport {
    /// MOVE (RFC 6851): UID MOVE.
    Move,
    /// UIDPLUS (RFC 4315) without MOVE: UID COPY, `\Deleted`, UID EXPUNGE.
    CopyAndUidExpunge,
    /// Neither: moving would need a plain EXPUNGE, which removes every
    /// message marked `\Deleted` in the folder. Nothing is moved.
    None,
}

/// What these capabilities (upper case) allow.
pub fn move_support(caps: &[String]) -> MoveSupport {
    let has = |c: &str| caps.iter().any(|x| x.eq_ignore_ascii_case(c));
    if has("MOVE") {
        MoveSupport::Move
    } else if has("UIDPLUS") {
        MoveSupport::CopyAndUidExpunge
    } else {
        MoveSupport::None
    }
}

/// Whether the session's server can move messages safely.
pub async fn can_move(session: &mut dyn RemoteSession) -> Result<bool, FetchError> {
    Ok(move_support(&session.capabilities().await?) != MoveSupport::None)
}

pub fn move_unsupported() -> FetchError {
    FetchError::new(
        super::codes::MOVE_UNSUPPORTED,
        "The other server offers neither MOVE nor UIDPLUS, so messages cannot be moved there without risking others: nothing is moved",
    )
}

/// The message key used for deduplication: the Message-ID, or for mail
/// without one a hash of Date, From, Subject and size.
pub fn message_key(meta: &RemoteMeta) -> String {
    match &meta.message_id {
        Some(id) if id.len() > 2 => id.clone(),
        _ => {
            use sha2::{Digest, Sha256};
            let mut h = Sha256::new();
            h.update(meta.date.trim().as_bytes());
            h.update([0]);
            h.update(meta.from.trim().as_bytes());
            h.update([0]);
            h.update(meta.subject.trim().as_bytes());
            h.update([0]);
            h.update(meta.size.to_le_bytes());
            let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
            format!("hash:{hex}")
        }
    }
}

/// A compact UID set (`1:3,7`).
pub fn uid_set(uids: &[u32]) -> String {
    let mut sorted = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        parts.push(if start == end { start.to_string() } else { format!("{start}:{end}") });
        i += 1;
    }
    parts.join(",")
}

/// An IMAP date for SEARCH (`1-Feb-2026`).
pub fn imap_day(day: chrono::NaiveDate) -> String {
    day.format("%-d-%b-%Y").to_string()
}

/// Read the meta of one FETCH response.
fn meta_from_fetch(fetch: &async_imap::types::Fetch) -> Option<RemoteMeta> {
    let uid = fetch.uid?;
    let parsed = fetch.header().and_then(|raw| mail_parser::MessageParser::default().parse_headers(raw));
    let header_text = |name: &str| -> String {
        parsed
            .as_ref()
            .and_then(|p| p.header_raw(name))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    // An ID that is not plain printable ASCII is treated as missing (the hash
    // key is used), so it never reaches an IMAP command.
    let message_id = parsed
        .as_ref()
        .and_then(|p| p.message_id())
        .map(|s| format!("<{s}>"))
        .filter(|id| crate::imap::parse::safe_message_id(id));
    Some(RemoteMeta {
        uid,
        size: fetch.size.unwrap_or(0),
        internal_date: fetch.internal_date(),
        flags: fetch.flags().map(|f| crate::imap::parse::flag_to_string(&f)).collect(),
        message_id,
        date: header_text("Date"),
        from: header_text("From"),
        subject: header_text("Subject"),
    })
}

/// `UID FETCH <set> (UID EMAILID)` written and read on the connection itself:
/// the IMAP parser does not know EMAILID (RFC 8474) and would fail the
/// response. Called between commands, when nothing else is buffered; the
/// answer is bounded by the session's byte budget and `limit` lines. Any
/// other untagged answer is read past (a literal in it too).
pub async fn object_ids_raw<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut S,
    set: &str,
    limit: usize,
) -> Result<std::collections::HashMap<u32, String>, async_imap::error::Error> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const TAG: &str = "RVOID";
    stream.write_all(format!("{TAG} UID FETCH {set} (UID EMAILID)\r\n").as_bytes()).await?;
    stream.flush().await?;
    let mut out = std::collections::HashMap::new();
    let mut buf: Vec<u8> = Vec::new();
    let mut lines = 0usize;
    // One line (with any literal in it), without the final CRLF.
    async fn line<S: tokio::io::AsyncRead + Unpin>(stream: &mut S, buf: &mut Vec<u8>) -> std::io::Result<String> {
        let mut text = Vec::new();
        loop {
            let end = loop {
                if let Some(i) = buf.windows(2).position(|w| w == b"\r\n") {
                    break i;
                }
                if buf.len() > 64 << 10 {
                    return Err(std::io::Error::other("line too long"));
                }
                let mut chunk = [0u8; 4096];
                let n = stream.read(&mut chunk).await?;
                if n == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                buf.extend_from_slice(&chunk[..n]);
            };
            let piece: Vec<u8> = buf.drain(..end + 2).take(end).collect();
            // A literal `{n}` at the end: its bytes, then the rest of the line.
            let literal = std::str::from_utf8(&piece)
                .ok()
                .and_then(|p| p.strip_suffix('}'))
                .and_then(|p| p.rsplit_once('{'))
                .and_then(|(_, n)| n.trim_end_matches('+').parse::<usize>().ok());
            text.extend_from_slice(&piece);
            match literal {
                Some(n) if n <= 1 << 20 => {
                    while buf.len() < n {
                        let mut chunk = [0u8; 4096];
                        let got = stream.read(&mut chunk).await?;
                        if got == 0 {
                            return Err(std::io::ErrorKind::UnexpectedEof.into());
                        }
                        buf.extend_from_slice(&chunk[..got]);
                    }
                    buf.drain(..n);
                }
                Some(_) => return Err(std::io::Error::other("literal too long")),
                None => return Ok(String::from_utf8_lossy(&text).into_owned()),
            }
        }
    }
    loop {
        let l = line(stream, &mut buf).await?;
        if let Some(rest) = l.strip_prefix(TAG).and_then(|r| r.strip_prefix(' ')) {
            let (status, text) = rest.split_once(' ').unwrap_or((rest, ""));
            return match status.to_ascii_uppercase().as_str() {
                "OK" => Ok(out),
                "NO" => Err(async_imap::error::Error::No(text.to_string())),
                _ => Err(async_imap::error::Error::Bad(text.to_string())),
            };
        }
        lines += 1;
        if lines > limit {
            return Err(async_imap::error::Error::Bad("more answers than asked for".into()));
        }
        if let Some((uid, id)) = parse_object_id(&l) {
            out.insert(uid, id);
        }
    }
}

/// The UID and EMAILID of one `* n FETCH (... UID u ... EMAILID (id) ...)` line.
pub fn parse_object_id(line: &str) -> Option<(u32, String)> {
    let upper = line.to_ascii_uppercase();
    let rest = upper.strip_prefix("* ")?;
    let (_, rest) = rest.split_once(' ')?;
    if !rest.starts_with("FETCH (") {
        return None;
    }
    let after = |key: &str| upper.find(key).map(|i| &line[i + key.len()..]);
    let uid: u32 = after(" UID ").or_else(|| after("(UID "))?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    let id: String = after("EMAILID (")?.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    (!id.is_empty() && id.len() <= 255).then_some((uid, id))
}

// ---------------------------------------------------------------------------
// Real connections
// ---------------------------------------------------------------------------

/// What the admin allows other accounts to connect to.
#[derive(Debug, Clone)]
pub struct NetPolicy {
    pub allowed_ports: Vec<u16>,
    pub allow_private: bool,
    pub allow_plain: bool,
    /// `TLS_CA_CERT_PATH`, trusted besides the system roots (a self-signed
    /// server such as Proton Mail Bridge).
    pub extra_ca: Option<std::sync::Arc<crate::extra_ca::ExtraCa>>,
}

impl NetPolicy {
    pub fn from_config(config: &crate::config::AppConfig) -> Self {
        NetPolicy {
            allowed_ports: crate::config::parse_ports(&config.fetch_allowed_ports),
            allow_private: config.fetch_allow_private_hosts,
            allow_plain: config.fetch_allow_plain_imap,
            extra_ca: crate::extra_ca::global(),
        }
    }

    /// Refuse what the policy does not allow before any connection is made.
    pub fn check(&self, login: &RemoteLogin) -> Result<(), FetchError> {
        if !self.allowed_ports.contains(&login.port) {
            return Err(FetchError::new(super::codes::PORT_NOT_ALLOWED, "This port is not allowed for other accounts")
                .with_detail(login.port.to_string()));
        }
        if login.security == Security::Plain && !self.allow_plain {
            return Err(FetchError::new(super::codes::PLAIN_NOT_ALLOWED, "Unencrypted IMAP is not allowed"));
        }
        Ok(())
    }
}

/// Connects for real.
pub struct RealConnector {
    pub policy: NetPolicy,
    /// The largest literal a server may announce (a message plus room for
    /// headers): FETCH_MAX_MESSAGE_MB + 1 MiB.
    pub max_literal: u64,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Most UIDs a search keeps, folders a listing keeps.
const MAX_SEARCH: usize = 200_000;
const MAX_FOLDERS: usize = 10_000;
/// A message body, or a move / expunge of many messages.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
/// Anything else (LIST, SELECT, SEARCH, FETCH of headers, login).
const META_TIMEOUT: Duration = Duration::from_secs(30);
/// What a command other than a body FETCH may answer, in bytes (200 000 UIDs
/// of SEARCH are about 1.4 MB, the header FETCH of 200 messages far less).
const META_BUDGET: u64 = 16 << 20;
/// UIDs one SEARCH covers. A server answers a SEARCH on one `* SEARCH` line;
/// 50 000 UIDs of up to 10 digits stay well under `META_RESPONSE`, however many
/// messages the folder has (Gmail's All Mail: millions of UIDs).
const SEARCH_WINDOW: u32 = 50_000;
/// The largest single response such a command may make async-imap buffer
/// (a SEARCH line of 200 000 UIDs fits; a header literal is far smaller).
const META_RESPONSE: usize = 4 << 20;

/// The per-command limit on one response's buffer, shared with the patched
/// async-imap (`Connection::set_response_limit`, see vendor/async-imap).
#[derive(Clone, Default)]
struct ResponseLimit(Arc<AtomicUsize>);

impl ResponseLimit {
    fn set(&self, bytes: usize) {
        self.0.store(bytes, Ordering::Relaxed);
    }
}

fn connect_failed(e: ConnectError) -> FetchError {
    FetchError::new(e.code(), &e.to_string())
}

fn protocol(e: async_imap::error::Error) -> FetchError {
    match crate::imap::connection::map_imap_error(e) {
        crate::imap::error::ImapError::ConnectionFailed(c) => connect_failed(c),
        other => FetchError::new(super::codes::PROTOCOL, &other.to_string()),
    }
}

async fn timed_for<T>(limit: Duration, f: impl std::future::Future<Output = Result<T, async_imap::error::Error>>) -> Result<T, FetchError> {
    match tokio::time::timeout(limit, f).await {
        Ok(r) => r.map_err(protocol),
        Err(_) => Err(connect_failed(ConnectError::Timeout)),
    }
}

async fn timed<T>(f: impl std::future::Future<Output = Result<T, async_imap::error::Error>>) -> Result<T, FetchError> {
    timed_for(META_TIMEOUT, f).await
}

/// A stream of answers was longer than asked for: the session is out of step.
fn too_many() -> FetchError {
    FetchError::new(super::codes::PROTOCOL, "The other server sent more answers than asked for")
}

#[async_trait]
impl RemoteConnector for RealConnector {
    async fn connect(&self, login: &RemoteLogin) -> Result<Box<dyn RemoteSession>, FetchError> {
        self.policy.check(login)?;
        // Resolve once, check the addresses and connect to exactly those (no
        // second lookup that could answer differently).
        let addrs: Vec<std::net::SocketAddr> = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio::net::lookup_host((login.host.as_str(), login.port)),
        )
        .await
        .map_err(|_| connect_failed(ConnectError::Timeout))?
        .map_err(|_| connect_failed(ConnectError::Unreachable))?
        .collect();
        if addrs.is_empty() {
            return Err(connect_failed(ConnectError::Unreachable));
        }
        if !self.policy.allow_private && addrs.iter().any(|a| crate::net_guard::is_non_public_ip(a.ip())) {
            return Err(FetchError::new(super::codes::HOST_NOT_ALLOWED, "This address is on a private network"));
        }
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect(&addrs[..]))
            .await
            .map_err(|_| connect_failed(ConnectError::Timeout))?
            .map_err(|e| connect_failed(ConnectError::from_io(&e)))?;

        // Strict certificate checks against the system roots (and
        // TLS_CA_CERT_PATH when set); the host name is always verified.
        let tls = crate::extra_ca::imap_connector(self.policy.extra_ca.as_deref());
        let budget = Budget::default();
        budget.reset(META_BUDGET);
        let limit = ResponseLimit::default();
        limit.set(META_RESPONSE);
        let guard = |s: ImapStream| Guarded::new(s, self.max_literal, budget.clone());
        // Every client gets the response limit (also the one after STARTTLS).
        let new_client = |s: ImapStream| {
            let mut c = async_imap::Client::new(guard(s));
            c.set_response_limit(limit.0.clone());
            c
        };
        let client = match login.security {
            Security::Tls => {
                let stream = tokio::time::timeout(CONNECT_TIMEOUT, tls.connect(&login.host, tcp))
                    .await
                    .map_err(|_| connect_failed(ConnectError::Timeout))?
                    .map_err(|_| connect_failed(ConnectError::TlsHandshake))?;
                let mut client = new_client(ImapStream::Tls(stream));
                read_greeting(&mut client).await?;
                client
            }
            Security::StartTls => {
                let mut client = new_client(ImapStream::Plain(tcp));
                read_greeting(&mut client).await?;
                timed(client.run_command_and_check_ok("STARTTLS", None)).await.map_err(|_| {
                    FetchError::new(super::codes::STARTTLS_FAILED, "The server does not offer STARTTLS")
                })?;
                let ImapStream::Plain(tcp) = client.into_inner().into_inner() else { unreachable!() };
                let stream = tokio::time::timeout(CONNECT_TIMEOUT, tls.connect(&login.host, tcp))
                    .await
                    .map_err(|_| connect_failed(ConnectError::Timeout))?
                    .map_err(|_| connect_failed(ConnectError::TlsHandshake))?;
                new_client(ImapStream::Tls(stream))
            }
            Security::Plain => {
                let mut client = new_client(ImapStream::Plain(tcp));
                read_greeting(&mut client).await?;
                client
            }
        };
        let attempt = async {
            if login.xoauth2 {
                let auth = XOAuth2 { user: login.username.clone(), token: login.password.clone() };
                client.authenticate("XOAUTH2", auth).await
            } else {
                client.login(&login.username, &login.password).await
            }
        };
        let session = match tokio::time::timeout(META_TIMEOUT, attempt).await {
            Err(_) => return Err(connect_failed(ConnectError::Timeout)),
            // Gmail answers a locked account's login with NO [ALERT] ...
            // bandwidth limits: not a wrong password.
            Ok(Err((async_imap::error::Error::No(text), _))) if super::import::is_lockout(&FetchError::new(super::codes::PROTOCOL, &text)) => {
                return Err(FetchError::new(super::codes::PROTOCOL, "The other server limits this account for now").with_detail(text));
            }
            Ok(Err((async_imap::error::Error::No(_), _))) => {
                return Err(FetchError::new(super::codes::AUTH_FAILED, "The other server rejected the login"));
            }
            Ok(Err((e, _))) => return Err(protocol(e)),
            Ok(Ok(s)) => s,
        };
        Ok(Box::new(RealSession { session: Some(session), idle_capable: None, budget, limit, max_literal: self.max_literal, top_uid: None, caps: None }))
    }
}

async fn read_greeting(client: &mut async_imap::Client<Stream>) -> Result<(), FetchError> {
    match tokio::time::timeout(CONNECT_TIMEOUT, client.read_response()).await {
        Ok(Ok(Some(_))) => Ok(()),
        Ok(_) => Err(connect_failed(ConnectError::BadServerResponse)),
        Err(_) => Err(connect_failed(ConnectError::Timeout)),
    }
}

/// A logged-in connection. A command that fails or is cut short leaves the
/// session out of step (untagged answers or the tagged OK still to come), so
/// the session is dropped then: the next command fails and the caller
/// reconnects.
struct RealSession {
    /// `None` while IDLE holds it, and after a broken command.
    session: Option<async_imap::Session<Stream>>,
    idle_capable: Option<bool>,
    budget: Budget,
    limit: ResponseLimit,
    max_literal: u64,
    /// The highest UID the selected folder can have (UIDNEXT - 1 from SELECT).
    top_uid: Option<u32>,
    /// CAPABILITY after login, once asked.
    caps: Option<Vec<String>>,
}

impl RealSession {
    /// The session for a command that may answer `budget` bytes in all, and
    /// make async-imap buffer at most `response` bytes for one answer.
    fn s(&mut self, budget: u64) -> Result<&mut async_imap::Session<Stream>, FetchError> {
        self.s_with(budget, META_RESPONSE)
    }

    fn s_with(&mut self, budget: u64, response: usize) -> Result<&mut async_imap::Session<Stream>, FetchError> {
        self.budget.reset(budget);
        self.limit.set(response);
        self.session
            .as_mut()
            .ok_or_else(|| connect_failed(ConnectError::Unreachable))
    }

    /// Drop the session when a command failed.
    fn check<T>(&mut self, r: Result<T, FetchError>) -> Result<T, FetchError> {
        if r.is_err() {
            self.session = None;
        }
        r
    }

    /// The highest UID in the selected folder: UIDNEXT - 1, else asked for (`UID *`).
    async fn top(&mut self) -> Result<u32, FetchError> {
        if let Some(top) = self.top_uid {
            return Ok(top);
        }
        let top = self.search("UID *".into()).await?.into_iter().max().unwrap_or(0);
        self.top_uid = Some(top);
        Ok(top)
    }

    /// `criteria` searched window by window over UIDs `from..=top` (see
    /// `SEARCH_WINDOW`), keeping at most `cap` UIDs: the lowest ones, or with
    /// `latest` the highest (searching from the top down). Ascending.
    async fn search_windows(&mut self, criteria: &str, from: u32, cap: usize, latest: bool) -> Result<Vec<u32>, FetchError> {
        let top = self.top().await?;
        let from = from.max(1);
        let mut found: Vec<u32> = Vec::new();
        if top < from {
            return Ok(found);
        }
        let windows = (top - from) / SEARCH_WINDOW + 1;
        for i in 0..windows {
            let (start, end) = if latest {
                let end = top - i * SEARCH_WINDOW;
                (end.saturating_sub(SEARCH_WINDOW - 1).max(from), end)
            } else {
                let start = from + i * SEARCH_WINDOW;
                (start, start.saturating_add(SEARCH_WINDOW - 1).min(top))
            };
            let mut uids = self.search(format!("UID {start}:{end} {criteria}").trim_end().to_string()).await?;
            uids.retain(|u| (start..=end).contains(u));
            found.extend(uids);
            if found.len() >= cap {
                break;
            }
        }
        found.sort_unstable();
        found.dedup();
        if latest {
            found = found.split_off(found.len().saturating_sub(cap));
        } else {
            found.truncate(cap);
        }
        Ok(found)
    }

    /// One `UID SEARCH`, keeping at most `MAX_SEARCH` UIDs (the rest of the answer
    /// is read and dropped, within the command's byte budget).
    async fn search(&mut self, query: String) -> Result<Vec<u32>, FetchError> {
        use async_imap::imap_proto::{MailboxDatum, Response, Status};
        let s = self.s(META_BUDGET)?;
        let r = timed(async {
            let id = s.run_command(format!("UID SEARCH {query}")).await?;
            let mut uids = Vec::new();
            loop {
                let Some(resp) = s.read_response().await? else {
                    return Err(async_imap::error::Error::ConnectionLost);
                };
                match resp.parsed() {
                    Response::MailboxData(MailboxDatum::Search(found)) => {
                        let room = MAX_SEARCH.saturating_sub(uids.len());
                        uids.extend(found.iter().take(room).copied());
                    }
                    Response::Done { tag, status, information, .. } if *tag == id => {
                        let text = information.as_ref().map(|i| i.to_string()).unwrap_or_default();
                        return match status {
                            Status::Ok => Ok(uids),
                            Status::No => Err(async_imap::error::Error::No(text)),
                            _ => Err(async_imap::error::Error::Bad(text)),
                        };
                    }
                    _ => {}
                }
            }
        })
        .await;
        let mut uids = self.check(r)?;
        uids.sort_unstable();
        Ok(uids)
    }
}

#[async_trait]
impl RemoteSession for RealSession {
    async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>, FetchError> {
        let s = self.s(META_BUDGET)?;
        let r = timed(async {
            let stream = s.list(Some(""), Some("*")).await?;
            Ok(stream.take(MAX_FOLDERS + 1).collect::<Vec<_>>().await)
        })
        .await;
        let names = self.check(r)?;
        if names.len() > MAX_FOLDERS {
            return self.check(Err(too_many()));
        }
        // A failed answer in the stream leaves the session out of step too.
        let names = self.check(names.into_iter().collect::<Result<Vec<_>, _>>().map_err(protocol))?;
        let mut out = Vec::new();
        for n in names {
            out.push(RemoteFolder {
                name: n.name().to_string(),
                attributes: n.attributes().iter().map(crate::imap::parse::name_attribute_to_string).collect(),
                delimiter: n.delimiter().map(str::to_string),
            });
        }
        Ok(out)
    }

    async fn select(&mut self, folder: &str) -> Result<Selected, FetchError> {
        self.top_uid = None;
        let s = self.s(META_BUDGET)?;
        let r = timed(s.select(folder)).await;
        // A missing folder (NO) leaves the session usable.
        let mb = match r {
            Err(e) if e.code == super::codes::PROTOCOL && e.message.contains("NO") => return Err(e),
            other => self.check(other)?,
        };
        self.top_uid = mb.uid_next.filter(|&n| n > 0).map(|n| n - 1);
        Ok(Selected {
            uid_validity: mb.uid_validity.unwrap_or(0),
            uid_next: mb.uid_next.unwrap_or(0),
            exists: mb.exists,
        })
    }

    async fn uids_after(&mut self, last_uid: u32) -> Result<Vec<u32>, FetchError> {
        self.search_windows("", last_uid.saturating_add(1), MAX_SEARCH, false).await
    }

    async fn uids_since(&mut self, day: chrono::NaiveDate) -> Result<Vec<u32>, FetchError> {
        self.search_windows(&format!("SINCE {}", imap_day(day)), 1, MAX_SEARCH, false).await
    }

    async fn uids_before(&mut self, day: chrono::NaiveDate) -> Result<Vec<u32>, FetchError> {
        self.search_windows(&format!("BEFORE {}", imap_day(day)), 1, MAX_SEARCH, false).await
    }

    async fn uids_latest(&mut self, n: usize) -> Result<Vec<u32>, FetchError> {
        self.search_windows("", 1, n, true).await
    }

    async fn search_message_id(&mut self, message_id: &str) -> Result<Vec<u32>, FetchError> {
        let quoted = crate::imap::parse::quoted_message_id(message_id)
            .ok_or_else(|| FetchError::new(super::codes::INVALID, "Message-ID cannot be searched for").with_detail("message_id"))?;
        self.search(format!("HEADER Message-ID {quoted}")).await
    }

    async fn fetch_meta(&mut self, uids: &[u32]) -> Result<Vec<RemoteMeta>, FetchError> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = uid_set(uids);
        let limit = uids.len() + 16;
        let s = self.s(META_BUDGET)?;
        let r = timed(async {
            let stream = s
                .uid_fetch(
                    &set,
                    "(UID RFC822.SIZE INTERNALDATE FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID DATE FROM SUBJECT)])",
                )
                .await?;
            // No more answers than UIDs asked for (a server may send a few others).
            Ok(stream.take(limit + 1).collect::<Vec<_>>().await)
        })
        .await;
        let fetches = self.check(r)?;
        if fetches.len() > limit {
            return self.check(Err(too_many()));
        }
        let fetches = self.check(fetches.into_iter().collect::<Result<Vec<_>, _>>().map_err(protocol))?;
        let mut out = Vec::new();
        for f in fetches {
            if let Some(m) = meta_from_fetch(&f) {
                out.push(m);
            }
        }
        out.sort_by_key(|m| m.uid);
        Ok(out)
    }

    async fn fetch_raw(&mut self, uid: u32, max: u32) -> Result<Option<Vec<u8>>, FetchError> {
        // A partial fetch: an honest server sends at most max + 1 bytes even
        // when RFC822.SIZE was understated; the guard stops a dishonest one.
        let budget = self.max_literal + (1 << 20);
        // The only command whose answer may hold a whole message.
        let s = self.s_with(budget, (self.max_literal + (64 << 10)) as usize)?;
        let query = format!("BODY.PEEK[]<0.{}>", max as u64 + 1);
        let r = timed_for(COMMAND_TIMEOUT, async {
            let stream = s.uid_fetch(uid.to_string(), &query).await?;
            Ok(stream.take(5).collect::<Vec<_>>().await)
        })
        .await;
        let fetches = self.check(r)?;
        if fetches.len() > 4 {
            return self.check(Err(too_many()));
        }
        let fetches = self.check(fetches.into_iter().collect::<Result<Vec<_>, _>>().map_err(protocol))?;
        for f in fetches {
            if f.uid == Some(uid)
                && let Some(body) = f.body()
            {
                return Ok((body.len() <= max as usize).then(|| body.to_vec()));
            }
        }
        Err(FetchError::new(super::codes::PROTOCOL, &format!("Message {uid} is gone")))
    }

    async fn uid_move(&mut self, uids: &[u32], folder: &str) -> Result<(), FetchError> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        let s = self.s(META_BUDGET)?;
        let r = timed_for(COMMAND_TIMEOUT, s.uid_mv(&set, folder)).await;
        self.check(r)
    }

    async fn uid_copy(&mut self, uids: &[u32], folder: &str) -> Result<(), FetchError> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        let s = self.s(META_BUDGET)?;
        let r = timed_for(COMMAND_TIMEOUT, s.uid_copy(&set, folder)).await;
        self.check(r)
    }

    async fn mark_deleted(&mut self, uids: &[u32]) -> Result<(), FetchError> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        let s = self.s(META_BUDGET)?;
        let r = timed_for(COMMAND_TIMEOUT, async {
            let stream = s.uid_store(&set, "+FLAGS.SILENT (\\Deleted)").await?;
            let _ = stream.collect::<Vec<_>>().await;
            Ok(())
        })
        .await;
        self.check(r)
    }

    async fn uid_expunge(&mut self, uids: &[u32]) -> Result<(), FetchError> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        let s = self.s(META_BUDGET)?;
        let r = timed_for(COMMAND_TIMEOUT, async {
            let stream = s.uid_expunge(&set).await?;
            let _ = stream.collect::<Vec<_>>().await;
            Ok(())
        })
        .await;
        self.check(r)
    }

    async fn idle(&mut self, timeout: Duration, wake: &Notify) -> Result<bool, FetchError> {
        if self.idle_capable.is_none() {
            let s = self.s(META_BUDGET)?;
            let r = timed(s.capabilities()).await;
            let caps = self.check(r)?;
            self.idle_capable = Some(caps.has_str("IDLE"));
        }
        if self.idle_capable == Some(false) {
            tokio::select! {
                _ = tokio::time::sleep(timeout) => {}
                _ = wake.notified() => {}
            }
            return Ok(false);
        }
        // What the server may say while we wait: a few lines of news.
        self.budget.reset(META_BUDGET);
        self.limit.set(META_RESPONSE);
        let session = self.session.take().ok_or_else(|| connect_failed(ConnectError::Unreachable))?;
        let mut handle = session.idle();
        timed(handle.init()).await?;
        let new_data = {
            // Dropping `stop` ends the wait.
            let (wait, stop) = handle.wait();
            let r = tokio::select! {
                r = tokio::time::timeout(timeout, wait) => match r {
                    Ok(Ok(async_imap::extensions::idle::IdleResponse::NewData(_))) => Ok(true),
                    Ok(Ok(_)) | Err(_) => Ok(false),
                    Ok(Err(e)) => Err(protocol(e)),
                },
                _ = wake.notified() => Ok(false),
            };
            drop(stop);
            r
        };
        let session = timed(handle.done()).await?;
        self.session = Some(session);
        new_data
    }

    async fn capabilities(&mut self) -> Result<Vec<String>, FetchError> {
        if let Some(caps) = &self.caps {
            return Ok(caps.clone());
        }
        let s = self.s(META_BUDGET)?;
        let r = timed(s.capabilities()).await;
        let caps = self.check(r)?;
        let caps: Vec<String> = caps.iter().map(|c| match c {
            async_imap::types::Capability::Imap4rev1 => "IMAP4REV1".to_string(),
            async_imap::types::Capability::Auth(a) => format!("AUTH={}", a.to_ascii_uppercase()),
            async_imap::types::Capability::Atom(a) => a.to_ascii_uppercase(),
        }).collect();
        self.caps = Some(caps.clone());
        Ok(caps)
    }

    async fn examine(&mut self, folder: &str) -> Result<Selected, FetchError> {
        self.top_uid = None;
        let s = self.s(META_BUDGET)?;
        let r = timed(s.examine(folder)).await;
        let mb = match r {
            Err(e) if e.code == super::codes::PROTOCOL && e.message.contains("NO") => return Err(e),
            other => self.check(other)?,
        };
        self.top_uid = mb.uid_next.filter(|&n| n > 0).map(|n| n - 1);
        Ok(Selected { uid_validity: mb.uid_validity.unwrap_or(0), uid_next: mb.uid_next.unwrap_or(0), exists: mb.exists })
    }

    async fn fetch_gmail_meta(&mut self, uids: &[u32], labels: bool) -> Result<Vec<GmailMeta>, FetchError> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = uid_set(uids);
        let limit = uids.len() + 16;
        let items = if labels {
            "(UID RFC822.SIZE INTERNALDATE FLAGS X-GM-MSGID X-GM-THRID X-GM-LABELS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID DATE FROM SUBJECT)])"
        } else {
            "(UID RFC822.SIZE INTERNALDATE FLAGS X-GM-MSGID X-GM-THRID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID DATE FROM SUBJECT)])"
        };
        let s = self.s(META_BUDGET)?;
        let r = timed(async {
            let stream = s.uid_fetch(&set, items).await?;
            Ok(stream.take(limit + 1).collect::<Vec<_>>().await)
        })
        .await;
        let fetches = self.check(r)?;
        if fetches.len() > limit {
            return self.check(Err(too_many()));
        }
        // A response imap-proto cannot parse (e.g. a label sent as a literal)
        // fails the whole FETCH; the caller splits the batch to find it.
        let fetches = self.check(fetches.into_iter().collect::<Result<Vec<_>, _>>().map_err(protocol))?;
        let mut out = Vec::new();
        for f in fetches {
            if let Some(meta) = meta_from_fetch(&f) {
                out.push(GmailMeta {
                    meta,
                    msgid: f.gmail_msg_id().copied(),
                    thrid: f.gmail_thr_id().copied(),
                    labels: labels.then(|| f.gmail_labels().map(|l| l.iter().map(|c| c.to_string()).collect()).unwrap_or_default()),
                });
            }
        }
        out.sort_by_key(|m| m.meta.uid);
        Ok(out)
    }

    async fn search_uids(&mut self, criteria: &str) -> Result<Vec<u32>, FetchError> {
        self.search(criteria.to_string()).await
    }

    async fn fetch_object_ids(&mut self, uids: &[u32]) -> Result<std::collections::HashMap<u32, String>, FetchError> {
        if uids.is_empty() || !self.capabilities().await?.iter().any(|c| c == "OBJECTID") {
            return Ok(std::collections::HashMap::new());
        }
        let set = uid_set(uids);
        let limit = uids.len() + 16;
        let s = self.s(META_BUDGET)?;
        let r = timed(object_ids_raw(s.get_mut(), &set, limit)).await;
        self.check(r)
    }

    async fn storage_used(&mut self) -> Result<Option<u64>, FetchError> {
        use async_imap::imap_proto::types::QuotaResourceName;
        use async_imap::imap_proto::Response;
        let s = self.s(META_BUDGET)?;
        let r = timed(async {
            let id = s.run_command("GETQUOTAROOT INBOX").await?;
            let mut used = None;
            loop {
                let Some(resp) = s.read_response().await? else {
                    return Err(async_imap::error::Error::ConnectionLost);
                };
                match resp.parsed() {
                    Response::Quota(q) => {
                        for r in &q.resources {
                            if matches!(r.name, QuotaResourceName::Storage) {
                                used = Some(r.usage * 1024);
                            }
                        }
                    }
                    Response::Done { tag, .. } if *tag == id => return Ok(used),
                    _ => {}
                }
            }
        })
        .await;
        self.check(r)
    }

    async fn logout(&mut self) {
        self.budget.reset(1 << 16);
        self.limit.set(1 << 16);
        if let Some(s) = self.session.as_mut() {
            let _ = tokio::time::timeout(Duration::from_secs(5), s.logout()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_ids_are_read_from_fetch_lines() {
        assert_eq!(parse_object_id("* 3 FETCH (UID 17 EMAILID (M6d99ac3275bb4e))"), Some((17, "M6d99ac3275bb4e".into())));
        assert_eq!(parse_object_id("* 3 FETCH (EMAILID (Ma-b_c) UID 9)"), Some((9, "Ma-b_c".into())));
        assert_eq!(parse_object_id("* 3 fetch (uid 9 emailid (x1))"), Some((9, "x1".into())));
        assert_eq!(parse_object_id("* 3 FETCH (UID 9)"), None);
        assert_eq!(parse_object_id("* 3 EXISTS"), None);
        assert_eq!(parse_object_id("* 3 FETCH (UID 9 EMAILID ())"), None);
    }

    /// The raw EMAILID fetch reads past other answers (a literal too) and
    /// stops at its tag; NO is an error.
    #[tokio::test]
    async fn object_ids_raw_reads_to_its_tag() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut client, mut server) = tokio::io::duplex(1 << 16);
        let serve = tokio::spawn(async move {
            let mut cmd = vec![0u8; 256];
            let n = server.read(&mut cmd).await.unwrap();
            let cmd = String::from_utf8_lossy(&cmd[..n]).into_owned();
            server
                .write_all(b"* 4 EXISTS\r\n* 1 FETCH (UID 5 EMAILID (Mabc))\r\n* OK {3}\r\nx\r\n trailing\r\n* 2 FETCH (UID 6 EMAILID (Mdef))\r\nRVOID OK done\r\n")
                .await
                .unwrap();
            cmd
        });
        let ids = object_ids_raw(&mut client, "5:6", 10).await.unwrap();
        assert_eq!(serve.await.unwrap(), "RVOID UID FETCH 5:6 (UID EMAILID)\r\n");
        assert_eq!(ids, std::collections::HashMap::from([(5, "Mabc".to_string()), (6, "Mdef".to_string())]));

        let (mut client, mut server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut cmd = vec![0u8; 256];
            let _ = server.read(&mut cmd).await;
            server.write_all(b"RVOID NO [LIMIT] too many\r\n").await.unwrap();
        });
        assert!(matches!(object_ids_raw(&mut client, "1", 10).await, Err(async_imap::error::Error::No(t)) if t.contains("LIMIT")));
    }

    fn meta(id: Option<&str>) -> RemoteMeta {
        RemoteMeta {
            uid: 1,
            size: 10,
            internal_date: None,
            flags: vec![],
            message_id: id.map(str::to_string),
            date: "Mon, 1 Dec 2026 10:00:00 +0100".into(),
            from: "a@b".into(),
            subject: "Hi".into(),
        }
    }

    #[test]
    fn keys_are_message_ids_or_hashes() {
        assert_eq!(message_key(&meta(Some("<x@y>"))), "<x@y>");
        let k = message_key(&meta(None));
        assert!(k.starts_with("hash:") && k.len() == 5 + 64);
        assert_eq!(k, message_key(&meta(None)));
        let mut other = meta(None);
        other.size = 11;
        assert_ne!(k, message_key(&other));
    }

    #[test]
    fn uid_sets_and_days() {
        assert_eq!(uid_set(&[5, 1, 2, 3, 9, 10]), "1:3,5,9:10");
        assert_eq!(imap_day(chrono::NaiveDate::from_ymd_opt(2026, 2, 1).unwrap()), "1-Feb-2026");
    }

    #[test]
    fn policy_refuses_ports_and_plain() {
        let p = NetPolicy { allowed_ports: vec![993, 143], allow_private: false, allow_plain: false, extra_ca: None };
        let mut l = RemoteLogin { host: "h".into(), port: 993, security: Security::Tls, username: "u".into(), password: "p".into(), xoauth2: false };
        assert!(p.check(&l).is_ok());
        l.port = 22;
        assert_eq!(p.check(&l).unwrap_err().code, super::super::codes::PORT_NOT_ALLOWED);
        l.port = 143;
        l.security = Security::Plain;
        assert_eq!(p.check(&l).unwrap_err().code, super::super::codes::PLAIN_NOT_ALLOWED);
        assert!(!format!("{l:?}").contains("\"p\""), "the password is not logged");
    }

    #[tokio::test]
    async fn private_hosts_are_refused() {
        let c = RealConnector { policy: NetPolicy { allowed_ports: vec![993], allow_private: false, allow_plain: false, extra_ca: None }, max_literal: 1 << 20 };
        let l = RemoteLogin { host: "127.0.0.1".into(), port: 993, security: Security::Tls, username: "u".into(), password: "p".into(), xoauth2: false };
        let e = c.connect(&l).await.err().unwrap();
        assert_eq!(e.code, super::super::codes::HOST_NOT_ALLOWED);
    }

    /// An IMAP server on localhost with a self-signed certificate (like
    /// Proton Mail Bridge): implicit TLS, or STARTTLS first. Any login works.
    async fn self_signed_imap(starttls: bool) -> u16 {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let acceptor = std::sync::Arc::new(crate::extra_ca::test_cert::acceptor());
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if starttls {
                        let _ = tcp.write_all(b"* OK [CAPABILITY IMAP4rev1 STARTTLS] ready\r\n").await;
                        let mut r = BufReader::new(tcp);
                        let mut line = String::new();
                        if r.read_line(&mut line).await.is_err() {
                            return;
                        }
                        let tag = line.split(' ').next().unwrap_or("").to_string();
                        tcp = r.into_inner();
                        let _ = tcp.write_all(format!("{tag} OK begin TLS\r\n").as_bytes()).await;
                    }
                    let Ok(tls) = acceptor.accept(tcp).await else { return };
                    let mut r = BufReader::new(tls);
                    if !starttls {
                        let _ = r.get_mut().write_all(b"* OK ready\r\n").await;
                    }
                    let mut line = String::new();
                    while r.read_line(&mut line).await.is_ok_and(|n| n > 0) {
                        let tag = line.split(' ').next().unwrap_or("").to_string();
                        let _ = r.get_mut().write_all(format!("{tag} OK done\r\n").as_bytes()).await;
                        line.clear();
                    }
                });
            }
        });
        port
    }

    /// TLS_CA_CERT_PATH makes a self-signed server usable, with the host name
    /// still checked; without it the handshake fails.
    #[tokio::test]
    async fn a_self_signed_server_needs_the_extra_ca() {
        let ca = std::sync::Arc::new(crate::extra_ca::ExtraCa::from_pem(crate::extra_ca::test_cert::CERT.as_bytes()).unwrap());
        for (starttls, security) in [(true, Security::StartTls), (false, Security::Tls)] {
            let port = self_signed_imap(starttls).await;
            let connector = |extra_ca| RealConnector {
                policy: NetPolicy { allowed_ports: vec![port], allow_private: true, allow_plain: false, extra_ca },
                max_literal: 1 << 20,
            };
            let login = |host: &str| RemoteLogin { host: host.into(), port, security, username: "u".into(), password: "p".into(), xoauth2: false };
            let tls_failed = connect_failed(ConnectError::TlsHandshake).code;

            let e = connector(None).connect(&login("127.0.0.1")).await.err().expect("system roots only");
            assert_eq!(e.code, tls_failed, "starttls {starttls}");
            assert!(connector(Some(ca.clone())).connect(&login("127.0.0.1")).await.is_ok(), "starttls {starttls}");
        }
    }

    /// The certificate is trusted for its own name only: it is made out to
    /// 127.0.0.1, so "localhost" (the same listener) is refused.
    #[tokio::test]
    async fn the_extra_ca_does_not_skip_the_host_name_check() {
        let ca = std::sync::Arc::new(crate::extra_ca::ExtraCa::from_pem(crate::extra_ca::test_cert::CERT.as_bytes()).unwrap());
        let port = self_signed_imap(true).await;
        let c = RealConnector {
            policy: NetPolicy { allowed_ports: vec![port], allow_private: true, allow_plain: false, extra_ca: Some(ca) },
            max_literal: 1 << 20,
        };
        let login = RemoteLogin { host: "localhost".into(), port, security: Security::StartTls, username: "u".into(), password: "p".into(), xoauth2: false };
        let e = c.connect(&login).await.err().expect("wrong host name");
        assert_eq!(e.code, connect_failed(ConnectError::TlsHandshake).code);
    }

    /// A scripted plain IMAP server on localhost: LOGIN and SELECT succeed;
    /// every other command gets `reply(command, tag)`.
    async fn hostile(reply: fn(&str, &str) -> Vec<u8>) -> u16 {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (r, mut w) = tokio::io::split(sock);
                    let mut lines = BufReader::new(r).lines();
                    let _ = w.write_all(b"* OK hostile ready\r\n").await;
                    while let Ok(Some(line)) = lines.next_line().await {
                        let tag = line.split(' ').next().unwrap_or("").to_string();
                        let out = if line.contains(" LOGIN ") {
                            format!("{tag} OK logged in\r\n").into_bytes()
                        } else if line.contains(" SELECT ") && !reply(&line, &tag).starts_with(b"*!") {
                            format!("* 3 EXISTS\r\n* OK [UIDVALIDITY 7] x\r\n* OK [UIDNEXT 9] x\r\n{tag} OK [READ-WRITE] done\r\n").into_bytes()
                        } else {
                            let out = reply(&line, &tag);
                            out.strip_prefix(b"*!").map(<[u8]>::to_vec).unwrap_or(out)
                        };
                        if w.write_all(&out).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        port
    }

    async fn session_to(port: u16) -> Box<dyn RemoteSession> {
        session_with(port, 1 << 20).await
    }

    async fn session_with(port: u16, max_literal: u64) -> Box<dyn RemoteSession> {
        let c = RealConnector {
            policy: NetPolicy { allowed_ports: vec![port], allow_private: true, allow_plain: true, extra_ca: None },
            max_literal,
        };
        let login = RemoteLogin { host: "127.0.0.1".into(), port, security: Security::Plain, username: "u".into(), password: "p".into(), xoauth2: false };
        c.connect(&login).await.unwrap()
    }

    /// A server announcing a huge literal and then going silent: the
    /// connection fails at once, before async-imap reserves the memory.
    #[tokio::test]
    async fn a_huge_announced_literal_fails_at_once() {
        let port = hostile(|_, _| b"* 1 FETCH (UID 5 BODY[]<0> {536000000}\r\n".to_vec()).await;
        let mut s = session_to(port).await;
        s.select("INBOX").await.unwrap();
        let started = std::time::Instant::now();
        assert!(s.fetch_raw(5, 1000).await.is_err());
        assert!(started.elapsed() < Duration::from_secs(5), "not left waiting for the timeout");
        // The session is gone: the next command fails and the caller reconnects.
        assert!(s.select("INBOX").await.is_err());
    }

    /// More answers than asked for leave the session out of step: it is dropped.
    #[tokio::test]
    async fn too_many_answers_drop_the_session() {
        let port = hostile(|line, tag| {
            if line.contains("UID FETCH") {
                let mut out = String::new();
                for i in 1..=40 {
                    out.push_str(&format!("* {i} FETCH (UID {i} RFC822.SIZE 10 FLAGS ())\r\n"));
                }
                out.push_str(&format!("{tag} OK done\r\n"));
                out.into_bytes()
            } else {
                format!("{tag} OK\r\n").into_bytes()
            }
        })
        .await;
        let mut s = session_to(port).await;
        s.select("INBOX").await.unwrap();
        let e = s.fetch_meta(&[1]).await.unwrap_err();
        assert_eq!(e.code, super::super::codes::PROTOCOL);
        assert!(s.select("INBOX").await.is_err(), "session dropped");
    }

    /// The big folder of `big_account`: UIDs 1 000 000 ..= 1 700 000. Answered
    /// on one `* SEARCH` line they would be over 5 MB, past the 4 MiB a
    /// response may take.
    const BIG_FIRST: u32 = 1_000_000;
    const BIG_LAST: u32 = 1_700_000;
    static BIG_SEARCHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// A server answering `UID a:b ...` with every UID of the big folder in a..b,
    /// and `UID *` with the highest.
    fn big_account(line: &str, tag: &str) -> Vec<u8> {
        if line.contains(" SELECT ") {
            return format!("*!* 700001 EXISTS\r\n* OK [UIDVALIDITY 7] x\r\n* OK [UIDNEXT {}] x\r\n{tag} OK [READ-WRITE] done\r\n", BIG_LAST + 1)
                .into_bytes();
        }
        if let Some(rest) = line.split("UID SEARCH UID ").nth(1) {
            BIG_SEARCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let range = rest.split(' ').next().unwrap();
            let (a, b) = match range.split_once(':') {
                Some((a, b)) => (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap()),
                None if range == "*" => (BIG_LAST, BIG_LAST),
                None => (range.parse().unwrap(), range.parse().unwrap()),
            };
            let ids: Vec<String> = (a.max(BIG_FIRST)..=b.min(BIG_LAST)).map(|i| i.to_string()).collect();
            return format!("* SEARCH {}\r\n{tag} OK done\r\n", ids.join(" ")).into_bytes();
        }
        if line.contains("UID SEARCH") {
            // Without a range: every UID on one line, over the response limit.
            let ids: Vec<String> = (BIG_FIRST..=BIG_LAST).map(|i| i.to_string()).collect();
            return format!("* SEARCH {}\r\n{tag} OK done\r\n", ids.join(" ")).into_bytes();
        }
        format!("{tag} OK\r\n").into_bytes()
    }

    /// Searches on a folder with more matches than one answer may hold go
    /// window by window, stop at the cap, and the session stays in step.
    #[tokio::test]
    async fn searches_on_a_big_folder_go_by_uid_windows() {
        let port = hostile(big_account).await;
        let mut s = session_with(port, BODY_LIMIT).await;
        s.select("[Gmail]/All Mail").await.unwrap();
        let day = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let before = s.uids_before(day).await.unwrap();
        assert_eq!(before.len(), MAX_SEARCH, "up to the cap, from the lowest");
        assert_eq!((before[0], *before.last().unwrap()), (BIG_FIRST, BIG_FIRST + MAX_SEARCH as u32 - 1));
        assert_eq!(s.uids_since(day).await.unwrap().len(), MAX_SEARCH);
        assert_eq!(s.uids_after(BIG_LAST - 10).await.unwrap(), (BIG_LAST - 9..=BIG_LAST).collect::<Vec<_>>());

        // The latest few from the top down: one window, not the whole folder.
        let searches = BIG_SEARCHES.load(std::sync::atomic::Ordering::Relaxed);
        let latest = s.uids_latest(2000).await.unwrap();
        assert_eq!(latest, (BIG_LAST - 1999..=BIG_LAST).collect::<Vec<_>>());
        assert!(BIG_SEARCHES.load(std::sync::atomic::Ordering::Relaxed) - searches <= 2);
        assert_eq!(s.select("INBOX").await.unwrap().uid_validity, 7, "still in step");
    }

    /// Gmail's FETCH with X-GM-* items: labels (quoted, atoms, modified
    /// UTF-7), ids, capabilities; a label sent as a literal fails the FETCH
    /// and drops the session, and the same message reads without labels.
    #[tokio::test]
    async fn gmail_meta_and_a_label_literal() {
        let port = hostile(|line, tag| {
            if line.contains("CAPABILITY") {
                return format!("* CAPABILITY IMAP4rev1 X-GM-EXT-1 UIDPLUS\r\n{tag} OK\r\n").into_bytes();
            }
            if line.contains("UID FETCH 5 ") && line.contains("X-GM-LABELS") {
                return format!("* 2 FETCH (UID 5 X-GM-MSGID 7 X-GM-LABELS (\\Inbox {{5}}\r\nab\"cd))\r\n{tag} OK\r\n").into_bytes();
            }
            if line.contains("UID FETCH") {
                let uid = if line.contains("UID FETCH 5 ") { 5 } else { 4 };
                let labels = if line.contains("X-GM-LABELS") { " X-GM-LABELS (\\Inbox \"Work stuff\" R&AOQ-kningar \\Important)" } else { "" };
                let head = "Message-ID: <a@x.example>\r\nFrom: B <b@x.example>\r\nSubject: Hi\r\n\r\n";
                return format!(
                    "* 1 FETCH (UID {uid} RFC822.SIZE 120 INTERNALDATE \"01-Feb-2026 10:00:00 +0100\" FLAGS (\\Seen) X-GM-MSGID 1278455344230334865 X-GM-THRID 1266894439832287888{labels} BODY[HEADER.FIELDS (MESSAGE-ID DATE FROM SUBJECT)] {{{}}}\r\n{head})\r\n{tag} OK\r\n",
                    head.len()
                )
                .into_bytes();
            }
            format!("{tag} OK\r\n").into_bytes()
        })
        .await;
        let mut s = session_to(port).await;
        assert!(s.capabilities().await.unwrap().contains(&"X-GM-EXT-1".to_string()));
        s.examine("[Gmail]/All Mail").await.unwrap();
        let m = s.fetch_gmail_meta(&[4], true).await.unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].msgid, m[0].thrid), (Some(1278455344230334865), Some(1266894439832287888)));
        assert_eq!(m[0].labels.as_deref(), Some(&["\\Inbox".to_string(), "Work stuff".into(), "R&AOQ-kningar".into(), "\\Important".into()][..]));
        assert_eq!((m[0].meta.uid, m[0].meta.size, m[0].meta.message_id.as_deref()), (4, 120, Some("<a@x.example>")));
        assert_eq!(m[0].meta.flags, vec!["\\Seen".to_string()]);

        assert!(s.fetch_gmail_meta(&[5], true).await.is_err());
        assert!(s.examine("[Gmail]/All Mail").await.is_err(), "the session is dropped");
        let mut s = session_to(port).await;
        s.examine("[Gmail]/All Mail").await.unwrap();
        let m = s.fetch_gmail_meta(&[5], false).await.unwrap();
        assert_eq!((m[0].meta.uid, m[0].labels.clone()), (5, None));
    }

    /// Gmail's lockout at login is not a wrong password.
    #[tokio::test]
    async fn a_locked_gmail_login_is_not_a_wrong_password() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let (r, mut w) = tokio::io::split(sock);
            let mut lines = BufReader::new(r).lines();
            w.write_all(b"* OK ready\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let tag = line.split(' ').next().unwrap_or("").to_string();
                let _ = w.write_all(format!("{tag} NO [ALERT] Account exceeded command or bandwidth limits. (Failure)\r\n").as_bytes()).await;
            }
        });
        let c = RealConnector { policy: NetPolicy { allowed_ports: vec![port], allow_private: true, allow_plain: true, extra_ca: None }, max_literal: 1 << 20 };
        let login = RemoteLogin { host: "127.0.0.1".into(), port, security: Security::Plain, username: "u".into(), password: "p".into(), xoauth2: false };
        let e = c.connect(&login).await.err().unwrap();
        assert_eq!(e.code, super::super::codes::PROTOCOL);
        assert!(super::super::import::is_lockout(&e));
    }

    /// The production limit for a body: FETCH_MAX_MESSAGE_MB (50) + 1 MiB.
    const BODY_LIMIT: u64 = (50 << 20) + (1 << 20);

    async fn fails_fast<T>(f: impl std::future::Future<Output = Result<T, FetchError>>) {
        let started = std::time::Instant::now();
        assert!(f.await.is_err());
        assert!(started.elapsed() < Duration::from_secs(5), "failed at once, not after a timeout");
    }

    /// `{0000…0536000000}`: leading zeros do not hide the length.
    #[tokio::test]
    async fn a_literal_with_leading_zeros_fails_at_once() {
        let port = hostile(|_, _| b"* 1 FETCH (UID 5 BODY[]<0> {0000000000000000000000000536000000}\r\n".to_vec()).await;
        let mut s = session_with(port, BODY_LIMIT).await;
        s.select("INBOX").await.unwrap();
        fails_fast(s.fetch_raw(5, 50 << 20)).await;
    }

    /// `* OK hello {64}` is text to imap-proto, not a literal: the real large
    /// literal on the next line is caught by the patched async-imap even though
    /// the byte guard skips over it.
    #[tokio::test]
    async fn a_fake_literal_cannot_hide_a_real_one() {
        let port = hostile(|_, _| {
            let real = b"* 1 FETCH (UID 5 BODY[]<0> {536000000}\r\n".to_vec();
            let mut out = format!("* OK hello {{{}}}\r\n", real.len()).into_bytes();
            out.extend(real);
            out
        })
        .await;
        let mut s = session_with(port, BODY_LIMIT).await;
        s.select("INBOX").await.unwrap();
        fails_fast(s.fetch_raw(5, 50 << 20)).await;
    }

    /// A 51 MB literal (under the body limit) in answer to commands that are
    /// not a body FETCH: their own, small limit applies.
    #[tokio::test]
    async fn a_large_literal_in_list_select_or_idle_fails_at_once() {
        const BIG: &str = "{53000000}";
        let port = hostile(|line, tag| {
            if line.contains(" LIST ") {
                format!("* LIST () \"/\" {BIG}\r\n").into_bytes()
            } else {
                format!("{tag} OK\r\n").into_bytes()
            }
        })
        .await;
        let mut s = session_with(port, BODY_LIMIT).await;
        fails_fast(s.list_folders()).await;

        let port = hostile(|line, _| {
            if line.contains(" SELECT ") {
                // An unsolicited FETCH with a literal, in the middle of SELECT's answers.
                format!("*!* 3 EXISTS\r\n* 1 FETCH (BODY[] {BIG}\r\n").into_bytes()
            } else {
                b"*!".to_vec()
            }
        })
        .await;
        let mut s = session_with(port, BODY_LIMIT).await;
        fails_fast(s.select("INBOX")).await;

        let port = hostile(|line, tag| {
            if line.contains("CAPABILITY") {
                format!("* CAPABILITY IMAP4rev1 IDLE\r\n{tag} OK\r\n").into_bytes()
            } else if line.ends_with("IDLE") {
                format!("+ idling\r\n* 1 FETCH (BODY[] {BIG}\r\n").into_bytes()
            } else {
                format!("{tag} OK\r\n").into_bytes()
            }
        })
        .await;
        let mut s = session_with(port, BODY_LIMIT).await;
        s.select("INBOX").await.unwrap();
        let wake = Notify::new();
        fails_fast(s.idle(Duration::from_secs(60), &wake)).await;
    }

    /// The patched async-imap refuses the response before growing its buffer
    /// (the bound on what is allocated, checked through its test hook).
    #[tokio::test]
    async fn the_buffer_is_not_grown_for_a_refused_response() {
        use tokio::io::AsyncWriteExt;
        for wire in [
            &b"* 1 FETCH (BODY[] {536000000}\r\n"[..],
            b"* 1 FETCH (BODY[] {0000000000000000000000000536000000}\r\n",
            b"* OK hello {38}\r\n* 1 FETCH (UID 5 BODY[]<0> {536000000}\r\n",
        ] {
            let (client_end, mut server) = tokio::io::duplex(1 << 16);
            server.write_all(wire).await.unwrap();
            let mut client = async_imap::Client::new(client_end);
            let limit = Arc::new(AtomicUsize::new(1 << 20));
            client.set_response_limit(limit);
            let mut result = Ok(None);
            for _ in 0..3 {
                result = tokio::time::timeout(Duration::from_secs(2), client.read_response()).await.unwrap();
                if result.is_err() {
                    break;
                }
            }
            assert!(result.is_err(), "{:?}", String::from_utf8_lossy(wire));
            assert!(client.buffer_capacity() <= 64 << 10, "grew to {}", client.buffer_capacity());
        }
    }
}
