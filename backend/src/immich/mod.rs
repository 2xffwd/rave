//! Immich (issue #99): a user's own Immich server, browsed from Files
//! (*From elsewhere → Immich*). Nothing is mirrored: the timeline, albums,
//! search, thumbnails and originals are read from Immich when they are shown,
//! through Rave, with the user's API key (never sent to the browser).
//!
//! - One account per user (V151 `immich_account`): the address and the key
//!   sealed ([`SecretBox`], key file `immich.key`), with what the key may do
//!   and the server's version as read when it was connected.
//! - The key is checked with `GET /api/api-keys/me`, which needs no
//!   permission and names the key's own. Rave needs `asset.read` and
//!   `asset.view` ([`REQUIRED`]); `asset.download` ([`DOWNLOAD`]) for Save to
//!   Files, attaching, downloading and quick edits; `album.read`
//!   ([`ALBUMS`]) for albums. A key with Immich's `all` works, and is shown
//!   as broader than needed.
//! - Read-only towards Immich: nothing is uploaded, changed or deleted there.
//! - Targets: public hosts over https; private ones (the usual LAN server)
//!   only when the administrator lists them in `IMMICH_ALLOWED_PRIVATE_HOSTS`
//!   (same format and rules as `CALENDAR_ALLOWED_PRIVATE_HOSTS`,
//!   `calendar::http`; plain http only to listed hosts). Redirects are not
//!   followed. Errors never carry the address or the key.
//! - Only with Files (`FILES_ENABLED`), never in DEMO_MODE.
//!
//! Tested against Immich 3.4; the endpoints used are stable since Immich 2.
//! Search pages: Immich 3.2 deprecated `page` for `cursor` (and refuses a
//! cursor together with the deprecated `order`), so Rave sends neither
//! `order` nor dates and follows whichever of `nextCursor` / `nextPage` the
//! server answers with ([`next_token`]).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::calendar::http::{PolicyResolver, PrivateHosts, codes as fetch_codes};
use crate::secret_box::SecretBox;

#[cfg(test)]
pub(crate) mod tests;

/// What the key must be allowed: list and search assets, see thumbnails.
pub const REQUIRED: &[&str] = &["asset.read", "asset.view"];
/// Originals: Save to Files, attach, download, quick edit.
pub const DOWNLOAD: &str = "asset.download";
/// Albums.
pub const ALBUMS: &str = "album.read";
/// Immich's permission for everything.
pub const ALL: &str = "all";

/// Assets on one page at most.
pub const MAX_PAGE: u32 = 200;
/// Largest JSON answer read (a page of assets with EXIF, the album list).
pub const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
/// Largest thumbnail or preview read.
pub const MAX_THUMB_BYTES: usize = 16 * 1024 * 1024;
/// Longest address accepted.
pub const MAX_URL_LEN: usize = 2048;
/// Longest API key accepted (Immich's are 40-odd characters).
pub const MAX_KEY_LEN: usize = 512;
/// Longest search text sent.
pub const MAX_QUERY_CHARS: usize = 500;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A JSON request or a thumbnail, start to end.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// An original (it may be a long video): no next bytes for this long fails.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// How long Settings waits for Immich when it checks the key.
pub const KEY_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Why a stored account does not work ([`Immich::problem`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export, rename = "ImmichProblem"))]
pub enum Problem {
    /// Immich no longer takes the key (deleted or expired): a new key.
    KeyRejected,
    /// The address is no longer allowed (IMMICH_ALLOWED_PRIVATE_HOSTS).
    AddressRefused,
    /// The stored address and key do not open here (another `immich.key`,
    /// or the data directory moved): connect again.
    Unreadable,
    /// Immich did not answer in time, or not as Immich (may pass).
    Unreachable,
}

/// Why a request to Immich failed. Never the address or the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The address is not one Rave may reach: `bad_url`, `refused`,
    /// `http_not_allowed` (as `calendar::http::codes`).
    Url(&'static str),
    /// Immich does not know the key (401).
    BadKey,
    /// The key lacks a permission (403); Immich's name for it when it says.
    Missing(String),
    /// No such asset or album, or not one this key may see.
    NotFound,
    /// The server could not be reached or answered with an error: `connect`,
    /// `timeout`, `tls`, `refused`, `redirect`, `status <n>`.
    Unreachable(String),
    /// The answer is not what an Immich server sends (another server there).
    NotImmich,
    /// More bytes than allowed.
    TooLarge,
}

