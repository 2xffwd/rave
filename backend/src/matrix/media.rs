//! Media in chat: what a media message carries for the web app, where its
//! bytes come from (plain `mxc://` or an encrypted file, and its thumbnail),
//! what a bridged network takes (`com.beeper.room_features`), and the media
//! cache.
//!
//! The cache is the SDK's media store in `DATA_DIR/<user>/matrix/` (SQLite,
//! values encrypted with the user's store key, so decrypted attachments are
//! not lying around in the clear). Its size is capped (`MATRIX_MEDIA_CACHE_MB`,
//! default 512 MB per user) and files not opened for as long as the user's
//! Settings → Chat → "Keep media" says (`display.chat_media_retention`) are
//! dropped: at client start and then daily ([`spawn_maintenance`]), and right
//! after the setting changes ([`retention_changed`]).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use matrix_sdk::Client;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaRetentionPolicy, MediaThumbnailSettings};
use matrix_sdk::ruma::UInt;
use matrix_sdk::ruma::events::room::MediaSource;
use serde_json::{Value, json};

use crate::db;
use crate::db::display_preferences::DEFAULT_CHAT_MEDIA_RETENTION;

/// Media cache per user unless `MATRIX_MEDIA_CACHE_MB` says otherwise.
const DEFAULT_CACHE_MB: u64 = 512;
/// Larger files are not cached (fetched again each time).
const MAX_CACHED_FILE: u64 = 50 * 1024 * 1024;
/// How often the cache is cleaned while the client runs.
const CLEAN_EVERY: Duration = Duration::from_secs(24 * 3600);
/// Thumbnails asked of the homeserver (it scales to fit).
const THUMB_W: u32 = 800;
const THUMB_H: u32 = 600;
/// The largest file served (by its declared size); `MATRIX_MEDIA_MAX_MB`.
const DEFAULT_MAX_SERVE_MB: u64 = 200;
/// The largest file the web app may send in one request (a proxy in front
/// usually takes 50 MB a request).
pub const MAX_UPLOAD: usize = 50 * 1024 * 1024;
/// The largest thumbnail the web app may send with a file.
pub const MAX_THUMBNAIL: usize = 1024 * 1024;
/// A list's thumbnail asked of the homeserver: this square, cropped (a
/// 32 px slot, twice for sharp screens).
pub const LIST_THUMB: u32 = 64;
/// The homeserver's crop for a tile of Files' grid (the tiles are up to
/// about 160 CSS px wide).
pub const GRID_THUMB: u32 = 320;
/// The largest sender's thumbnail (`info.thumbnail_url`) fetched.
const MAX_THUMB_FILE: u64 = 5 * 1024 * 1024;
/// Files whose served size was checked, kept for [`SIZE_CHECKED_TTL`] (at
/// most [`MAX_SIZE_CHECKED`]), so that a picture shown again is not asked
/// about again.
const MAX_SIZE_CHECKED: usize = 20_000;
const SIZE_CHECKED_TTL: Duration = Duration::from_secs(24 * 3600);

static DB_POOL: OnceLock<Arc<db::pool::DbPoolManager>> = OnceLock::new();

/// The user databases, where the retention setting is kept.
pub fn set_db_pool(pool: Arc<db::pool::DbPoolManager>) {
    let _ = DB_POOL.set(pool);
}

fn cache_bytes() -> u64 {
    std::env::var("MATRIX_MEDIA_CACHE_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_CACHE_MB) * 1024 * 1024
}

/// The largest file served, in bytes.
pub fn max_serve_bytes() -> u64 {
    std::env::var("MATRIX_MEDIA_MAX_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_MAX_SERVE_MB) * 1024 * 1024
}

/// The cache policy for a retention choice (`30`, `90`, `365` days or
/// `forever`; anything else is the default).
pub fn policy(retention: &str, max_cache: u64) -> MediaRetentionPolicy {
    let days = match retention {
        "forever" => None,
        r => Some(r.parse::<u64>().ok().filter(|d| [30, 90, 365].contains(d)).unwrap_or_else(|| {
            DEFAULT_CHAT_MEDIA_RETENTION.parse().unwrap_or(90)
        })),
    };
    MediaRetentionPolicy::new()
        .with_max_cache_size(Some(max_cache))
        .with_max_file_size(Some(MAX_CACHED_FILE.min(max_cache)))
        .with_last_access_expiry(days.map(|d| Duration::from_secs(d * 24 * 3600)))
        .with_cleanup_frequency(Some(CLEAN_EVERY))
}

async fn retention_of(user: &str) -> String {
    let Some(pool) = DB_POOL.get() else { return DEFAULT_CHAT_MEDIA_RETENTION.to_string() };
    db::pool::with_user_db(pool, user, db::display_preferences::chat_media_retention)
        .await
        .unwrap_or_else(|_| DEFAULT_CHAT_MEDIA_RETENTION.to_string())
}

/// Set the user's policy on the client and clean the cache by it.
async fn apply(client: &Client, user: &str) {
    let retention = retention_of(user).await;
    let media = client.media();
    if let Err(e) = media.set_media_retention_policy(policy(&retention, cache_bytes())).await {
        tracing::warn!(error = %e, "Matrix: media cache policy");
        return;
    }
    if let Err(e) = media.clean().await {
        tracing::warn!(error = %e, "Matrix: media cache cleanup");
    }
}

/// The cache upkeep of one running client: the policy now, a cleanup daily.
pub fn spawn_maintenance(client: Client, user: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            apply(&client, &user).await;
            tokio::time::sleep(CLEAN_EVERY).await;
        }
    })
}

