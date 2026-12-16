//! `GET /api/messages/{folder}/{uid}/raw`: the whole message as the IMAP
//! server holds it (RFC 822 source), as a `.eml` download named after its
//! subject.

use std::sync::Arc;

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::Extension;

use super::{build_creds, cipher_for};
use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::folder_cipher::FolderId;
use crate::imap::client::{ImapClient, ImapError};

/// Largest message served: twice the largest draft attachment (25 MB), so a
/// message carrying a full-size attachment (base64 adds a third) always fits.
pub(crate) const MAX_RAW_BYTES: usize = 50 * 1024 * 1024;

/// Longest file name stem, in characters (before `.eml`).
const MAX_STEM_CHARS: usize = 80;

/// The download's file name: the subject without characters file systems
/// refuse (path separators, `:*?"<>|`, control characters), spaces collapsed,
/// no leading or trailing dots, at most [`MAX_STEM_CHARS`] characters, and
/// `.eml`. "message.eml" for an empty subject. Non-ASCII letters stay: the
/// header carries them as `filename*` (RFC 5987) and an ASCII fallback.
pub(crate) fn eml_filename(subject: &str) -> String {
    let stem = safe_stem(subject);
    if stem.is_empty() { "message.eml".to_string() } else { format!("{stem}.eml") }
}

/// A file name stem made from `text` as [`eml_filename`] does; empty when
/// nothing is left.
pub(crate) fn safe_stem(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut stem: String = collapsed.chars().take(MAX_STEM_CHARS).collect();
    // A cut subject ends at a whole word ("… in another" rather than "… in another f"),
    // unless that would throw away more than half of it.
    if collapsed.chars().count() > MAX_STEM_CHARS {
        if let Some(i) = stem.rfind(' ').filter(|&i| i >= stem.len() / 2) {
            stem.truncate(i);
        }
    }
    stem.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
}

/// The subject from the source itself, for a message not in the cache.
fn subject_of(raw: &[u8]) -> String {
    mail_parser::MessageParser::default()
        .parse_headers(raw)
        .and_then(|m| m.subject().map(str::to_string))
        .unwrap_or_default()
}

fn too_large() -> AppError {
    AppError::Status { status: StatusCode::PAYLOAD_TOO_LARGE, code: "MESSAGE_TOO_LARGE", message: "Message too large to download".to_string() }
}

pub async fn download_raw(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;

    // The cached row gives the decoded subject and the size before fetching.
    let cached = {
        let folder = folder.clone();
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| db::messages::get_single_message(conn, &folder, uid))
            .await
            .map_err(AppError::InternalError)?
    };
    if cached.as_ref().is_some_and(|m| m.size as usize > MAX_RAW_BYTES) {
        return Err(too_large());
    }

    let raw = imap_client.fetch_raw_bytes(&build_creds(&session), &folder, uid).await.map_err(|e| match e {
        ImapError::MessageNotFound { .. } => AppError::NotFound(format!("Message UID {uid} not found in folder {folder}")),
        other => AppError::ServiceUnavailable(format!("IMAP error: {other}")),
    })?;
    if raw.len() > MAX_RAW_BYTES {
        return Err(too_large());
    }

    let subject = cached.map(|m| m.subject).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| subject_of(&raw));
    let filename = eml_filename(&subject);

    let mut res = axum::body::Body::from(raw).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("message/rfc822"));
    if let Ok(v) = HeaderValue::from_str(&super::inline_image::disposition("attachment", &filename)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    // The sender's bytes: never sniffed or run with this origin.
    crate::routes::untrusted::harden(h);
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_from_subject() {
        assert_eq!(eml_filename("Invoice 42"), "Invoice 42.eml");
        assert_eq!(eml_filename(""), "message.eml");
        assert_eq!(eml_filename("   "), "message.eml");
        assert_eq!(eml_filename("..."), "message.eml");
        assert_eq!(eml_filename("Re: a/b\\c *?\"<>|"), "Re a b c.eml");
        assert_eq!(eml_filename("line\r\nbreak\tand\0nul"), "line break and nul.eml");
        assert_eq!(eml_filename("../../etc/passwd"), "etc passwd.eml");
        assert_eq!(eml_filename("Möte på fredag"), "Möte på fredag.eml");
        let long = "x".repeat(200);
        assert_eq!(eml_filename(&long), format!("{}.eml", "x".repeat(MAX_STEM_CHARS)));
        let long_utf8 = "å".repeat(200);
        assert_eq!(eml_filename(&long_utf8).chars().count(), MAX_STEM_CHARS + 4);
        let subject = "[henrikekblad/rave] [Bug]: The Mail icon opens an old unread message in another folder instead of the Inbox";
        assert_eq!(
            eml_filename(subject),
            "[henrikekblad rave] [Bug] The Mail icon opens an old unread message in another.eml"
        );
    }

    #[test]
    fn header_is_ascii_with_utf8_name() {
        let d = super::super::inline_image::disposition("attachment", &eml_filename("Möte \"x\""));
        assert!(d.is_ascii());
        assert_eq!(d, "attachment; filename=\"M_te x.eml\"; filename*=UTF-8''M%C3%B6te%20x.eml");
    }

    #[test]
    fn subject_from_source() {
        assert_eq!(subject_of(b"From: a@example.com\r\nSubject: =?UTF-8?Q?M=C3=B6te?=\r\n\r\nBody"), "Möte");
        assert_eq!(subject_of(b"From: a@example.com\r\n\r\nBody"), "");
    }
}