/// The user's connection: the server's address (without `/api`) and the key.
#[derive(Clone)]
pub struct Conn {
    pub base: url::Url,
    pub key: String,
}

impl std::fmt::Debug for Conn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conn").field("host", &display_host(&self.base)).finish_non_exhaustive()
    }
}

/// The Immich client: a guarded HTTP client, the private-hosts policy and
/// the key that seals the stored address and API key.
pub struct Immich {
    client: reqwest::Client,
    /// Originals: no overall time limit (a long video), a read timeout instead.
    stream_client: reqwest::Client,
    policy: Arc<PrivateHosts>,
    secrets: SecretBox,
}

static GLOBAL: OnceLock<Arc<Immich>> = OnceLock::new();

/// The service, when Files is on and not in the demo.
pub fn global() -> Option<&'static Arc<Immich>> {
    GLOBAL.get()
}

/// Set up the service (with FILES_ENABLED, not in DEMO_MODE).
pub fn init(config: &crate::config::AppConfig) -> Result<(), String> {
    if config.demo.mode || !config.files_enabled {
        return Ok(());
    }
    let policy = PrivateHosts::parse_for(&config.immich_allowed_private_hosts, "IMMICH_ALLOWED_PRIVATE_HOSTS")?;
    if !policy.is_empty() {
        tracing::info!("Immich servers may be on the private hosts in IMMICH_ALLOWED_PRIVATE_HOSTS");
    }
    let key = crate::link_proxy::load_or_create_key_file(&config.data_dir, "immich.key")?;
    let _ = GLOBAL.set(Arc::new(Immich::new(policy, &key)?));
    Ok(())
}

/// The service for the router tests: private hosts on 127.0.0.1 allowed.
#[cfg(test)]
pub fn install_for_tests() -> &'static Arc<Immich> {
    GLOBAL.get_or_init(|| Arc::new(Immich::new(PrivateHosts::parse_for("127.0.0.1/32", "IMMICH_ALLOWED_PRIVATE_HOSTS").unwrap(), &[5u8; 32]).unwrap()))
}

fn aad(user: &str, field: &str) -> String {
    format!("immich|{user}|{field}")
}

/// `scheme://host[:port]` of an address (its path may be private).
pub fn display_host(url: &url::Url) -> String {
    crate::webhooks::url_display(url)
}

/// What the user typed as the server's address, made the base Rave adds
/// `/api/...` to: spaces and trailing slashes gone, and a trailing `/api`
/// (the address of the API, as Immich's apps show it) left out.
pub fn base_of(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches('/').to_string();
    if s.to_ascii_lowercase().ends_with("/api") {
        s.truncate(s.len() - 4);
    }
    s.trim_end_matches('/').to_string()
}

impl Immich {
    pub fn new(policy: PrivateHosts, file_key: &[u8]) -> Result<Self, String> {
        let policy = Arc::new(policy);
        let build = |timeout: Option<Duration>| {
            let mut b = crate::net_guard::guarded_client()
                .dns_resolver(Arc::new(PolicyResolver::new(Arc::clone(&policy))))
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
                .min_tls_version(reqwest::tls::Version::TLS_1_2)
                .user_agent(concat!("Rave/", env!("CARGO_PKG_VERSION")));
            b = match timeout {
                Some(t) => b.timeout(t),
                None => b.read_timeout(READ_TIMEOUT),
            };
            b.build().map_err(|e| format!("Immich HTTP client: {e}"))
        };
        Ok(Immich {
            client: build(Some(REQUEST_TIMEOUT))?,
            stream_client: build(None)?,
            policy,
            secrets: SecretBox::derive(file_key, "immich-secret", false),
        })
    }

    /// Whether the administrator listed private hosts (the settings say so).
    pub fn allows_private(&self) -> bool {
        !self.policy.is_empty()
    }

