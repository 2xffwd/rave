//! Privacy image proxy for remote images in mail (like Gmail's image proxy, plus
//! Apple Mail Privacy Protection style prefetching).
//!
//! - `rewrite_html` points every remote `<img src>`, `background=` attribute and CSS
//!   `url(...)` at `/api/img/...` on this server, and removes tracking pixels
//!   (1x1/hidden images and well-known open-tracking URLs) altogether.
//! - The proxy fetches the image itself: the sender never sees the reader's IP,
//!   browser, cookies or referrer. Images are cached per user on disk.
//! - `prefetch` fetches a new message's images when it is synced, before it is read.
//!   The sender then sees every message "opened" on arrival, which tells it nothing
//!   about whether or when it was actually read.
//!
//! Proxy URLs are HMAC-signed over (url, user, expiry) with the same scheme as the
//! link proxy, so the server only fetches URLs it put into a message itself. They
//! need no session: the image may be requested without the active-account header
//! (and from a saved or printed copy of the message).
//!
//! Outbound requests go through `net_guard::PrivateFilterResolver` and refuse IP
//! literals in non-public ranges, so mail cannot make the server reach the LAN.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, SystemTime};

use regex::Regex;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::link_proxy::{load_or_create_key_file, proxy_url_expiry, sign_parts};
use crate::net_guard::is_non_public_ip;

/// Largest image the proxy fetches.
pub(crate) const MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
/// A failed fetch is not retried for this long (avoids hammering dead trackers/hosts).
const NEGATIVE_TTL: Duration = Duration::from_secs(3600);
/// At most this many images are prefetched per message.
const MAX_PREFETCH_PER_MESSAGE: usize = 40;
/// A common desktop browser UA: a distinctive one would identify this proxy.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0";

pub struct ImageProxy {
    secret: Vec<u8>,
    data_dir: PathBuf,
    client: reqwest::Client,
    /// Only messages newer than this many days are prefetched on sync.
    pub prefetch_days: u32,
    prefetch_slots: Arc<Semaphore>,
    /// The images are cached under the user's directory: a deleted user's is
    /// not made again (see `crate::users::shutdown`).
    gate: Arc<crate::users::gate::UserGate>,
}

static GLOBAL: OnceLock<Arc<ImageProxy>> = OnceLock::new();

/// Make the proxy available to the HTTP route and the sync worker.
pub fn install(proxy: Arc<ImageProxy>) {
    let _ = GLOBAL.set(proxy);
}

#[cfg(test)]
thread_local! {
    static TEST_PROXY: std::cell::Cell<Option<&'static Arc<ImageProxy>>> = const { std::cell::Cell::new(None) };
}

/// Tests: a proxy for the calling thread only (a `#[tokio::test]` runs its
/// handlers on its own thread), so other tests keep seeing none.
#[cfg(test)]
pub fn install_for_this_thread(proxy: Arc<ImageProxy>) {
    let leaked: &'static Arc<ImageProxy> = Box::leak(Box::new(proxy));
    TEST_PROXY.with(|c| c.set(Some(leaked)));
}

/// The proxy, when IMAGE_PROXY_ENABLED is set.
pub fn global() -> Option<&'static Arc<ImageProxy>> {
    #[cfg(test)]
    if let Some(p) = TEST_PROXY.with(std::cell::Cell::get) {
        return Some(p);
    }
    GLOBAL.get()
}

/// A request that failed on the way (no answer, broken off): what happened,
/// without the URL (it may carry an address's hash), e.g. "timed out: ...".
fn request_failed(e: reqwest::Error) -> FetchError {
    let kind = if e.is_timeout() {
        "timed out"
    } else if e.is_connect() {
        "connect failed"
    } else {
        "request failed"
    };
    let e = e.without_url();
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    FetchError::Failed(format!("{kind}: {cause}"))
}

#[derive(Debug)]
pub enum FetchError {
    NotAllowed(String),
    Failed(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::NotAllowed(m) => write!(f, "not allowed: {m}"),
            FetchError::Failed(m) => write!(f, "failed: {m}"),
        }
    }
}

