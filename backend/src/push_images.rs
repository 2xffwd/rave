//! Pictures in notifications (#120): a sender's avatar and a chat picture's
//! thumbnail, fetched by the device after the push arrived.
//!
//! A push service takes about 4 KB (the app's relay record leaves
//! [`crate::native_push::MAX_PLAINTEXT`] bytes of JSON), too little for even
//! a small JPEG next to the text. So the encrypted payload carries a short
//! signed path instead, and the app (or the service worker) fetches it with a
//! short timeout, showing the text alone when that fails or takes too long.
//!
//! `GET /api/push/img/{token}` needs no session (the push handler has none):
//! - the token is sealed (AES-256-GCM, a key of its own derived from
//!   `push_img.key`) over the user, the expiry and one picture, so a path
//!   works only for the user it was made for, only for its picture, and
//!   only for [`TTL_SECS`]; and it says nothing to whoever sees it (a
//!   proxy's access log: no user hash, address or room).
//! - The picture is an avatar (at most [`AVATAR_PX`] px) or a chat picture's
//!   thumbnail (at most [`THUMB_PX`] px): a mail sender's address, a chat
//!   member's `mxc://` avatar on one of the user's accounts, or a message
//!   (room and event) whose thumbnail is wanted. Nothing else can be named.
//! - A thumbnail is the sender's thumbnail (decrypted in an encrypted room) or
//!   the homeserver's of a plain picture, never the original
//!   ([`crate::matrix::media::fetch_list_thumbnail`]). Everything is decoded
//!   and made again as a small JPEG (PNG with transparency) before it is
//!   served, so only raster pixels leave the server.
//! - The bytes are the sender's, so decoding is guarded as for the
//!   thumbnails of Files (JPEG, PNG, WebP, GIF and TIFF are decoded in the
//!   server there too): the header's size is checked before any pixel is
//!   decoded, with limits far below the image editor's ([`THUMB_MAX_PIXELS`],
//!   [`AVATAR_MAX_PIXELS`]), the decoder's allocations are capped to match,
//!   and at most [`MAX_DECODING`] pictures are decoded at once.
//! - Every device of the user fetches the same picture as the push arrives,
//!   and the next message of a sender names the same avatar: each picture is
//!   made once and kept for [`TTL_SECS`] ([`Cache`], one fetch at a time per
//!   picture, the others wait for it).
//!
//! The paths go only into the end-to-end encrypted payload, never into
//! anything the push service or the relay can read.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;

use crate::db;
use crate::secret_box::SecretBox;

/// How long a signed path works: enough for a push to arrive and be shown,
/// not to be kept.
pub const TTL_SECS: i64 = 15 * 60;
/// Longest side of an avatar, pixels.
pub const AVATAR_PX: u32 = 96;
/// Longest side of a thumbnail, pixels.
pub const THUMB_PX: u32 = 320;
/// Longest token made or accepted (base64url characters): a room and an
/// event id of 255 bytes each fit; longer is no picture, not a refused one.
const MAX_TOKEN: usize = 1024;
/// What the sealed token is bound to.
const AAD: &str = "rave-push-img v2";
/// A picture that takes longer than this to find is not served.
const FETCH_TIMEOUT: Duration = Duration::from_secs(6);
/// The largest thumbnail decoded: a side, and pixels in all (from the header,
/// before any pixel is decoded).
pub const THUMB_MAX_SIDE: u32 = 4096;
pub const THUMB_MAX_PIXELS: u64 = 16_000_000;
/// The largest avatar decoded.
pub const AVATAR_MAX_SIDE: u32 = 2048;
pub const AVATAR_MAX_PIXELS: u64 = 4_000_000;
/// Pictures decoded at once for these paths, on the whole server.
pub const MAX_DECODING: usize = 2;
/// How long a fetch waits for a turn to decode before it gives up (404).
const DECODE_WAIT: Duration = Duration::from_secs(5);
/// Pictures kept made ([`Cache`]): at most this many, and this many bytes.
const CACHE_ENTRIES: usize = 256;
const CACHE_BYTES: usize = 24 * 1024 * 1024;
/// How long a picture that could not be made is remembered as missing (a
/// slow homeserver may answer the next time).
const MISS_SECS: i64 = 60;
/// The most bytes read for an avatar before it is made small.
#[cfg(feature = "matrix")]
const MAX_AVATAR_FILE: usize = 2 * 1024 * 1024;
const PATH_PREFIX: &str = "/api/push/img/";
// Minutes, not hours: a path must not outlive the notification.
const _: () = assert!(TTL_SECS <= 30 * 60);