    /// Check an address before it is stored or used: https to a public
    /// host, or a host in IMMICH_ALLOWED_PRIVATE_HOSTS (http allowed there);
    /// no credentials, query or fragment. Names are checked again on every
    /// connect.
    pub fn check_url(&self, raw: &str) -> Result<url::Url, Fail> {
        let base = base_of(raw);
        if base.len() > MAX_URL_LEN {
            return Err(Fail::Url(fetch_codes::BAD_URL));
        }
        let lower = base.to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return Err(Fail::Url(fetch_codes::BAD_URL));
        }
        let url = crate::calendar::http::check_url(&self.policy, &base).map_err(|f| Fail::Url(f.code))?;
        if url.query().is_some() || url.fragment().is_some() {
            return Err(Fail::Url(fetch_codes::BAD_URL));
        }
        Ok(url)
    }

    pub fn seal(&self, user: &str, field: &str, plain: &str) -> Vec<u8> {
        self.secrets.seal(&aad(user, field), plain.as_bytes())
    }

    pub fn open(&self, user: &str, field: &str, sealed: &[u8]) -> Option<String> {
        self.secrets.open(&aad(user, field), sealed).and_then(|(p, _)| String::from_utf8(p).ok())
    }

    /// The stored account as a connection, or `None` when it does not open
    /// (another key file) or its address is no longer allowed.
    pub fn conn_of(&self, user: &str, stored: &Stored) -> Option<Conn> {
        self.conn_state(user, stored).ok()
    }

    /// [`Self::conn_of`], saying why not: [`Problem::Unreadable`] (another
    /// key file, or the data directory moved: the user is in the seal) or
    /// [`Problem::AddressRefused`] (IMMICH_ALLOWED_PRIVATE_HOSTS changed).
    pub fn conn_state(&self, user: &str, stored: &Stored) -> Result<Conn, Problem> {
        let url = self.open(user, "url", &stored.url_sealed).ok_or(Problem::Unreadable)?;
        let key = self.open(user, "key", &stored.key_sealed).ok_or(Problem::Unreadable)?;
        let base = self.check_url(&url).map_err(|_| Problem::AddressRefused)?;
        Ok(Conn { base, key })
    }

    /// Whether the stored account still works: it opens, its address is
    /// allowed and (with `ask`) Immich still takes the key, asked with a
    /// short time limit ([`KEY_CHECK_TIMEOUT`]). `None`: it works (or
    /// Immich answered something else, which use will show).
    pub async fn problem(&self, user: &str, stored: &Stored, ask: bool) -> Option<Problem> {
        let conn = match self.conn_state(user, stored) {
            Ok(c) => c,
            Err(p) => return Some(p),
        };
        if !ask {
            return None;
        }
        match tokio::time::timeout(KEY_CHECK_TIMEOUT, self.key_info(&conn)).await {
            Ok(Ok(_)) => None,
            Ok(Err(Fail::BadKey)) => Some(Problem::KeyRejected),
            Ok(Err(Fail::Url(_))) => Some(Problem::AddressRefused),
            Ok(Err(Fail::Unreachable(_) | Fail::NotImmich)) | Err(_) => Some(Problem::Unreachable),
            Ok(Err(_)) => None,
        }
    }

    fn api(conn: &Conn, path: &str) -> Result<url::Url, Fail> {
        let mut base = conn.base.as_str().trim_end_matches('/').to_string();
        base.push_str("/api");
        base.push_str(path);
        url::Url::parse(&base).map_err(|_| Fail::Url(fetch_codes::BAD_URL))
    }

    async fn send(&self, conn: &Conn, req: reqwest::RequestBuilder) -> Result<reqwest::Response, Fail> {
        // The address again (a redirect is never followed, but the name may
        // resolve elsewhere now: the resolver checks that on connect).
        self.check_url(conn.base.as_str())?;
        let resp = req.header("x-api-key", &conn.key).send().await.map_err(|e| classify(&e))?;
        if resp.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(missing_permission(resp).await);
        }
        status_fail(resp.status())?;
        Ok(resp)
    }

    async fn get_json(&self, conn: &Conn, path: &str) -> Result<Value, Fail> {
        let url = Self::api(conn, path)?;
        let resp = self.send(conn, self.client.get(url).header(reqwest::header::ACCEPT, "application/json")).await?;
        read_json(resp).await
    }

    async fn post_json(&self, conn: &Conn, path: &str, body: &Value) -> Result<Value, Fail> {
        let url = Self::api(conn, path)?;
        let resp = self.send(conn, self.client.post(url).header(reqwest::header::ACCEPT, "application/json").json(body)).await?;
        read_json(resp).await
    }

    /// The key's name and permissions (`GET /api/api-keys/me`). A server
    /// that is not Immich answers something else: [`Fail::NotImmich`].
    pub async fn key_info(&self, conn: &Conn) -> Result<KeyInfo, Fail> {
        let v = self.get_json(conn, "/api-keys/me").await.map_err(|f| if f == Fail::NotFound { Fail::NotImmich } else { f })?;
        let permissions = v["permissions"].as_array().ok_or(Fail::NotImmich)?.iter().filter_map(|p| p.as_str().map(str::to_string)).collect();
        Ok(KeyInfo { name: v["name"].as_str().unwrap_or_default().to_string(), permissions })
    }

    /// The server's version and whether it has smart search (both answered
    /// without a key; best effort: unknown is empty and false).
    pub async fn server_info(&self, conn: &Conn) -> (String, bool) {
        let version = match self.get_json(conn, "/server/version").await {
            Ok(v) => match (v["major"].as_u64(), v["minor"].as_u64(), v["patch"].as_u64()) {
                (Some(a), Some(b), Some(c)) => format!("{a}.{b}.{c}"),
                _ => String::new(),
            },
            Err(_) => String::new(),
        };
        let smart = matches!(self.get_json(conn, "/server/features").await, Ok(v) if v["smartSearch"].as_bool() == Some(true));
        (version, smart)
    }

    /// One page of assets, newest first ([`Search`]): smart search for
    /// words when the server has it (`smart`), else by file name.
    pub async fn search(&self, conn: &Conn, s: &Search, smart: bool) -> Result<AssetsPage, Fail> {
        let (path, body) = search_request(s, smart);
        let v = self.post_json(conn, path, &body).await?;
        let smart_used = path == "/search/smart";
        page_of(&v, smart_used)
    }

    /// The albums the key may read (own and shared), newest change first.
    pub async fn albums(&self, conn: &Conn) -> Result<Vec<ImmichAlbum>, Fail> {
        let v = self.get_json(conn, "/albums").await?;
        let list = v.as_array().ok_or(Fail::NotImmich)?;
        let mut out: Vec<ImmichAlbum> = list.iter().filter_map(album_of).collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.updated));
        Ok(out)
    }

    /// One asset's thumbnail (`thumbnail`, about 250 px, WebP) or preview
    /// (`preview`, about 1440 px, JPEG): its bytes and type.
    pub async fn thumbnail(&self, conn: &Conn, id: &str, size: ThumbSize) -> Result<(Vec<u8>, String), Fail> {
        let mut url = Self::api(conn, &format!("/assets/{}/thumbnail", checked_id(id)?))?;
        url.query_pairs_mut().append_pair("size", size.as_str());
        let resp = self.send(conn, self.client.get(url)).await?;
        let mime = content_type(&resp);
        if !THUMB_TYPES.contains(&mime.as_str()) {
            return Err(Fail::NotImmich);
        }
        let bytes = read_limited(resp, MAX_THUMB_BYTES).await?;
        Ok((bytes, mime))
    }

    /// An asset's original as it streams (`range`: the browser's `Range`).
    /// The answer is 200 or 206.
    pub async fn original(&self, conn: &Conn, id: &str, range: Option<&str>) -> Result<reqwest::Response, Fail> {
        let url = Self::api(conn, &format!("/assets/{}/original", checked_id(id)?))?;
        let mut req = self.stream_client.get(url);
        if let Some(r) = range.filter(|r| valid_range(r)) {
            req = req.header(reqwest::header::RANGE, r);
        }
        self.send(conn, req).await
    }

    /// An asset's original in memory (a picture to edit), at most `max` bytes:
    /// its bytes, its type, and its file name when Immich gives one.
    pub async fn original_bytes(&self, conn: &Conn, id: &str, max: u64) -> Result<(Vec<u8>, String, Option<String>), Fail> {
        let resp = self.original(conn, id, None).await?;
        if resp.content_length().is_some_and(|n| n > max) {
            return Err(Fail::TooLarge);
        }
        let mime = content_type(&resp);
        let name = resp.headers().get(reqwest::header::CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()).and_then(disposition_name);
        let bytes = read_limited(resp, usize::try_from(max).unwrap_or(usize::MAX)).await?;
        Ok((bytes, mime, name))
    }

    /// One asset (its name and type, before its original is saved).
    pub async fn asset(&self, conn: &Conn, id: &str) -> Result<ImmichAsset, Fail> {
        let v = self.get_json(conn, &format!("/assets/{}", checked_id(id)?)).await?;
        asset_of(&v).ok_or(Fail::NotImmich)
    }
}