/// The user changed "Keep media": apply it now if their chat runs.
pub async fn retention_changed(user: &str) {
    let Some(c) = super::global() else { return };
    for c in c.all(user).await {
        apply(&c.client, user).await;
    }
}

/// The message types that carry a file, by a file's type (as the SDK picks
/// them when it sends).
pub fn msgtype_for(mime: &str) -> &'static str {
    let t = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match t.split('/').next() {
        Some("image") => "m.image",
        Some("video") => "m.video",
        Some("audio") => "m.audio",
        _ => "m.file",
    }
}

fn uint(v: &Value) -> Option<u64> {
    v.as_u64()
}

/// The `media` of a timeline message (`m.image`/`m.video`/`m.audio`/
/// `m.file` content, or a sticker's with `msgtype` `m.sticker`): `{msgtype,
/// mimetype, size, width, height, duration (ms), mxc, encrypted,
/// thumbnail: {mimetype, width, height} | null}`. Never the file's key; the
/// bytes come from `GET /api/chat/rooms/{room}/media/{event}`.
pub fn media_info(msgtype: &str, content: &Value) -> Option<Value> {
    let encrypted = content["file"].is_object();
    let mxc = if encrypted { content["file"]["url"].as_str() } else { content["url"].as_str() };
    let mxc = mxc.filter(|u| u.starts_with("mxc://"))?;
    let info = &content["info"];
    let has_thumb = info["thumbnail_file"]["url"].is_string() || info["thumbnail_url"].is_string();
    let ti = &info["thumbnail_info"];
    // The homeserver makes thumbnails of plain images itself.
    let thumbnail = if has_thumb {
        json!({ "mimetype": ti["mimetype"].as_str(), "width": uint(&ti["w"]), "height": uint(&ti["h"]) })
    } else if !encrypted && matches!(msgtype, "m.image" | "m.sticker") {
        json!({ "mimetype": null, "width": null, "height": null })
    } else {
        Value::Null
    };
    Some(json!({
        "msgtype": msgtype,
        "mimetype": info["mimetype"].as_str().map(|m| crate::matrix::rooms::cap(m, 255)),
        "size": uint(&info["size"]),
        "width": uint(&info["w"]),
        "height": uint(&info["h"]),
        "duration": uint(&info["duration"]),
        "mxc": crate::matrix::rooms::cap(mxc, 512),
        "encrypted": encrypted,
        "thumbnail": thumbnail,
    }))
}

/// The file of a media content (`url` or `file`).
pub fn source(content: &Value) -> Option<MediaSource> {
    let v = if content["file"].is_object() { json!({ "file": content["file"] }) } else { json!({ "url": content["url"] }) };
    serde_json::from_value(v).ok()
}

/// The thumbnail the sender attached (`info.thumbnail_url` or
/// `info.thumbnail_file`).
pub fn thumbnail_source(content: &Value) -> Option<MediaSource> {
    let info = &content["info"];
    let v = if info["thumbnail_file"].is_object() {
        json!({ "file": info["thumbnail_file"] })
    } else if info["thumbnail_url"].is_string() {
        json!({ "url": info["thumbnail_url"] })
    } else {
        return None;
    };
    serde_json::from_value(v).ok()
}

/// Most link previews passed on per message.
const MAX_PREVIEWS: usize = 5;
/// A link preview's picture: a thumbnail this large, or the original GIF
/// (to keep it moving) up to [`MAX_PREVIEW_GIF`] bytes.
const PREVIEW_THUMB: u32 = 800;
const MAX_PREVIEW_GIF: usize = 10 * 1024 * 1024;

/// A preview field that may be a number or a string of one (mautrix's
/// `IntOrString`).
fn int_or_string(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).filter(|n| *n > 0)
}

