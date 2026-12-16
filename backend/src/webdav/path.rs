//! Request paths and hrefs: `/dav/files/<segments>`, each segment a
//! percent-encoded name.

/// Where the user's files are, below `BASE_PATH`.
pub const FILES: &str = "/dav/files";

/// A path below the files root, as decoded names (empty: the root). `None`:
/// not below it, or not decodable (bad escapes, not UTF-8, a `/` or NUL
/// inside a segment).
pub fn segments(path: &str) -> Option<Vec<String>> {
    let rest = path.strip_prefix(FILES)?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    rest.split('/').filter(|s| !s.is_empty()).map(decode).collect()
}

/// One percent-decoded segment.
pub fn decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = raw.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).ok()?;
    (!s.contains(['/', '\0'])).then_some(s)
}

/// A name as a path segment: everything but unreserved characters escaped.
pub fn encode(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The href of `names` below the files root under `base` (`BASE_PATH`,
/// without a trailing `/`); collections end with `/`.
pub fn href(base: &str, names: &[String], collection: bool) -> String {
    let mut out = format!("{base}{FILES}/");
    for (i, n) in names.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&encode(n));
    }
    if collection && !names.is_empty() {
        out.push('/');
    }
    out
}

/// The path part of a `Destination` header or a tagged `If` resource: an
/// absolute URI (scheme and authority dropped: a proxy may have rewritten
/// them) or an absolute path; query and fragment dropped. Then `base`
/// taken off; `None` when it is not there.
pub fn local_path<'a>(raw: &'a str, base: &str) -> Option<&'a str> {
    let raw = raw.trim();
    let path = match raw.find("://") {
        Some(i) => {
            let after = &raw[i + 3..];
            &after[after.find('/')?..]
        }
        None if raw.starts_with('/') => raw,
        None => return None,
    };
    let path = path.split(['?', '#']).next().unwrap_or_default();
    if base.is_empty() {
        return Some(path);
    }
    path.strip_prefix(base).filter(|p| p.starts_with('/'))
}

/// The key a path is compared by (locks): each name's [`name_key`], so
/// `Docs/A.txt` and `docs/a.txt` are one resource, as in Files.
///
/// [`name_key`]: crate::files::names::name_key
pub fn key(names: &[String]) -> String {
    names.iter().map(|n| crate::files::names::name_key(n)).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_decode_and_encode() {
        assert_eq!(segments("/dav/files"), Some(vec![]));
        assert_eq!(segments("/dav/files/"), Some(vec![]));
        assert_eq!(segments("/dav/files/a%20b/c%C3%A5.txt"), Some(vec!["a b".to_string(), "cå.txt".to_string()]));
        assert_eq!(segments("/dav/filesx"), None);
        assert_eq!(segments("/dav/files/a%2Fb"), None, "no / inside a name");
        assert_eq!(segments("/dav/files/%ZZ"), None);
        assert_eq!(segments("/dav/files/%FF"), None, "not UTF-8");
        assert_eq!(encode("a b/å+.txt"), "a%20b%2F%C3%A5%2B.txt");
        assert_eq!(href("", &[], true), "/dav/files/");
        assert_eq!(href("/mail", &["Docs".into(), "a b".into()], true), "/mail/dav/files/Docs/a%20b/");
        assert_eq!(href("", &["a.txt".into()], false), "/dav/files/a.txt");
    }

    #[test]
    fn destinations_lose_scheme_host_and_base() {
        assert_eq!(local_path("https://mail.example.com/dav/files/a", ""), Some("/dav/files/a"));
        assert_eq!(local_path("http://proxy.internal:8080/mail/dav/files/a?x#y", "/mail"), Some("/dav/files/a"));
        assert_eq!(local_path("/dav/files/b", ""), Some("/dav/files/b"));
        assert_eq!(local_path("/other/dav/files/b", "/mail"), None);
        assert_eq!(local_path("dav/files/b", ""), None);
        assert_eq!(key(&["Docs".into(), "A.TXT".into()]), "docs/a.txt");
    }
}