/// The key's name and permissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    pub name: String,
    pub permissions: Vec<String>,
}

impl KeyInfo {
    fn has(&self, p: &str) -> bool {
        self.permissions.iter().any(|x| x == p || x == ALL)
    }

    /// The required permissions the key lacks.
    pub fn missing_required(&self) -> Vec<String> {
        REQUIRED.iter().filter(|p| !self.has(p)).map(|p| p.to_string()).collect()
    }
}

/// What the stored permissions allow.
pub fn may(permissions: &str, p: &str) -> bool {
    permissions.split_whitespace().any(|x| x == p || x == ALL)
}

/// `thumbnail` or `preview`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbSize {
    Thumbnail,
    Preview,
}

impl ThumbSize {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        match s.unwrap_or("thumbnail") {
            "thumbnail" => Some(Self::Thumbnail),
            "preview" => Some(Self::Preview),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Thumbnail => "thumbnail",
            Self::Preview => "preview",
        }
    }
}

/// Types a thumbnail or preview may have.
const THUMB_TYPES: &[&str] = &["image/webp", "image/jpeg", "image/png", "image/avif"];

/// An Immich id (a UUID), or [`Fail::NotFound`]: nothing else goes into a path.
pub fn checked_id(id: &str) -> Result<&str, Fail> {
    let ok = id.len() == 36
        && id.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() });
    if ok { Ok(id) } else { Err(Fail::NotFound) }
}

