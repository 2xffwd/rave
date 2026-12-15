use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::link_proxy::verify;

/// GET /api/img/{user}/{exp}/{sig}/{url} - serve a remote image through the privacy
/// proxy. Authorised by the HMAC signature (made when the message was rendered for
/// this user), not by the session cookie: the mail iframe is sandboxed and the
/// browser does not send the cookie with its image requests.
pub async fn serve(Path((user, exp, sig, u)): Path<(String, i64, String, String)>) -> Response {
    let Some(proxy) = crate::image_proxy::global() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let url = match verify(proxy.secret(), &u, exp, &sig, &user) {
        Ok(url) => url,
        Err(reason) => {
            tracing::debug!("Image proxy rejected: {reason}");
            return StatusCode::NOT_FOUND.into_response();
        }
    };
    match proxy.get(&user, &url).await {
        Ok((bytes, content_type)) => {
            let mut res = Response::new(axum::body::Body::from(bytes));
            let h = res.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&content_type) {
                h.insert(header::CONTENT_TYPE, v);
            }
            // Named after the original URL, so "Save image as" does not offer "download".
            let name = filename_from_url(&url, &content_type);
            let disposition = crate::routes::messages::inline_image::content_disposition(&name);
            if let Ok(v) = HeaderValue::from_str(&disposition) {
                h.insert(header::CONTENT_DISPOSITION, v);
            }
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=2592000, immutable"));
            h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
            // An SVG opened directly must not run script with this origin.
            h.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
            );
            res
        }
        Err(e) => {
            tracing::debug!(url = %url, error = %e, "Image proxy fetch failed");
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

/// The last path segment of the image URL (decoded), with an extension for the
/// content type when it has none, or `image.<ext>` when the path gives no name.
pub(crate) fn filename_from_url(url: &str, content_type: &str) -> String {
    let base_type = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let ext = crate::routes::messages::inline_image::extension_for(&base_type);
    let segment = url::Url::parse(url)
        .ok()
        .and_then(|u| u.path_segments().and_then(|mut s| s.rfind(|p| !p.is_empty()).map(str::to_string)))
        .map(|s| {
            percent_decode(&s)
                .chars()
                .filter(|c| !c.is_control() && !matches!(*c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
                .take(120)
                .collect::<String>()
        })
        .map(|s| s.trim().trim_matches('.').to_string())
        .filter(|s| !s.is_empty());
    match segment {
        Some(name) => {
            let has_image_ext = name.rsplit_once('.').is_some_and(|(stem, e)| {
                !stem.is_empty()
                    && matches!(
                        e.to_ascii_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "ico" | "tif" | "tiff"
                    )
            });
            if has_image_ext { name } else { format!("{name}.{ext}") }
        }
        None => format!("image.{ext}"),
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::filename_from_url;

    #[test]
    fn names_from_url() {
        assert_eq!(filename_from_url("https://cdn.x.se/a/b/Bild%20%C3%A5.JPG?w=600", "image/jpeg"), "Bild å.JPG");
        assert_eq!(filename_from_url("https://cdn.x.se/img/12345", "image/png; charset=x"), "12345.png");
        assert_eq!(filename_from_url("https://cdn.x.se/", "image/webp"), "image.webp");
        assert_eq!(filename_from_url("https://cdn.x.se/logo.png/", "image/png"), "logo.png");
    }
}