/// The answer to [`ImageProxy::fetch_page_once`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageAnswer {
    /// Where the server sends the browser (resolved against the page's URL).
    Redirect(url::Url),
    /// The start of the page (at most the bytes asked for).
    Html(Vec<u8>),
}

/// Result of rewriting one message's HTML.
pub struct Rewritten {
    pub html: String,
    /// Remote image URLs that now go through the proxy (deduplicated, in order).
    pub urls: Vec<String>,
    /// Number of tracking images removed.
    pub trackers_removed: usize,
}

impl ImageProxy {
    pub fn new(data_dir: &str, prefetch_days: u32) -> Result<Self, String> {
        let secret = load_or_create_key_file(data_dir, "image_proxy.key")?;
        let client = crate::net_guard::guarded_client()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(5))
            .user_agent(USER_AGENT)
            .build()
            .map_err(|e| format!("image proxy HTTP client: {e}"))?;
        Ok(Self {
            secret,
            data_dir: PathBuf::from(data_dir),
            client,
            prefetch_days,
            prefetch_slots: Arc::new(Semaphore::new(4)),
            gate: Arc::default(),
        })
    }

    /// Share the user gate of the database pools (see `DbPoolManager::gate`).
    pub fn with_gate(mut self, gate: Arc<crate::users::gate::UserGate>) -> Self {
        self.gate = gate;
        self
    }

    pub fn secret(&self) -> &[u8] {
        &self.secret
    }

    /// Rewrite remote images in `html` to signed proxy URLs under `{base}/api/img/`
    /// and drop tracking pixels.
    pub fn rewrite_html(&self, html: &str, user_hash: &str, base: &str) -> Rewritten {
        // Same URL for the whole day (see `proxy_url_expiry`), so the browser's
        // immutable cache of the image is used.
        let exp = proxy_url_expiry();
        rewrite_html_with(html, |url| {
            let (u, s) = sign_parts(&self.secret, url, user_hash, exp);
            format!("{base}/api/img/{user_hash}/{exp}/{s}/{u}")
        })
    }

    /// Fetch the message's images into the cache in the background (see module docs).
    pub fn prefetch(self: &Arc<Self>, user_hash: &str, html: &str) {
        let urls = rewrite_html_with(html, |u| u.to_string()).urls;
        if urls.is_empty() {
            return;
        }
        let this = Arc::clone(self);
        let user_hash = user_hash.to_string();
        tokio::spawn(async move {
            for url in urls.into_iter().take(MAX_PREFETCH_PER_MESSAGE) {
                let Ok(_permit) = this.prefetch_slots.acquire().await else { return };
                if let Err(e) = this.get(&user_hash, &url).await {
                    tracing::debug!(url = %url, error = %e, "Image prefetch failed");
                }
            }
        });
    }

    /// The image for `url`, from the cache or fetched (and cached) now.
    pub async fn get(&self, user_hash: &str, url: &str) -> Result<(Vec<u8>, String), FetchError> {
        if !is_safe_user_hash(user_hash) || self.gate.is_deleted(user_hash) {
            return Err(FetchError::NotAllowed("bad user".into()));
        }
        let (data_path, ct_path, err_path) = self.cache_paths(user_hash, url);

        if let (Ok(bytes), Ok(ct)) = (tokio::fs::read(&data_path).await, tokio::fs::read_to_string(&ct_path).await) {
            touch(&data_path);
            return Ok((bytes, ct));
        }
        if let Ok(meta) = tokio::fs::metadata(&err_path).await {
            let fresh = meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age < NEGATIVE_TTL);
            if fresh {
                return Err(FetchError::Failed("recently failed".into()));
            }
        }

        match self.fetch(url).await {
            Ok((bytes, ct)) => {
                if let Some(dir) = data_path.parent() {
                    let _ = tokio::fs::create_dir_all(dir).await;
                }
                let tmp = data_path.with_extension("tmp");
                if tokio::fs::write(&tmp, &bytes).await.is_ok()
                    && tokio::fs::write(&ct_path, &ct).await.is_ok()
                {
                    let _ = tokio::fs::rename(&tmp, &data_path).await;
                }
                let _ = tokio::fs::remove_file(&err_path).await;
                Ok((bytes, ct))
            }
            Err(e) => {
                if let Some(dir) = err_path.parent() {
                    let _ = tokio::fs::create_dir_all(dir).await;
                }
                let _ = tokio::fs::write(&err_path, e.to_string()).await;
                Err(e)
            }
        }
    }

    /// The user's directory for sender images, inside the image cache (so it
    /// is pruned with it and removed with the user). None for a deleted user.
    pub fn avatar_dir(&self, user_hash: &str) -> Option<PathBuf> {
        if !is_safe_user_hash(user_hash) || self.gate.is_deleted(user_hash) {
            return None;
        }
        Some(self.data_dir.join(user_hash).join("imgcache").join("avatars"))
    }

    /// Tests: `url`'s picture in the user's cache, as if fetched.
    #[cfg(test)]
    pub fn seed_cache(&self, user_hash: &str, url: &str, bytes: &[u8], content_type: &str) {
        let (data, ct, _) = self.cache_paths(user_hash, url);
        std::fs::create_dir_all(data.parent().unwrap()).unwrap();
        std::fs::write(&data, bytes).unwrap();
        std::fs::write(&ct, content_type).unwrap();
    }

    fn cache_paths(&self, user_hash: &str, url: &str) -> (PathBuf, PathBuf, PathBuf) {
        let digest = Sha256::digest(url.as_bytes());
        let key: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let dir = self.data_dir.join(user_hash).join("imgcache").join(&key[..2]);
        (dir.join(&key), dir.join(format!("{key}.ct")), dir.join(format!("{key}.err")))
    }

    async fn fetch(&self, url: &str) -> Result<(Vec<u8>, String), FetchError> {
        self.fetch_capped(url, MAX_BYTES, Targets::Any).await
    }

    /// Fetch an image of at most `max_bytes` past the cache, with the same
    /// guards as every proxied image (public addresses only, image types,
    /// no cookies or Referer). `targets`: what every hop (the URL and each
    /// redirect) may be; sender images (`crate::avatars`) use
    /// [`Targets::Https443`].
    pub async fn fetch_capped(&self, url: &str, max_bytes: usize, targets: Targets) -> Result<(Vec<u8>, String), FetchError> {
        let mut current = url::Url::parse(url).map_err(|e| FetchError::NotAllowed(e.to_string()))?;
        for _ in 0..=MAX_REDIRECTS {
            check_target(&current)?;
            targets.check(&current)?;
            let resp = self
                .client
                .get(current.clone())
                .header(reqwest::header::ACCEPT, "image/avif,image/webp,image/png,image/svg+xml,image/*;q=0.8")
                // What a browser sends for an image of another site. Some CDNs
                // (e.g. Akamai in front of community.oracle.com) refuse an image
                // request without them (403). No cookies or Referer are sent.
                .header("Sec-Fetch-Dest", "image")
                .header("Sec-Fetch-Mode", "no-cors")
                .header("Sec-Fetch-Site", "cross-site")
                .send()
                .await
                .map_err(request_failed)?;

            if resp.status().is_redirection() {
                let location = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| FetchError::Failed("redirect without Location".into()))?;
                current = redirect_target(&current, location, targets)?;
                continue;
            }
            if !resp.status().is_success() {
                return Err(FetchError::Failed(format!("HTTP {}", resp.status())));
            }

            let ct = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            // Some servers send images as a generic download type; those are
            // accepted when the bytes turn out to be an image (checked below).
            let generic = matches!(ct.as_str(), "" | "application/octet-stream" | "binary/octet-stream" | "application/binary");
            if !ct.starts_with("image/") && !generic {
                return Err(FetchError::NotAllowed(format!("not an image: {ct}")));
            }
            if resp.content_length().is_some_and(|n| n as usize > max_bytes) {
                return Err(FetchError::NotAllowed("too large".into()));
            }

            let mut resp = resp;
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(request_failed)? {
                if bytes.len() + chunk.len() > max_bytes {
                    return Err(FetchError::NotAllowed("too large".into()));
                }
                bytes.extend_from_slice(&chunk);
            }
            if generic {
                let sniffed = sniff_image_type(&bytes)
                    .ok_or_else(|| FetchError::NotAllowed(format!("not an image: {ct}")))?;
                return Ok((bytes, sniffed.to_string()));
            }
            return Ok((bytes, ct));
        }
        Err(FetchError::Failed("too many redirects".into()))
    }

    /// One request for an HTML page (a site's home page, read for the icons
    /// its `<link rel="icon">` tags declare; `crate::avatars`), with the same
    /// guards as images (public addresses only, no cookies or Referer) and
    /// only https on port 443 ([`Targets::Https443`]). A redirect is not
    /// followed but given back: the caller decides where it may go. Only
    /// `text/html` (or XHTML); at most the first `max_bytes` are read (the
    /// `<head>` is at the start).
    pub async fn fetch_page_once(&self, url: &url::Url, max_bytes: usize) -> Result<PageAnswer, FetchError> {
        check_target(url)?;
        Targets::Https443.check(url)?;
        let resp = self
            .client
            .get(url.clone())
            .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml;q=0.9")
            .header("Sec-Fetch-Dest", "document")
            .header("Sec-Fetch-Mode", "navigate")
            .header("Sec-Fetch-Site", "none")
            .send()
            .await
            .map_err(request_failed)?;
        if resp.status().is_redirection() {
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| FetchError::Failed("redirect without Location".into()))?;
            return url.join(location).map(PageAnswer::Redirect).map_err(|e| FetchError::Failed(e.to_string()));
        }
        if !resp.status().is_success() {
            return Err(FetchError::Failed(format!("HTTP {}", resp.status())));
        }
        let ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if ct != "text/html" && ct != "application/xhtml+xml" {
            return Err(FetchError::NotAllowed(format!("not HTML: {ct}")));
        }
        let mut resp = resp;
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(request_failed)? {
            let room = max_bytes - bytes.len();
            bytes.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if bytes.len() >= max_bytes {
                break;
            }
        }
        Ok(PageAnswer::Html(bytes))
    }

    /// Delete cached images not used for `max_age` (run periodically).
    pub async fn prune(&self, max_age: Duration) {
        let base = self.data_dir.clone();
        let _ = tokio::task::spawn_blocking(move || prune_dir(&base, max_age)).await;
    }
}

