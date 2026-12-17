//! Files' *Immich* place (#99): the user's own Immich server, read through
//! Rave (`crate::immich`; the API key never reaches the browser). All under
//! the Files guard (404 `FILES_DISABLED` without FILES_ENABLED).
//!
//! - `GET /api/files/sources/immich/account` → [`ImmichAccountResponse`];
//!   `PUT` `{url, api_key}` checks the key with Immich and stores it;
//!   `DELETE` forgets it (nothing changes in Immich).
//! - `GET /api/files/sources/immich/assets?q=&album=&type=image|video&next=&limit=`
//!   → [`ImmichAssetsResponse`], newest first; words go to Immich's smart
//!   search when the server has it, else to the file name.
//! - `GET /api/files/sources/immich/albums` → [`ImmichAlbumsResponse`].
//! - `GET /api/files/sources/immich/assets/{id}/thumb?size=thumbnail|preview&v=`:
//!   Immich's own thumbnail (WebP) or preview (JPEG), at most
//!   [`THUMBS_PER_USER`] per user at once (a gate of their own, apart from
//!   the mail attachments' thumbnails), kept a day by the browser (`v`
//!   changes with the picture).
//! - `GET /api/files/sources/immich/assets/{id}/original?download=1&name=`:
//!   the original as it streams (Range passed on), hardened as any untrusted
//!   file.
//! - `POST /api/files/sources/immich/save` `{asset_id, parent_id?, name?,
//!   image_ops?}`: the original (or, with `image_ops`, the edited picture) as
//!   a new file in *Saved from Immich* or the folder chosen. The Immich
//!   original is never changed.

use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use super::AppServices;
use crate::auth::session::SessionState;
use crate::error::{AppError, codes};
use crate::files::image_edit::ImageOp;
use crate::immich::{self, Conn, Fail, Immich, ImmichAccountView, ImmichAlbum, ImmichAsset, Search, Stored, ThumbSize};

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichAccountResponse {
    /// Immich can be connected on this server (Files on, not the demo).
    pub available: bool,
    /// The administrator allows some private hosts (IMMICH_ALLOWED_PRIVATE_HOSTS).
    pub allows_private: bool,
    pub account: Option<ImmichAccountView>,
    /// The account does not work as stored (`null`: it does, or it was not
    /// asked; `check=1` also asks Immich whether the key still works).
    pub problem: Option<immich::Problem>,
}

