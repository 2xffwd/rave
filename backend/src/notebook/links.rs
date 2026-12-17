//! Links to other notes in a Markdown body, for `note_links` (backlinks):
//!
//! - `[label](note:<id>)` (what the editor writes; also as an image),
//! - `[[<id>]]` and `[[<id>|label]]`,
//! - `[[Title]]` and `[[Title|label]]` (agents and typed links: the live
//!   note of that title, case aside, when there is one).
//!
//! Nothing inside code (fenced blocks, `inline code`) counts.

/// What a link names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    Id(String),
    Title(String),
}

/// Byte ranges of `body` that are code: code blocks (fenced with ``` or ~~~,
/// or indented, also inside quotes and lists) and inline code spans. Neither
/// links nor HTML count there.
///
/// Read by a CommonMark parser rather than by hand, so that what counts as
/// code here is what the editor and the web app show as code: a range that
/// is too short corrupts code (its `<` escaped), one that is too long lets
/// HTML outside code through the sanitiser.
pub fn code_ranges(body: &str) -> Vec<(usize, usize)> {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut out: Vec<(usize, usize)> = Parser::new_ext(body, opts)
        .into_offset_iter()
        // A block's start comes with the range of the whole block.
        .filter(|(event, _)| matches!(event, Event::Start(Tag::CodeBlock(_)) | Event::Code(_)))
        .map(|(_, range)| (range.start, range.end))
        .collect();
    out.sort_unstable();
    out
}

/// Whether byte `i` is inside one of `ranges` (sorted).
pub fn in_ranges(ranges: &[(usize, usize)], i: usize) -> bool {
    let k = ranges.partition_point(|(s, _)| *s <= i);
    k > 0 && i < ranges[k - 1].1
}

/// The notes `body` links to, in order, each once.
pub fn extract(body: &str) -> Vec<Target> {
    let code = code_ranges(body);
    let mut out: Vec<Target> = Vec::new();
    let push = |t: Target, out: &mut Vec<Target>| {
        if !out.contains(&t) {
            out.push(t);
        }
    };
    // (note:<id>) after a link's text.
    let mut from = 0;
    while let Some(k) = body[from..].find("](note:") {
        let at = from + k;
        from = at + 7;
        if in_ranges(&code, at) {
            continue;
        }
        let rest = &body[from..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).unwrap_or(rest.len());
        let id = &rest[..end];
        if super::valid_id(id) && rest[end..].starts_with([')', ' ', '#']) {
            push(Target::Id(id.to_string()), &mut out);
        }
    }
    // [[...]]
    let mut from = 0;
    while let Some(k) = body[from..].find("[[") {
        let at = from + k;
        from = at + 2;
        if in_ranges(&code, at) || (at > 0 && body.as_bytes()[at - 1] == b'\\') {
            continue;
        }
        let Some(close) = body[from..].find("]]") else { break };
        let inner = &body[from..from + close];
        if inner.contains('\n') || inner.contains("[[") || inner.is_empty() || inner.len() > 600 {
            continue;
        }
        from += close + 2;
        let name = inner.split('|').next().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        // An id is what the editor writes; otherwise a title.
        let t = if name.len() == 12 && super::valid_id(name) && name.bytes().any(|b| b.is_ascii_digit()) {
            Target::Id(name.to_string())
        } else {
            Target::Title(name.to_string())
        };
        push(t, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(body: &str) -> Vec<Target> {
        extract(body)
    }

    #[test]
    fn note_links_in_markdown_and_wiki_form() {
        let body = "See [the plan](note:abc123DEF456) and ![pic](note:Zz9Zz9Zz9Zz9 \"x\").\n\
                    Also [[Shopping list]], [[abc123DEF456|again]] and [[ Ideas | label ]].\n";
        assert_eq!(
            ids(body),
            vec![
                Target::Id("abc123DEF456".into()),
                Target::Id("Zz9Zz9Zz9Zz9".into()),
                Target::Title("Shopping list".into()),
                Target::Title("Ideas".into()),
            ]
        );
    }

    #[test]
    fn nothing_inside_code_counts() {
        let body = "Text `[[Not a link]]` and\n\n```\n[x](note:abc123DEF456)\n[[Inside]]\n```\n\n~~~md\n[[Tilde]]\n~~~\n[[Real]]";
        assert_eq!(ids(body), vec![Target::Title("Real".into())]);
        // An escaped bracket is text.
        assert!(ids("\\[[Nope]]").is_empty());
        // A fence never closed takes the rest.
        assert!(ids("```\n[[a]]\n").is_empty());
    }

    #[test]
    fn code_ranges_find_code_in_quotes_lists_and_indented_blocks() {
        let r = |body: &str, what: &str| in_ranges(&code_ranges(body), body.find(what).unwrap());
        assert!(r("> ```\n> <a1>\n> ```\n", "<a1>"), "a fence in a quote");
        assert!(r("- item\n\n  ```\n  <a2>\n  ```\n", "<a2>"), "a fence in a list");
        assert!(r("Text\n\n    <a3> indented\n", "<a3>"), "an indented block");
        assert!(r("1. one\n\n       <a4>\n", "<a4>"), "an indented block in a list");
        assert!(!r("Text\n    <a5> continues the paragraph\n", "<a5>"));
        // A span never crosses a blank line: what is between is no code.
        assert!(!r("`a\n\n<img src=x onerror=alert(1)>\n\n`b", "<img"));
        // In an HTML block backticks are no code span.
        assert!(!r("<div>\n`<img src=x>`\n</div>\n", "<img"));
    }

    #[test]
    fn code_ranges_find_fences_and_spans() {
        let body = "a `b` c\n```\nx\n```\nd ``e`f`` g";
        let r = code_ranges(body);
        assert_eq!(r.len(), 3);
        assert!(in_ranges(&r, body.find('b').unwrap()));
        assert!(!in_ranges(&r, body.find('c').unwrap()));
        assert!(in_ranges(&r, body.find('x').unwrap()));
        assert!(in_ranges(&r, body.find('f').unwrap()));
        assert!(!in_ranges(&r, body.rfind('g').unwrap()));
    }
}
