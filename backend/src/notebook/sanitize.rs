//! What HTML a note's Markdown may hold. Markdown is the body; a small
//! subset of HTML is allowed where Markdown has no syntax, so Trilium's
//! colours and tables survive an import:
//!
//! - `<span>` and `<mark>` with `style` holding only `color` and
//!   `background-color` (a hex colour, `rgb()`/`rgba()`, `hsl()`/`hsla()` or
//!   a colour name);
//! - `<sub>`, `<sup>`, `<u>`, `<br>`;
//! - tables with merged cells: `<table>`, `<thead>`, `<tbody>`, `<tfoot>`,
//!   `<tr>`, `<th>`, `<td>` (`colspan`, `rowspan`, and the colours above),
//!   and inside them the inline tags Markdown cannot reach in HTML:
//!   `<strong>`, `<b>`, `<em>`, `<i>`, `<s>`, `<del>`, `<code>` and `<a>`
//!   with an `http(s):`, `mailto:`, `note:`, `attachment:` or `#` link.
//!
//! Every other tag, comment or declaration is written as text (its `<`
//! becomes `&lt;`), and a tag of the subset keeps only the attributes it
//! may have. Nothing inside code (fences, spans) is touched, and a tag that
//! is already clean is left byte for byte, so a body the editor wrote comes
//! back as it was sent. The web app sanitises again when it renders.

use std::borrow::Cow;

use super::links::{code_ranges, in_ranges};

const TAGS: &[&str] = &[
    "span", "mark", "sub", "sup", "u", "br", "table", "thead", "tbody", "tfoot", "tr", "th", "td", "strong", "b", "em", "i", "s", "del", "code", "a",
];

/// Whether a CSS colour value is one we keep.
fn colour_ok(v: &str) -> bool {
    let v = v.trim();
    if v.is_empty() || v.len() > 64 {
        return false;
    }
    if let Some(hex) = v.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let lower = v.to_ascii_lowercase();
    for f in ["rgb(", "rgba(", "hsl(", "hsla("] {
        if let Some(rest) = lower.strip_prefix(f) {
            return rest.ends_with(')') && rest[..rest.len() - 1].bytes().all(|b| b.is_ascii_digit() || b" .,%/deg".contains(&b));
        }
    }
    v.bytes().all(|b| b.is_ascii_alphabetic())
}

/// `style` with only the colour properties (normalised), or `None`.
pub fn clean_style(style: &str) -> Option<String> {
    let mut out = Vec::new();
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let k = k.trim().to_ascii_lowercase();
        let k = if k == "background" { "background-color".to_string() } else { k };
        if matches!(k.as_str(), "color" | "background-color") && colour_ok(v) {
            out.push(format!("{k}:{}", v.trim()));
        }
    }
    (!out.is_empty()).then(|| out.join(";"))
}

/// Whether a link target is one we keep in `<a href>`.
pub fn href_ok(v: &str) -> bool {
    let v = v.trim();
    let lower = v.to_ascii_lowercase();
    ["http://", "https://", "mailto:", "note:", "attachment:", "#"].iter().any(|p| lower.starts_with(p)) && !v.chars().any(|c| c.is_control())
}

fn escape_attr(v: &str) -> String {
    v.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape_attr(v: &str) -> String {
    v.replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// The attributes of a tag's text after its name (`a="b" c='d' e=f g`).
fn parse_attrs(s: &str) -> Option<Vec<(String, Option<String>)>> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            if b[i] == b'"' || b[i] == b'\'' {
                return None;
            }
            i += 1;
        }
        let name = s[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= b.len() {
                return None;
            }
            let value = if b[i] == b'"' || b[i] == b'\'' {
                let q = b[i];
                let vs = i + 1;
                let ve = s[vs..].bytes().position(|c| c == q)? + vs;
                i = ve + 1;
                &s[vs..ve]
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                &s[vs..i]
            };
            out.push((name, Some(unescape_attr(value))));
        } else {
            out.push((name, None));
        }
    }
    Some(out)
}

