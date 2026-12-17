//! HTML to Markdown, for imported notes (Trilium stores text notes as
//! CKEditor HTML). The HTML is cleaned by ammonia first (scripts, styles,
//! events and unknown tags go; its output is well-formed and escaped in one
//! way), then read into a small tree here and written as GFM Markdown with
//! the allowed HTML subset (`super::sanitize`) where Markdown has no syntax:
//! text colours and backgrounds, `<mark>`, `<sub>`, `<sup>`, `<u>`, and
//! tables with merged cells.
//!
//! Links and pictures go through a [`Resolve`], so an import can point them
//! at the notes and attachments it made. What could not be kept (font
//! sizes, alignment, other styles, unknown elements) is counted in
//! [`Converted::lossy`].

use std::collections::HashMap;

/// Where links and pictures of the HTML go.
pub trait Resolve {
    /// The Markdown target of a link (`note:<id>`, a URL), `None`: text only.
    fn link(&mut self, href: &str) -> Option<String>;
    /// The Markdown target of a picture (`attachment:<id>`, a URL), `None`: left out.
    fn image(&mut self, src: &str) -> Option<String>;
}

/// Links and pictures as they are, http(s) and mailto only.
pub struct Plain;

impl Resolve for Plain {
    fn link(&mut self, href: &str) -> Option<String> {
        super::sanitize::href_ok(href).then(|| href.to_string())
    }
    fn image(&mut self, src: &str) -> Option<String> {
        let l = src.to_ascii_lowercase();
        (l.starts_with("https://") || l.starts_with("http://")).then(|| src.to_string())
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Converted {
    pub markdown: String,
    /// Things that could not be kept (styles, elements), by name.
    pub lossy: HashMap<String, usize>,
}

#[derive(Debug, Clone)]
enum Node {
    Text(String),
    El { name: String, attrs: Vec<(String, String)>, children: Vec<Node> },
}

impl Node {
    fn attr(&self, k: &str) -> Option<&str> {
        match self {
            Node::El { attrs, .. } => attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()),
            Node::Text(_) => None,
        }
    }
    fn name(&self) -> &str {
        match self {
            Node::El { name, .. } => name,
            Node::Text(_) => "",
        }
    }
    fn kids(&self) -> &[Node] {
        match self {
            Node::El { children, .. } => children,
            Node::Text(_) => &[],
        }
    }
    fn has_class(&self, c: &str) -> bool {
        self.attr("class").is_some_and(|v| v.split_whitespace().any(|x| x == c))
    }
    fn text(&self) -> String {
        match self {
            Node::Text(t) => t.clone(),
            Node::El { children, .. } => children.iter().map(Node::text).collect(),
        }
    }
}

const VOID: &[&str] = &["br", "hr", "img", "input", "col", "wbr"];
const BLOCK: &[&str] = &[
    "p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "blockquote", "pre", "table", "hr", "figure", "figcaption", "section", "article",
    "header", "footer", "aside", "main", "nav", "details", "summary", "dl", "dt", "dd", "caption", "thead", "tbody", "tfoot", "tr", "td", "th",
];

fn clean(html: &str, schemes: &[&'static str]) -> String {
    let tags: std::collections::HashSet<&str> = [
        "p", "div", "br", "hr", "h1", "h2", "h3", "h4", "h5", "h6", "strong", "b", "em", "i", "u", "s", "del", "strike", "sub", "sup", "mark", "code", "pre",
        "blockquote", "ul", "ol", "li", "a", "img", "table", "thead", "tbody", "tfoot", "tr", "th", "td", "caption", "span", "figure", "figcaption", "label",
        "input", "section", "article", "header", "footer", "aside", "main", "nav", "details", "summary", "dl", "dt", "dd", "kbd", "var", "samp", "small",
        "big", "font", "abbr", "cite", "q", "ins", "tt",
    ]
    .into_iter()
    .collect();
    let mut b = ammonia::Builder::default();
    b.tags(tags)
        .clean_content_tags(["script", "style", "title", "head", "template", "noscript", "iframe", "object", "svg", "math"].into_iter().collect())
        .generic_attributes(["class", "style"].into_iter().collect())
        .add_tag_attributes("a", ["href"])
        .add_tag_attributes("img", ["src", "alt", "title"])
        .add_tag_attributes("td", ["colspan", "rowspan"])
        .add_tag_attributes("th", ["colspan", "rowspan"])
        .add_tag_attributes("input", ["type", "checked"])
        .add_tag_attributes("ol", ["start"])
        .add_tag_attributes("font", ["color"])
        .link_rel(None)
        .url_schemes(schemes.iter().copied().collect())
        .url_relative(ammonia::UrlRelative::PassThrough)
        .strip_comments(true);
    b.clean(html).to_string()
}

fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(k) = rest.find('&') {
        out.push_str(&rest[..k]);
        rest = &rest[k..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let Some(end) = end else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Read ammonia's output (well-formed: every element closed except the
/// void ones, attributes in double quotes, text escaped) into a tree.
fn parse(html: &str) -> Vec<Node> {
    // (name, attributes, children) of the open elements.
    type Open = (String, Vec<(String, String)>, Vec<Node>);
    let mut stack: Vec<Open> = vec![(String::new(), Vec::new(), Vec::new())];
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            let Some(end) = html[i..].find('>').map(|e| i + e) else { break };
            let inner = &html[i + 1..end];
            i = end + 1;
            if let Some(name) = inner.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                // Close up to the matching element.
                if stack.iter().skip(1).any(|(n, _, _)| *n == name) {
                    while stack.len() > 1 {
                        let (n, attrs, children) = stack.pop().expect("len > 1");
                        let done = n == name;
                        stack.last_mut().expect("root").2.push(Node::El { name: n, attrs, children });
                        if done {
                            break;
                        }
                    }
                }
                continue;
            }
            let inner = inner.trim_end_matches('/');
            let name_end = inner.find(|c: char| c.is_ascii_whitespace()).unwrap_or(inner.len());
            let name = inner[..name_end].to_ascii_lowercase();
            let attrs = parse_attrs(&inner[name_end..]);
            if VOID.contains(&name.as_str()) {
                stack.last_mut().expect("root").2.push(Node::El { name, attrs, children: Vec::new() });
            } else {
                stack.push((name, attrs, Vec::new()));
            }
        } else {
            let end = html[i..].find('<').map_or(html.len(), |e| i + e);
            stack.last_mut().expect("root").2.push(Node::Text(decode(&html[i..end])));
            i = end;
        }
    }
    while stack.len() > 1 {
        let (n, attrs, children) = stack.pop().expect("len > 1");
        stack.last_mut().expect("root").2.push(Node::El { name: n, attrs, children });
    }
    stack.pop().map(|(_, _, c)| c).unwrap_or_default()
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() {
        let name_end = rest.find(|c: char| c == '=' || c.is_ascii_whitespace()).unwrap_or(rest.len());
        let name = rest[..name_end].to_ascii_lowercase();
        rest = rest[name_end..].trim_start();
        if let Some(r) = rest.strip_prefix('=') {
            let r = r.trim_start();
            if let Some(r) = r.strip_prefix('"') {
                let e = r.find('"').unwrap_or(r.len());
                out.push((name, decode(&r[..e])));
                rest = r.get(e + 1..).unwrap_or("").trim_start();
            } else {
                let e = r.find(|c: char| c.is_ascii_whitespace()).unwrap_or(r.len());
                out.push((name, decode(&r[..e])));
                rest = r[e..].trim_start();
            }
        } else {
            out.push((name, String::new()));
        }
    }
    out
}

struct Writer<'a> {
    resolve: &'a mut dyn Resolve,
    lossy: HashMap<String, usize>,
    /// A mail's HTML: tables used for layout are read as their cells' content.
    mail: bool,
}