fn prune_dir(data_dir: &std::path::Path, max_age: Duration) {
    let Ok(users) = std::fs::read_dir(data_dir) else { return };
    for user in users.flatten() {
        let Ok(shards) = std::fs::read_dir(user.path().join("imgcache")) else { continue };
        for shard in shards.flatten() {
            let Ok(files) = std::fs::read_dir(shard.path()) else { continue };
            for f in files.flatten() {
                let old = f
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age > max_age);
                if old {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }
}

/// Refresh the mtime of a cache hit so pruning keeps images that are still viewed.
fn touch(path: &std::path::Path) {
    if let Ok(f) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

fn is_safe_user_hash(h: &str) -> bool {
    !h.is_empty() && h.len() <= 128 && h.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Where a redirect from `current` to `location` goes, when it may go there.
fn redirect_target(current: &url::Url, location: &str, targets: Targets) -> Result<url::Url, FetchError> {
    let next = current.join(location).map_err(|e| FetchError::Failed(e.to_string()))?;
    check_target(&next)?;
    targets.check(&next)?;
    Ok(next)
}

/// Where a fetch (and each redirect on the way) may go, on top of [`check_target`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Targets {
    /// Images in mail: http or https, any port.
    Any,
    /// Sender images: https on port 443 only, without user or password, on
    /// every hop (no downgrade to http, no other services on the host).
    Https443,
    /// Photos of Google contacts (`crate::contacts::google`): as
    /// [`Targets::Https443`], and only on Google's photo hosts
    /// (`googleusercontent.com`, `ggpht.com` and their subdomains).
    GooglePhotos,
}

/// Hosts Google serves contact photos from (and their subdomains).
const GOOGLE_PHOTO_HOSTS: [&str; 2] = ["googleusercontent.com", "ggpht.com"];

impl Targets {
    pub fn check(self, url: &url::Url) -> Result<(), FetchError> {
        match self {
            Targets::Any => Ok(()),
            Targets::Https443 => {
                if url.scheme() != "https" {
                    return Err(FetchError::NotAllowed(format!("not https: {}", url.scheme())));
                }
                if url.port_or_known_default() != Some(443) {
                    return Err(FetchError::NotAllowed("port other than 443".into()));
                }
                if !url.username().is_empty() || url.password().is_some() {
                    return Err(FetchError::NotAllowed("user or password in the URL".into()));
                }
                Ok(())
            }
            Targets::GooglePhotos => {
                Targets::Https443.check(url)?;
                let host = url.host_str().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
                let google = matches!(url.host(), Some(url::Host::Domain(_)))
                    && GOOGLE_PHOTO_HOSTS.iter().any(|h| host == *h || host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.')));
                if !google {
                    return Err(FetchError::NotAllowed("not a Google photo host".into()));
                }
                Ok(())
            }
        }
    }
}

/// Only http(s), and no IP literal outside public ranges (hostnames are checked by
/// the resolver at connect time).
fn check_target(url: &url::Url) -> Result<(), FetchError> {
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(FetchError::NotAllowed(format!("scheme {}", url.scheme())));
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) if is_non_public_ip(ip.into()) => Err(FetchError::NotAllowed("private address".into())),
        Some(url::Host::Ipv6(ip)) if is_non_public_ip(ip.into()) => Err(FetchError::NotAllowed("private address".into())),
        Some(_) => Ok(()),
        None => Err(FetchError::NotAllowed("no host".into())),
    }
}

// ---------------------------------------------------------------------------
// HTML rewriting
// ---------------------------------------------------------------------------

/// `<link>` tags that load something remote (web fonts, stylesheets, preconnect).
static REMOTE_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<link\b[^>]*\bhref\s*=\s*["']?(?:https?:)?//[^>]*>"#).expect("valid regex")
});
/// CSS `@import` of a remote stylesheet.
static REMOTE_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)@import\s+(?:url\()?\s*["']?(?:https?:)?//[^;]*;"#).expect("valid regex")
});
static IMG_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<img\b[^>]*>"#).unwrap());
static SRC_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)(\ssrc\s*=\s*)(?:"([^"]*)"|'([^']*)'|([^\s>"']+))"#).unwrap());
static SRCSET_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)\s(?:data-)?srcset\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>"']+)"#).unwrap());
static BACKGROUND_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)(\sbackground\s*=\s*)(?:"([^"]*)"|'([^']*)')"#).unwrap());
static CSS_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)url\(\s*(?:&quot;|&#34;|["'])?\s*((?:https?:)?//[^"'()\s]+?)\s*(?:&quot;|&#34;|["'])?\s*\)"#).unwrap()
});
static DIM_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\s(width|height)\s*=\s*["']?\s*(\d+)"#).unwrap());
static DIM_STYLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(?:^|[\s;"'])(width|height)\s*:\s*(\d+)(?:\.\d+)?\s*(?:px)?\s*(?:;|"|'|!|$)"#).unwrap());
static STYLE_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)\sstyle\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());

/// URL fragments used by mail services for open-tracking pixels.
const TRACKER_PATTERNS: &[&str] = &[
    "/track/open",
    "/trk/open",
    "/open.gif",
    "/open.php",
    "/open.aspx",
    "/open?",
    "/o.gif",
    "/wf/open",
    "/ss/o/",
    "/e/o/",
    "/email/open",
    "/openrate",
    "/imp?",
    "/beacon",
    "/pixel.",
    "/pixel?",
    "/pixel/",
    "tracking.gif",
    "/t.gif",
    "list-manage.com/track/",
    "mandrillapp.com/track/",
    "sparkpostmail.com/q/",
    "mailtrack.io",
    "emltrk.com",
    "google-analytics.com",
    "doubleclick.net",
];

/// Normalize an attribute value to an absolute http(s) URL, or None if it is not remote.
fn remote_url(raw: &str) -> Option<String> {
    let v = raw
        .trim()
        .replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&#x26;", "&")
        .replace("&quot;", "\"");
    let lower = v.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(v)
    } else if v.starts_with("//") {
        Some(format!("https:{v}"))
    } else {
        None
    }
}

