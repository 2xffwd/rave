//! `Authentication-Results` (RFC 8601): the receiving server's verdict on a
//! message's DKIM signatures, SPF and DMARC.
//!
//! Only parsing lives here; which of a message's headers may be believed is
//! decided in `super::select`.

use serde::Serialize;

/// The result of one method, as RFC 8601 (and RFC 7208 for SPF) names them.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum Outcome {
    Pass,
    Fail,
    Softfail,
    Neutral,
    None,
    Temperror,
    Permerror,
    Policy,
    /// Something the RFCs do not define (shown as it is not a pass).
    Other,
}

impl Outcome {
    fn parse(s: &str) -> Outcome {
        match s.to_ascii_lowercase().as_str() {
            "pass" => Outcome::Pass,
            // `hardfail` is what some SPF checkers write for `fail`.
            "fail" | "hardfail" => Outcome::Fail,
            "softfail" => Outcome::Softfail,
            "neutral" => Outcome::Neutral,
            "none" => Outcome::None,
            "temperror" => Outcome::Temperror,
            "permerror" => Outcome::Permerror,
            "policy" => Outcome::Policy,
            _ => Outcome::Other,
        }
    }
}

/// One method's result: `dkim=pass header.d=example.com`.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MethodResult {
    pub result: Outcome,
    /// The domain it is about: `header.d` (DKIM), `smtp.mailfrom` or
    /// `smtp.helo` (SPF), `header.from` (DMARC); `None` when not given.
    pub domain: Option<String>,
}

/// One parsed `Authentication-Results` header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthResults {
    /// The authserv-id: who wrote the header (normally its host name).
    /// `None` when the header starts with a result instead (Microsoft 365
    /// writes it that way).
    pub authserv_id: Option<String>,
    pub dkim: Vec<MethodResult>,
    pub spf: Option<MethodResult>,
    pub dmarc: Option<MethodResult>,
}

/// The value without comments (RFC 5322 CFWS: `(...)`, nested, `\` escapes),
/// with quoted strings kept as they are.
fn strip_comments(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut depth = 0usize;
    let mut quoted = false;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if depth > 0 || quoted => {
                let next = chars.next();
                if depth == 0
                    && let Some(n) = next
                {
                    out.push(c);
                    out.push(n);
                }
            }
            '"' if depth == 0 => {
                quoted = !quoted;
                out.push(c);
            }
            '(' if !quoted => depth += 1,
            ')' if !quoted && depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(' ');
                }
            }
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

/// Split on `sep` outside quoted strings.
fn split_unquoted(value: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in value.chars() {
        if c == '"' {
            quoted = !quoted;
        }
        if c == sep && !quoted {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    parts
}

/// `key = value` pairs of one resinfo, in order: whitespace around `=` and
/// `.` is allowed by the grammar, so it is closed up first.
fn pairs(resinfo: &str) -> Vec<(String, String)> {
    let mut closed = String::with_capacity(resinfo.len());
    let mut quoted = false;
    let chars: Vec<char> = resinfo.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            quoted = !quoted;
        }
        if !quoted && c.is_whitespace() {
            // Drop whitespace next to `=` or `.`.
            let prev = closed.chars().last();
            let next = chars[i..].iter().find(|c| !c.is_whitespace()).copied();
            if matches!(prev, Some('=') | Some('.')) || matches!(next, Some('=') | Some('.')) {
                i += 1;
                continue;
            }
            closed.push(' ');
        } else {
            closed.push(c);
        }
        i += 1;
    }
    split_unquoted(&closed, ' ')
        .into_iter()
        .filter_map(|tok| {
            let (k, v) = tok.split_once('=')?;
            let v = v.trim().trim_matches('"');
            Some((k.trim().to_ascii_lowercase(), v.to_string()))
        })
        .collect()
}

/// A domain from a property value: `example.com`, `user@example.com` or
/// `@example.com` give `example.com`; lower case.
fn domain_of(value: &str) -> Option<String> {
    let v = value.trim().trim_matches(|c| c == '<' || c == '>');
    let d = v.rsplit_once('@').map_or(v, |(_, d)| d).trim().trim_end_matches('.');
    (!d.is_empty()).then(|| d.to_ascii_lowercase())
}

