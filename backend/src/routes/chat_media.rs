//! Files in chat (feature `matrix`): serving a media message's file or
//! thumbnail through the user's Matrix client (authenticated media,
//! encrypted attachments decrypted here, the SDK's media cache), and sending
//! files. See [`crate::matrix::media`] and the contract in
//! [`crate::routes::chat`].

use std::time::Duration;

use axum::extract::{Multipart, Path, Query};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use matrix_sdk::attachment::{AttachmentConfig, AttachmentInfo, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo, Thumbnail};
use matrix_sdk::media::MediaError;
use matrix_sdk::ruma::events::room::message::TextMessageEventContent;
use matrix_sdk::ruma::{OwnedEventId, UInt};
use serde::Deserialize;
use serde_json::{json, Value};

use super::chat::joined;
use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::matrix::media::{self, FetchError, FileRefusal};
use crate::matrix::rooms::{cap, MAX_BODY, MEDIA_TYPES};

/// The room's network or the homeserver does not take a file this large.
const CHAT_FILE_TOO_LARGE: &str = "CHAT_FILE_TOO_LARGE";
/// The room's network does not take this kind of file.
const CHAT_FILE_NOT_ALLOWED: &str = "CHAT_FILE_NOT_ALLOWED";
/// Longest file name kept, in bytes.
const MAX_FILENAME: usize = 255;

#[derive(Deserialize)]
pub struct MediaQuery {
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    download: Option<String>,
    /// The name to download as (the web app names files the network sent
    /// without one, "WhatsApp Image 2026-12-10 at 15.22.33.jpg"); cleaned
    /// as any file name.
    #[serde(default)]
    name: Option<String>,
    /// The picture of the message's link preview with this index.
    #[serde(default)]
    preview: Option<usize>,
}

fn flag(v: &Option<String>) -> bool {
    matches!(v.as_deref(), Some("1" | "true"))
}

/// A file name fit for a header and a disk: no control characters, no
/// directories, not empty.
/// Most waveform points kept.
const MAX_WAVEFORM: usize = 256;

/// A voice message's waveform as the web app sends it (comma-separated
/// numbers 0–1); anything else is dropped.
fn waveform(s: &str) -> Vec<f32> {
    s.split(',').filter_map(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0)).take(MAX_WAVEFORM).collect()
}

fn clean_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base.chars().filter(|c| !c.is_control()).collect();
    let s = cap(s.trim(), MAX_FILENAME);
    if s.is_empty() || s == "." || s == ".." { "file".to_string() } else { s }
}

/// The new content of a message's latest edit (as the room's timeline has
/// it, so only an edit by the message's sender) when that is a media message.
async fn latest_media_edit(c: &crate::matrix::UserClient, room: &matrix_sdk::Room, eid: &OwnedEventId) -> Option<Value> {
    let t = c.timeline(room.room_id()).await.ok()?;
    let item = t.item_by_event_id(eid).await?;
    let edit: Value = item.latest_edit_json()?.deserialize_as().ok()?;
    media_edit_content(&edit)
}

/// An edit event's `m.new_content` when it is a media message.
fn media_edit_content(edit: &Value) -> Option<Value> {
    let new = &edit["content"]["m.new_content"];
    new["msgtype"].as_str().filter(|t| MEDIA_TYPES.contains(t))?;
    Some(new.clone())
}

/// `GET /api/chat/rooms/{id}/media/{event_id}` (`?thumbnail=1`,
/// `?thumbnail=small` for a list's thumbnail, `?thumbnail=grid` for a tile's,
/// `?download=1`, `?preview=<index>` for a link preview's picture): the
/// file of a media message or sticker in a joined room,
/// decrypted, with the headers of a mail attachment (sandboxed, `nosniff`,
/// inline only for passive types) and single byte ranges for players.
pub async fn media(
    Extension(session): Extension<SessionState>,
    Path((id, event_id)): Path<(String, String)>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let found = message_content(&session.user_hash, &id, &event_id).await?;
    let content = &found.content;
    if let Some(index) = q.preview {
        return preview_image(&found.client.client, content, index).await;
    }
    let msgtype = found.msgtype.as_deref().ok_or_else(no_file)?;
    if let Some(side) = match q.thumbnail.as_deref() {
        Some("small") => Some(media::LIST_THUMB),
        Some("grid") => Some(media::GRID_THUMB),
        _ => None,
    } {
        return small_thumbnail(&found.client.client, msgtype, content, side).await;
    }
    let (data, mime) = fetch_bytes(&found.client.client, msgtype, content, flag(&q.thumbnail)).await?;
    let name = q
        .name
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| content_name(content));
    Ok(file_response(data, &mime, &clean_filename(&name), flag(&q.download), headers.get(header::RANGE)))
}