/// The previews' entries of a message (`com.beeper.linkpreviews`, as the
/// mautrix bridges send them), each with its index there.
fn preview_entries(content: &Value) -> impl Iterator<Item = (usize, &Value)> {
    content["com.beeper.linkpreviews"].as_array().into_iter().flatten().enumerate().take(MAX_PREVIEWS).filter(|(_, p)| p.is_object())
}

/// The content holding a message's previews: an edit's new content, else
/// the content itself.
pub fn previews_content(content: &Value) -> &Value {
    if content["m.new_content"].is_object() { &content["m.new_content"] } else { content }
}

/// The picture of a preview: an encrypted file (`beeper:image:encryption`)
/// or a plain `og:image` mxc URI.
fn preview_image_source(p: &Value) -> Option<MediaSource> {
    let enc = &p["beeper:image:encryption"];
    if enc.is_object() && enc["url"].as_str().is_some_and(crate::matrix::rooms::valid_mxc) {
        return serde_json::from_value(json!({ "file": enc })).ok();
    }
    let url = p["og:image"].as_str().filter(|u| crate::matrix::rooms::valid_mxc(u))?;
    serde_json::from_value(json!({ "url": url })).ok()
}

/// The link previews of a message for the web app: `[{index, url, title,
/// description, site, image: {width, height, mimetype} | null}]`, only
/// what the sender (a bridge) put in the event; the picture's bytes come
/// from `GET /rooms/{room}/media/{event}?preview=<index>`, never its key or
/// a URL to fetch elsewhere. Entries without an http(s) link are left out.
pub fn link_previews(content: &Value) -> Vec<Value> {
    let text = |v: &Value, max: usize| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| crate::matrix::rooms::cap(s, max));
    preview_entries(content)
        .filter_map(|(i, p)| {
            let url = text(&p["matched_url"], 2048).or_else(|| text(&p["og:url"], 2048))?;
            let lower = url.to_ascii_lowercase();
            if !(lower.starts_with("https://") || lower.starts_with("http://")) {
                return None;
            }
            let image = preview_image_source(p).map(|_| {
                json!({
                    "width": int_or_string(&p["og:image:width"]),
                    "height": int_or_string(&p["og:image:height"]),
                    "mimetype": text(&p["og:image:type"], 255),
                })
            });
            Some(json!({
                "index": i,
                "url": url,
                "title": text(&p["og:title"], 512),
                "description": text(&p["og:description"], 2048),
                "site": text(&p["og:site_name"], 256),
                "image": image,
            }))
        })
        .collect()
}

/// The picture of a message's link preview `index`: for a plain picture
/// the homeserver's thumbnail (at most [`PREVIEW_THUMB`] pixels), a GIF as
/// it is (so it moves) when small enough; an encrypted one decrypted. Only
/// raster images: the caller refuses anything [`sniff_image`] does not know.
pub async fn fetch_preview_image(client: &Client, content: &Value, index: usize) -> Result<Vec<u8>, FetchError> {
    let p = preview_entries(previews_content(content)).find(|(i, _)| *i == index).map(|(_, p)| p).ok_or(FetchError::NotFound)?;
    let src = preview_image_source(p).ok_or(FetchError::NotFound)?;
    let media = client.media();
    let gif = p["og:image:type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("image/gif"));
    let small = int_or_string(&p["og:image:size"]).is_none_or(|s| s <= MAX_PREVIEW_GIF as u64);
    if matches!(src, MediaSource::Plain(_)) && !(gif && small) {
        let settings = MediaThumbnailSettings::new(UInt::from(PREVIEW_THUMB), UInt::from(PREVIEW_THUMB));
        let req = MediaRequestParameters { source: src.clone(), format: MediaFormat::Thumbnail(settings) };
        match media.get_media_content(&req, true).await {
            Ok(data) if sniff_image(&data).is_some() => return Ok(data),
            Ok(_) => tracing::debug!("Matrix: preview thumbnail is not a raster image"),
            Err(e) => tracing::debug!(error = %e, "Matrix: preview thumbnail"),
        }
    }
    let data = file_capped(client, src, MAX_PREVIEW_GIF as u64).await?;
    if data.len() > MAX_PREVIEW_GIF {
        return Err(FetchError::TooLarge);
    }
    Ok(data)
}

/// The size of a file as its homeserver serves it, at most `max + 1`: the
/// `Content-Length` when it gives one (the body is then not read), else the
/// body is read and counted (not kept), stopping past `max` (Continuwuity
/// streams media without a length). The sender's `info.size` is only their
/// word.
pub async fn served_size(client: &Client, source: &MediaSource, max: u64) -> Result<u64, String> {
    use matrix_sdk::ruma::api::client::authenticated_media;
    use matrix_sdk::ruma::api::Metadata;
    let uri = match source {
        MediaSource::Plain(uri) => uri,
        MediaSource::Encrypted(file) => &file.url,
    };
    let (server, media_id) = uri.parts().map_err(|e| e.to_string())?;
    let token = client.access_token().ok_or("not signed in")?;
    let versions = client.supported_versions().await.map_err(|e| e.to_string())?;
    let path = if authenticated_media::get_content::v1::Request::PATH_BUILDER.is_supported(&versions) {
        "_matrix/client/v1/media/download"
    } else {
        "_matrix/media/v3/download"
    };
    let mut url = client.homeserver();
    url.path_segments_mut()
        .map_err(|_| "bad homeserver URL".to_string())?
        .pop_if_empty()
        .extend(path.split('/'))
        .push(server.as_str())
        .push(media_id);
    let mut resp = client.http_client().raw().get(url).bearer_auth(token).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("status {}", resp.status()));
    }
    if let Some(n) = resp.content_length() {
        return Ok(n);
    }
    let mut n: u64 = 0;
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.without_url().to_string())? {
        n += chunk.len() as u64;
        if n > max {
            break;
        }
    }
    Ok(n)
}