/// What attribute `k` of tag `name` keeps of `v` (`None`: it goes).
fn kept(name: &str, k: &str, v: &str) -> Option<String> {
    match (name, k) {
        ("span" | "mark" | "td" | "th", "style") => clean_style(v),
        ("td" | "th", "colspan" | "rowspan") => v.trim().parse::<u16>().ok().filter(|n| (1..=1000).contains(n)).map(|n| n.to_string()),
        ("a", "href") => href_ok(v).then(|| v.trim().to_string()),
        _ => None,
    }
}

/// The tag with only what it may keep.
fn rebuild(close: bool, name: &str, attrs: &[(String, Option<String>)]) -> String {
    if close {
        return format!("</{name}>");
    }
    let mut out = format!("<{name}");
    for (k, v) in attrs {
        if let Some(val) = kept(name, k, v.as_deref().unwrap_or("")) {
            out.push_str(&format!(" {k}=\"{}\"", escape_attr(&val)));
        }
    }
    out.push('>');
    out
}

/// Whether a tag of the subset is clean as written: every attribute is
/// kept as it is (a closing tag has none).
fn clean_as_written(close: bool, name: &str, attrs: Option<&[(String, Option<String>)]>) -> bool {
    let Some(attrs) = attrs else { return false };
    if close {
        return attrs.is_empty();
    }
    attrs.iter().all(|(k, v)| v.as_deref().is_some_and(|v| kept(name, k, v).as_deref() == Some(v)))
}

/// A tag starting at `body[i]` (`<`): (end, closing, name lower case, the
/// attribute text), or `None` when it is no tag (`a < b`, `<https://...>`).
fn tag_at(body: &str, i: usize) -> Option<(usize, bool, String, &str)> {
    let rest = &body[i + 1..];
    let (close, rest2, off) = match rest.strip_prefix('/') {
        Some(r) => (true, r, 2),
        None => (false, rest, 1),
    };
    let name_len = rest2.bytes().take_while(|b| b.is_ascii_alphanumeric()).count();
    if name_len == 0 || !rest2.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let after = &rest2[name_len..];
    if !(after.starts_with(|c: char| c.is_ascii_whitespace()) || after.starts_with('>') || after.starts_with('/')) {
        return None;
    }
    // The tag ends at the first `>` outside quotes, before any `<`.
    let mut quote: Option<u8> = None;
    for (k, c) in after.bytes().enumerate() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(c),
            (None, b'<') => return None,
            (None, b'>') => {
                let end = i + off + name_len + k + 1;
                return Some((end, close, rest2[..name_len].to_ascii_lowercase(), &after[..k]));
            }
            _ => {}
        }
    }
    None
}

