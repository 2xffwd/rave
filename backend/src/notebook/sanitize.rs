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
//!   with an `http(s):`, `mailto:`, `note:`, `attachment:`, `files:` or `#` link.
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

/// Chroma (max - min of r, g, b, 0..1) at or below which a colour is a grey.
pub const THEME_MAX_CHROMA: f64 = 0.085;
/// Lightness from which a grey is very light.
pub const THEME_MIN_LIGHT: f64 = 0.65;
/// Lightness up to which a grey is very dark.
pub const THEME_MAX_DARK: f64 = 0.25;

/// Grey colour names (other names are real colours).
const GREY_NAMES: &[(&str, &str)] = &[
    ("white", "#ffffff"),
    ("black", "#000000"),
    ("snow", "#fffafa"),
    ("ghostwhite", "#f8f8ff"),
    ("whitesmoke", "#f5f5f5"),
    ("gainsboro", "#dcdcdc"),
    ("lightgray", "#d3d3d3"),
    ("lightgrey", "#d3d3d3"),
    ("silver", "#c0c0c0"),
    ("darkgray", "#a9a9a9"),
    ("darkgrey", "#a9a9a9"),
    ("gray", "#808080"),
    ("grey", "#808080"),
    ("dimgray", "#696969"),
    ("dimgrey", "#696969"),
    ("ivory", "#fffff0"),
    ("floralwhite", "#fffaf0"),
    ("mintcream", "#f5fffa"),
    ("azure", "#f0ffff"),
    ("aliceblue", "#f0f8ff"),
    ("seashell", "#fff5ee"),
    ("linen", "#faf0e6"),
];

/// A CSS colour as r, g, b (0..255) and alpha (0..1), when we read it.
fn parse_colour(value: &str) -> Option<(f64, f64, f64, f64)> {
    let mut v = value.trim().to_ascii_lowercase();
    if v.is_empty() {
        return None;
    }
    if v == "transparent" {
        return Some((0.0, 0.0, 0.0, 0.0));
    }
    if let Some((_, hex)) = GREY_NAMES.iter().find(|(n, _)| *n == v) {
        v = (*hex).to_string();
    }
    if let Some(hex) = v.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let d = |s: &str| u8::from_str_radix(s, 16).ok().map(f64::from);
        return match hex.len() {
            3 | 4 => {
                let c: Vec<f64> = hex.chars().map(|c| d(&format!("{c}{c}"))).collect::<Option<_>>()?;
                Some((c[0], c[1], c[2], if hex.len() == 4 { c[3] / 255.0 } else { 1.0 }))
            }
            6 | 8 => {
                let a = if hex.len() == 8 { d(&hex[6..8])? / 255.0 } else { 1.0 };
                Some((d(&hex[0..2])?, d(&hex[2..4])?, d(&hex[4..6])?, a))
            }
            _ => None,
        };
    }
    let (f, rest) = v.split_once('(')?;
    let inner = rest.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(|c: char| c.is_whitespace() || c == ',' || c == '/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }
    let num = |s: &str, scale: f64| -> Option<f64> {
        match s.strip_suffix('%') {
            Some(p) => p.parse::<f64>().ok().map(|x| x / 100.0 * scale),
            None => s.trim_end_matches("deg").parse::<f64>().ok(),
        }
    };
    let alpha = match parts.get(3) {
        Some(a) => num(a, 1.0)?,
        None => 1.0,
    };
    match f {
        "rgb" | "rgba" => Some((num(parts[0], 255.0)?, num(parts[1], 255.0)?, num(parts[2], 255.0)?, alpha)),
        "hsl" | "hsla" => {
            let (h, s, l) = (num(parts[0], 1.0)?, num(parts[1], 1.0)?, num(parts[2], 1.0)?);
            let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
            let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
            let m = l - c / 2.0;
            let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
                0 => (c, x, 0.0),
                1 => (x, c, 0.0),
                2 => (0.0, c, x),
                3 => (0.0, x, c),
                4 => (x, 0.0, c),
                _ => (c, 0.0, x),
            };
            Some(((r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0, alpha))
        }
        _ => None,
    }
}