/// Downloads of files larger than the media cache keeps, at once.
static LARGE_DOWNLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Files whose served size was found: URI → (when, size).
static SIZE_CHECKED: LazyLock<Mutex<HashMap<String, (Instant, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn source_uri(source: &MediaSource) -> String {
    match source {
        MediaSource::Plain(uri) => uri.to_string(),
        MediaSource::Encrypted(file) => file.url.to_string(),
    }
}

/// Whether a served size passes `max`.
fn size_allowed(served: u64, max: u64) -> bool {
    served <= max
}

/// A whole file (not a thumbnail the homeserver makes) through the media
/// cache, when the homeserver serves it at no more than `max` bytes: the SDK
/// reads a download whole into memory, so its size is asked first (once a
/// day per file), whatever the sender declared.
async fn file_capped(client: &Client, source: MediaSource, max: u64) -> Result<Vec<u8>, FetchError> {
    let key = source_uri(&source);
    let mut size = SIZE_CHECKED.lock().unwrap().get(&key).filter(|(at, size)| at.elapsed() < SIZE_CHECKED_TTL && *size <= max).map(|(_, size)| *size);
    if size.is_none() {
        let served = tokio::time::timeout(Duration::from_secs(60), served_size(client, &source, max))
            .await
            .map_err(|_| FetchError::Failed("size check timed out".into()))?
            .map_err(FetchError::Failed)?;
        if !size_allowed(served, max) {
            return Err(FetchError::TooLarge);
        }
        let mut checked = SIZE_CHECKED.lock().unwrap();
        if checked.len() >= MAX_SIZE_CHECKED {
            checked.retain(|_, (at, _)| at.elapsed() < SIZE_CHECKED_TTL);
            if checked.len() >= MAX_SIZE_CHECKED {
                checked.clear();
            }
        }
        checked.insert(key, (Instant::now(), served));
        size = Some(served);
    }
    // Files too large for the media cache are downloaded whole each time (a
    // player's range requests too): only a few at once, to bound memory.
    let _permit = match size {
        Some(n) if n > MAX_CACHED_FILE => Some(LARGE_DOWNLOADS.acquire().await.map_err(|e| FetchError::Failed(e.to_string()))?),
        _ => None,
    };
    let req = MediaRequestParameters { source, format: MediaFormat::File };
    let data = client.media().get_media_content(&req, true).await.map_err(|e| FetchError::Failed(e.to_string()))?;
    if data.len() as u64 > max {
        return Err(FetchError::TooLarge);
    }
    Ok(data)
}

/// What could not be fetched.
#[derive(Debug)]
pub enum FetchError {
    /// No such file (or no thumbnail to give).
    NotFound,
    /// Larger than this server serves.
    TooLarge,
    Failed(String),
}

/// The bytes of a media message, decrypted, and their type: the file, or with
/// `thumbnail` the sender's thumbnail, else the homeserver's (plain media
/// only), else for an image the image itself. Through the media cache.
pub async fn fetch(client: &Client, msgtype: &str, content: &Value, thumbnail: bool) -> Result<(Vec<u8>, String), FetchError> {
    let declared = content["info"]["mimetype"].as_str().unwrap_or("application/octet-stream").to_string();
    let media = client.media();
    if thumbnail {
        if let Some(src) = thumbnail_source(content) {
            match file_capped(client, src, MAX_THUMB_FILE).await {
                Ok(data) => {
                    let t = content["info"]["thumbnail_info"]["mimetype"].as_str().map(str::to_string);
                    let t = t.or_else(|| sniff_image(&data).map(str::to_string)).unwrap_or_else(|| "application/octet-stream".into());
                    return Ok((data, t));
                }
                Err(e) => tracing::debug!(error = ?e, "Matrix: thumbnail"),
            }
        }
        let src = source(content).ok_or(FetchError::NotFound)?;
        if matches!(src, MediaSource::Plain(_)) && matches!(msgtype, "m.image" | "m.sticker" | "m.video") {
            let settings = MediaThumbnailSettings::new(UInt::from(THUMB_W), UInt::from(THUMB_H));
            let req = MediaRequestParameters { source: src, format: MediaFormat::Thumbnail(settings) };
            match media.get_media_content(&req, true).await {
                Ok(data) => {
                    if let Some(t) = sniff_image(&data) {
                        return Ok((data, t.to_string()));
                    }
                }
                Err(e) => tracing::debug!(error = %e, "Matrix: server thumbnail"),
            }
        }
        if !matches!(msgtype, "m.image" | "m.sticker") {
            return Err(FetchError::NotFound);
        }
    }
    if content["info"]["size"].as_u64().is_some_and(|s| s > max_serve_bytes()) {
        return Err(FetchError::TooLarge);
    }
    let src = source(content).ok_or(FetchError::NotFound)?;
    let data = file_capped(client, src, max_serve_bytes()).await?;
    Ok((data, declared))
}

/// A small thumbnail of a picture or video for a list (Files' *Chat
/// files*): the sender's thumbnail (decrypted in an encrypted room), else for
/// a plain picture the homeserver's `side` px crop ([`LIST_THUMB`] for a
/// row, [`GRID_THUMB`] for a tile of the grid). Never the
/// original, and only a raster image ([`sniff_image`]); with `jpeg_only`
/// (a HEIC original) only a JPEG. Else [`FetchError::NotFound`], and the
/// list shows the file's icon.
pub async fn fetch_list_thumbnail(client: &Client, msgtype: &str, content: &Value, jpeg_only: bool, side: u32) -> Result<(Vec<u8>, &'static str), FetchError> {
    use matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method;
    let fit = |data: &[u8]| sniff_image(data).filter(|t| !jpeg_only || *t == "image/jpeg");
    if !matches!(msgtype, "m.image" | "m.video") {
        return Err(FetchError::NotFound);
    }
    if let Some(src) = thumbnail_source(content) {
        match file_capped(client, src, MAX_THUMB_FILE).await {
            Ok(data) => {
                if let Some(t) = fit(&data) {
                    return Ok((data, t));
                }
            }
            Err(e) => tracing::debug!(error = ?e, "Matrix: list thumbnail"),
        }
    }
    if msgtype == "m.image"
        && let Some(src @ MediaSource::Plain(_)) = source(content)
    {
        let settings = MediaThumbnailSettings::with_method(Method::Crop, UInt::from(side), UInt::from(side));
        let req = MediaRequestParameters { source: src, format: MediaFormat::Thumbnail(settings) };
        match client.media().get_media_content(&req, true).await {
            Ok(data) => {
                if let Some(t) = fit(&data) {
                    return Ok((data, t));
                }
            }
            Err(e) => tracing::debug!(error = %e, "Matrix: list server thumbnail"),
        }
    }
    Err(FetchError::NotFound)
}

/// An avatar (`mxc://` URI, plain media) as a `size`×`size` thumbnail,
/// cropped, through the media cache; when the homeserver makes none, the
/// picture itself if it is at most `max_file` bytes. The bytes are not
/// checked here: the caller serves only raster images ([`sniff_image`]).
pub async fn fetch_avatar(client: &Client, mxc: &str, size: u32, max_file: usize) -> Result<Vec<u8>, FetchError> {
    use matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method;
    let uri = matrix_sdk::ruma::OwnedMxcUri::from(mxc);
    if !uri.is_valid() {
        return Err(FetchError::NotFound);
    }
    let media = client.media();
    let settings = MediaThumbnailSettings::with_method(Method::Crop, UInt::from(size), UInt::from(size));
    let req = MediaRequestParameters { source: MediaSource::Plain(uri.clone()), format: MediaFormat::Thumbnail(settings) };
    match media.get_media_content(&req, true).await {
        Ok(data) if sniff_image(&data).is_some() => return Ok(data),
        Ok(_) => tracing::debug!("Matrix: avatar thumbnail is not a raster image"),
        Err(e) => tracing::debug!(error = %e, "Matrix: avatar thumbnail"),
    }
    file_capped(client, MediaSource::Plain(uri), max_file as u64).await
}

/// A raster image's type from its first bytes.
pub fn sniff_image(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// The type a file is served as: what a browser shows passively keeps the
/// sender's type (images but SVG and other XML, audio, video, PDF, plain
/// text); anything else, HTML and SVG included, is
/// `application/octet-stream`. Same rule as the web app's `localBlobType`.
pub fn served_type(mime: &str) -> String {
    let t = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b));
    let Some((major, minor)) = t.split_once('/') else { return "application/octet-stream".into() };
    if !token(major) || !token(minor) {
        return "application/octet-stream".into();
    }
    let passive = match major {
        "image" => minor != "svg+xml" && !minor.ends_with("+xml") && !minor.contains("xml"),
        "audio" | "video" => true,
        _ => t == "application/pdf" || t == "text/plain",
    };
    if passive { t } else { "application/octet-stream".into() }
}