/// The body with only the allowed HTML (see the module); borrowed when
/// nothing changed.
pub fn sanitize(body: &str) -> Cow<'_, str> {
    if !body.contains('<') {
        return Cow::Borrowed(body);
    }
    let code = code_ranges(body);
    let mut out = String::with_capacity(body.len() + 16);
    let mut last = 0;
    let mut changed = false;
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' || in_ranges(&code, i) || (i > 0 && bytes[i - 1] == b'\\') {
            i += 1;
            continue;
        }
        let rest = &body[i + 1..];
        // Only what a browser could take for markup: `<` before a letter,
        // `/`, `!` or `?` (`a < b`, `3<4` are text).
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) {
            i += 1;
            continue;
        }
        // An autolink (<https://...>, <name@example.com>) is Markdown.
        let first = rest.split(|c: char| c == '>' || c.is_whitespace() || c == '<').next().unwrap_or("");
        let closed = rest[first.len()..].starts_with('>');
        if closed && !first.contains(['"', '\'']) && (first.contains(':') || first.contains('@')) {
            i += 1;
            continue;
        }
        match tag_at(body, i) {
            Some((end, close, name, attr_text)) if TAGS.contains(&name.as_str()) => {
                let attrs = parse_attrs(attr_text);
                if clean_as_written(close, &name, attrs.as_deref()) {
                    i = end;
                    continue;
                }
                out.push_str(&body[last..i]);
                out.push_str(&rebuild(close, &name, attrs.as_deref().unwrap_or(&[])));
                last = end;
                i = end;
                changed = true;
            }
            _ => {
                out.push_str(&body[last..i]);
                out.push_str("&lt;");
                last = i + 1;
                i += 1;
                changed = true;
            }
        }
    }
    if !changed {
        return Cow::Borrowed(body);
    }
    out.push_str(&body[last..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_and_clean_subset_stay_as_written() {
        for body in [
            "# Title\n\nSome **bold** text, a < b and c > d, 3<4.\n\n> quote\n",
            "Mail <name@example.com> and <https://example.com/a?b=c>",
            "<span style=\"color:hsl(0,75%,60%)\">red</span> and <mark>hi</mark> H<sub>2</sub>O x<sup>2</sup> <u>u</u><br>",
            "<table><tbody><tr><td colspan=\"2\">a <strong>b</strong> <a href=\"https://example.com\">c</a></td></tr></tbody></table>",
            "`<script>alert(1)</script>` in code\n\n```html\n<div onclick=\"x\">\n```\n",
            "Escaped \\<div> stays",
            "a<-b and 3 < 4",
        ] {
            assert_eq!(sanitize(body), body, "{body}");
        }
    }

    #[test]
    fn other_html_becomes_text() {
        assert_eq!(sanitize("<script>alert(1)</script>"), "&lt;script>alert(1)&lt;/script>");
        assert_eq!(sanitize("a <img src=x onerror=alert(1)> b"), "a &lt;img src=x onerror=alert(1)> b");
        assert_eq!(sanitize("<!-- hidden --> x"), "&lt;!-- hidden --> x");
        assert_eq!(sanitize("<div><p>x</p></div>"), "&lt;div>&lt;p>x&lt;/p>&lt;/div>");
        assert_eq!(sanitize("<iframe src=\"https://example.com\"></iframe>"), "&lt;iframe src=\"https://example.com\">&lt;/iframe>");
        assert_eq!(sanitize("<style>body{}</style>"), "&lt;style>body{}&lt;/style>");
        assert_eq!(sanitize("<img/src=x onerror=alert(1)>"), "&lt;img/src=x onerror=alert(1)>");
        assert_eq!(sanitize("<a:b onclick=alert(1)>"), "&lt;a:b onclick=alert(1)>");
        assert_eq!(sanitize("x<y"), "x&lt;y");
    }

    #[test]
    fn allowed_tags_keep_only_allowed_attributes() {
        assert_eq!(sanitize("<span style=\"color:red;font-size:40px\" onclick=\"x\">a</span>"), "<span style=\"color:red\">a</span>");
        assert_eq!(sanitize("<span style=\"color:expression(alert(1))\">a</span>"), "<span>a</span>");
        assert_eq!(sanitize("<span style=\"background:url(javascript:x)\">a</span>"), "<span>a</span>");
        assert_eq!(sanitize("<mark style=\"background-color:#ff0\">a</mark>"), "<mark style=\"background-color:#ff0\">a</mark>");
        assert_eq!(sanitize("<a href=\"javascript:alert(1)\">x</a>"), "<a>x</a>");
        assert_eq!(sanitize("<a href=\"note:abc123DEF456\" target=\"_blank\">x</a>"), "<a href=\"note:abc123DEF456\">x</a>");
        assert_eq!(sanitize("<td rowspan=\"3\" colspan=\"x\">a</td>"), "<td rowspan=\"3\">a</td>");
        assert_eq!(sanitize("<b onmouseover=alert(1)>x</b>"), "<b>x</b>");
    }

    #[test]
    fn styles() {
        assert_eq!(clean_style("color: #FF0000; background-color: rgba(1,2,3,0.5)").as_deref(), Some("color:#FF0000;background-color:rgba(1,2,3,0.5)"));
        assert_eq!(clean_style("background: hsl(120deg 50% 50%)").as_deref(), Some("background-color:hsl(120deg 50% 50%)"));
        assert_eq!(clean_style("font-size: 3em"), None);
        assert_eq!(clean_style("color: red\" onload=\"x"), None);
    }
}