/// Whether a colour is a "theme colour": the plain text or background
/// colour of a code editor's or dark page's theme (Monokai's `#f8f8f2`,
/// VS Code's `#d4d4d4` on `#1e1e1e`), copied along with pasted code. A grey
/// (almost no hue) that is very light or very dark, or no colour at all
/// (transparent). It means nothing in a note and makes the text unreadable
/// in the other light or dark mode. The web app uses the same rule
/// (frontend/src/lib/themeColours.ts).
pub fn is_theme_colour(v: &str) -> bool {
    let Some((r, g, b, a)) = parse_colour(v) else { return false };
    if a == 0.0 {
        return true;
    }
    let max = r.max(g).max(b) / 255.0;
    let min = r.min(g).min(b) / 255.0;
    let light = (max + min) / 2.0;
    max - min <= THEME_MAX_CHROMA && (light >= THEME_MIN_LIGHT || light <= THEME_MAX_DARK)
}

/// A clean style ([`clean_style`]) without its theme colours, or `None`
/// when nothing is left.
pub fn without_theme_colours(style: &str) -> Option<String> {
    let kept: Vec<&str> = style
        .split(';')
        .filter(|d| d.split_once(':').is_none_or(|(_, v)| !is_theme_colour(v)))
        .filter(|d| !d.trim().is_empty())
        .collect();
    (!kept.is_empty()).then(|| kept.join(";"))
}

/// The body without theme colours ([`is_theme_colour`]) in the styles of
/// its `<span>`, `<mark>`, `<td>` and `<th>`: a `<span>` or `<mark>` left
/// with no style goes with its closing tag (a bare `<mark>` would be a
/// yellow highlight). Code is not touched; borrowed when nothing changed.
pub fn strip_theme_colours(body: &str) -> Cow<'_, str> {
    if !body.contains("style") {
        return Cow::Borrowed(body);
    }
    let code = code_ranges(body);
    let mut out = String::with_capacity(body.len());
    let mut last = 0;
    let mut changed = false;
    // Open spans and marks: whether each was dropped.
    let mut open: Vec<(String, bool)> = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' || in_ranges(&code, i) || escaped(bytes, i) {
            i += 1;
            continue;
        }
        let Some((end, close, name, attr_text)) = tag_at(body, i) else {
            i += 1;
            continue;
        };
        if !matches!(name.as_str(), "span" | "mark" | "td" | "th") {
            i = end;
            continue;
        }
        let mut replace: Option<String> = None;
        if close {
            if matches!(name.as_str(), "span" | "mark")
                && let Some(at) = open.iter().rposition(|(n, _)| *n == name)
            {
                let (_, dropped) = open.remove(at);
                if dropped {
                    replace = Some(String::new());
                }
            }
        } else {
            let attrs = parse_attrs(attr_text).unwrap_or_default();
            let style = attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("style")).and_then(|(_, v)| v.clone());
            let kept = style.as_deref().map(|s| clean_style(s).and_then(|c| without_theme_colours(&c)));
            let stripped = matches!((&style, &kept), (Some(s), Some(k)) if clean_style(s) != *k);
            if stripped {
                let kept = kept.flatten();
                if kept.is_none() && matches!(name.as_str(), "span" | "mark") {
                    replace = Some(String::new());
                } else {
                    let mut tag = format!("<{name}");
                    for (k, v) in &attrs {
                        if k.eq_ignore_ascii_case("style") {
                            if let Some(s) = &kept {
                                tag.push_str(&format!(" style=\"{}\"", escape_attr(s)));
                            }
                        } else if let Some(v) = v {
                            tag.push_str(&format!(" {k}=\"{}\"", escape_attr(v)));
                        } else {
                            tag.push_str(&format!(" {k}"));
                        }
                    }
                    tag.push('>');
                    replace = Some(tag);
                }
            }
            if matches!(name.as_str(), "span" | "mark") {
                open.push((name.clone(), replace.as_deref() == Some("")));
            }
        }
        if let Some(r) = replace {
            out.push_str(&body[last..i]);
            out.push_str(&r);
            last = end;
            changed = true;
        }
        i = end;
    }
    if !changed {
        return Cow::Borrowed(body);
    }
    out.push_str(&body[last..]);
    Cow::Owned(out)
}