#[derive(Debug, Deserialize, Default)]
pub struct AccountQuery {
    /// `1`: ask Immich whether the key still works (Settings).
    pub check: Option<String>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichConnectBody {
    /// The server's address (`https://photos.example.com`, with or without `/api`).
    pub url: String,
    /// An API key made in Immich (Account settings → API keys).
    pub api_key: String,
}

/// Never the key, and the address only as its host (its path may be private).
impl std::fmt::Debug for ImmichConnectBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let host = url::Url::parse(immich::base_of(&self.url).as_str()).map(|u| immich::display_host(&u)).unwrap_or_else(|_| "?".into());
        f.debug_struct("ImmichConnectBody").field("host", &host).field("api_key", &"<redacted>").finish()
    }
}

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichAssetsQuery {
    /// Words: Immich's smart search ("beach at sunset"), else part of the file name.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub q: Option<String>,
    /// One album's id.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub album: Option<String>,
    /// `image` or `video`.
    #[serde(rename = "type")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub media: Option<String>,
    /// The `next` of the page before.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub next: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichAssetsResponse {
    pub items: Vec<ImmichAsset>,
    /// Pass as `next` for the next page; `null` at the end.
    pub next: Option<String>,
    /// Found by Immich's smart search (else by file name, or the timeline).
    pub smart: bool,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichAlbumsResponse {
    pub items: Vec<ImmichAlbum>,
}

#[derive(Debug, Deserialize)]
pub struct ThumbQuery {
    pub size: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct OriginalQuery {
    pub download: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImmichSaveBody {
    pub asset_id: String,
    /// The folder; absent: *Saved from Immich* at the top (made when missing).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent_id: Option<i64>,
    /// Another name; absent: the photo's own.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    /// A picture's quick edits: the copy saved is the edited picture.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub image_ops: Option<Vec<ImageOp>>,
}

fn coded(status: StatusCode, code: &'static str, message: &str) -> AppError {
    AppError::Status { status, code, message: message.to_string() }.with_code(code)
}

/// A failure as the API answers it (never the address or the key).
pub(crate) fn fail_error(f: Fail) -> AppError {
    match f {
        Fail::Url(detail) => coded(StatusCode::BAD_REQUEST, codes::IMMICH_URL_REFUSED, "This address cannot be used for Immich").with_detail(detail),
        Fail::BadKey => coded(StatusCode::BAD_REQUEST, codes::IMMICH_BAD_KEY, "Immich does not accept the API key"),
        Fail::Missing(p) => coded(StatusCode::FORBIDDEN, codes::IMMICH_PERMISSION, "The Immich API key lacks a permission").with_detail(p),
        Fail::NotFound => coded(StatusCode::NOT_FOUND, codes::IMMICH_NOT_FOUND, "Not found in Immich"),
        Fail::Unreachable(detail) => coded(StatusCode::BAD_GATEWAY, codes::IMMICH_UNREACHABLE, "The Immich server could not be reached").with_detail(detail),
        Fail::NotImmich => coded(StatusCode::BAD_GATEWAY, codes::IMMICH_NOT_IMMICH, "The server did not answer as Immich does"),
        Fail::TooLarge => super::files::too_large(),
    }
}

fn not_connected() -> AppError {
    coded(StatusCode::NOT_FOUND, codes::IMMICH_NOT_CONNECTED, "No Immich server is connected")
}

fn service() -> Result<&'static std::sync::Arc<Immich>, AppError> {
    immich::global().ok_or_else(|| AppError::NotFound("Immich is not available on this server".into()))
}

async fn stored(services: &AppServices, user: &str) -> Result<Option<Stored>, AppError> {
    crate::db::pool::with_user_db(&services.db_pool_manager, user, |c| immich::load(c).map_err(|e| e.to_string())).await.map_err(AppError::InternalError)
}

/// The user's connection and what the key may do.
pub(crate) async fn connection(services: &AppServices, user: &str) -> Result<(&'static Immich, Conn, Stored), AppError> {
    let svc = service()?;
    let s = stored(services, user).await?.ok_or_else(not_connected)?;
    // An address no longer allowed (the administrator's list changed), or a
    // key that does not open: as if not connected (connect again).
    let conn = svc.conn_of(user, &s).ok_or_else(not_connected)?;
    Ok((svc.as_ref(), conn, s))
}

pub(crate) fn needs(stored: &Stored, permission: &str) -> Result<(), AppError> {
    if immich::may(&stored.permissions, permission) { Ok(()) } else { Err(fail_error(Fail::Missing(permission.to_string()))) }
}

/// `GET /api/files/sources/immich/account[?check=1]`: the account, and
/// whether it works as stored (`problem`): it opens and its address is
/// still allowed; with `check=1` (Settings) Immich is also asked, briefly,
/// whether the key still works.
pub async fn account(Extension(session): Extension<SessionState>, services: AppServices, Query(q): Query<AccountQuery>) -> Result<Json<ImmichAccountResponse>, AppError> {
    let Some(svc) = immich::global() else {
        return Ok(Json(ImmichAccountResponse { available: false, allows_private: false, account: None, problem: None }));
    };
    let s = stored(&services, &session.user_hash).await?;
    let ask = q.check.as_deref().is_some_and(|c| c == "1" || c == "true");
    let problem = match &s {
        Some(s) => svc.problem(&session.user_hash, s, ask).await,
        None => None,
    };
    Ok(Json(ImmichAccountResponse { available: true, allows_private: svc.allows_private(), account: s.map(|s| s.view()), problem }))
}

/// `PUT /api/files/sources/immich/account`: check the address and the key
/// with Immich, then store them (replacing the account there was).
pub async fn connect(Extension(session): Extension<SessionState>, services: AppServices, Json(body): Json<ImmichConnectBody>) -> Result<Json<ImmichAccountResponse>, AppError> {
    let svc = service()?;
    let key = body.api_key.trim();
    if key.is_empty() || key.len() > immich::MAX_KEY_LEN || key.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(fail_error(Fail::BadKey));
    }
    let base = svc.check_url(&body.url).map_err(fail_error)?;
    let conn = Conn { base: base.clone(), key: key.to_string() };
    let info = svc.key_info(&conn).await.map_err(fail_error)?;
    if let Some(p) = info.missing_required().into_iter().next() {
        return Err(fail_error(Fail::Missing(p)));
    }
    let (version, smart_search) = svc.server_info(&conn).await;
    let user = session.user_hash.clone();
    let now = chrono::Utc::now().timestamp();
    let s = Stored {
        url_sealed: svc.seal(&user, "url", base.as_str()),
        key_sealed: svc.seal(&user, "key", key),
        host: immich::display_host(&base),
        key_name: info.name.chars().take(200).collect(),
        permissions: info.permissions.join(" "),
        version,
        smart_search,
        connected_at: now,
        checked_at: now,
    };
    let saved = s.clone();
    crate::db::pool::with_user_db(&services.db_pool_manager, &user, move |c| immich::save(c, &saved).map_err(|e| e.to_string()))
        .await
        .map_err(AppError::InternalError)?;
    let s = stored(&services, &user).await?.unwrap_or(s);
    Ok(Json(ImmichAccountResponse { available: true, allows_private: svc.allows_private(), account: Some(s.view()), problem: None }))
}

/// `DELETE /api/files/sources/immich/account`: forget the server and the key.
pub async fn disconnect(Extension(session): Extension<SessionState>, services: AppServices) -> Result<StatusCode, AppError> {
    service()?;
    crate::db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, |c| immich::delete(c).map_err(|e| e.to_string()))
        .await
        .map_err(AppError::InternalError)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/files/sources/immich/assets`
pub async fn assets(Extension(session): Extension<SessionState>, services: AppServices, Query(q): Query<ImmichAssetsQuery>) -> Result<Json<ImmichAssetsResponse>, AppError> {
    let (svc, conn, s) = connection(&services, &session.user_hash).await?;
    let search = Search { q: q.q, album: q.album, media: q.media, next: q.next, size: q.limit.unwrap_or(100) };
    let page = match svc.search(&conn, &search, s.smart_search).await {
        // Smart search turned off on the server since: by file name.
        Err(Fail::NotFound | Fail::Unreachable(_)) if s.smart_search && search.q.as_deref().is_some_and(|q| !q.trim().is_empty()) && search.next.is_none() => {
            svc.search(&conn, &search, false).await
        }
        other => other,
    }
    .map_err(fail_error)?;
    Ok(Json(ImmichAssetsResponse { items: page.items, next: page.next, smart: page.smart }))
}

/// `GET /api/files/sources/immich/albums`
pub async fn albums(Extension(session): Extension<SessionState>, services: AppServices) -> Result<Json<ImmichAlbumsResponse>, AppError> {
    let (svc, conn, s) = connection(&services, &session.user_hash).await?;
    needs(&s, immich::ALBUMS)?;
    Ok(Json(ImmichAlbumsResponse { items: svc.albums(&conn).await.map_err(fail_error)? }))
}

/// Immich thumbnails one user may have in flight at once. Immich makes them
/// ahead of time, so they are cheap: more than the mail thumbnails' slots.
pub const THUMBS_PER_USER: usize = 6;

static THUMB_SLOTS: crate::files::mail_thumbs::UserGate = crate::files::mail_thumbs::UserGate::new(THUMBS_PER_USER);

/// `GET /api/files/sources/immich/assets/{id}/thumb`
pub async fn thumb(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>, Query(q): Query<ThumbQuery>) -> Result<Response, AppError> {
    let size = ThumbSize::parse(q.size.as_deref()).ok_or_else(|| AppError::BadRequest("size is thumbnail or preview".into()))?;
    immich::checked_id(&id).map_err(fail_error)?;
    let (svc, conn, _) = connection(&services, &session.user_hash).await?;
    // A grid of a hundred photos does not open a hundred requests to Immich
    // at once, and does not hold up the mail attachments' thumbnails.
    let _slot = THUMB_SLOTS.slot(&session.user_hash).await;
    let (bytes, mime) = svc.thumbnail(&conn, &id, size).await.map_err(fail_error)?;
    let mut res = super::untrusted::file_response(bytes, &mime, if size == ThumbSize::Preview { "preview" } else { "thumbnail" });
    // The URL carries the picture's version (`v`): the same URL is the same picture.
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    Ok(res)
}

/// `GET /api/files/sources/immich/assets/{id}/original`
pub async fn original(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    Query(q): Query<OriginalQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    immich::checked_id(&id).map_err(fail_error)?;
    let (svc, conn, s) = connection(&services, &session.user_hash).await?;
    needs(&s, immich::DOWNLOAD)?;
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let resp = svc.original(&conn, &id, range).await.map_err(fail_error)?;
    let status = if resp.status() == reqwest::StatusCode::PARTIAL_CONTENT { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "application/octet-stream".into());
    let passthrough: Vec<(header::HeaderName, HeaderValue)> = [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ACCEPT_RANGES]
        .into_iter()
        .filter_map(|h| resp.headers().get(h.as_str()).and_then(|v| HeaderValue::from_bytes(v.as_bytes()).ok()).map(|v| (h, v)))
        .collect();
    let name = crate::files::names::sanitize(q.name.as_deref().unwrap_or_default(), "photo");
    // A failed chunk's error never carries Immich's address.
    let body = Body::from_stream(immich::body_stream(resp));
    // Headers as for any untrusted file: inline only for plain types, a
    // download with `download=1`.
    let mut res = super::untrusted::file_response(Vec::new(), &mime, &name);
    *res.body_mut() = body;
    *res.status_mut() = status;
    let h = res.headers_mut();
    for (k, v) in passthrough {
        h.insert(k, v);
    }
    if q.download.as_deref().is_some_and(|d| d == "1" || d == "true")
        && let Ok(v) = HeaderValue::from_str(&super::messages::inline_image::disposition("attachment", &name))
    {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    Ok(res)
}

/// Saves from Immich one user may have running at once: each holds an
/// upload slot and a stream from Immich (or, edited, a picture in memory).
/// More wait their turn.
pub const SAVES_PER_USER: usize = 2;

static SAVE_SLOTS: crate::files::mail_thumbs::UserGate = crate::files::mail_thumbs::UserGate::new(SAVES_PER_USER);

/// The largest picture saved with quick edits: it is read into memory to
/// be edited (a 50-megapixel picture is far less, even uncompressed TIFF).
pub const MAX_EDIT_BYTES: u64 = 256 << 20;

/// `POST /api/files/sources/immich/save`: the folder, the name and the
/// quota are checked with the size Immich gives before the original is
/// fetched; then it streams into Files (never whole in memory), within the
/// upload limit and the quota. With quick edits the picture is edited in
/// memory, at most [`MAX_EDIT_BYTES`].
pub async fn save(Extension(session): Extension<SessionState>, services: AppServices, Json(body): Json<ImmichSaveBody>) -> Result<Response, AppError> {
    immich::checked_id(&body.asset_id).map_err(fail_error)?;
    if let Some(ops) = &body.image_ops {
        super::files::check_image_ops(ops)?;
    }
    let (svc, conn, s) = connection(&services, &session.user_hash).await?;
    needs(&s, immich::DOWNLOAD)?;
    let asset = svc.asset(&conn, &body.asset_id).await.map_err(fail_error)?;
    let size = asset.size;
    let what = super::files::FromElsewhere {
        parent: body.parent_id,
        name: body.name,
        fallback: asset.filename,
        sent_mime: asset.content_type,
        image_ops: body.image_ops,
        source: format!("immich:{}", asset.id),
        default_folder: super::files::SAVED_FROM_IMMICH,
    };
    if what.image_ops.is_some() {
        let max = crate::files::max_upload_bytes(&services.config).min(MAX_EDIT_BYTES);
        if size > max {
            return Err(super::files::too_large());
        }
        let _slot = SAVE_SLOTS.slot(&session.user_hash).await;
        let (data, _, _) = svc.original_bytes(&conn, &body.asset_id, max).await.map_err(fail_error)?;
        return super::files::save_from_elsewhere(&services, &session, what, data).await;
    }
    // Refused here (folder, name, size, quota) before a byte is fetched.
    let incoming = super::files::check_incoming(&services, &session, what, size).await?;
    let _slot = SAVE_SLOTS.slot(&session.user_hash).await;
    let resp = svc.original(&conn, &body.asset_id, None).await.map_err(fail_error)?;
    if resp.content_length().is_some_and(|n| n > crate::files::max_upload_bytes(&services.config)) {
        return Err(super::files::too_large());
    }
    let broke = |why: String| coded(StatusCode::BAD_GATEWAY, codes::IMMICH_UNREACHABLE, "The Immich server could not be reached").with_detail(why);
    super::files::save_streamed(&services, &session, incoming, immich::body_stream(resp), broke).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_connect_body_never_shows_the_key_or_the_path() {
        let body = ImmichConnectBody { url: "https://photos.example.com/private/path/api".into(), api_key: "s3cret-key-value".into() };
        let s = format!("{body:?}");
        assert!(s.contains("https://photos.example.com") && s.contains("<redacted>"), "{s}");
        assert!(!s.contains("s3cret") && !s.contains("private"), "{s}");
    }

    #[test]
    fn failures_never_carry_the_address() {
        let e = fail_error(Fail::Unreachable("status 500".into()));
        let s = format!("{e:?}");
        assert!(s.contains("IMMICH_UNREACHABLE") && s.contains("status 500"));
        let e = fail_error(Fail::Missing("asset.download".into()));
        assert!(format!("{e:?}").contains("asset.download"));
    }
}
