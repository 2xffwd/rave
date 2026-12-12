//! Unsubscribing from mailing lists: the `List-Unsubscribe` header (RFC 2369)
//! and its one-click POST (RFC 8058, `List-Unsubscribe-Post: List-Unsubscribe=One-Click`).
//!
//! The header is parsed from the message's cached raw headers on the server, both
//! for the message detail (so the client knows whether to show the button) and
//! again when the user unsubscribes: the URL that is POSTed to always comes from
//! the stored message, never from the client.
//!
//! The one-click POST goes through `net_guard::PrivateFilterResolver`, refuses IP
//! literals in non-public ranges and follows no redirects, so a mail cannot make
//! the server reach the LAN.

use std::sync::LazyLock;
use std::time::Duration;

use serde::Serialize;

use crate::net_guard::is_non_public_ip;

/// What a message's `List-Unsubscribe` header offers.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct UnsubscribeInfo {
    /// An https URL is offered together with `List-Unsubscribe-Post:
    /// List-Unsubscribe=One-Click` (RFC 8058): the server can unsubscribe with a POST.
    pub one_click: bool,
    /// The first http(s) URL, to open in the browser when one-click is not offered.
    pub http: Option<String>,
    /// The first `mailto:` URI.
    pub mailto: Option<String>,
}

/// Header lines with folded continuations joined (RFC 5322 unfolding).
pub(crate) fn unfolded_headers(raw: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = out.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            out.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    out
}

/// The `<...>` URIs of a `List-Unsubscribe` value, in order. Comments in
/// parentheses outside the brackets are skipped; whitespace inside the brackets
/// is dropped (RFC 2369 allows a URI to be folded there).
fn bracketed_uris(value: &str) -> Vec<String> {
    let mut uris = Vec::new();
    let mut chars = value.chars();
    let mut depth = 0usize;
    while let Some(c) = chars.next() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '<' if depth == 0 => {
                let mut uri = String::new();
                for c in chars.by_ref() {
                    if c == '>' {
                        break;
                    }
                    if !c.is_whitespace() {
                        uri.push(c);
                    }
                }
                if !uri.is_empty() {
                    uris.push(uri);
                }
            }
            _ => {}
        }
    }
    uris
}

/// Parse the unsubscribe options from a message's raw header block.
pub fn parse(raw_headers: &str) -> Option<UnsubscribeInfo> {
    let headers = unfolded_headers(raw_headers);
    let uris: Vec<String> = headers
        .iter()
        .filter(|(n, _)| n == "list-unsubscribe")
        .flat_map(|(_, v)| bracketed_uris(v))
        .collect();
    let http = uris.iter().find(|u| {
        let l = u.to_ascii_lowercase();
        (l.starts_with("https://") || l.starts_with("http://")) && url::Url::parse(u).is_ok()
    });
    let mailto = uris
        .iter()
        .find(|u| u.to_ascii_lowercase().starts_with("mailto:") && parse_mailto(u).is_some());
    if http.is_none() && mailto.is_none() {
        return None;
    }
    let post_one_click = headers.iter().any(|(n, v)| {
        n == "list-unsubscribe-post" && v.to_ascii_lowercase().replace(' ', "").contains("list-unsubscribe=one-click")
    });
    let one_click = post_one_click && http.is_some_and(|u| u.to_ascii_lowercase().starts_with("https://"));
    Some(UnsubscribeInfo { one_click, http: http.cloned(), mailto: mailto.cloned() })
}

/// An unsubscribe mail from a `mailto:` URI (RFC 6068).
#[derive(Debug, PartialEq, Eq)]
pub struct MailtoTarget {
    pub to: String,
    pub subject: String,
    pub body: String,
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Recipient, subject (default "unsubscribe") and body of a `mailto:` URI.
pub fn parse_mailto(uri: &str) -> Option<MailtoTarget> {
    let rest = uri.get(7..).filter(|_| uri[..7].eq_ignore_ascii_case("mailto:"))?;
    let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
    // Only the first address: an unsubscribe goes to one list address.
    let to = percent_decode(addr.split(',').next().unwrap_or("")).trim().to_string();
    let (local, domain) = to.split_once('@')?;
    if local.is_empty() || domain.is_empty() || to.contains(char::is_whitespace) || to.contains(['<', '>', '"']) {
        return None;
    }
    let mut subject = None;
    let mut body = String::new();
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k.to_ascii_lowercase().as_str() {
            "subject" => subject = Some(percent_decode(v)),
            "body" => body = percent_decode(v),
            _ => {}
        }
    }
    let subject = subject.map(|s| s.replace(['\r', '\n'], " ")).filter(|s| !s.trim().is_empty());
    Some(MailtoTarget { to, subject: subject.unwrap_or_else(|| "unsubscribe".to_string()), body })
}

/// Why a one-click POST did not unsubscribe.
#[derive(Debug)]
pub enum PostError {
    NotAllowed(String),
    Failed(String),
}