/// `?thumbnail=small|grid`: a list's (or tile's) thumbnail of a picture or video
/// ([`media::fetch_list_thumbnail`]), never the original; 404 when there is
/// none, and the list shows the file's icon.
async fn small_thumbnail(client: &matrix_sdk::Client, msgtype: &str, content: &Value, side: u32) -> Result<Response, AppError> {
    let name = content_name(content);
    let heic = super::files_chat::is_heic(content["info"]["mimetype"].as_str().unwrap_or_default(), &name);
    if !super::files_chat::list_thumbnail(msgtype, content, heic) {
        return Err(no_file());
    }
    let (data, mime) = media::fetch_list_thumbnail(client, msgtype, content, heic, side).await.map_err(fetch_error)?;
    Ok(file_response(data, mime, &clean_filename(&name), false, None))
}

fn no_file() -> AppError {
    AppError::NotFound("No such file".to_string())
}

/// A message of a joined room the user may see, with the content its file
/// is in.
pub(crate) struct MessageContent {
    pub client: std::sync::Arc<crate::matrix::UserClient>,
    /// The content shown: a media edit's new content, a kept file's noted one.
    pub content: Value,
    /// `m.image`, `m.file`, `m.video`, `m.audio` or `m.sticker`; `None` for
    /// a message without a file.
    pub msgtype: Option<String>,
}

/// The message `event_id` of the user's joined room `id`, as its file is
/// served (not one hidden by a removal of history or of the message).
pub(crate) async fn message_content(user: &str, id: &str, event_id: &str) -> Result<MessageContent, AppError> {
    let (c, room) = joined(user, id).await?;
    super::chat_actions::check_visible(user, &c, id, event_id).await?;
    let eid = OwnedEventId::try_from(event_id).map_err(|_| AppError::BadRequest("bad event id".to_string()))?;
    let ev = room.load_or_fetch_event(&eid, None).await.map_err(|_| no_file())?;
    let v: Value = ev.raw().deserialize_as().unwrap_or_default();
    // A deleted file the user kept (its content noted when it arrived; the
    // homeserver pruned the event's): that content.
    let kept = if v["unsigned"]["redacted_because"].is_object() || v["content"].as_object().is_some_and(|o| o.is_empty()) {
        crate::matrix::index::kept_media(user, c.account, event_id).await
    } else {
        None
    };
    let (kind, content) = match kept {
        Some(k) => (Some("m.room.message".to_string()), k),
        None => {
            let content = match latest_media_edit(&c, &room, &eid).await {
                // A placeholder the bridge later edited into the file (Google
                // Messages sends "Waiting for attachment …" until the phone
                // has delivered it): the edit's file, as the timeline shows it.
                Some(edited) => edited,
                None => v["content"].clone(),
            };
            (v["type"].as_str().map(str::to_string), content)
        }
    };
    let msgtype = match kind.as_deref() {
        Some("m.room.message") => content["msgtype"].as_str().filter(|t| MEDIA_TYPES.contains(t)).map(str::to_string),
        Some("m.sticker") => Some("m.sticker".to_string()),
        _ => None,
    };
    Ok(MessageContent { client: c, content, msgtype })
}

/// A media message's file name: `filename`, else `body`, else "file".
pub(crate) fn content_name(content: &Value) -> String {
    content["filename"]
        .as_str()
        .filter(|f| !f.is_empty())
        .or_else(|| content["body"].as_str().filter(|b| !b.is_empty()))
        .unwrap_or("file")
        .to_string()
}