/// Parse one `Authentication-Results` value (unfolded). `None` for a value
/// that is not one (empty).
pub fn parse(value: &str) -> Option<AuthResults> {
    let stripped = strip_comments(value);
    let mut parts = split_unquoted(&stripped, ';').into_iter();
    let head = parts.next()?;
    let head = head.trim();
    let mut out = AuthResults::default();
    let mut resinfos: Vec<String> = parts.collect();
    if head.contains('=') {
        // No authserv-id: the first part is already a result.
        resinfos.insert(0, head.to_string());
    } else {
        // authserv-id [version]
        let id = head.split_whitespace().next()?.trim_matches('"');
        if id.is_empty() {
            return None;
        }
        out.authserv_id = Some(id.to_ascii_lowercase());
    }
    for info in resinfos {
        let kv = pairs(&info);
        let Some((method, result)) = kv.first() else { continue };
        // `method/version`
        let method = method.split('/').next().unwrap_or("").trim();
        let result = Outcome::parse(result);
        let prop = |name: &str| kv.iter().skip(1).find(|(k, _)| k == name).and_then(|(_, v)| domain_of(v));
        match method {
            "dkim" => out.dkim.push(MethodResult { result, domain: prop("header.d").or_else(|| prop("header.i")) }),
            "spf" if out.spf.is_none() => {
                out.spf = Some(MethodResult { result, domain: prop("smtp.mailfrom").or_else(|| prop("smtp.helo")) })
            }
            "dmarc" if out.dmarc.is_none() => out.dmarc = Some(MethodResult { result, domain: prop("header.from") }),
            _ => {}
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_typical_header() {
        let r = parse(
            "mx.example.com; dkim=pass (2048-bit key) header.d=example.org header.s=s1 header.b=abc; \
             spf=pass (mx.example.com: domain of bob@example.org designates 192.0.2.1 as permitted sender) smtp.mailfrom=bob@example.org; \
             dmarc=pass (p=REJECT sp=REJECT dis=NONE) header.from=example.org",
        )
        .unwrap();
        assert_eq!(r.authserv_id.as_deref(), Some("mx.example.com"));
        assert_eq!(r.dkim, vec![MethodResult { result: Outcome::Pass, domain: Some("example.org".into()) }]);
        assert_eq!(r.spf, Some(MethodResult { result: Outcome::Pass, domain: Some("example.org".into()) }));
        assert_eq!(r.dmarc, Some(MethodResult { result: Outcome::Pass, domain: Some("example.org".into()) }));
    }

    #[test]
    fn version_comments_spaces_and_case() {
        let r = parse("MX.Example.COM 1; DKIM = Fail reason=\"bad; signature\" header.i = @Example.ORG; dmarc/1=FAIL header . from=example.org").unwrap();
        assert_eq!(r.authserv_id.as_deref(), Some("mx.example.com"));
        assert_eq!(r.dkim[0].result, Outcome::Fail);
        assert_eq!(r.dkim[0].domain.as_deref(), Some("example.org"));
        assert_eq!(r.dmarc.as_ref().unwrap().result, Outcome::Fail);
        assert_eq!(r.dmarc.unwrap().domain.as_deref(), Some("example.org"));
    }

    #[test]
    fn no_result_and_several_signatures() {
        let r = parse("mail.example.com; none").unwrap();
        assert_eq!(r.authserv_id.as_deref(), Some("mail.example.com"));
        assert!(r.dkim.is_empty() && r.spf.is_none() && r.dmarc.is_none());

        let r = parse("mail.example.com; dkim=pass header.d=example.org; dkim=fail header.d=example.net; spf=softfail smtp.helo=relay.example.net").unwrap();
        assert_eq!(r.dkim.len(), 2);
        assert_eq!(r.spf.unwrap(), MethodResult { result: Outcome::Softfail, domain: Some("relay.example.net".into()) });
    }

    #[test]
    fn header_without_an_authserv_id() {
        // Microsoft 365 style.
        let r = parse("spf=pass (sender IP is 192.0.2.1) smtp.mailfrom=example.org; dkim=pass (signature was verified) header.d=example.org;dmarc=pass action=none header.from=example.org;compauth=pass reason=100").unwrap();
        assert_eq!(r.authserv_id, None);
        assert_eq!(r.spf.unwrap().result, Outcome::Pass);
        assert_eq!(r.dkim[0].result, Outcome::Pass);
        assert_eq!(r.dmarc.unwrap().result, Outcome::Pass);
    }

    #[test]
    fn garbage_is_harmless() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("   "), None);
        let r = parse("example.com; ;;; =; dkim; spf=").unwrap();
        assert!(r.dkim.is_empty());
        assert_eq!(r.spf.unwrap().result, Outcome::Other);
        let r = parse("example.com; dmarc=pass header.from=\"unterminated").unwrap();
        assert_eq!(r.dmarc.unwrap().result, Outcome::Pass);
    }
}