/// `bytes=<start>-[<end>]` (one range), as the browser sends for media.
fn valid_range(r: &str) -> bool {
    let Some(spec) = r.strip_prefix("bytes=") else { return false };
    r.len() <= 64 && !spec.contains(',') && spec.split_once('-').is_some_and(|(a, b)| a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit()) && !(a.is_empty() && b.is_empty()))
}

fn content_type(resp: &reqwest::Response) -> String {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default()
}

/// The file name of `inline; filename*=UTF-8''IMG_1234.jpg` (or `filename="..."`).
fn disposition_name(v: &str) -> Option<String> {
    for part in v.split(';').map(str::trim) {
        if let Some(enc) = part.strip_prefix("filename*=") {
            let raw = enc.split_once("''").map_or(enc, |(_, n)| n);
            if let Ok(n) = percent_decode(raw) {
                return Some(n).filter(|n| !n.is_empty());
            }
        }
    }
    v.split(';').map(str::trim).find_map(|p| p.strip_prefix("filename=")).map(|n| n.trim_matches('"').to_string()).filter(|n| !n.is_empty())
}

fn percent_decode(s: &str) -> Result<String, ()> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3).ok_or(())?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| ())?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

/// An error status as a [`Fail`] (403 is read for its permission first).
fn status_fail(s: reqwest::StatusCode) -> Result<(), Fail> {
    if s.is_success() {
        return Ok(());
    }
    Err(match s.as_u16() {
        401 => Fail::BadKey,
        403 => Fail::Missing(String::new()),
        // Immich answers a missing (or not shared) asset with 400 "Not found or no ... access".
        400 | 404 => Fail::NotFound,
        300..=399 => Fail::Unreachable("redirect".into()),
        n => Fail::Unreachable(format!("status {n}")),
    })
}