/// The file (or its thumbnail) of a media content, decrypted, with its type.
pub(crate) async fn fetch_bytes(client: &matrix_sdk::Client, msgtype: &str, content: &Value, thumbnail: bool) -> Result<(Vec<u8>, String), AppError> {
    media::fetch(client, msgtype, content, thumbnail).await.map_err(fetch_error)
}

fn fetch_error(e: FetchError) -> AppError {
    match e {
        FetchError::NotFound => no_file(),
        FetchError::TooLarge => AppError::Status {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: CHAT_FILE_TOO_LARGE,
            message: "This file is larger than this server serves".to_string(),
        },
        FetchError::Failed(e) => {
            tracing::warn!(error = %e, "Matrix: media download failed");
            AppError::Status { status: StatusCode::BAD_GATEWAY, code: "CHAT_MEDIA_FAILED", message: "The file could not be fetched".to_string() }
        }
    }
}

/// A chat file as Files saves or converts it: bytes, type, a clean name.
pub(crate) struct ChatFile {
    pub data: Vec<u8>,
    pub mime: String,
    pub name: String,
    pub account: crate::matrix::Account,
}

/// The file of an image, file, video or audio message (not a sticker) the
/// user may see.
pub(crate) async fn chat_file(user: &str, id: &str, event_id: &str) -> Result<ChatFile, AppError> {
    let found = message_content(user, id, event_id).await?;
    let msgtype = found.msgtype.as_deref().filter(|t| MEDIA_TYPES.contains(t)).ok_or_else(no_file)?;
    let (data, mime) = fetch_bytes(&found.client.client, msgtype, &found.content, false).await?;
    Ok(ChatFile { data, mime, name: clean_filename(&content_name(&found.content)), account: found.client.account })
}

