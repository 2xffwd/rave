//! The Files search query: the mail search syntax where it fits. `tag:`
//! (and `-tag:`), `type:docs|sheets|slides|pdf|images|other` (and `-type:`),
//! `name:`, `in:` (a folder's name or path below My files, or `trash`),
//! `from:` (the sender, for mail attachments), `larger:`/`smaller:` (`500k`,
//! `10M`, `1G` or bytes), `before:`/`after:` (as in mail: `2026-12-01`,
//! `2026-12`, `2026`, `today`, `last-week`, ...), `content:` (words that
//! must be in the file's text), and free text: words that must all be in
//! the name or the text (`name:` for the name only). Unknown operators are
//! free text. The text is the Files search index's (`crate::search::files`);
//! where there is none (mail attachments, chat files) free text is matched
//! against the name only.

use crate::db::tags::MessageTag;
use crate::routes::search::{parse_date_start, split_operator, tokenize_query};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct FileQuery {
    /// Lower-case words the name (or, for My files, the text) must contain.
    pub words: Vec<String>,
    /// `name:`: lower-case words the name must contain.
    pub name_words: Vec<String>,
    /// `content:`: words the file's text must contain.
    pub content_words: Vec<String>,
    pub tags: Vec<String>,
    pub not_tags: Vec<String>,
    pub kinds: Vec<&'static str>,
    pub not_kinds: Vec<&'static str>,
    /// Lower case.
    pub folder: Option<String>,
    /// `in:trash`.
    pub trash: bool,
    /// Lower case.
    pub from: Option<String>,
    pub larger: Option<u64>,
    pub smaller: Option<u64>,
    pub after: Option<i64>,
    pub before: Option<i64>,
}

/// `500k`, `10M`, `1.5G`, `2048` (bytes); KB/MB/GB too, powers of 1024.
pub fn parse_size(value: &str) -> Option<u64> {
    let v = value.trim().to_ascii_lowercase();
    let v = v.strip_suffix('b').filter(|s| !s.is_empty() && !s.ends_with(|c: char| c.is_ascii_digit())).unwrap_or(&v);
    let (num, mult) = match v.chars().last()? {
        'k' => (&v[..v.len() - 1], 1024f64),
        'm' => (&v[..v.len() - 1], 1024f64 * 1024.0),
        'g' => (&v[..v.len() - 1], 1024f64 * 1024.0 * 1024.0),
        _ => (v, 1f64),
    };
    let n: f64 = num.parse().ok()?;
    (n.is_finite() && n >= 0.0).then_some((n * mult) as u64)
}

pub fn parse(input: &str) -> FileQuery {
    let mut q = FileQuery::default();
    for token in tokenize_query(input) {
        let (negated, bare) = match token.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, token.as_str()),
        };
        let Some((op, value)) = split_operator(bare) else {
            q.words.extend(token.to_lowercase().split_whitespace().map(str::to_string));
            continue;
        };
        let lower = value.to_lowercase();
        let handled = match (op.to_lowercase().as_str(), negated) {
            ("tag" | "label", false) => {
                q.tags.push(lower);
                true
            }
            ("tag" | "label", true) => {
                q.not_tags.push(lower);
                true
            }
            ("type", n) => match super::kinds::parse_kind(&lower) {
                Some(k) if n => {
                    q.not_kinds.push(k);
                    true
                }
                Some(k) => {
                    q.kinds.push(k);
                    true
                }
                None => false,
            },
            ("name" | "filename", false) => {
                q.name_words.extend(lower.split_whitespace().map(str::to_string));
                true
            }
            ("content" | "text", false) if !lower.trim().is_empty() => {
                q.content_words.extend(lower.split_whitespace().map(str::to_string));
                true
            }
            ("in" | "folder", false) if lower == "trash" => {
                q.trash = true;
                true
            }
            ("in" | "folder", false) => {
                q.folder = Some(lower.trim_matches('/').to_string());
                true
            }
            ("from", false) => {
                q.from = Some(lower);
                true
            }
            ("larger", false) | ("smaller", true) => parse_size(&value).map(|s| q.larger = Some(s)).is_some(),
            ("smaller", false) | ("larger", true) => parse_size(&value).map(|s| q.smaller = Some(s)).is_some(),
            ("after", n) | ("before", n) => match parse_date_start(&value) {
                Some(epoch) if (op.eq_ignore_ascii_case("after")) != n => {
                    q.after = Some(epoch);
                    true
                }
                Some(epoch) => {
                    q.before = Some(epoch);
                    true
                }
                None => false,
            },
            _ => false,
        };
        if !handled {
            q.words.extend(token.to_lowercase().split_whitespace().map(str::to_string));
        }
    }
    q
}

/// What a candidate (a file, or a mail attachment) shows to the query.
pub struct Candidate<'a> {
    pub name: &'a str,
    pub mime: &'a str,
    pub size: u64,
    /// Seconds: the file's last change, the message's date.
    pub time: i64,
    pub folder: bool,
    /// The folder path it is in, lower case, `/`-separated (empty at the top).
    pub path: &'a str,
    pub tags: &'a [MessageTag],
    /// Sender (name and address), for mail attachments.
    pub from: Option<&'a str>,
}

impl FileQuery {
    /// Whether the candidate matches, the free text in its name: for what
    /// has no text in an index (mail attachments, chat files), where
    /// `content:` matches nothing.
    pub fn matches(&self, c: &Candidate) -> bool {
        self.content_words.is_empty() && self.name_has_words(c.name) && self.matches_filters(c)
    }