/// Why a network does not take a file.
#[derive(Debug, PartialEq)]
pub enum FileRefusal {
    /// This kind or type of file.
    NotAllowed,
    /// Larger than `max` bytes.
    TooLarge { max: u64 },
}

/// The room features' file entry for voice messages (MSC3245).
pub const VOICE_TYPE: &str = "org.matrix.msc3245.voice";

/// The support level a `mime_types` map gives a type: the exact type, else
/// `type/*`, else `*/*`.
fn mime_level(types: &serde_json::Map<String, Value>, mime: &str) -> Option<i64> {
    let t = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let major = t.split('/').next().unwrap_or("");
    [t.clone(), format!("{major}/*"), "*/*".to_string()].iter().find_map(|k| types.get(k).and_then(Value::as_i64))
}

/// Whether a room takes a file of this message type, type and size, by the
/// bridge's `com.beeper.room_features` (`file.<msgtype>`: `mime_types`
/// with support levels, -2 rejected … 2 full; `max_size` in bytes). No
/// features or no `file` map: anything goes (the homeserver's limit still
/// applies).
pub fn check_file(features: Option<&Value>, msgtype: &str, mime: &str, size: u64) -> Result<(), FileRefusal> {
    let Some(files) = features.and_then(|f| f["file"].as_object()) else { return Ok(()) };
    let Some(f) = files.get(msgtype).filter(|f| f.is_object()) else { return Err(FileRefusal::NotAllowed) };
    if let Some(types) = f["mime_types"].as_object().filter(|t| !t.is_empty())
        && mime_level(types, mime).is_none_or(|l| l <= 0)
    {
        return Err(FileRefusal::NotAllowed);
    }
    match f["max_size"].as_u64() {
        Some(max) if max > 0 && size > max => Err(FileRefusal::TooLarge { max }),
        _ => Ok(()),
    }
}