/// `GET /api/chat/rooms/{id}/media/{event_id}/preview.pdf`: an office file
/// posted in a chat as PDF for the preview, through the converter (and
/// cache) mail attachments and Files use.
pub async fn preview_pdf(
    Extension(session): Extension<SessionState>,
    services: super::AppServices,
    Path((id, event_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    use super::messages::office_preview::{busy, converted_pdf, pdf_stem, status as preview_status};
    use crate::office_preview::{looks_like, office_extension};
    let Some(converter) = services.office_preview.clone() else {
        return Err(AppError::NotFound("Office previews are not enabled on this server".into()));
    };
    let Some(_slot) = converter.begin(&session.user_hash) else {
        return Ok(busy(StatusCode::TOO_MANY_REQUESTS, "Other previews are still being converted", "5"));
    };
    let file = chat_file(&session.user_hash, &id, &event_id).await?;
    let Some(ext) = office_extension(&file.mime, Some(&file.name)).filter(|e| converter.handles(e)) else {
        return Err(preview_status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not an office document"));
    };
    if file.data.is_empty() {
        return Err(preview_status(StatusCode::UNPROCESSABLE_ENTITY, "PREVIEW_UNREADABLE", "The file is empty"));
    }
    if file.data.len() as u64 > converter.max_bytes {
        return Err(preview_status(StatusCode::PAYLOAD_TOO_LARGE, "PREVIEW_TOO_LARGE", "The file is too large to preview"));
    }
    // LibreOffice goes by the content, not the name.
    if !looks_like(ext, &file.data) {
        return Err(preview_status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not an office document"));
    }
    let stem = Some(pdf_stem(&file.name)).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "file".to_string());
    converted_pdf(&session, &services.db_pool_manager, &converter, ext, &file.data, &stem).await
}

/// Avatar thumbnail sizes the web app asks for (CSS pixels 24–48 at 1× and
/// 2×); anything else is the larger.
const AVATAR_SIZES: [u32; 2] = [48, 96];
/// A server that cannot make a thumbnail: the picture itself, up to this.
const MAX_AVATAR_FILE: usize = 2 * 1024 * 1024;
/// Avatars never change under an `mxc://` URI: kept for 30 days.
const AVATAR_CACHE: &str = "private, max-age=2592000, immutable";

#[derive(Deserialize)]
pub struct AvatarQuery {
    #[serde(default)]
    account: crate::matrix::Account,
    mxc: String,
    #[serde(default)]
    size: Option<u32>,
}

/// The `ETag` of an avatar: the URI and size it was made for (the bytes
/// under an `mxc://` URI do not change).
fn avatar_etag(mxc: &str, size: u32) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(mxc.as_bytes());
    h.update(size.to_be_bytes());
    let d = h.finalize();
    format!("\"{}\"", d[..12].iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// `GET /api/chat/avatar?account=main|external&mxc=mxc://…&size=48|96`: a
/// person's or room's picture as a square thumbnail (cropped), fetched by
/// the user's own client of that account (authenticated media, so only what
/// the account could fetch anyway) through the SDK's media cache. Only PNG,
/// JPEG, WebP and GIF by their bytes (no SVG); hardened as chat media,
/// cached privately with an `ETag`.
pub async fn avatar(
    Extension(session): Extension<SessionState>,
    Query(q): Query<AvatarQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if !crate::matrix::rooms::valid_mxc(&q.mxc) {
        return Err(AppError::BadRequest("bad mxc URI".to_string()));
    }
    let size = q.size.filter(|s| AVATAR_SIZES.contains(s)).unwrap_or(AVATAR_SIZES[1]);
    let c = super::chat::account_client(&session.user_hash, q.account).await?;
    let etag = avatar_etag(&q.mxc, size);
    let fresh = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    if fresh {
        let mut res = StatusCode::NOT_MODIFIED.into_response();
        avatar_headers(res.headers_mut(), &etag);
        return Ok(res);
    }
    let data = media::fetch_avatar(&c.client, &q.mxc, size, MAX_AVATAR_FILE).await.map_err(|e| match e {
        FetchError::NotFound => AppError::NotFound("No such picture".to_string()),
        FetchError::TooLarge => AppError::Status {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: CHAT_FILE_TOO_LARGE,
            message: "This picture is larger than this server serves".to_string(),
        },
        FetchError::Failed(e) => {
            tracing::debug!(error = %e, "Matrix: avatar download failed");
            AppError::Status { status: StatusCode::BAD_GATEWAY, code: "CHAT_MEDIA_FAILED", message: "The picture could not be fetched".to_string() }
        }
    })?;
    let Some(mime) = media::sniff_image(&data) else {
        return Err(AppError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: CHAT_FILE_NOT_ALLOWED,
            message: "Not a picture this server shows".to_string(),
        });
    };
    let mut res = super::untrusted::file_response(data, mime, "avatar");
    avatar_headers(res.headers_mut(), &etag);
    Ok(res)
}

fn avatar_headers(h: &mut HeaderMap, etag: &str) {
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(AVATAR_CACHE));
    if let Ok(v) = HeaderValue::from_str(etag) {
        h.insert(header::ETAG, v);
    }
    super::untrusted::harden(h);
}

/// The picture of a link preview (`?preview=<index>`): raster images only,
/// hardened as chat media, cached privately.
async fn preview_image(client: &matrix_sdk::Client, content: &Value, index: usize) -> Result<Response, AppError> {
    let data = media::fetch_preview_image(client, content, index).await.map_err(|e| match e {
        FetchError::NotFound => AppError::NotFound("No such picture".to_string()),
        FetchError::TooLarge => AppError::Status {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: CHAT_FILE_TOO_LARGE,
            message: "This picture is larger than this server serves".to_string(),
        },
        FetchError::Failed(e) => {
            tracing::debug!(error = %e, "Matrix: preview picture download failed");
            AppError::Status { status: StatusCode::BAD_GATEWAY, code: "CHAT_MEDIA_FAILED", message: "The picture could not be fetched".to_string() }
        }
    })?;
    let Some(mime) = media::sniff_image(&data) else {
        return Err(AppError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: CHAT_FILE_NOT_ALLOWED,
            message: "Not a picture this server shows".to_string(),
        });
    };
    let mut res = super::untrusted::file_response(data, mime, "preview");
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=604800"));
    Ok(res)
}

/// The bytes as a hardened file response (see `routes::untrusted`), a
/// single byte range of them when asked.
fn file_response(data: Vec<u8>, mime: &str, filename: &str, download: bool, range: Option<&HeaderValue>) -> Response {
    let served = media::served_type(mime);
    let len = data.len() as u64;
    let (status, body, content_range) = match media::byte_range(range.and_then(|r| r.to_str().ok()), len) {
        Ok(None) => (StatusCode::OK, data, None),
        Ok(Some((a, b))) => (StatusCode::PARTIAL_CONTENT, data[a as usize..=b as usize].to_vec(), Some(format!("bytes {a}-{b}/{len}"))),
        Err(()) => {
            let mut res = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{len}")) {
                res.headers_mut().insert(header::CONTENT_RANGE, v);
            }
            super::untrusted::harden(res.headers_mut());
            return res;
        }
    };
    let mut res = super::untrusted::file_response(body, &served, filename);
    *res.status_mut() = status;
    let h = res.headers_mut();
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    // A Matrix file never changes; the response is the user's own.
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=604800"));
    if let Some(v) = content_range.and_then(|r| HeaderValue::from_str(&r).ok()) {
        h.insert(header::CONTENT_RANGE, v);
    }
    if download && let Ok(v) = HeaderValue::from_str(&super::messages::inline_image::disposition("attachment", filename)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    res
}

fn refusal(r: FileRefusal) -> AppError {
    match r {
        FileRefusal::TooLarge { max } => AppError::Status {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: CHAT_FILE_TOO_LARGE,
            message: format!("This chat takes files up to {max} bytes"),
        },
        FileRefusal::NotAllowed => AppError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: CHAT_FILE_NOT_ALLOWED,
            message: "This chat does not take this kind of file".to_string(),
        },
    }
}