impl std::fmt::Display for PostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PostError::NotAllowed(m) => write!(f, "not allowed: {m}"),
            PostError::Failed(m) => write!(f, "failed: {m}"),
        }
    }
}

/// Only https, and no IP literal in a non-public range (names are checked by the resolver).
fn check_target(url: &url::Url) -> Result<(), PostError> {
    if url.scheme() != "https" {
        return Err(PostError::NotAllowed(format!("scheme {}", url.scheme())));
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) if is_non_public_ip(ip.into()) => Err(PostError::NotAllowed("private address".into())),
        Some(url::Host::Ipv6(ip)) if is_non_public_ip(ip.into()) => Err(PostError::NotAllowed("private address".into())),
        Some(_) => Ok(()),
        None => Err(PostError::NotAllowed("no host".into())),
    }
}

static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    crate::net_guard::guarded_client()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5))
        .user_agent("Mozilla/5.0 (compatible; Rav webmail unsubscribe)")
        .build()
        .ok()
});

/// Send the RFC 8058 one-click POST. Redirects are not followed: the sender has
/// received the request by then, so a 3xx counts as done, like a 2xx.
pub async fn post_one_click(target: &str) -> Result<u16, PostError> {
    let url = url::Url::parse(target).map_err(|e| PostError::NotAllowed(e.to_string()))?;
    check_target(&url)?;
    let client = CLIENT.as_ref().ok_or_else(|| PostError::Failed("HTTP client unavailable".into()))?;
    let resp = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .map_err(|e| PostError::Failed(e.to_string()))?;
    let status = resp.status();
    if status.is_success() || status.is_redirection() {
        Ok(status.as_u16())
    } else {
        Err(PostError::Failed(format!("HTTP {status}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_header_with_several_uris() {
        let raw = "From: News <news@example.com>\r\nList-Unsubscribe: <mailto:leave@lists.example.com?subject=remove%20me>,\r\n\t<https://example.com/unsub?\r\n id=42>\r\nSubject: hi\r\n";
        let info = parse(raw).unwrap();
        assert_eq!(info.http.as_deref(), Some("https://example.com/unsub?id=42"));
        assert_eq!(info.mailto.as_deref(), Some("mailto:leave@lists.example.com?subject=remove%20me"));
        assert!(!info.one_click);
    }

    #[test]
    fn one_click_detection() {
        let raw = "list-unsubscribe: <https://e.example/u/abc>\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\n";
        assert!(parse(raw).unwrap().one_click);
        // One-click needs https.
        let raw = "List-Unsubscribe: <http://e.example/u/abc>\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\n";
        let info = parse(raw).unwrap();
        assert!(!info.one_click);
        assert_eq!(info.http.as_deref(), Some("http://e.example/u/abc"));
        // Post header without an http URI: mailto only.
        let raw = "List-Unsubscribe: <mailto:u@e.example>\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\n";
        let info = parse(raw).unwrap();
        assert!(!info.one_click);
        assert!(info.http.is_none());
    }

    #[test]
    fn comments_and_junk() {
        let raw = "List-Unsubscribe: (Use this one) <https://e.example/x> (not <https://evil.example/y>)\n";
        assert_eq!(parse(raw).unwrap().http.as_deref(), Some("https://e.example/x"));
        assert!(parse("List-Unsubscribe: <javascript:alert(1)>\n").is_none());
        assert!(parse("Subject: none\n").is_none());
        assert!(parse("List-Unsubscribe: no brackets https://e.example\n").is_none());
    }

    #[test]
    fn mailto_subject_and_default() {
        let t = parse_mailto("mailto:leave%2Bx@lists.example.com?subject=Unsubscribe%20me&body=bye").unwrap();
        assert_eq!(t, MailtoTarget { to: "leave+x@lists.example.com".into(), subject: "Unsubscribe me".into(), body: "bye".into() });
        let t = parse_mailto("MAILTO:l@e.example").unwrap();
        assert_eq!(t.subject, "unsubscribe");
        assert!(parse_mailto("mailto:?subject=x").is_none());
        assert!(parse_mailto("mailto:a@b?subject=%0D%0ABcc:%20x@y").unwrap().subject.contains("Bcc"));
        assert!(!parse_mailto("mailto:a@b?subject=%0D%0ABcc:%20x@y").unwrap().subject.contains('\n'));
    }

    #[tokio::test]
    async fn refuses_private_and_loopback_targets() {
        for url in [
            "https://127.0.0.1/unsub",
            "https://10.0.0.5/unsub",
            "https://192.168.1.1/unsub",
            "https://169.254.169.254/latest",
            "https://[::1]/unsub",
            "https://[fd00::1]/unsub",
            "http://example.com/unsub",
            "file:///etc/passwd",
        ] {
            assert!(matches!(post_one_click(url).await, Err(PostError::NotAllowed(_))), "{url}");
        }
        // A name resolving to loopback is refused by the resolver before connecting.
        assert!(post_one_click("https://localhost/unsub").await.is_err());
    }
}
