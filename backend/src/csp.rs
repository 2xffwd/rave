//! Content-Security-Policy for the web app's own pages.
//!
//! Next's static export inlines its bootstrap scripts (and the palette boot
//! script of app/layout.tsx). The frontend build hashes every inline script
//! into `csp-hashes.json` next to the pages (frontend/scripts/csp-hashes.mjs);
//! only those, and scripts from this origin, may run.
//!
//! The mail itself is shown in a srcdoc iframe, which inherits this policy on
//! top of its own (EmailRenderer): its images need `data:` and this origin
//! (inline images, the image proxy), and remote `http(s):` images when the
//! image proxy is off.
//!
//! `CSP_ENABLED=false` turns the header off.

use std::path::Path;
use std::sync::Arc;

use axum::http::{HeaderValue, header};
use serde::Deserialize;

use crate::config::AppConfig;

#[derive(Deserialize)]
struct HashFile {
    #[serde(rename = "script-src")]
    script_src: Vec<String>,
}

/// The policy, built once at startup; `connect-src` gets the request's host
/// for the WebSocket.
#[derive(Debug, Clone)]
pub struct AppCsp {
    before_connect: String,
    after_connect: String,
}

impl AppCsp {
    /// The policy for these script hashes (`'sha256-…'`).
    pub fn new(hashes: &[String], remote_images: bool) -> Self {
        let mut script_src = String::from("script-src 'self' 'wasm-unsafe-eval'");
        for h in hashes {
            script_src.push(' ');
            script_src.push_str(h);
        }
        let img_src = if remote_images { "img-src 'self' data: blob: https: http:" } else { "img-src 'self' data: blob:" };
        Self {
            before_connect: format!(
                "default-src 'self'; {script_src}; style-src 'self' 'unsafe-inline'; {img_src}; font-src 'self' data:; media-src 'self' data: blob:"
            ),
            after_connect: "worker-src 'self' blob:; frame-src 'self' blob: data:; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'".to_string(),
        }
    }

    /// From `csp-hashes.json` in the static directory; `None` when disabled,
    /// or when the file is missing or unreadable (the inline scripts could not
    /// run, so no policy rather than a broken app).
    pub fn load(config: &AppConfig) -> Option<Self> {
        if !config.csp_enabled {
            tracing::info!("Content-Security-Policy disabled (CSP_ENABLED=false)");
            return None;
        }
        let path = Path::new(&config.static_dir).join("csp-hashes.json");
        let hashes = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| {
            serde_json::from_str::<HashFile>(&s).map_err(|e| e.to_string())
        }) {
            Ok(f) => f.script_src,
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "No CSP script hashes (build the frontend with `bun run build`); Content-Security-Policy not sent");
                return None;
            }
        };
        if let Some(bad) = hashes.iter().find(|h| !is_hash_source(h)) {
            tracing::warn!(hash = %bad, "Invalid CSP script hash; Content-Security-Policy not sent");
            return None;
        }
        Some(Self::new(&hashes, !config.image_proxy_enabled))
    }

    /// The editors' origin (`OFFICE_EDITOR_URL`) may be framed: Files opens
    /// its bridge page in an iframe.
    pub fn with_frame_src(mut self, origin: Option<&str>) -> Self {
        if let Some(o) = origin {
            self.after_connect = self.after_connect.replace("frame-src 'self' blob: data:", &format!("frame-src 'self' blob: data: {o}"));
        }
        self
    }

    /// Allow framing (DEMO_MODE): `frame-ancestors 'self' <origins>` instead of `'none'`.
    pub fn with_frame_ancestors(mut self, directive: Option<&str>) -> Self {
        if let Some(d) = directive {
            self.after_connect = self.after_connect.replace("frame-ancestors 'none'", d);
        }
        self
    }

    /// The header value for a request to `host` (the Host header).
    pub fn header_value(&self, host: Option<&str>) -> HeaderValue {
        // blob: for files only this browser has, read by the attachment
        // preview (a decrypted message's); only Rave's own code makes them.
        let mut connect = String::from("connect-src 'self' blob:");
        if let Some(h) = host.filter(|h| is_host(h)) {
            connect.push_str(&format!(" ws://{h} wss://{h}"));
        }
        HeaderValue::from_str(&format!("{}; {connect}; {}", self.before_connect, self.after_connect))
            .unwrap_or_else(|_| HeaderValue::from_static("default-src 'self'"))
    }
}