struct State {
    sealer: SecretBox,
    db: Arc<db::pool::DbPoolManager>,
}

static STATE: OnceLock<State> = OnceLock::new();
static DECODING: LazyLock<Arc<tokio::sync::Semaphore>> = LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(MAX_DECODING)));
static CACHE: LazyLock<Cache> = LazyLock::new(Cache::default);

/// A picture as served: its bytes and type; None when there is none.
type Pic = Option<(Bytes, &'static str)>;

struct Cached {
    pic: Arc<tokio::sync::OnceCell<Pic>>,
    /// Unix seconds after which it is made again.
    until: i64,
}

/// Pictures made for the paths, by user and picture (not by path: every
/// push signs a new one), for [`TTL_SECS`] (a miss for [`MISS_SECS`]).
/// Requests for a picture being made wait for it instead of fetching and
/// decoding it again.
#[derive(Default)]
struct Cache {
    entries: std::sync::Mutex<HashMap<String, Cached>>,
}

impl Cache {
    async fn get_or_make<F, Fut>(&self, key: String, now: i64, make: F) -> Pic
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Pic>,
    {
        let cell = {
            let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            map.retain(|_, c| c.until > now);
            if !map.contains_key(&key) {
                Self::make_room(&mut map);
            }
            map.entry(key.clone()).or_insert_with(|| Cached { pic: Default::default(), until: now + TTL_SECS }).pic.clone()
        };
        let pic = cell.get_or_init(make).await.clone();
        if pic.is_none() {
            let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = map.get_mut(&key).filter(|c| Arc::ptr_eq(&c.pic, &cell)) {
                c.until = c.until.min(now + MISS_SECS);
            }
        }
        pic
    }

    /// Room for one more: the entries that end first go.
    fn make_room(map: &mut HashMap<String, Cached>) {
        let bytes = |map: &HashMap<String, Cached>| map.values().filter_map(|c| c.pic.get()?.as_ref().map(|(b, _)| b.len())).sum::<usize>();
        while !map.is_empty() && (map.len() >= CACHE_ENTRIES || bytes(map) > CACHE_BYTES) {
            let Some(first) = map.iter().min_by_key(|(_, c)| c.until).map(|(k, _)| k.clone()) else { break };
            map.remove(&first);
        }
    }
}

/// Load (or make) the key at startup.
pub fn init(data_dir: &str, db: Arc<db::pool::DbPoolManager>) -> Result<(), String> {
    let secret = crate::link_proxy::load_or_create_key_file(data_dir, "push_img.key")?;
    let _ = STATE.set(State { sealer: sealer(&secret), db });
    Ok(())
}

/// One picture a path may name.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A mail sender's image (contact photo, Gravatar, BIMI, site icon) by
    /// their address, as the message list shows it.
    MailAvatar { email: String },
    /// A chat member's avatar (`mxc://`) on one of the user's accounts.
    ChatAvatar { account: String, mxc: String },
    /// The thumbnail of a picture or video message.
    ChatThumb { room: String, event: String },
}