fn escape_text(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        match c {
            // Inside a word (`snake_case`, `a__b`, a URL's path) `_` is no
            // emphasis: kept as it is, so URLs written as text still work as links.
            '_' if intraword_underscore(&chars, i) => out.push(c),
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' => {
                out.push('\\');
                out.push(c);
            }
            // `~~~` opens a code block like ```` ``` ```` (whose backticks are
            // escaped above): the first `~` of such a run is escaped.
            '~' if (i == 0 || chars[i - 1] != '~') && chars[i..].iter().take_while(|c| **c == '~').count() >= 3 => out.push_str("\\~"),
            '\u{a0}' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

/// Whether the run of `_` around `i` has a letter or digit right before and
/// after it (in this piece of text), so it cannot open or close emphasis.
fn intraword_underscore(chars: &[char], i: usize) -> bool {
    let start = chars[..i].iter().rposition(|c| *c != '_').map_or(0, |p| p + 1);
    let end = chars[i..].iter().position(|c| *c != '_').map_or(chars.len(), |p| i + p);
    start > 0 && end < chars.len() && chars[start - 1].is_alphanumeric() && chars[end].is_alphanumeric()
}

/// A paragraph's text without hard line breaks at its end (`\` before the
/// end shows as a backslash), however many there are. An escaped backslash
/// (`\\`) at the end is text and stays.
fn trim_end_breaks(s: &str) -> &str {
    let mut t = s.trim_end_matches([' ', '\n']);
    while (t.len() - t.trim_end_matches('\\').len()) % 2 == 1 {
        t = t[..t.len() - 1].trim_end_matches([' ', '\n']);
    }
    t
}

/// Text of a block made safe at the start of a line (`#`, `>`, `- `, `1. `).
fn escape_line_start(s: &str) -> String {
    let t = s.trim_start();
    let lead = &s[..s.len() - t.len()];
    let needs = t.starts_with('#')
        || t.starts_with('>')
        || t.starts_with("- ")
        || t.starts_with("+ ")
        || t.starts_with("---")
        || t.starts_with("===")
        || {
            let d = t.bytes().take_while(u8::is_ascii_digit).count();
            d > 0 && (t[d..].starts_with(". ") || t[d..].starts_with(") "))
        };
    if needs {
        if let Some(d) = t.find(|c: char| !c.is_ascii_digit()).filter(|d| *d > 0) {
            return format!("{lead}{}\\{}", &t[..d], &t[d..]);
        }
        return format!("{lead}\\{t}");
    }
    s.to_string()
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

fn is_block(n: &Node) -> bool {
    BLOCK.contains(&n.name())
}

/// Wrap `inner` in `open`/`close`, with the spaces at its ends outside
/// (`** x**` is not bold in Markdown).
fn wrap(inner: &str, open: &str, close: &str) -> String {
    let t = inner.trim();
    if t.is_empty() {
        return inner.to_string();
    }
    let lead = if inner.starts_with(char::is_whitespace) { " " } else { "" };
    let trail = if inner.ends_with(char::is_whitespace) { " " } else { "" };
    format!("{lead}{open}{t}{close}{trail}")
}

impl Writer<'_> {
    fn note(&mut self, what: &str) {
        *self.lossy.entry(what.to_string()).or_default() += 1;
    }

    /// The colour part of a style (kept), noting the rest as lost.
    fn style(&mut self, n: &Node) -> Option<String> {
        let mut style = n.attr("style").unwrap_or("").to_string();
        if let Some(c) = n.attr("color") {
            style = format!("color:{c};{style}");
        }
        if style.trim().is_empty() {
            return None;
        }
        for decl in style.split(';') {
            if let Some((k, _)) = decl.split_once(':') {
                let k = k.trim().to_ascii_lowercase();
                if !matches!(k.as_str(), "color" | "background-color" | "background") {
                    self.note(&format!("style:{k}"));
                }
            }
        }
        // A code theme's plain colours (pasted from an IDE into Trilium)
        // mean nothing here.
        super::sanitize::clean_style(&style).and_then(|s| super::sanitize::without_theme_colours(&s))
    }

    /// Inline content as Markdown (`html`: as the HTML subset, inside an
    /// HTML table).
    fn inline(&mut self, nodes: &[Node], html: bool) -> String {
        let mut out = String::new();
        for n in nodes {
            let piece = self.inline_one(n, html);
            // A `!` right before a link makes it a picture (a mail's
            // `!<a href="https://…/pixel.png">` would load a remote image):
            // that `!` is text, so it is escaped.
            if !html && piece.starts_with('[') && out.ends_with('!') {
                let slashes = out[..out.len() - 1].bytes().rev().take_while(|b| *b == b'\\').count();
                if slashes % 2 == 0 {
                    out.insert(out.len() - 1, '\\');
                }
            }
            out.push_str(&piece);
        }
        out
    }

    fn inline_one(&mut self, n: &Node, html: bool) -> String {
        let tag = |open: &str, close: &str, inner: String| if html { format!("<{open}>{inner}</{close}>") } else { inner };
        match n {
            Node::Text(t) => {
                let t = collapse_ws(t);
                if html { t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\u{a0}', " ") } else { escape_text(&t) }
            }
            Node::El { name, children, .. } => match name.as_str() {
                "br" => {
                    if html {
                        "<br>".into()
                    } else {
                        "\\\n".into()
                    }
                }
                "strong" | "b" => {
                    let inner = self.inline(children, html);
                    if html { tag("strong", "strong", inner) } else { wrap(&inner, "**", "**") }
                }
                "em" | "i" | "cite" | "var" => {
                    let inner = self.inline(children, html);
                    if html { tag("em", "em", inner) } else { wrap(&inner, "*", "*") }
                }
                "s" | "del" | "strike" => {
                    let inner = self.inline(children, html);
                    if html { tag("s", "s", inner) } else { wrap(&inner, "~~", "~~") }
                }
                "code" | "kbd" | "samp" | "tt" => {
                    let text = collapse_ws(&n.text());
                    if html {
                        format!("<code>{}</code>", text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
                    } else {
                        let ticks = "`".repeat(longest_run(&text, '`') + 1);
                        let pad = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
                        format!("{ticks}{pad}{text}{pad}{ticks}")
                    }
                }
                "u" | "ins" => format!("<u>{}</u>", self.inline(children, html)),
                "sub" | "sup" | "mark" => format!("<{name}>{}</{name}>", self.inline(children, html)),
                "span" | "font" => {
                    let style = self.style(n);
                    let inner = self.inline(children, html);
                    match style {
                        Some(s) if !inner.trim().is_empty() => format!("<span style=\"{s}\">{inner}</span>"),
                        _ => inner,
                    }
                }
                "a" => {
                    let inner = self.inline(children, html);
                    let target = n.attr("href").and_then(|h| self.resolve.link(h));
                    match target {
                        Some(t) if html => format!("<a href=\"{}\">{inner}</a>", t.replace('"', "%22")),
                        Some(t) => {
                            let label = if inner.trim().is_empty() { escape_text(&t) } else { inner };
                            format!("[{label}]({})", link_dest(&t))
                        }
                        None => inner,
                    }
                }
                "img" => {
                    let alt = n.attr("alt").unwrap_or("");
                    match n.attr("src").and_then(|s| self.resolve.image(s)) {
                        Some(t) if !html => format!("![{}]({})", escape_text(alt), link_dest(&t)),
                        Some(_) => {
                            self.note("image in a merged table");
                            escape_text(alt)
                        }
                        None => {
                            self.note("image");
                            String::new()
                        }
                    }
                }
                "input" => String::new(),
                "small" | "big" | "abbr" | "q" | "label" => {
                    if name != "label" {
                        self.note(name);
                    }
                    self.inline(children, html)
                }
                _ => {
                    // A block inside inline content: its text, spaced.
                    let inner = self.inline(children, html);
                    if is_block(n) { format!(" {} ", inner.trim()) } else { inner }
                }
            },
        }
    }

    /// Blocks of `nodes`, inline runs made paragraphs.
    fn blocks(&mut self, nodes: &[Node]) -> Vec<String> {
        let mut out = Vec::new();
        let mut run: Vec<Node> = Vec::new();
        for n in nodes {
            if is_block(n) {
                self.flush(&mut run, &mut out);
                self.block(n, &mut out);
            } else {
                run.push(n.clone());
            }
        }
        self.flush(&mut run, &mut out);
        out
    }

    fn flush(&mut self, run: &mut Vec<Node>, out: &mut Vec<String>) {
        if run.is_empty() {
            return;
        }
        let text = self.inline(run, false);
        run.clear();
        let text = trim_end_breaks(text.trim_start_matches([' ', '\n'])).to_string();
        if !text.is_empty() {
            out.push(text.lines().map(|l| escape_line_start(l.trim_start())).collect::<Vec<_>>().join("\n"));
        }
    }

    fn block(&mut self, n: &Node, out: &mut Vec<String>) {
        let kids = n.kids();
        match n.name() {
            "p" | "summary" | "dt" | "caption" | "figcaption" => {
                let mut run = kids.to_vec();
                if n.name() == "figcaption" {
                    let inner = self.inline(kids, false);
                    if !inner.trim().is_empty() {
                        out.push(wrap(inner.trim(), "*", "*"));
                    }
                    return;
                }
                if kids.iter().any(is_block) {
                    out.extend(self.blocks(kids));
                } else {
                    self.flush(&mut run, out);
                }
            }
            h @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                let level: usize = h[1..].parse().unwrap_or(1);
                let text = self.inline(kids, false).replace("\\\n", " ");
                let text = text.trim();
                if !text.is_empty() {
                    out.push(format!("{} {}", "#".repeat(level), text));
                }
            }
            "hr" => out.push("---".into()),
            "pre" => {
                let code = kids.iter().find(|k| k.name() == "code");
                let lang = code
                    .and_then(|c| c.attr("class"))
                    .or(n.attr("class"))
                    .and_then(|c| c.split_whitespace().find_map(|x| x.strip_prefix("language-")))
                    .map(|l| l.trim_start_matches("text-x-").trim_start_matches("text-vnd.").trim_start_matches("application-").to_string())
                    .filter(|l| l != "plaintext" && l != "text-plain" && l != "trilium-auto" && l.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-_#.".contains(&b)))
                    // A diagram in a mail is kept as its source: someone else
                    // wrote it, and a note draws a `mermaid` block on its own.
                    .filter(|l| !(self.mail && l.eq_ignore_ascii_case("mermaid")))
                    .unwrap_or_default();
                // Verbatim: line breaks as written (also `<br>`), nothing escaped.
                let text = pre_text(n);
                let text = text.strip_suffix('\n').unwrap_or(&text);
                let fence = "`".repeat(longest_run(text, '`').max(2) + 1);
                out.push(format!("{fence}{lang}\n{text}\n{fence}"));
            }
            "blockquote" => {
                let inner = self.blocks(kids).join("\n\n");
                if !inner.is_empty() {
                    out.push(inner.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n"));
                }
            }
            "ul" | "ol" => out.push(self.list(n)),
            "table" if self.mail && layout_table(n) => {
                let mut rows = Vec::new();
                collect_rows(n, &mut rows);
                for r in rows {
                    for c in r.kids().iter().filter(|c| matches!(c.name(), "td" | "th")) {
                        out.extend(self.blocks(c.kids()));
                    }
                }
            }
            "table" => out.push(self.table(n)),
            "li" => {
                // A list item outside a list: as a bullet.
                let item = self.blocks(kids).join("\n\n");
                out.push(format!("- {item}"));
            }
            other => {
                if !matches!(other, "div" | "figure" | "section" | "article" | "main" | "header" | "footer" | "aside" | "nav" | "details" | "dl" | "dd") {
                    self.note(other);
                }
                out.extend(self.blocks(kids));
            }
        }
    }

    fn list(&mut self, n: &Node) -> String {
        let ordered = n.name() == "ol";
        let todo = n.has_class("todo-list");
        let start: usize = n.attr("start").and_then(|s| s.parse().ok()).unwrap_or(1);
        let mut items = Vec::new();
        for (number, li) in (start..).zip(n.kids().iter().filter(|k| k.name() == "li")) {
            let checkbox = find(li, &|x: &Node| x.name() == "input" && x.attr("type") == Some("checkbox"));
            let marker = if ordered { format!("{number}. ") } else { "- ".to_string() };
            let task = match checkbox {
                Some(cb) => {
                    if cb.attr("checked").is_some() {
                        "[x] "
                    } else {
                        "[ ] "
                    }
                }
                None if todo => "[ ] ",
                None => "",
            };
            // A nested list follows its item's text without a blank line.
            let mut body = String::new();
            for (i, b) in self.blocks(li.kids()).into_iter().enumerate() {
                if i > 0 {
                    body.push_str(if is_list_block(&b) { "\n" } else { "\n\n" });
                }
                body.push_str(&b);
            }
            let indent = " ".repeat(marker.len());
            let mut lines = body.lines();
            let first = lines.next().unwrap_or("");
            let mut item = format!("{marker}{task}{first}");
            for l in lines {
                item.push('\n');
                if !l.is_empty() {
                    item.push_str(&indent);
                    item.push_str(l);
                }
            }
            items.push(item.trim_end().to_string());
        }
        items.join("\n")
    }

    fn table(&mut self, n: &Node) -> String {
        let mut rows: Vec<&Node> = Vec::new();
        collect_rows(n, &mut rows);
        let merged = rows.iter().any(|r| {
            r.kids().iter().any(|c| matches!(c.name(), "td" | "th") && (c.attr("colspan").is_some_and(|v| v != "1") || c.attr("rowspan").is_some_and(|v| v != "1")))
        });
        if rows.is_empty() {
            return String::new();
        }
        if merged {
            let mut out = String::from("<table>\n<tbody>\n");
            for r in &rows {
                out.push_str("<tr>");
                for c in r.kids().iter().filter(|c| matches!(c.name(), "td" | "th")) {
                    let name = c.name();
                    let mut attrs = String::new();
                    for k in ["colspan", "rowspan"] {
                        if let Some(v) = c.attr(k).and_then(|v| v.parse::<u16>().ok()).filter(|v| (2..=1000).contains(v)) {
                            attrs.push_str(&format!(" {k}=\"{v}\""));
                        }
                    }
                    if let Some(s) = self.style(c) {
                        attrs.push_str(&format!(" style=\"{s}\""));
                    }
                    let inner = self.cell_html(c.kids());
                    out.push_str(&format!("<{name}{attrs}>{inner}</{name}>"));
                }
                out.push_str("</tr>\n");
            }
            out.push_str("</tbody>\n</table>");
            return out;
        }
        let width = rows.iter().map(|r| r.kids().iter().filter(|c| matches!(c.name(), "td" | "th")).count()).max().unwrap_or(0).max(1);
        let mut lines = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let mut cells: Vec<String> = r
                .kids()
                .iter()
                .filter(|c| matches!(c.name(), "td" | "th"))
                .map(|c| {
                    let blocks = self.blocks(c.kids());
                    blocks.join("<br>").replace('\n', "<br>").replace('|', "\\|")
                })
                .collect();
            cells.resize(width, String::new());
            lines.push(format!("| {} |", cells.join(" | ")));
            if i == 0 {
                lines.push(format!("|{}|", vec![" --- "; width].join("|")));
            }
        }
        lines.join("\n")
    }

    /// A merged table's cell: its blocks as inline HTML, `<br>` between.
    fn cell_html(&mut self, kids: &[Node]) -> String {
        let mut parts = Vec::new();
        let mut run = Vec::new();
        for k in kids {
            if is_block(k) {
                if !run.is_empty() {
                    parts.push(self.inline(&run, true).trim().to_string());
                    run.clear();
                }
                if matches!(k.name(), "ul" | "ol") {
                    for li in k.kids().iter().filter(|x| x.name() == "li") {
                        parts.push(format!("• {}", self.cell_html(li.kids())));
                    }
                } else {
                    parts.push(self.cell_html(k.kids()));
                }
            } else {
                run.push(k.clone());
            }
        }
        if !run.is_empty() {
            parts.push(self.inline(&run, true).trim().to_string());
        }
        parts.retain(|p| !p.is_empty());
        parts.join("<br>")
    }
}

/// Whether a written block is a list (`- `, `1. `).
fn is_list_block(b: &str) -> bool {
    let d = b.bytes().take_while(u8::is_ascii_digit).count();
    b.starts_with("- ") || (d > 0 && b[d..].starts_with(". "))
}

fn collect_rows<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
    for k in n.kids() {
        match k.name() {
            "tr" => out.push(k),
            "thead" | "tbody" | "tfoot" => collect_rows(k, out),
            _ => {}
        }
    }
}

/// Whether a mail's table lays the message out rather than holding data:
/// a table inside it, pictures or headings in it, or a single row or column
/// (newsletters are tables of tables; a table of figures is neither).
fn layout_table(n: &Node) -> bool {
    let mut rows = Vec::new();
    collect_rows(n, &mut rows);
    let columns = rows.iter().map(|r| r.kids().iter().filter(|c| matches!(c.name(), "td" | "th")).count()).max().unwrap_or(0);
    rows.len() < 2
        || columns < 2
        || rows.iter().any(|r| find(r, &|x: &Node| matches!(x.name(), "table" | "img" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6")).is_some())
}

fn find<'a>(n: &'a Node, f: &dyn Fn(&Node) -> bool) -> Option<&'a Node> {
    for k in n.kids() {
        if f(k) {
            return Some(k);
        }
        // Not into a nested list: its boxes are its own.
        if matches!(k.name(), "ul" | "ol") {
            continue;
        }
        if let Some(x) = find(k, f) {
            return Some(x);
        }
    }
    None
}

/// The text of a `<pre>`, `<br>` as a line break.
fn pre_text(n: &Node) -> String {
    match n {
        Node::Text(t) => t.clone(),
        Node::El { name, .. } if name == "br" => "\n".into(),
        Node::El { children, .. } => children.iter().map(pre_text).collect(),
    }
}

fn longest_run(s: &str, c: char) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for ch in s.chars() {
        if ch == c {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// A link destination: in `<...>` when it has spaces or parentheses.
fn link_dest(t: &str) -> String {
    if t.contains([' ', '(', ')', '<', '>']) { format!("<{}>", t.replace('<', "%3C").replace('>', "%3E")) } else { t.to_string() }
}

/// Convert `html` (a whole document or a fragment) to Markdown.
pub fn convert(html: &str, resolve: &mut dyn Resolve) -> Converted {
    // A whole document's body; Trilium's export wraps the content in
    // `<div class="ck-content">` after an `<h1>` with the title.
    let cleaned = clean(html, &["http", "https", "mailto"]);
    let tree = parse(&cleaned);
    let content = find_class(&tree, "ck-content").map(|n| n.kids().to_vec()).unwrap_or(tree);
    write(content, resolve, false)
}

/// Convert a mail's HTML to Markdown: as [`convert`], but its own parts'
/// pictures (`cid:`) reach `resolve`, and the tables mail uses for layout
/// are read as the content of their cells, one after the other.
pub fn convert_mail(html: &str, resolve: &mut dyn Resolve) -> Converted {
    let cleaned = clean(html, &["http", "https", "mailto", "cid"]);
    write(parse(&cleaned), resolve, true)
}

/// Text written as Markdown text (`*`, `_`, `[` and the like escaped), for
/// a line made around it.
pub fn escape(text: &str) -> String {
    escape_text(&collapse_ws(text))
}

fn write(content: Vec<Node>, resolve: &mut dyn Resolve, mail: bool) -> Converted {
    let mut w = Writer { resolve, lossy: HashMap::new(), mail };
    let blocks = w.blocks(&content);
    let markdown = blocks.into_iter().filter(|b| !b.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
    let markdown = super::sanitize::sanitize(&markdown).into_owned();
    Converted { markdown: if markdown.is_empty() { markdown } else { format!("{markdown}\n") }, lossy: w.lossy }
}

fn find_class<'a>(nodes: &'a [Node], class: &str) -> Option<&'a Node> {
    for n in nodes {
        if n.has_class(class) {
            return Some(n);
        }
        if let Some(x) = find_class(n.kids(), class) {
            return Some(x);
        }
    }
    None
}

/// The title as the first heading of a Trilium page (dropped: the note has it).
pub fn drop_title_heading(markdown: &str, title: &str) -> String {
    let t = markdown.trim_start();
    if let Some(rest) = t.strip_prefix("# ") {
        let (first, after) = rest.split_once('\n').unwrap_or((rest, ""));
        if first.trim() == escape_text(title.trim()).trim() || first.trim() == title.trim() {
            return after.trim_start_matches('\n').to_string();
        }
    }
    markdown.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Map;
    impl Resolve for Map {
        fn link(&mut self, href: &str) -> Option<String> {
            if href == "../Other.html" { Some("note:abc123DEF456".into()) } else { Plain.link(href) }
        }
        fn image(&mut self, src: &str) -> Option<String> {
            (src == "pic.png").then(|| "attachment:att456XYZ789".to_string())
        }
    }

    fn md(html: &str) -> String {
        convert(html, &mut Map).markdown
    }

    #[test]
    fn paragraphs_headings_and_inline_formatting() {
        let html = "<h2>Plan</h2><p>Some <strong>bold</strong>, <em>italic</em>, <s>gone</s>, <code>x*y</code> and <u>under</u>.</p>\
                    <p>A * star_ and [bracket]<br>next line</p><hr>";
        assert_eq!(md(html), "## Plan\n\nSome **bold**, *italic*, ~~gone~~, `x*y` and <u>under</u>.\n\nA \\* star\\_ and \\[bracket\\]\\\nnext line\n\n---\n");
    }

    #[test]
    fn underscores_inside_words_and_urls_are_not_escaped() {
        let html = "<p>See https://example.com/fan_coil_wall/x__y and snake_case, _lead and trail_ or a _ b.</p>";
        assert_eq!(md(html), "See https://example.com/fan_coil_wall/x__y and snake_case, \\_lead and trail\\_ or a \\_ b.\n");
    }

    #[test]
    fn line_breaks_at_the_end_of_a_paragraph_are_dropped() {
        // Trilium's empty lines: paragraphs of only `<br>`s, or ending in them.
        let html = "<p>One</p><p>\n  <br>\n  <br>\n</p><p>Two<br>&nbsp;<br> </p><p>C:\\<br></p><p><span style=\"color:red\">Three<br></span></p>";
        assert_eq!(md(html), "One\n\nTwo\n\nC:\\\\\n\n<span style=\"color:red\">Three\\\n</span>\n");
    }

    #[test]
    fn trilium_auto_code_has_no_language() {
        assert_eq!(md("<pre><code class=\"language-text-x-trilium-auto\">ip a\n</code></pre>"), "```\nip a\n```\n");
    }

    #[test]
    fn colours_marks_and_sub_sup_are_kept_other_styles_counted() {
        let c = convert(
            "<p><span style=\"color:hsl(0,75%,60%);font-size:22px\">red</span> <mark>hi</mark> H<sub>2</sub>O x<sup>2</sup></p>",
            &mut Plain,
        );
        assert_eq!(c.markdown, "<span style=\"color:hsl(0,75%,60%)\">red</span> <mark>hi</mark> H<sub>2</sub>O x<sup>2</sup>\n");
        assert_eq!(c.lossy.get("style:font-size"), Some(&1));
    }

    #[test]
    fn theme_colours_are_not_imported() {
        let c = convert(
            "<pre><code>x</code></pre><p><span style=\"color:#f8f8f2;background-color:#272822\">code</span> <span style=\"color:#d4d4d4;background-color:#ffec99\">kept</span> <font color=\"#000\">plain</font></p>",
            &mut Plain,
        );
        assert_eq!(c.markdown, "```\nx\n```\n\ncode <span style=\"background-color:#ffec99\">kept</span> plain\n");
    }

    #[test]
    fn lists_todos_and_nesting() {
        let html = "<ul><li>one<ul><li>inner</li></ul></li><li>two</li></ul>\
                    <ol start=\"3\"><li>three</li><li>four</li></ol>\
                    <ul class=\"todo-list\"><li><label class=\"todo-list__label\"><input type=\"checkbox\" checked=\"checked\" disabled=\"disabled\"><span class=\"todo-list__label__description\">done</span></label></li>\
                    <li><label><input type=\"checkbox\"><span>open</span></label></li></ul>";
        assert_eq!(md(html), "- one\n  - inner\n- two\n\n3. three\n4. four\n\n- [x] done\n- [ ] open\n");
    }

    #[test]
    fn code_blocks_quotes_links_and_pictures() {
        let html = "<pre><code class=\"language-text-x-python\">def f():\n    return `x`\n</code></pre>\
                    <blockquote><p>quoted</p><p>more</p></blockquote>\
                    <p><a href=\"../Other.html\">other note</a>, <a href=\"https://example.com/a\">site</a>, <a href=\"javascript:alert(1)\">bad</a></p>\
                    <figure class=\"image\"><img src=\"pic.png\" alt=\"A picture\"><figcaption>Caption</figcaption></figure>";
        assert_eq!(
            md(html),
            "```python\ndef f():\n    return `x`\n```\n\n> quoted\n>\n> more\n\n[other note](note:abc123DEF456), [site](https://example.com/a), bad\n\n![A picture](attachment:att456XYZ789)\n\n*Caption*\n"
        );
    }

    #[test]
    fn tables_plain_and_merged() {
        let plain = "<figure class=\"table\"><table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1 | 2</td><td><strong>x</strong></td></tr></tbody></table></figure>";
        assert_eq!(md(plain), "| A | B |\n| --- | --- |\n| 1 \\| 2 | **x** |\n");
        let merged = "<table><tbody><tr><td colspan=\"2\" style=\"background-color:#ffec99\">wide <strong>b</strong></td></tr><tr><td>a</td><td><a href=\"https://example.com\">l</a></td></tr></tbody></table>";
        assert_eq!(
            md(merged),
            "<table>\n<tbody>\n<tr><td colspan=\"2\" style=\"background-color:#ffec99\">wide <strong>b</strong></td></tr>\n<tr><td>a</td><td><a href=\"https://example.com\">l</a></td></tr>\n</tbody>\n</table>\n"
        );
    }

    #[test]
    fn scripts_and_unknown_markup_never_survive() {
        let c = convert("<p>ok</p><script>alert(1)</script><p onclick=\"x\">x<img src=\"x\" onerror=\"alert(1)\"></p><iframe src=\"https://example.com\"></iframe>", &mut Plain);
        assert_eq!(c.markdown, "ok\n\nx\n");
        // Text that looks like markup is text.
        assert_eq!(md("<p>&lt;script&gt;alert(1)&lt;/script&gt; 2 &lt; 3</p>"), "\\<script>alert(1)\\</script> 2 \\< 3\n");
    }

    #[test]
    fn a_trilium_page_gives_its_content() {
        let page = "<html><head><meta charset=\"utf-8\"><title>My note</title><style>h1{}</style></head><body><div class=\"content\"><h1>My note</h1>\
                    <div class=\"ck-content\"><p># not a heading</p><p>1. not a list</p></div></div></body></html>";
        assert_eq!(md(page), "\\# not a heading\n\n1\\. not a list\n");
        assert_eq!(drop_title_heading("# My note\n\nText\n", "My note"), "Text\n");
    }

    #[test]
    fn a_mails_layout_tables_are_read_as_their_content_and_its_own_pictures_resolved() {
        struct Cids;
        impl Resolve for Cids {
            fn link(&mut self, href: &str) -> Option<String> {
                Plain.link(href)
            }
            fn image(&mut self, src: &str) -> Option<String> {
                src.strip_prefix("cid:").map(|c| format!("attachment:{}", c.replace(['@', '.'], "")))
            }
        }
        let mail = "<html><head><style>p{}</style></head><body><table role=\"presentation\"><tr><td>\
                    <table><tr><td><h1>News</h1></td></tr><tr><td><p>Hello <b>you</b></p><img src=\"cid:logo@x.example\" alt=\"Logo\">\
                    <img src=\"https://tracker.example/p.gif\"></td></tr></table></td></tr></table>\
                    <table><tr><th>Item</th><th>Price</th></tr><tr><td>Tea</td><td>3</td></tr></table></body></html>";
        let c = convert_mail(mail, &mut Cids);
        assert_eq!(c.markdown, "# News\n\nHello **you**\n\n![Logo](attachment:logoxexample)\n\n| Item | Price |\n| --- | --- |\n| Tea | 3 |\n");
        // An import's HTML never takes a mail's parts.
        assert_eq!(convert("<img src=\"cid:logo@x.example\" alt=\"L\">", &mut Cids).markdown, "");
        assert_eq!(escape("a *b* [c]\n d_e"), "a \\*b\\* \\[c\\] d_e");
    }

    #[test]
    fn tilde_fences_in_text_stay_text() {
        // A mail's text cannot open a code block (or a diagram) with `~~~`.
        let c = convert_mail("<p>~~~mermaid<br>graph TD<br>~~~</p><p>a ~~ b ~~~~ c</p>", &mut Plain);
        assert_eq!(c.markdown, "\\~~~mermaid\\\ngraph TD\\\n\\~~~\n\na ~~ b \\~~~~ c\n");
        assert_eq!(escape("~~~"), "\\~~~");
    }

    #[test]
    fn a_mails_mermaid_code_is_plain_code() {
        let html = "<pre><code class=\"language-mermaid\">graph TD\nA--&gt;B\n</code></pre>";
        assert_eq!(convert_mail(html, &mut Plain).markdown, "```\ngraph TD\nA-->B\n```\n");
        assert_eq!(convert_mail(&html.replace("mermaid", "Mermaid"), &mut Plain).markdown, "```\ngraph TD\nA-->B\n```\n");
        // An import (Trilium) keeps its diagrams.
        assert_eq!(md(html), "```mermaid\ngraph TD\nA-->B\n```\n");
    }

    #[test]
    fn a_bang_before_a_link_is_no_picture() {
        let html = "<p>Look!<a href=\"https://t.example/pixel.png\">x</a> <b>!</b><a href=\"https://t.example/a\">y</a></p>";
        assert_eq!(convert_mail(html, &mut Plain).markdown, "Look\\![x](https://t.example/pixel.png) **!**[y](https://t.example/a)\n");
        // An escaped backslash before it leaves the `!` to be escaped too.
        assert_eq!(md("<p>a\\!<a href=\"https://t.example/b\">z</a></p>"), "a\\\\\\![z](https://t.example/b)\n");
    }
}