    /// Free text or `content:` was given: the text index has a say.
    pub fn has_text(&self) -> bool {
        !self.words.is_empty() || !self.content_words.is_empty()
    }

    /// Every free-text word is in the name (also when there are none).
    pub fn name_has_words(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.words.iter().all(|w| name.contains(w.as_str()))
    }

    /// Everything but the free text and `content:`: the operators, and the
    /// `name:` words.
    pub fn matches_filters(&self, c: &Candidate) -> bool {
        let name = c.name.to_lowercase();
        if !self.name_words.iter().all(|w| name.contains(w.as_str())) {
            return false;
        }
        let tag_hit = |want: &String| c.tags.iter().any(|t| t.name.to_lowercase() == *want || t.id.eq_ignore_ascii_case(want));
        if !self.tags.iter().all(tag_hit) || self.not_tags.iter().any(tag_hit) {
            return false;
        }
        let kind = if c.folder { "folder" } else { super::kinds::kind_of(c.name, c.mime) };
        if (!self.kinds.is_empty() && !self.kinds.contains(&kind)) || self.not_kinds.contains(&kind) {
            return false;
        }
        if let Some(folder) = &self.folder {
            let inside = c.path == folder || c.path.starts_with(&format!("{folder}/")) || c.path.split('/').any(|l| l == folder);
            if !inside {
                return false;
            }
        }
        if let Some(from) = &self.from
            && !c.from.is_some_and(|f| f.to_lowercase().contains(from.as_str()))
        {
            return false;
        }
        let sized = self.larger.is_some() || self.smaller.is_some();
        if sized && c.folder {
            return false;
        }
        if self.larger.is_some_and(|l| c.size <= l) || self.smaller.is_some_and(|s| c.size >= s) {
            return false;
        }
        if self.after.is_some_and(|a| c.time < a) || self.before.is_some_and(|b| c.time >= b) {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand<'a>(name: &'a str, path: &'a str, tags: &'a [MessageTag]) -> Candidate<'a> {
        Candidate { name, mime: "", size: 2048, time: 1_700_000_000, folder: false, path, tags, from: Some("Alice <alice@example.com>") }
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("500k"), Some(512_000));
        assert_eq!(parse_size("10M"), Some(10 * 1024 * 1024));
        assert_eq!(parse_size("10MB"), Some(10 * 1024 * 1024));
        assert_eq!(parse_size("1.5g"), Some(1_610_612_736));
        assert_eq!(parse_size("2048"), Some(2048));
        assert_eq!(parse_size("lots"), None);
        assert_eq!(parse_size("-1"), None);
    }

    #[test]
    fn operators() {
        let q = parse(r#"budget tag:Receipts -tag:old type:sheets -type:pdf in:"Projects/Specs" larger:1k smaller:1M after:2026-01-01 before:2027 name:q4 from:alice unknown:x"#);
        assert_eq!(q.words, ["budget", "unknown:x"]);
        assert_eq!(q.name_words, ["q4"]);
        let c = parse("content:invoice report tag:x");
        assert_eq!((c.words.as_slice(), c.content_words.as_slice()), (&["report".to_string()][..], &["invoice".to_string()][..]));
        assert!(c.has_text() && !parse("tag:x").has_text());
        assert_eq!((q.tags.as_slice(), q.not_tags.as_slice()), (&["receipts".to_string()][..], &["old".to_string()][..]));
        assert_eq!((q.kinds.as_slice(), q.not_kinds.as_slice()), (&["sheets"][..], &["pdf"][..]));
        assert_eq!(q.folder.as_deref(), Some("projects/specs"));
        assert_eq!((q.larger, q.smaller), (Some(1024), Some(1024 * 1024)));
        assert!(q.after.is_some() && q.before.is_some());
        assert_eq!(q.from.as_deref(), Some("alice"));
        assert_eq!(parse("in:trash"), FileQuery { trash: true, ..Default::default() });
    }

    #[test]
    fn matching() {
        let tags = [MessageTag { id: "t1".into(), name: "Receipts".into(), color: String::new(), keyword: String::new() }];
        let c = cand("Budget Q4.xlsx", "projects/specs", &tags);
        for yes in ["budget", "BUDGET q4", "tag:receipts", "type:sheets", "in:projects", "in:specs", "in:projects/specs", "larger:1k", "smaller:1M", "after:2023-01-01", "before:2024", "from:example.com"] {
            assert!(parse(yes).matches(&c), "{yes}");
        }
        for no in ["report", "tag:other", "-tag:receipts", "type:pdf", "-type:sheets", "in:proj", "in:other", "larger:1M", "smaller:1k", "after:2024", "before:2023", "from:bob"] {
            assert!(!parse(no).matches(&c), "{no}");
        }
        // Without a text index, `content:` finds nothing; `name:` is the name.
        assert!(!parse("content:budget").matches(&c));
        assert!(parse("name:budget").matches(&c) && !parse("name:report").matches(&c));
        assert!(parse("report").matches_filters(&c) && !parse("report").name_has_words(c.name));
        let folder = Candidate { folder: true, ..cand("Budget", "", &[]) };
        assert!(parse("budget").matches(&folder));
        assert!(!parse("type:sheets").matches(&folder));
        assert!(!parse("larger:0").matches(&folder));
    }
}