impl Target {
    /// `a` for avatars, `t` for thumbnails.
    pub fn kind(&self) -> &'static str {
        match self {
            Target::MailAvatar { .. } | Target::ChatAvatar { .. } => "a",
            Target::ChatThumb { .. } => "t",
        }
    }

    /// The picture as the token holds it: its shape and parts on lines.
    fn raw(&self) -> String {
        match self {
            Target::MailAvatar { email } => format!("m\n{email}"),
            Target::ChatAvatar { account, mxc } => format!("c\n{account}\n{mxc}"),
            Target::ChatThumb { room, event } => format!("r\n{room}\n{event}"),
        }
    }

    fn parse(raw: &str) -> Option<Target> {
        if raw.chars().any(|c| c.is_control() && c != '\n') {
            return None;
        }
        let parts: Vec<&str> = raw.split('\n').collect();
        Some(match parts.as_slice() {
            ["m", email] if !email.is_empty() => Target::MailAvatar { email: email.to_string() },
            ["c", account, mxc] if matches!(*account, "main" | "external") && mxc.starts_with("mxc://") => {
                Target::ChatAvatar { account: account.to_string(), mxc: mxc.to_string() }
            }
            ["r", room, event] if room.starts_with('!') && event.starts_with('$') => Target::ChatThumb { room: room.to_string(), event: event.to_string() },
            _ => return None,
        })
    }
}

/// The token's key from the key file.
fn sealer(secret: &[u8]) -> SecretBox {
    SecretBox::derive(secret, "push-img", false)
}

/// The path for `target`, for `user`, working until `now + TTL_SECS`; None
/// when the picture's name is too long for a path.
pub fn sign_with(sealer: &SecretBox, user: &str, target: &Target, now: i64) -> Option<String> {
    let exp = now + TTL_SECS;
    let plain = format!("{user}\n{exp}\n{}", target.raw());
    let token = B64.encode(sealer.seal(AAD, plain.as_bytes()));
    (token.len() <= MAX_TOKEN).then(|| format!("{PATH_PREFIX}{token}"))
}

/// [`sign_with`] the server's key; None before [`init`].
pub fn sign(user: &str, target: &Target) -> Option<String> {
    let state = STATE.get()?;
    sign_with(&state.sealer, user, target, chrono::Utc::now().timestamp())
}

/// Open a path's token: the user and the picture it names, or why not.
pub fn verify_with(sealer: &SecretBox, token: &str, now: i64) -> Result<(String, Target), &'static str> {
    if token.len() > MAX_TOKEN {
        return Err("too long");
    }
    let sealed = B64.decode(token).map_err(|_| "not a token")?;
    let (plain, _) = sealer.open(AAD, &sealed).ok_or("bad token")?;
    let plain = String::from_utf8(plain).map_err(|_| "bad token")?;
    let mut parts = plain.splitn(3, '\n');
    let (Some(user), Some(exp), Some(raw)) = (parts.next(), parts.next(), parts.next()) else { return Err("bad token") };
    let exp: i64 = exp.parse().map_err(|_| "bad token")?;
    if exp < now {
        return Err("expired");
    }
    if exp > now + TTL_SECS + 60 {
        return Err("expiry too far ahead");
    }
    let target = Target::parse(raw).ok_or("bad target")?;
    Ok((user.to_string(), target))
}

/// Shrink picture bytes to an avatar ([`AVATAR_PX`]) or a thumbnail
/// ([`THUMB_PX`]): a JPEG, or a PNG when it has transparency. None for
/// anything that is not a raster picture, or is larger than such a picture
/// may be ([`AVATAR_MAX_PIXELS`], [`THUMB_MAX_PIXELS`]; read from the header,
/// nothing decoded).
pub fn shrink(data: &[u8], avatar: bool) -> Option<(Vec<u8>, &'static str)> {
    use image::{DynamicImage, ImageFormat};
    let (side, max_side, max_pixels) =
        if avatar { (AVATAR_PX, AVATAR_MAX_SIDE, AVATAR_MAX_PIXELS) } else { (THUMB_PX, THUMB_MAX_SIDE, THUMB_MAX_PIXELS) };
    let (img, _) = crate::files::image_edit::decode_within(data, max_side, max_pixels).ok()?;
    let small = if img.width() > side || img.height() > side { img.thumbnail(side, side) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    if small.color().has_alpha() {
        DynamicImage::ImageRgba8(small.to_rgba8()).write_to(&mut out, ImageFormat::Png).ok()?;
        Some((out.into_inner(), "image/png"))
    } else {
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80);
        DynamicImage::ImageRgb8(small.to_rgb8()).write_with_encoder(enc).ok()?;
        Some((out.into_inner(), "image/jpeg"))
    }
}