/// [`status_fail`]'s 403 with the permission Immich names
/// (`Missing required permission: asset.download`).
fn missing_from(body: &Value) -> Option<String> {
    let msg = body["message"].as_str()?;
    let p = msg.strip_prefix("Missing required permission: ")?.trim();
    (!p.is_empty() && p.len() <= 64 && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_')).then(|| p.to_string())
}

/// A response's body as it streams (an original passed on or saved). A
/// failure's text says only why (`timeout`, `connect`, ...): reqwest's own
/// carries the request's address, whose path may be private.
pub fn body_stream(resp: reqwest::Response) -> impl futures::Stream<Item = Result<axum::body::Bytes, std::io::Error>> + Send + Unpin + 'static {
    Box::pin(futures::stream::unfold(Some(resp), |r| async move {
        let mut r = r?;
        match r.chunk().await {
            Ok(Some(c)) => Some((Ok(c), Some(r))),
            Ok(None) => None,
            // Nothing more after a failure.
            Err(e) => Some((Err(stream_error(&e)), None)),
        }
    }))
}

/// A body that broke off, without the address.
fn stream_error(e: &reqwest::Error) -> std::io::Error {
    let why = match classify(e) {
        Fail::Unreachable(w) => w,
        Fail::Url(code) => code.to_string(),
        _ => "connect".to_string(),
    };
    let why = if e.is_body() || e.is_decode() { "body".to_string() } else { why };
    std::io::Error::other(format!("Immich: the original broke off ({why})"))
}

async fn read_limited(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, Fail> {
    let mut out = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(c)) => {
                if out.len() + c.len() > max {
                    return Err(Fail::TooLarge);
                }
                out.extend_from_slice(&c);
            }
            Ok(None) => return Ok(out),
            Err(e) => return Err(classify(&e)),
        }
    }
}

async fn read_json(resp: reqwest::Response) -> Result<Value, Fail> {
    let bytes = read_limited(resp, MAX_JSON_BYTES).await?;
    serde_json::from_slice(&bytes).map_err(|_| Fail::NotImmich)
}

fn classify(e: &reqwest::Error) -> Fail {
    let mut chain = String::new();
    let mut cur: Option<&dyn std::error::Error> = std::error::Error::source(e);
    while let Some(x) = cur {
        chain.push_str(&x.to_string());
        chain.push(' ');
        cur = x.source();
    }
    if chain.contains(crate::calendar::http::REFUSED_MARK) {
        return Fail::Url(fetch_codes::REFUSED);
    }
    if e.is_timeout() {
        return Fail::Unreachable("timeout".into());
    }
    let lower = chain.to_ascii_lowercase();
    if lower.contains("certificate") || lower.contains("tls") {
        return Fail::Unreachable("tls".into());
    }
    Fail::Unreachable("connect".into())
}

// ---------------------------------------------------------------------------
// Searching
// ---------------------------------------------------------------------------

/// What to list: words (smart search, else the file name), one album,
/// pictures or videos only, and where the last page ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    pub q: Option<String>,
    pub album: Option<String>,
    /// `image` or `video`.
    pub media: Option<String>,
    /// [`next_token`] of the page before.
    pub next: Option<String>,
    pub size: u32,
}

/// The request for a search: its path and body.
pub fn search_request(s: &Search, smart: bool) -> (&'static str, Value) {
    let size = s.size.clamp(1, MAX_PAGE);
    let mut body = json!({ "size": size, "withExif": true });
    let q: Option<String> = s.q.as_deref().map(str::trim).filter(|q| !q.is_empty()).map(|q| q.chars().take(MAX_QUERY_CHARS).collect());
    let path = match &q {
        Some(q) if smart => {
            body["query"] = json!(q);
            "/search/smart"
        }
        Some(q) => {
            body["originalFileName"] = json!(q);
            "/search/metadata"
        }
        None => "/search/metadata",
    };
    if let Some(a) = s.album.as_deref().and_then(|a| checked_id(a).ok()) {
        body["albumIds"] = json!([a]);
    }
    match s.media.as_deref() {
        Some("image") => body["type"] = json!("IMAGE"),
        Some("video") => body["type"] = json!("VIDEO"),
        _ => {}
    }
    match s.next.as_deref() {
        Some(n) if n.starts_with("p:") => {
            if let Ok(p) = n[2..].parse::<u32>()
                && p > 1
            {
                body["page"] = json!(p);
            }
        }
        // Smart search pages by number only.
        Some(n) if n.starts_with("c:") && path == "/search/metadata" && n.len() > 2 => body["cursor"] = json!(&n[2..]),
        _ => {}
    }
    (path, body)
}