/// What the web app sent with a file.
#[derive(Default)]
struct Upload {
    file: Option<(String, String, Vec<u8>)>,
    thumbnail: Option<Vec<u8>>,
    caption: Option<String>,
    width: Option<u64>,
    height: Option<u64>,
    duration_ms: Option<u64>,
    thumbnail_width: Option<u64>,
    thumbnail_height: Option<u64>,
    /// A recorded voice message (MSC3245), with its waveform (0–1 each).
    voice: bool,
    waveform: Option<Vec<f32>>,
    reply_to: Option<String>,
    thread: Option<String>,
}

async fn read_upload(mut multipart: Multipart) -> Result<Upload, AppError> {
    let bad = |e: axum::extract::multipart::MultipartError| AppError::BadRequest(format!("Invalid multipart data: {e}"));
    let mut u = Upload::default();
    while let Some(field) = multipart.next_field().await.map_err(bad)? {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                let filename = clean_filename(field.file_name().unwrap_or("file"));
                let ct = field.content_type().unwrap_or("application/octet-stream").to_string();
                let data = field.bytes().await.map_err(bad)?;
                if data.len() > media::MAX_UPLOAD {
                    return Err(refusal(FileRefusal::TooLarge { max: media::MAX_UPLOAD as u64 }));
                }
                u.file = Some((filename, ct, data.to_vec()));
            }
            "thumbnail" => {
                let data = field.bytes().await.map_err(bad)?;
                if data.len() > media::MAX_THUMBNAIL {
                    return Err(AppError::BadRequest("thumbnail too large".to_string()));
                }
                u.thumbnail = Some(data.to_vec());
            }
            "caption" => u.caption = Some(cap(&field.text().await.map_err(bad)?, MAX_BODY)),
            "voice" => u.voice = field.text().await.map_err(bad)?.trim() == "1",
            "waveform" => u.waveform = Some(waveform(&field.text().await.map_err(bad)?)),
            "reply_to" | "thread" => {
                let v = field.text().await.map_err(bad)?.trim().to_string();
                let v = (!v.is_empty()).then_some(v);
                if name == "thread" { u.thread = v } else { u.reply_to = v }
            }
            "width" | "height" | "duration" | "thumbnail_width" | "thumbnail_height" => {
                let v = field.text().await.map_err(bad)?.trim().parse::<u64>().ok();
                match name.as_str() {
                    "width" => u.width = v,
                    "height" => u.height = v,
                    "duration" => u.duration_ms = v,
                    "thumbnail_width" => u.thumbnail_width = v,
                    _ => u.thumbnail_height = v,
                }
            }
            _ => {}
        }
    }
    Ok(u)
}

