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

/// Byte ranges of `body` that are code: fenced blocks (``` and ~~~) and
/// inline code spans. Neither links nor HTML count there.
pub fn code_ranges(body: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize, usize)> = None; // (char, length, start)
    let mut pos = 0;
    let mut prose_start = 0;
    for line in body.split_inclusive('\n') {
        let start = pos;
        pos += line.len();
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        let run = |c: u8| trimmed.bytes().take_while(|b| *b == c).count();
        match fence {
            Some((c, n, from)) => {
                let r = run(c);
                if indent < 4 && r >= n && trimmed[r..].trim().is_empty() {
                    out.push((from, pos));
                    fence = None;
                    prose_start = pos;
                }
            }
            None => {
                if indent < 4 {
                    for c in *b"`~" {
                        let r = run(c);
                        if r >= 3 && !(c == b'`' && trimmed[r..].contains('`')) {
                            spans(body, prose_start, start, &mut out);
                            fence = Some((c, r, start));
                            break;
                        }
                    }
                }
            }
        }
    }
    match fence {
        // An unclosed fence runs to the end.
        Some((_, _, from)) => out.push((from, body.len())),
        None => spans(body, prose_start, body.len(), &mut out),
    }
    out.sort_unstable();
    out
}

/// Inline code spans in `body[from..to]`: a run of backticks up to the next
/// run of the same length.
fn spans(body: &str, from: usize, to: usize, out: &mut Vec<(usize, usize)>) {
    let b = body.as_bytes();
    let mut i = from;
    while i < to {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] != b'`' {
            i += 1;
            continue;
        }
        let open = i;
        while i < to && b[i] == b'`' {
            i += 1;
        }
        let n = i - open;
        let mut j = i;
        let mut closed = None;
        while j < to {
            if b[j] == b'`' {
                let s = j;
                while j < to && b[j] == b'`' {
                    j += 1;
                }
                if j - s == n {
                    closed = Some(j);
                    break;
                }
            } else {
                j += 1;
            }
        }
        match closed {
            Some(end) => {
                out.push((open, end));
                i = end;
            }
            None => i = open + n,
        }
    }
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