/// `GET /api/push/img/{token}`
pub async fn serve(Path(token): Path<String>) -> Response {
    let Some(state) = STATE.get() else { return StatusCode::NOT_FOUND.into_response() };
    let (user, t) = match verify_with(&state.sealer, &token, chrono::Utc::now().timestamp()) {
        Ok(found) => found,
        Err(reason) => {
            tracing::debug!(reason, "Push picture refused");
            return StatusCode::NOT_FOUND.into_response();
        }
    };
    let key = format!("{user}\n{}", t.raw());
    let Some((bytes, mime)) = CACHE.get_or_make(key, chrono::Utc::now().timestamp(), || make(state, &user, &t)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = Response::new(axum::body::Body::from(bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=900"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; sandbox"));
    res
}

/// The picture found and made small: fetched within [`FETCH_TIMEOUT`], then
/// decoded in a turn of [`DECODING`] (waiting at most [`DECODE_WAIT`] for it).
async fn make(state: &State, user: &str, t: &Target) -> Pic {
    let bytes = tokio::time::timeout(FETCH_TIMEOUT, fetch(state, user, t)).await.ok()??;
    let turn = tokio::time::timeout(DECODE_WAIT, Arc::clone(&DECODING).acquire_owned()).await.ok()?.ok()?;
    let avatar = t.kind() == "a";
    // The turn goes with the decode: a request given up on does not free it
    // while its picture is still being decoded.
    let made = tokio::task::spawn_blocking(move || {
        let made = shrink(&bytes, avatar);
        drop(turn);
        made
    })
    .await
    .ok()??;
    Some((Bytes::from(made.0), made.1))
}

/// The picture's bytes as found (made small afterwards).
async fn fetch(state: &State, user: &str, t: &Target) -> Option<Vec<u8>> {
    match t {
        Target::MailAvatar { email } => {
            let service = crate::avatars::global()?;
            let list = db::pool::with_user_db(&state.db, user, db::display_preferences::sender_images).await.ok()?;
            let sources = crate::avatars::Sources::from_list(&list);
            let email = crate::avatars::normalize_email(email)?;
            match service.lookup(user, &email, sources, crate::avatars::When::Delivery).await {
                crate::avatars::Answer::Image { key, .. } => service.image(user, &key).await.map(|(b, _)| b),
                _ => None,
            }
        }
        #[cfg(feature = "matrix")]
        Target::ChatAvatar { account, mxc } => {
            if !crate::matrix::rooms::valid_mxc(mxc) {
                return None;
            }
            let account = if account == "external" { crate::matrix::Account::External } else { crate::matrix::Account::Main };
            let c = crate::matrix::global()?.get_account(user, account).await?;
            crate::matrix::media::fetch_avatar(&c.client, mxc, AVATAR_PX, MAX_AVATAR_FILE).await.ok()
        }
        #[cfg(feature = "matrix")]
        Target::ChatThumb { room, event } => {
            let found = crate::routes::chat_media::message_content(user, room, event).await.ok()?;
            let msgtype = found.msgtype.as_deref()?;
            let content = &found.content;
            let name = crate::routes::chat_media::content_name(content);
            let heic = crate::routes::files_chat::is_heic(content["info"]["mimetype"].as_str().unwrap_or_default(), &name);
            if !crate::routes::files_chat::list_thumbnail(msgtype, content, heic) {
                return None;
            }
            crate::matrix::media::fetch_list_thumbnail(&found.client.client, msgtype, content, heic, THUMB_PX).await.ok().map(|(b, _)| b)
        }
        #[cfg(not(feature = "matrix"))]
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn key() -> SecretBox {
        sealer(b"0123456789abcdef0123456789abcdef")
    }

    fn token(path: &str) -> &str {
        let token = path.strip_prefix(PATH_PREFIX).unwrap();
        assert!(!token.contains('/') && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'), "{path}");
        token
    }

    fn thumb() -> Target {
        Target::ChatThumb { room: "!room:example.org".into(), event: "$event:example.org".into() }
    }

    #[test]
    fn a_path_names_its_picture_for_its_user() {
        let now = 1_800_000_000;
        for t in [
            thumb(),
            Target::MailAvatar { email: "anna@example.com".into() },
            Target::ChatAvatar { account: "main".into(), mxc: "mxc://example.org/abc".into() },
        ] {
            let path = sign_with(&key(), ALICE, &t, now).unwrap();
            assert_eq!(verify_with(&key(), token(&path), now + 60), Ok((ALICE.to_string(), t)));
        }
    }

    #[test]
    fn a_path_tells_nothing_of_whom_or_what() {
        let t = Target::MailAvatar { email: "anna@example.com".into() };
        let path = sign_with(&key(), ALICE, &t, 1_800_000_000).unwrap();
        assert!(!path.contains(ALICE) && !path.contains(&B64.encode(t.raw())) && !path.contains("anna"), "{path}");
        // Two pushes of the same picture: two unrelated paths.
        assert_ne!(path, sign_with(&key(), ALICE, &t, 1_800_000_000).unwrap());
    }

    #[test]
    fn paths_expire_within_minutes() {
        let now = 1_800_000_000;
        let path = sign_with(&key(), ALICE, &thumb(), now).unwrap();
        assert!(verify_with(&key(), token(&path), now + TTL_SECS).is_ok());
        assert_eq!(verify_with(&key(), token(&path), now + TTL_SECS + 1), Err("expired"));
        // Made with a clock far ahead: not something this server signed now.
        let ahead = sign_with(&key(), ALICE, &thumb(), now + 3600).unwrap();
        assert_eq!(verify_with(&key(), token(&ahead), now), Err("expiry too far ahead"));
    }

    #[test]
    fn a_changed_or_foreign_token_is_refused() {
        let now = 1_800_000_000;
        let path = sign_with(&key(), ALICE, &thumb(), now).unwrap();
        let t = token(&path);
        // One character changed.
        let mut chars: Vec<char> = t.chars().collect();
        let i = chars.len() / 2;
        chars[i] = if chars[i] == 'A' { 'B' } else { 'A' };
        let changed: String = chars.into_iter().collect();
        assert!(verify_with(&key(), &changed, now).is_err());
        // Another server's key.
        assert_eq!(verify_with(&sealer(b"another key, another server....."), t, now), Err("bad token"));
        // Garbage, and too long.
        assert!(verify_with(&key(), "zz", now).is_err());
        assert_eq!(verify_with(&key(), &"A".repeat(MAX_TOKEN + 1), now), Err("too long"));
    }

    #[test]
    fn a_picture_named_too_long_for_a_path_gets_none() {
        let long = Target::ChatThumb { room: format!("!{}:example.org", "r".repeat(255)), event: format!("${}:example.org", "e".repeat(255)) };
        let path = sign_with(&key(), ALICE, &long, 1_800_000_000).unwrap();
        assert!(path.len() - PATH_PREFIX.len() <= MAX_TOKEN);
        let longer = Target::ChatAvatar { account: "main".into(), mxc: format!("mxc://example.org/{}", "m".repeat(800)) };
        assert_eq!(sign_with(&key(), ALICE, &longer, 1_800_000_000), None, "not signed and then refused");
    }

    #[test]
    fn targets_of_the_wrong_shape_do_not_parse() {
        assert!(Target::parse("r\nnot-a-room\n$e").is_none());
        assert!(Target::parse("c\nsomeone-else\nmxc://x/y").is_none());
        assert!(Target::parse("c\nmain\nhttps://example.org/a.png").is_none());
        assert!(Target::parse("m\n").is_none());
        assert!(Target::parse("m\nanna@example.com\u{0}").is_none());
        assert_eq!(Target::parse("m\nanna@example.com"), Some(Target::MailAvatar { email: "anna@example.com".into() }));
    }

    #[test]
    fn pictures_are_made_small() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1000, 500, image::Rgb([10, 20, 30])));
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let (out, mime) = shrink(&png, true).unwrap();
        assert_eq!(mime, "image/jpeg");
        let back = image::load_from_memory(&out).unwrap();
        assert!(back.width() <= AVATAR_PX && back.height() <= AVATAR_PX);
        let (out, _) = shrink(&png, false).unwrap();
        let back = image::load_from_memory(&out).unwrap();
        assert_eq!((back.width(), back.height()), (THUMB_PX, THUMB_PX / 2));
        assert!(shrink(b"<svg xmlns='http://www.w3.org/2000/svg'/>", true).is_none());
    }

    fn gray_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(w, h, image::Luma([200])));
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        png.into_inner()
    }

    #[test]
    fn pictures_larger_than_a_notification_needs_are_not_decoded() {
        // One colour compresses to almost nothing, so only the header tells.
        let wide = gray_png(THUMB_MAX_SIDE + 1, 1);
        assert!(wide.len() < 10_000);
        assert!(shrink(&wide, false).is_none(), "a side over the limit");
        assert!(shrink(&gray_png(THUMB_MAX_SIDE, 1), false).is_some());
        // An avatar's limits are lower than a thumbnail's.
        let big = gray_png(2000, 2001);
        assert!(shrink(&big, true).is_none(), "over the avatar's pixels");
        assert!(shrink(&big, false).is_some(), "within the thumbnail's");
        assert!(shrink(&gray_png(AVATAR_MAX_SIDE + 1, 1), true).is_none());
    }

    #[tokio::test]
    async fn a_picture_is_made_once_for_every_device() {
        let cache = Cache::default();
        let made = std::sync::atomic::AtomicUsize::new(0);
        let make = || async {
            made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            Some((Bytes::from_static(b"jpeg"), "image/jpeg"))
        };
        let now = 1_800_000_000;
        // Three devices at once, then a later push naming the same picture.
        let (a, b, c) = tokio::join!(cache.get_or_make("k".into(), now, make), cache.get_or_make("k".into(), now, make), cache.get_or_make("k".into(), now, make));
        assert!(a.is_some() && b.is_some() && c.is_some());
        assert!(cache.get_or_make("k".into(), now + TTL_SECS - 1, make).await.is_some());
        assert_eq!(made.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Made again once kept long enough.
        cache.get_or_make("k".into(), now + TTL_SECS, make).await;
        assert_eq!(made.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_missing_picture_is_tried_again_soon() {
        let cache = Cache::default();
        let tries = std::sync::atomic::AtomicUsize::new(0);
        let miss = || async {
            tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        };
        let now = 1_800_000_000;
        assert!(cache.get_or_make("k".into(), now, miss).await.is_none());
        assert!(cache.get_or_make("k".into(), now + MISS_SECS - 1, miss).await.is_none());
        assert_eq!(tries.load(std::sync::atomic::Ordering::SeqCst), 1);
        cache.get_or_make("k".into(), now + MISS_SECS, miss).await;
        assert_eq!(tries.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn the_cache_stays_bounded() {
        let cache = Cache::default();
        let now = 1_800_000_000;
        let big = Bytes::from(vec![0u8; 512 * 1024]);
        for i in 0..CACHE_ENTRIES + 10 {
            let pic = big.clone();
            cache.get_or_make(format!("k{i}"), now + i as i64, || async move { Some((pic, "image/png")) }).await;
        }
        let map = cache.entries.lock().unwrap();
        assert!(map.len() <= CACHE_ENTRIES);
        let bytes: usize = map.values().filter_map(|c| c.pic.get()?.as_ref().map(|(b, _)| b.len())).sum();
        assert!(bytes <= CACHE_BYTES + big.len(), "{bytes}");
        // The newest is kept.
        assert!(map.contains_key(&format!("k{}", CACHE_ENTRIES + 9)));
    }
}