fn is_hidden_style(style: &str) -> bool {
    let s: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    s.contains("display:none")
        || s.contains("visibility:hidden")
        || s.contains("max-height:0;")
        || s.ends_with("max-height:0")
        || s.contains("opacity:0;")
        || s.ends_with("opacity:0")
}

/// Whether an `<img>` tag is an open-tracking pixel.
fn is_tracker(tag: &str, url: &str) -> bool {
    let lower_url = url.to_ascii_lowercase();
    if TRACKER_PATTERNS.iter().any(|p| lower_url.contains(p)) {
        return true;
    }
    let style = STYLE_ATTR
        .captures(tag)
        .and_then(|c| c.get(1).or(c.get(2)))
        .map(|m| m.as_str())
        .unwrap_or("");
    if is_hidden_style(style) {
        return true;
    }
    let mut width = None;
    let mut height = None;
    for caps in DIM_ATTR.captures_iter(tag).chain(DIM_STYLE.captures_iter(style)) {
        let value: u32 = caps[2].parse().unwrap_or(u32::MAX);
        if caps[1].eq_ignore_ascii_case("width") {
            width = Some(width.map_or(value, |w: u32| w.min(value)));
        } else {
            height = Some(height.map_or(value, |h: u32| h.min(value)));
        }
    }
    matches!((width, height), (Some(w), Some(h)) if w <= 3 && h <= 3) || width == Some(0) || height == Some(0)
}