/// Where the next page starts: `c:<cursor>` when Immich gives a cursor,
/// else `p:<page>`; `None` at the end.
pub fn next_token(assets: &Value) -> Option<String> {
    if let Some(c) = assets["nextCursor"].as_str().filter(|c| !c.is_empty()) {
        return Some(format!("c:{c}"));
    }
    match &assets["nextPage"] {
        Value::String(p) if p.parse::<u32>().is_ok() => Some(format!("p:{p}")),
        Value::Number(n) => n.as_u64().map(|p| format!("p:{p}")),
        _ => None,
    }
}

/// A page of assets as Immich answers a search.
fn page_of(v: &Value, smart: bool) -> Result<AssetsPage, Fail> {
    let assets = &v["assets"];
    let items = assets["items"].as_array().ok_or(Fail::NotImmich)?;
    Ok(AssetsPage { items: items.iter().filter_map(asset_of).collect(), next: next_token(assets), smart })
}

fn seconds(v: &Value) -> Option<i64> {
    v.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp())
}

/// An asset as Rave lists it; `None` for one without an id or in the trash.
pub fn asset_of(v: &Value) -> Option<ImmichAsset> {
    let id = checked_id(v["id"].as_str()?).ok()?.to_string();
    if v["isTrashed"].as_bool() == Some(true) {
        return None;
    }
    let media = match v["type"].as_str().unwrap_or_default() {
        "IMAGE" => "image",
        "VIDEO" => "video",
        _ => "other",
    };
    let filename = crate::files::names::sanitize(v["originalFileName"].as_str().unwrap_or_default(), if media == "video" { "video" } else { "photo" });
    let sent = v["originalMimeType"].as_str().filter(|m| !m.is_empty());
    let content_type = crate::files::kinds::mime_for(&filename, sent);
    let date = seconds(&v["fileCreatedAt"]).or_else(|| seconds(&v["localDateTime"])).or_else(|| seconds(&v["createdAt"])).unwrap_or(0);
    let version = v["thumbhash"].as_str().filter(|t| !t.is_empty()).or_else(|| v["updatedAt"].as_str()).unwrap_or_default();
    Some(ImmichAsset {
        file_type: crate::files::kinds::kind_of(&filename, &content_type).to_string(),
        id,
        filename,
        content_type,
        media: media.to_string(),
        date,
        width: v["width"].as_u64().and_then(|w| u32::try_from(w).ok()),
        height: v["height"].as_u64().and_then(|h| u32::try_from(h).ok()),
        size: v["exifInfo"]["fileSizeInByte"].as_u64().unwrap_or(0),
        favorite: v["isFavorite"].as_bool().unwrap_or(false),
        version: version.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | ':' | '.')).take(64).collect(),
    })
}

fn album_of(v: &Value) -> Option<ImmichAlbum> {
    let id = checked_id(v["id"].as_str()?).ok()?.to_string();
    Some(ImmichAlbum {
        id,
        name: v["albumName"].as_str().unwrap_or_default().chars().take(200).collect(),
        count: v["assetCount"].as_u64().unwrap_or(0),
        cover: v["albumThumbnailAssetId"].as_str().and_then(|c| checked_id(c).ok()).map(str::to_string),
        shared: v["shared"].as_bool().unwrap_or(false),
        start: seconds(&v["startDate"]),
        end: seconds(&v["endDate"]),
        updated: seconds(&v["lastModifiedAssetTimestamp"]).or_else(|| seconds(&v["updatedAt"])).unwrap_or(0),
    })
}

/// A photo or video in Immich.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichAsset {
    /// Immich's id (a UUID).
    pub id: String,
    pub filename: String,
    pub content_type: String,
    /// `docs`, `sheets`, ..., `images`, `other` (as Files says).
    pub file_type: String,
    /// `image`, `video` or `other`.
    pub media: String,
    /// When it was taken (or made), seconds.
    pub date: i64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Bytes of the original (0: not known).
    pub size: u64,
    pub favorite: bool,
    /// Changes when Immich makes new thumbnails (pass as `v` to the thumbnail).
    pub version: String,
}