/// Whether byte `i` is escaped: an odd number of backslashes right before it
/// (`\\<b>` is an escaped backslash and then a tag).
fn escaped(bytes: &[u8], i: usize) -> bool {
    bytes[..i].iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1
}

/// Whether a link target is one we keep in `<a href>`.
pub fn href_ok(v: &str) -> bool {
    let v = v.trim();
    let lower = v.to_ascii_lowercase();
    if v.chars().any(|c| c.is_control()) {
        return false;
    }
    if lower.starts_with("mid:") {
        return mid_ok(v);
    }
    ["http://", "https://", "mailto:", "note:", "attachment:", "files:", "#"].iter().any(|p| lower.starts_with(p))
}

/// A link to a mail as [`super::capture::mid_link`] writes it: `mid:` and
/// the Message-ID with every other byte percent-encoded, naming a real id.
fn mid_ok(v: &str) -> bool {
    let Some(rest) = v.strip_prefix("mid:") else { return false };
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if !(i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit()) {
                return false;
            }
            i += 3;
        } else if b[i].is_ascii_alphanumeric() || b"@.-_~!$&'*+=".contains(&b[i]) {
            i += 1;
        } else {
            return false;
        }
    }
    super::capture::message_id_of_link(v).is_some()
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
        if bytes[i] != b'<' || in_ranges(&code, i) || escaped(bytes, i) {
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
    fn code_in_quotes_lists_and_indented_blocks_is_kept() {
        for body in [
            "> ```html\n> <div onclick=\"x\">\n> ```\n",
            "- item\n\n  ```\n  <div>\n  ```\n",
            "Text\n\n    <div> in indented code\n",
            "1. step\n\n       <b onclick=x>\n",
        ] {
            assert_eq!(sanitize(body), body, "{body}");
        }
    }

    #[test]
    fn no_way_around_by_spans_or_backslashes() {
        // A code span ends at a blank line: the tag between is no code.
        assert_eq!(sanitize("`a\n\n<img src=x onerror=alert(1)>\n\n`b"), "`a\n\n&lt;img src=x onerror=alert(1)>\n\n`b");
        // `\\` is a backslash: the tag after it is a tag.
        assert_eq!(sanitize("x \\\\<img src=x onerror=alert(1)>"), "x \\\\&lt;img src=x onerror=alert(1)>");
        assert_eq!(sanitize("x \\\\\\<img>"), "x \\\\\\<img>");
    }

    #[test]
    fn mail_links_are_kept_when_well_formed() {
        assert_eq!(sanitize("<a href=\"mid:abc%2F1@mail.example.com\">m</a>"), "<a href=\"mid:abc%2F1@mail.example.com\">m</a>");
        assert!(href_ok("mid:a.b-c_d~e!f$g&h'i*j+k=l@x"));
        assert!(!href_ok("mid:"));
        assert!(!href_ok("mid:a b@x"));
        assert!(!href_ok("mid:a%2@x"));
        assert!(!href_ok("mid:a%0Ab"));
        assert!(!href_ok("mid:a\"onclick=x"));
        assert_eq!(sanitize("<a href=\"mid:javascript:alert(1)\">m</a>"), "<a>m</a>");
    }

    #[test]
    fn allowed_tags_keep_only_allowed_attributes() {
        assert_eq!(sanitize("<span style=\"color:red;font-size:40px\" onclick=\"x\">a</span>"), "<span style=\"color:red\">a</span>");
        assert_eq!(sanitize("<span style=\"color:expression(alert(1))\">a</span>"), "<span>a</span>");
        assert_eq!(sanitize("<span style=\"background:url(javascript:x)\">a</span>"), "<span>a</span>");
        assert_eq!(sanitize("<mark style=\"background-color:#ff0\">a</mark>"), "<mark style=\"background-color:#ff0\">a</mark>");
        assert_eq!(sanitize("<a href=\"javascript:alert(1)\">x</a>"), "<a>x</a>");
        assert_eq!(sanitize("<a href=\"note:abc123DEF456\" target=\"_blank\">x</a>"), "<a href=\"note:abc123DEF456\">x</a>");
        assert_eq!(sanitize("<a href=\"files:42\">x</a>"), "<a href=\"files:42\">x</a>");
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

    #[test]
    fn theme_colours() {
        // (colour, a theme colour?)
        for (c, theme) in [
            ("#f8f8f2", true),
            ("#d4d4d4", true),
            ("#abb2bf", true),
            ("#e6e6e6", true),
            ("#ccc", true),
            ("#fff", true),
            ("#FFFFFF", true),
            ("#000", true),
            ("#1e1e1e", true),
            ("#282a36", true),
            ("#272822", true),
            ("white", true),
            ("Black", true),
            ("whitesmoke", true),
            ("transparent", true),
            ("rgba(255,0,0,0)", true),
            ("rgb(248, 248, 242)", true),
            ("rgb(30 30 30)", true),
            ("rgba(212,212,212,0.8)", true),
            ("hsl(0, 0%, 100%)", true),
            ("hsl(0deg 0% 12%)", true),
            ("hsla(220, 13%, 18%, 1)", true),
            ("#808080", false),
            ("gray", false),
            ("#999", false),
            ("#555", false),
            ("#ff0000", false),
            ("red", false),
            ("#ffff00", false),
            ("#fffbcc", false),
            ("#e8f4ff", false),
            ("hsl(0,75%,60%)", false),
            ("rgb(25, 113, 194)", false),
            ("#1971c2", false),
            ("#ffec99", false),
            ("navy", false),
            ("nonsense", false),
        ] {
            assert_eq!(is_theme_colour(c), theme, "{c}");
        }
    }

    #[test]
    fn theme_colours_leave_the_body() {
        assert_eq!(
            strip_theme_colours("<span style=\"color:#f8f8f2;background-color:#272822\">code</span> and <span style=\"color:red\">red</span>"),
            "code and <span style=\"color:red\">red</span>"
        );
        assert_eq!(strip_theme_colours("<span style=\"color:#e03131;background-color:#1e1e1e\">x</span>"), "<span style=\"color:#e03131\">x</span>");
        assert_eq!(
            strip_theme_colours("<span style=\"color:#ccc\">a <span style=\"color:red\">b</span> c</span> <mark style=\"background-color:#fff\">d</mark>"),
            "a <span style=\"color:red\">b</span> c d"
        );
        assert_eq!(
            strip_theme_colours("<table><tbody><tr><td colspan=\"2\" style=\"background-color:#ffffff\">a</td><th style=\"background-color:#ffec99\">b</th></tr></tbody></table>"),
            "<table><tbody><tr><td colspan=\"2\">a</td><th style=\"background-color:#ffec99\">b</th></tr></tbody></table>"
        );
        for body in [
            "<span style=\"color:hsl(0,75%,60%)\">red</span> <mark>hi</mark> <mark style=\"background-color:#ffec99\">y</mark>",
            "`<span style=\"color:#fff\">x</span>`",
            "no html at all",
        ] {
            assert!(matches!(strip_theme_colours(body), Cow::Borrowed(_)), "{body}");
        }
    }
}