/// `POST /api/chat/rooms/{id}/attachments` (multipart): upload a file and
/// send it as an image, video, audio or file message (encrypted in an
/// encrypted room), with the image size, a thumbnail and a caption the web
/// app made; `voice=1` (with `waveform`) makes a recorded clip a voice
/// message, `reply_to` / `thread` relate it as text does
/// ([`super::chat_compose`]). Checked against the network's
/// `com.beeper.room_features` and the homeserver's upload limit first.
pub async fn send_attachment(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    multipart: Multipart,
) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    let u = read_upload(multipart).await?;
    let (filename, ct, data) = u.file.ok_or_else(|| AppError::BadRequest("No file".to_string()))?;
    let mime: mime::Mime = ct.parse().unwrap_or(mime::APPLICATION_OCTET_STREAM);
    let msgtype = media::msgtype_for(mime.essence_str());
    let size = data.len() as u64;
    let features = c.meta.features(&room).await;
    // A voice message goes by the network's voice entry when it has one.
    let kind = match features.as_ref() {
        Some(f) if u.voice && msgtype == "m.audio" && f["file"][media::VOICE_TYPE].is_object() => media::VOICE_TYPE,
        _ => msgtype,
    };
    media::check_file(features.as_ref(), kind, mime.essence_str(), size).map_err(refusal)?;
    if let Ok(max) = c.client.load_or_fetch_max_upload_size().await
        && size > u64::from(max)
    {
        return Err(refusal(FileRefusal::TooLarge { max: max.into() }));
    }

    let n = |v: Option<u64>| v.and_then(UInt::new);
    let duration = u.duration_ms.map(Duration::from_millis);
    let info = match msgtype {
        "m.image" => AttachmentInfo::Image(BaseImageInfo { width: n(u.width), height: n(u.height), size: UInt::new(size), ..Default::default() }),
        "m.video" => AttachmentInfo::Video(BaseVideoInfo { width: n(u.width), height: n(u.height), size: UInt::new(size), duration, ..Default::default() }),
        "m.audio" if u.voice => AttachmentInfo::Voice(BaseAudioInfo { duration, size: UInt::new(size), waveform: u.waveform }),
        "m.audio" => AttachmentInfo::Audio(BaseAudioInfo { duration, size: UInt::new(size), ..Default::default() }),
        _ => AttachmentInfo::File(BaseFileInfo { size: UInt::new(size) }),
    };
    // A thumbnail only for pictures and videos, and only a raster image.
    let thumbnail = u.thumbnail.filter(|_| matches!(msgtype, "m.image" | "m.video")).and_then(|t| {
        let ty: mime::Mime = media::sniff_image(&t)?.parse().ok()?;
        Some(Thumbnail {
            size: UInt::new(t.len() as u64)?,
            width: n(u.thumbnail_width)?,
            height: n(u.thumbnail_height)?,
            content_type: ty,
            data: t,
        })
    });
    let reply = super::chat_compose::reply_for(u.reply_to.as_deref(), u.thread.as_deref())?;
    let mut config = AttachmentConfig::new().info(info).thumbnail(thumbnail).reply(reply);
    if let Some(caption) = u.caption.filter(|c| !c.trim().is_empty()) {
        config = config.caption(Some(TextMessageEventContent::markdown(caption)));
    }
    room.send_attachment(filename, &mime, data, config).store_in_cache().await.map_err(|e| match e {
        matrix_sdk::Error::Media(MediaError::MediaTooLargeToUpload { max, .. }) => refusal(FileRefusal::TooLarge { max: max.into() }),
        e => {
            tracing::warn!(error = %e, "Matrix: sending a file failed");
            AppError::Status { status: StatusCode::BAD_GATEWAY, code: "CHAT_SEND_FAILED", message: "The file could not be sent".to_string() }
        }
    })?;
    Ok(Json(json!({ "status": "sent" })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_etags() {
        let a = avatar_etag("mxc://example.com/a", 48);
        assert!(a.starts_with('"') && a.ends_with('"') && a.len() == 26);
        assert_eq!(a, avatar_etag("mxc://example.com/a", 48));
        assert_ne!(a, avatar_etag("mxc://example.com/a", 96));
        assert_ne!(a, avatar_etag("mxc://example.com/b", 48));
        let mut h = HeaderMap::new();
        avatar_headers(&mut h, &a);
        assert_eq!(h[header::CACHE_CONTROL], AVATAR_CACHE);
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }

    #[test]
    fn a_placeholder_edited_into_a_file_serves_the_file() {
        // Google Messages: "Waiting for attachment" first, the picture as an edit.
        let edit = json!({"type": "m.room.message", "content": {
            "msgtype": "m.image", "body": "* photo.jpeg",
            "m.new_content": {"msgtype": "m.image", "body": "photo.jpeg", "url": "mxc://example.com/p", "info": {"mimetype": "image/jpeg"}},
            "m.relates_to": {"rel_type": "m.replace", "event_id": "$placeholder"}}});
        let new = media_edit_content(&edit).expect("the edit's file");
        assert_eq!(new["url"], "mxc://example.com/p");
        assert!(media::source(&new).is_some());
        // A text edit is not a file.
        let text = json!({"content": {"m.new_content": {"msgtype": "m.text", "body": "hi"}}});
        assert!(media_edit_content(&text).is_none());
        assert!(media_edit_content(&json!({"content": {}})).is_none());
    }

    #[test]
    fn waveforms_are_clamped() {
        assert_eq!(waveform("0, 0.5,2,-1,x,NaN"), vec![0.0, 0.5, 1.0, 0.0]);
        assert_eq!(waveform(&"0.1,".repeat(1000)).len(), MAX_WAVEFORM);
    }

    #[test]
    fn file_names_are_cleaned() {
        assert_eq!(clean_filename("../../etc/passwd"), "passwd");
        assert_eq!(clean_filename("C:\\x\\a b.png"), "a b.png");
        assert_eq!(clean_filename("a\r\nb.txt"), "ab.txt");
        assert_eq!(clean_filename(""), "file");
        assert_eq!(clean_filename(".."), "file");
        assert!(clean_filename(&"å".repeat(400)).len() <= MAX_FILENAME);
    }

    #[test]
    fn served_files_are_hardened_and_ranged() {
        let res = file_response(b"<svg onload=alert(1)/>".to_vec(), "image/svg+xml", "x.svg", false, None);
        let h = res.headers();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(h[header::CONTENT_TYPE], "application/octet-stream");
        assert!(h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("attachment;"));
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("sandbox"));

        let res = file_response(b"<html>".to_vec(), "text/html", "x.html", false, None);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/octet-stream");

        let res = file_response(vec![1, 2, 3], "image/png", "a.png", false, None);
        assert!(res.headers()[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("inline;"));
        let res = file_response(vec![1, 2, 3], "image/png", "a.png", true, None);
        assert!(res.headers()[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("attachment;"));

        let range = HeaderValue::from_static("bytes=1-");
        let res = file_response(vec![1, 2, 3], "video/mp4", "v.mp4", false, Some(&range));
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(res.headers()[header::CONTENT_RANGE], "bytes 1-2/3");
        assert_eq!(res.headers()[header::CONTENT_TYPE], "video/mp4");
        let bad = HeaderValue::from_static("bytes=9-");
        let res = file_response(vec![1, 2, 3], "video/mp4", "v.mp4", false, Some(&bad));
        assert_eq!(res.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(res.headers()[header::CONTENT_RANGE], "bytes */3");
    }
}