/// An Immich album.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichAlbum {
    pub id: String,
    pub name: String,
    pub count: u64,
    /// The asset whose thumbnail is the album's.
    pub cover: Option<String>,
    /// Shared with others, or by someone else.
    pub shared: bool,
    /// The first and last photo's dates, seconds.
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// Its last change, seconds (newest first).
    pub updated: i64,
}

/// A page of assets.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetsPage {
    pub items: Vec<ImmichAsset>,
    pub next: Option<String>,
    /// Found by smart search.
    pub smart: bool,
}

// ---------------------------------------------------------------------------
// The stored account
// ---------------------------------------------------------------------------

/// The `immich_account` row.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub url_sealed: Vec<u8>,
    pub key_sealed: Vec<u8>,
    pub host: String,
    pub key_name: String,
    /// Space-separated.
    pub permissions: String,
    pub version: String,
    pub smart_search: bool,
    pub connected_at: i64,
    pub checked_at: i64,
}

pub fn load(c: &Connection) -> rusqlite::Result<Option<Stored>> {
    c.query_row(
        "SELECT url_sealed, key_sealed, host, key_name, permissions, version, smart_search, connected_at, checked_at FROM immich_account WHERE id = 1",
        [],
        |r| {
            Ok(Stored {
                url_sealed: r.get(0)?,
                key_sealed: r.get(1)?,
                host: r.get(2)?,
                key_name: r.get(3)?,
                permissions: r.get(4)?,
                version: r.get(5)?,
                smart_search: r.get(6)?,
                connected_at: r.get(7)?,
                checked_at: r.get(8)?,
            })
        },
    )
    .optional()
}

/// Store the account (replacing the one there; `connected_at` kept when the
/// same server is connected again).
pub fn save(c: &Connection, s: &Stored) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO immich_account (id, url_sealed, key_sealed, host, key_name, permissions, version, smart_search, connected_at, checked_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET url_sealed = excluded.url_sealed, key_sealed = excluded.key_sealed,
            connected_at = CASE WHEN host = excluded.host THEN connected_at ELSE excluded.connected_at END,
            host = excluded.host, key_name = excluded.key_name, permissions = excluded.permissions,
            version = excluded.version, smart_search = excluded.smart_search, checked_at = excluded.checked_at",
        params![s.url_sealed, s.key_sealed, s.host, s.key_name, s.permissions, s.version, s.smart_search, s.connected_at, s.checked_at],
    )?;
    Ok(())
}

pub fn delete(c: &Connection) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM immich_account WHERE id = 1", [])? > 0)
}

/// What the browser is told about the account (never the address's path or the key).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichAccountView {
    /// `https://photos.example.com` (scheme, host, port).
    pub host: String,
    pub key_name: String,
    pub permissions: Vec<String>,
    /// `asset.download`: Save to Files, attach, download and edit.
    pub can_download: bool,
    /// `album.read`: albums.
    pub can_albums: bool,
    /// The key may do everything (`all`): a narrower one is better.
    pub broad: bool,
    pub version: String,
    pub smart_search: bool,
    pub connected_at: i64,
}

impl Stored {
    pub fn view(&self) -> ImmichAccountView {
        ImmichAccountView {
            host: self.host.clone(),
            key_name: self.key_name.clone(),
            permissions: self.permissions.split_whitespace().map(str::to_string).collect(),
            can_download: may(&self.permissions, DOWNLOAD),
            can_albums: may(&self.permissions, ALBUMS),
            broad: self.permissions.split_whitespace().any(|p| p == ALL),
            version: self.version.clone(),
            smart_search: self.smart_search,
            connected_at: self.connected_at,
        }
    }
}

/// A 403 with the permission Immich names.
async fn missing_permission(resp: reqwest::Response) -> Fail {
    match read_json(resp).await {
        Ok(v) => Fail::Missing(missing_from(&v).unwrap_or_default()),
        Err(_) => Fail::Missing(String::new()),
    }
}