fn remember(u: &str, urls: &mut Vec<String>) {
    if !urls.iter().any(|x| x == u) {
        urls.push(u.to_string());
    }
}

/// Rewrite remote image references with `proxy(url)`; trackers are removed.
fn rewrite_html_with(html: &str, proxy: impl Fn(&str) -> String) -> Rewritten {
    let mut urls: Vec<String> = Vec::new();
    let mut trackers_removed = 0;

    // Remote stylesheets and web fonts (e.g. Google Fonts) are dropped, as Gmail
    // does: they would load from the sender's side on every open, and the mail
    // falls back to ordinary fonts. Before the url() pass, which would otherwise
    // point an @import at the image proxy.
    let html = REMOTE_LINK.replace_all(html, "");
    let html = REMOTE_IMPORT.replace_all(&html, "");

    // <img> tags
    let html = IMG_TAG.replace_all(&html, |caps: &regex::Captures| {
        let tag = &caps[0];
        let Some(src) = SRC_ATTR.captures(tag) else { return tag.to_string() };
        let raw = src.get(2).or(src.get(3)).or(src.get(4)).map(|m| m.as_str()).unwrap_or("");
        let Some(url) = remote_url(raw) else { return tag.to_string() };
        if is_tracker(tag, &url) {
            trackers_removed += 1;
            return String::new();
        }
        remember(&url, &mut urls);
        let proxied = proxy(&url);
        let tag = SRC_ATTR.replace(tag, |c: &regex::Captures| format!("{}\"{}\"", &c[1], proxied));
        SRCSET_ATTR.replace_all(&tag, "").into_owned()
    });

    // background="..." on tables/cells
    let html = BACKGROUND_ATTR.replace_all(&html, |caps: &regex::Captures| {
        let raw = caps.get(2).or(caps.get(3)).map(|m| m.as_str()).unwrap_or("");
        match remote_url(raw) {
            Some(url) => {
                remember(&url, &mut urls);
                format!("{}\"{}\"", &caps[1], proxy(&url))
            }
            None => caps[0].to_string(),
        }
    });

    // CSS url(...) in <style> blocks and style attributes
    let html = CSS_URL.replace_all(&html, |caps: &regex::Captures| match remote_url(&caps[1]) {
        Some(url) => {
            remember(&url, &mut urls);
            format!("url({})", proxy(&url))
        }
        None => caps[0].to_string(),
    });

    Rewritten { html: html.into_owned(), urls, trackers_removed }
}