/// One byte range of a `Range` header (`bytes=a-b`, `bytes=a-`, `bytes=-n`)
/// within `len` bytes: `Ok(None)` for no or an unusable header (send it
/// all), `Err(())` when it cannot be satisfied (416).
#[allow(clippy::result_unit_err)]
pub fn byte_range(header: Option<&str>, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else { return Ok(None) };
    if spec.contains(',') {
        return Ok(None);
    }
    let Some((a, b)) = spec.split_once('-') else { return Ok(None) };
    let (a, b) = (a.trim(), b.trim());
    let range = if a.is_empty() {
        let Ok(n) = b.parse::<u64>() else { return Ok(None) };
        if n == 0 || len == 0 {
            return Err(());
        }
        (len.saturating_sub(n), len - 1)
    } else {
        let Ok(start) = a.parse::<u64>() else { return Ok(None) };
        let end = if b.is_empty() {
            len.saturating_sub(1)
        } else {
            match b.parse::<u64>() {
                Ok(e) => e.min(len.saturating_sub(1)),
                Err(_) => return Ok(None),
            }
        };
        if start >= len || end < start {
            return Err(());
        }
        (start, end)
    };
    Ok(Some(range))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_size_within_the_limit_is_downloaded() {
        assert!(size_allowed(1000, 1000));
        assert!(!size_allowed(1001, 1000), "the sender's info.size does not count, the served size does");
    }

    #[test]
    fn media_info_never_carries_the_key() {
        let enc = json!({
            "msgtype": "m.image", "body": "a.jpg",
            "file": {"url": "mxc://example.com/abc", "key": {"k": "secret", "alg": "A256CTR"}, "iv": "x", "hashes": {"sha256": "y"}, "v": "v2"},
            "info": {"mimetype": "image/jpeg", "size": 1234, "w": 640, "h": 480,
                     "thumbnail_file": {"url": "mxc://example.com/t", "key": {"k": "secret2"}}, "thumbnail_info": {"mimetype": "image/jpeg", "w": 320, "h": 240}}
        });
        let m = media_info("m.image", &enc).unwrap();
        assert_eq!(m["encrypted"], true);
        assert_eq!(m["mxc"], "mxc://example.com/abc");
        assert_eq!((m["width"].as_u64(), m["height"].as_u64(), m["size"].as_u64()), (Some(640), Some(480), Some(1234)));
        assert_eq!(m["thumbnail"]["width"], 320);
        assert!(!m.to_string().contains("secret"));

        let plain = json!({"msgtype": "m.image", "url": "mxc://example.com/p", "info": {"mimetype": "image/png"}});
        let m = media_info("m.image", &plain).unwrap();
        assert_eq!(m["encrypted"], false);
        // A plain image: the homeserver makes a thumbnail.
        assert!(m["thumbnail"].is_object());
        let file = json!({"msgtype": "m.file", "url": "mxc://example.com/f", "info": {"mimetype": "application/pdf", "size": 9}});
        assert!(media_info("m.file", &file).unwrap()["thumbnail"].is_null());
        // Encrypted without a thumbnail of its own: none.
        let enc_nothumb = json!({"file": {"url": "mxc://example.com/abc"}, "info": {}});
        assert!(media_info("m.image", &enc_nothumb).unwrap()["thumbnail"].is_null());
        assert_eq!(media_info("m.file", &json!({"url": "https://example.com/x"})), None);
        assert_eq!(media_info("m.file", &json!({})), None);
    }

    #[test]
    fn sources() {
        let plain = json!({"url": "mxc://example.com/p", "info": {"thumbnail_url": "mxc://example.com/t"}});
        assert!(matches!(source(&plain), Some(MediaSource::Plain(u)) if u.as_str() == "mxc://example.com/p"));
        assert!(matches!(thumbnail_source(&plain), Some(MediaSource::Plain(u)) if u.as_str() == "mxc://example.com/t"));
        let enc = json!({"file": {"url": "mxc://example.com/e", "key": {"kty": "oct", "key_ops": ["encrypt", "decrypt"], "alg": "A256CTR", "k": "qcHVMSgYg-71CauWBezXI5qkaRb0LuIy-Wx5kIaHMIA", "ext": true}, "iv": "X85+XgHN+HEAAAAAAAAAAA", "hashes": {"sha256": "5qG4fFnbbVdlAB1Q72JDKwCagV6Dbkx9uds4rSak37c"}, "v": "v2"}});
        assert!(matches!(source(&enc), Some(MediaSource::Encrypted(_))));
        assert!(thumbnail_source(&enc).is_none());
        assert!(source(&json!({})).is_none());
    }

    #[test]
    fn only_passive_types_keep_theirs() {
        for t in ["image/png", "IMAGE/JPEG", "image/webp", "video/mp4", "audio/ogg; codecs=opus", "application/pdf", "text/plain"] {
            assert_ne!(served_type(t), "application/octet-stream", "{t}");
        }
        assert_eq!(served_type("audio/ogg; codecs=opus"), "audio/ogg");
        for t in ["image/svg+xml", "text/html", "application/xhtml+xml", "text/xml", "image/x-foo+xml", "application/javascript", "", "image/", "image/png\r\nx: y", "nonsense"] {
            assert_eq!(served_type(t), "application/octet-stream", "{t}");
        }
    }

    #[test]
    fn msgtypes_by_type() {
        assert_eq!(msgtype_for("image/jpeg"), "m.image");
        assert_eq!(msgtype_for("Video/MP4"), "m.video");
        assert_eq!(msgtype_for("audio/ogg"), "m.audio");
        assert_eq!(msgtype_for("application/pdf"), "m.file");
        assert_eq!(msgtype_for(""), "m.file");
    }

    #[test]
    fn room_features_limit_files() {
        let f = json!({"file": {
            "m.image": {"mime_types": {"image/jpeg": 2, "image/png": 2, "image/gif": 1, "image/webp": -1}, "max_size": 1000},
            "m.file": {"mime_types": {"*/*": 2}, "max_size": 5000},
            "m.audio": {"mime_types": {"audio/*": 2}},
        }});
        assert_eq!(check_file(Some(&f), "m.image", "image/jpeg", 500), Ok(()));
        assert_eq!(check_file(Some(&f), "m.image", "image/jpeg", 1001), Err(FileRefusal::TooLarge { max: 1000 }));
        assert_eq!(check_file(Some(&f), "m.image", "image/webp", 10), Err(FileRefusal::NotAllowed));
        assert_eq!(check_file(Some(&f), "m.image", "image/bmp", 10), Err(FileRefusal::NotAllowed));
        assert_eq!(check_file(Some(&f), "m.file", "application/zip", 10), Ok(()));
        assert_eq!(check_file(Some(&f), "m.audio", "audio/ogg; codecs=opus", 10), Ok(()));
        assert_eq!(check_file(Some(&f), "m.video", "video/mp4", 10), Err(FileRefusal::NotAllowed));
        // No features, or no file map: anything.
        assert_eq!(check_file(None, "m.video", "video/mp4", u64::MAX), Ok(()));
        assert_eq!(check_file(Some(&json!({"reply": 2})), "m.video", "video/mp4", 1), Ok(()));
        // No mime list: only the size counts.
        let only_size = json!({"file": {"m.file": {"max_size": 10}}});
        assert_eq!(check_file(Some(&only_size), "m.file", "x/y", 10), Ok(()));
        assert!(check_file(Some(&only_size), "m.file", "x/y", 11).is_err());
    }

    #[test]
    fn retention_policies() {
        let p = policy("30", 1000);
        assert_eq!(p.last_access_expiry, Some(Duration::from_secs(30 * 86400)));
        assert_eq!(p.max_cache_size, Some(1000));
        assert_eq!(p.max_file_size, Some(1000));
        assert_eq!(policy("forever", 1 << 40).last_access_expiry, None);
        assert_eq!(policy("forever", 1 << 40).max_file_size, Some(MAX_CACHED_FILE));
        assert_eq!(policy("365", 1).last_access_expiry, Some(Duration::from_secs(365 * 86400)));
        // Anything else: the default.
        assert_eq!(policy("7", 1).last_access_expiry, Some(Duration::from_secs(90 * 86400)));
        assert_eq!(policy("", 1).last_access_expiry, Some(Duration::from_secs(90 * 86400)));
    }

    #[test]
    fn ranges() {
        assert_eq!(byte_range(None, 100), Ok(None));
        assert_eq!(byte_range(Some("bytes=0-"), 100), Ok(Some((0, 99))));
        assert_eq!(byte_range(Some("bytes=10-19"), 100), Ok(Some((10, 19))));
        assert_eq!(byte_range(Some("bytes=90-200"), 100), Ok(Some((90, 99))));
        assert_eq!(byte_range(Some("bytes=-10"), 100), Ok(Some((90, 99))));
        assert_eq!(byte_range(Some("bytes=-1000"), 100), Ok(Some((0, 99))));
        assert_eq!(byte_range(Some("bytes=100-"), 100), Err(()));
        assert_eq!(byte_range(Some("bytes=5-1"), 100), Err(()));
        assert_eq!(byte_range(Some("bytes=0-1,5-6"), 100), Ok(None));
        assert_eq!(byte_range(Some("items=0-1"), 100), Ok(None));
        assert_eq!(byte_range(Some("bytes=x-1"), 100), Ok(None));
        assert_eq!(byte_range(Some("bytes=0-"), 0), Err(()));
    }

    #[test]
    fn link_previews_from_the_bridge() {
        let content = json!({
            "body": "see https://example.com/a",
            "com.beeper.linkpreviews": [
                {"matched_url": "https://example.com/a", "og:title": " A page ", "og:description": "About it", "og:site_name": "Example",
                 "og:image": "mxc://example.com/img", "og:image:width": 400, "og:image:height": "216", "og:image:type": "image/gif"},
                {"matched_url": "javascript:alert(1)", "og:title": "x"},
                {"og:url": "http://example.com/b", "beeper:image:encryption": {"url": "mxc://example.com/enc", "key": {"kty": "oct", "key_ops": ["encrypt", "decrypt"], "alg": "A256CTR", "k": "qcHVMSgYg-71CauWBezXI5qkaRb0LuIy-Wx5kIaHMIA", "ext": true}, "iv": "X85+XgHN+HEAAAAAAAAAAA", "hashes": {"sha256": "5qG4fFnbbVdlAB1Q72JDKwCagV6Dbkx9uds4rSak37c"}, "v": "v2"}},
                {"matched_url": "https://example.com/c", "og:image": "https://example.com/c.png"},
                "nonsense"
            ]
        });
        let p = link_previews(&content);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0]["index"], 0);
        assert_eq!(p[0]["title"], "A page");
        assert_eq!(p[0]["site"], "Example");
        assert_eq!(p[0]["image"], json!({"width": 400, "height": 216, "mimetype": "image/gif"}));
        assert_eq!(p[1]["index"], 2);
        assert_eq!(p[1]["url"], "http://example.com/b");
        assert!(p[1]["image"].is_object());
        assert!(!p[1].to_string().contains("qcHVMSgYg"));
        // A picture that is not an mxc URI is never fetched.
        assert_eq!(p[2]["index"], 3);
        assert!(p[2]["image"].is_null());
        assert!(matches!(preview_image_source(&content["com.beeper.linkpreviews"][2]), Some(MediaSource::Encrypted(_))));
        assert!(link_previews(&json!({"body": "x"})).is_empty());
        let edit = json!({"body": "* x", "m.new_content": content.clone()});
        assert_eq!(link_previews(previews_content(&edit)).len(), 3);
        assert!(link_previews(&json!({"com.beeper.linkpreviews": "x"})).is_empty());
    }

    #[test]
    fn sniffs_raster_images() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff_image(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff_image(b"<svg"), None);
    }
}