fn is_hash_source(h: &str) -> bool {
    h.strip_prefix("'sha256-")
        .and_then(|r| r.strip_suffix('\''))
        .is_some_and(|b| !b.is_empty() && b.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=')))
}

/// A plain `host[:port]` (no spaces, quotes or `;` that could change the policy).
fn is_host(h: &str) -> bool {
    !h.is_empty() && h.len() <= 255 && h.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b':' | b'[' | b']'))
}

/// Middleware: the policy on everything that is not the API (the pages, and
/// sw.js, whose own fetches it governs).
pub async fn apply(csp: Option<Arc<AppCsp>>, req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let Some(csp) = csp else { return next.run(req).await };
    // The API, and WebDAV (`crate::webdav`), which sets a sandboxing
    // policy of its own on the files it serves: no pages of the app there.
    let path = req.uri().path();
    if path.contains("/api/") || crate::webdav::is_dav_path(path) {
        return next.run(req).await;
    }
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).map(str::to_string);
    let mut resp = next.run(req).await;
    resp.headers_mut().insert(header::CONTENT_SECURITY_POLICY, csp.header_value(host.as_deref()));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "'sha256-2H6XR+xYS1CsAMWj+sn23bMF8lbAlvyIvu21PCncwqY='";

    #[test]
    fn policy_lists_the_hashes_and_the_websocket_host() {
        let v = AppCsp::new(&[H.to_string()], false).header_value(Some("mail.example.com:8443"));
        let v = v.to_str().unwrap();
        assert!(v.starts_with("default-src 'self'; script-src 'self' 'wasm-unsafe-eval' 'sha256-2H6X"), "{v}");
        assert!(v.contains("; img-src 'self' data: blob:;"));
        assert!(v.contains("; connect-src 'self' blob: ws://mail.example.com:8443 wss://mail.example.com:8443;"));
        for d in ["object-src 'none'", "base-uri 'self'", "form-action 'self'", "frame-ancestors 'none'", "style-src 'self' 'unsafe-inline'"] {
            assert!(v.contains(d), "{d} missing: {v}");
        }
        let script_src = v.split(';').find(|d| d.trim_start().starts_with("script-src")).unwrap();
        assert!(!script_src.contains(" 'unsafe-eval'") && !script_src.contains("'unsafe-inline'"), "{script_src}");
    }

    #[test]
    fn remote_images_only_without_the_image_proxy() {
        let v = AppCsp::new(&[], true).header_value(None);
        assert!(v.to_str().unwrap().contains("img-src 'self' data: blob: https: http:;"));
        assert!(v.to_str().unwrap().contains("; connect-src 'self' blob:;"));
    }

    #[test]
    fn the_editors_origin_may_be_framed() {
        let v = AppCsp::new(&[], false).with_frame_src(Some("https://office.example.com")).header_value(None);
        assert!(v.to_str().unwrap().contains("frame-src 'self' blob: data: https://office.example.com;"));
        let v = AppCsp::new(&[], false).with_frame_src(None).header_value(None);
        assert!(v.to_str().unwrap().contains("frame-src 'self' blob: data:;"));
    }

    #[test]
    fn rejects_odd_hosts_and_hashes() {
        assert!(!is_host("evil; script-src *"));
        assert!(is_host("[::1]:3001"));
        assert!(is_hash_source(H));
        assert!(!is_hash_source("'unsafe-inline'"));
        assert!(!is_hash_source("'sha256-abc' *"));
    }
}