/// The image type of `bytes` by their signature (raster formats only; SVG is
/// never guessed: it is a document that can carry script).
pub(crate) fn sniff_image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis") {
        Some("image/avif")
    } else if bytes.starts_with(b"BM") && bytes.len() > 14 {
        Some("image/bmp")
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rw(html: &str) -> Rewritten {
        rewrite_html_with(html, |u| format!("/p?{u}"))
    }

    #[test]
    fn drops_remote_fonts_and_stylesheets() {
        let r = rw(r#"<head><link rel="preconnect" href="https://fonts.googleapis.com"><link rel="stylesheet"
    href="https://fonts.googleapis.com/css2?family=Roboto&display=swap"><style>@import url('https://x.test/a.css'); p{color:red}</style></head><a href="https://example.com">x</a>"#);
        assert!(!r.html.contains("googleapis"), "{}", r.html);
        assert!(!r.html.contains("x.test"));
        assert!(r.html.contains("p{color:red}"));
        assert!(r.html.contains(r#"<a href="https://example.com">"#));
    }

    #[test]
    fn proxies_remote_images_and_keeps_inline_ones() {
        let r = rw(r#"<img src="https://cdn.example.com/logo.png" alt="Logo"><img src="cid:abc"><img src="data:image/png;base64,AA==">"#);
        assert_eq!(r.urls, vec!["https://cdn.example.com/logo.png"]);
        assert!(r.html.contains(r#"src="/p?https://cdn.example.com/logo.png""#));
        assert!(r.html.contains(r#"src="cid:abc""#));
        assert!(r.html.contains("data:image/png"));
    }

    #[test]
    fn decodes_entities_and_protocol_relative_urls() {
        let r = rw(r#"<img src='//img.example.com/a.jpg?x=1&amp;y=2'>"#);
        assert_eq!(r.urls, vec!["https://img.example.com/a.jpg?x=1&y=2"]);
    }

    #[test]
    fn removes_tracking_pixels() {
        let r = rw(concat!(
            r#"<img src="https://t.example.com/x.gif" width="1" height="1">"#,
            r#"<img src="https://e.example.com/x.png" style="display: none">"#,
            r#"<img src="https://u123.list-manage.com/track/open.php?u=1">"#,
            r#"<img src="https://sg.example.com/wf/open?upn=abc" width="600">"#,
            r#"<img src="https://cdn.example.com/hero.jpg" width="600" height="300">"#,
        ));
        assert_eq!(r.trackers_removed, 4);
        assert_eq!(r.urls, vec!["https://cdn.example.com/hero.jpg"]);
        assert!(!r.html.contains("t.example.com"));
    }

    #[test]
    fn keeps_thin_spacers_that_are_not_pixels() {
        let r = rw(r#"<img src="https://cdn.example.com/line.gif" width="600" height="1">"#);
        assert_eq!(r.trackers_removed, 0);
        assert_eq!(r.urls.len(), 1);
    }

    #[test]
    fn drops_srcset_and_rewrites_backgrounds_and_css() {
        let r = rw(concat!(
            r#"<img src="https://cdn.example.com/a.png" srcset="https://cdn.example.com/a@2x.png 2x">"#,
            r#"<td background="https://cdn.example.com/bg.jpg">"#,
            r#"<div style="background-image: url('https://cdn.example.com/c.jpg')">"#,
            r#"<style>.x{background:url(https://cdn.example.com/d.jpg)}</style>"#,
        ));
        assert!(!r.html.contains("srcset"));
        assert!(r.html.contains(r#"background="/p?https://cdn.example.com/bg.jpg""#));
        assert!(r.html.contains("url(/p?https://cdn.example.com/c.jpg)"));
        assert!(r.html.contains("url(/p?https://cdn.example.com/d.jpg)"));
        assert_eq!(r.urls.len(), 4);
    }

    #[test]
    fn refuses_private_targets() {
        for u in ["http://127.0.0.1/a.png", "http://192.168.1.1/a.png", "http://[::1]/a.png", "ftp://example.com/a.png"] {
            assert!(check_target(&url::Url::parse(u).unwrap()).is_err(), "{u}");
        }
        assert!(check_target(&url::Url::parse("https://cdn.example.com/a.png").unwrap()).is_ok());
    }

    #[test]
    fn google_photo_targets_are_googles_photo_hosts_over_https() {
        let ok = |u: &str| Targets::GooglePhotos.check(&url::Url::parse(u).unwrap()).is_ok();
        assert!(ok("https://lh3.googleusercontent.com/cm/abc=s100"));
        assert!(ok("https://googleusercontent.com/x"));
        assert!(ok("https://lh5.ggpht.com/x"));
        assert!(!ok("http://lh3.googleusercontent.com/x"), "https only");
        assert!(!ok("https://lh3.googleusercontent.com:8443/x"));
        assert!(!ok("https://evilgoogleusercontent.com/x"));
        assert!(!ok("https://googleusercontent.com.evil.example/x"));
        assert!(!ok("https://user@lh3.googleusercontent.com/x"));
        assert!(!ok("https://example.com/x"));
        assert!(!ok("https://142.250.74.1/x"), "no addresses");
    }

    #[test]
    fn sender_image_targets_are_https_on_443_only() {
        let check = |u: &str| Targets::Https443.check(&url::Url::parse(u).unwrap()).is_ok();
        assert!(check("https://cdn.example.com/a.png"));
        assert!(check("https://cdn.example.com:443/a.png"));
        for u in ["http://cdn.example.com/a.png", "http://cdn.example.com:443/a.png", "https://cdn.example.com:8443/a.png", "https://cdn.example.com:80/a.png", "https://u:p@cdn.example.com/a.png"] {
            assert!(!check(u), "{u}");
        }
        // Mail images keep http and other ports.
        for u in ["http://cdn.example.com/a.png", "https://cdn.example.com:8443/a.png"] {
            assert!(Targets::Any.check(&url::Url::parse(u).unwrap()).is_ok(), "{u}");
        }
    }

    #[test]
    fn sender_image_redirects_stay_on_https_443() {
        let from = url::Url::parse("https://cdn.example.com/logo.png").unwrap();
        let strict = |to: &str| redirect_target(&from, to, Targets::Https443).map(|u| u.to_string());
        assert_eq!(strict("/other.png").unwrap(), "https://cdn.example.com/other.png");
        assert_eq!(strict("https://img.example.net/x.png").unwrap(), "https://img.example.net/x.png");
        for to in ["http://cdn.example.com/logo.png", "//cdn.example.com:8443/x.png", "https://cdn.example.com:22/", "https://10.0.0.1/x.png", "ftp://cdn.example.com/x"] {
            assert!(matches!(strict(to), Err(FetchError::NotAllowed(_))), "{to}");
        }
        // Mail images may still be redirected to http.
        assert!(redirect_target(&from, "http://cdn.example.com/logo.png", Targets::Any).is_ok());
    }

    #[tokio::test]
    async fn sender_image_fetches_refuse_http_before_asking_anyone() {
        let dir = tempfile::TempDir::new().unwrap();
        let proxy = ImageProxy::new(dir.path().to_str().unwrap(), 0).unwrap();
        for u in ["http://logo.invalid/a.svg", "https://logo.invalid:8443/a.svg"] {
            assert!(matches!(proxy.fetch_capped(u, 1024, Targets::Https443).await, Err(FetchError::NotAllowed(_))), "{u}");
        }
        let page = url::Url::parse("http://logo.invalid/").unwrap();
        assert!(matches!(proxy.fetch_page_once(&page, 1024).await, Err(FetchError::NotAllowed(_))));
    }

    #[test]
    fn user_hash_must_be_plain() {
        assert!(is_safe_user_hash("156b3451d54e8f66"));
        assert!(!is_safe_user_hash("../etc"));
        assert!(!is_safe_user_hash(""));
    }

    #[test]
    fn sniffs_images_sent_as_downloads() {
        assert_eq!(super::sniff_image_type(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(super::sniff_image_type(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(super::sniff_image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(super::sniff_image_type(b"<svg xmlns=..."), None);
        assert_eq!(super::sniff_image_type(b"<html>"), None);
    }
}
