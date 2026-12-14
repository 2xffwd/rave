//! A server-side Sieve script as the source of truth for filter rules.
//!
//! The script is split into its top-level commands with their exact text, so writing
//! it back without edits reproduces it byte for byte. Each `if` command that the rule
//! editor can represent becomes a rule; anything else (other extensions, elsif/else,
//! vacation, ...) is a "raw" rule shown and edited as Sieve text. Only rules that are
//! changed are regenerated; untouched ones keep their original text.
//!
//! A "tag" action holds the tag's IMAP keyword here (`addflag "<keyword>"`); the
//! filter routes translate between keywords and Rav's tag ids.
//!
//! Rule names use the Roundcube convention (`# rule:[name]` before the command) and
//! disabled rules its `if false # <test>` form, so scripts stay interchangeable with
//! Roundcube's managesieve plugin.

use crate::db::filters::{FilterAction, FilterCondition, FilterRule};
use crate::imap_utf7;

#[derive(Debug, Clone)]
pub struct Script {
    segments: Vec<Segment>,
    trailing: String,
    /// Line ending of the script ("\r\n" when it has any, as Roundcube writes);
    /// generated text uses it so the file never mixes line endings.
    eol: &'static str,
}

#[derive(Debug, Clone)]
struct Segment {
    /// Whitespace and comments before the command (holds `# rule:[name]`).
    leading: String,
    /// The command itself, exactly as written.
    text: String,
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Require(Vec<String>),
    Rule(RuleData),
    Raw,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RuleData {
    pub enabled: bool,
    pub match_mode: String,
    pub conditions: Vec<FilterCondition>,
    pub actions: Vec<FilterAction>,
    pub stop_processing: bool,
}

impl PartialEq for FilterCondition {
    fn eq(&self, o: &Self) -> bool {
        self.field == o.field && self.op == o.op && self.value == o.value
    }
}

impl PartialEq for FilterAction {
    fn eq(&self, o: &Self) -> bool {
        self.action_type == o.action_type && self.action_value == o.action_value
    }
}

/// A change to one rule from the editor.
pub enum RuleEdit {
    Structured { name: String, data: RuleData },
    Raw { name: String, text: String },
}

impl Script {
    pub fn parse(src: &str) -> Script {
        let (cmds, trailing) = split_commands(src);
        let segments = cmds
            .into_iter()
            .map(|(leading, text)| {
                let kind = classify(&text);
                Segment { leading, text, kind }
            })
            .collect();
        let eol = if src.contains("\r\n") { "\r\n" } else { "\n" };
        Script { segments, trailing, eol }
    }

    /// Convert generated/typed text (LF) to the script's line ending.
    fn eol_text(&self, text: &str) -> String {
        let lf = text.replace("\r\n", "\n");
        if self.eol == "\n" { lf } else { lf.replace('\n', self.eol) }
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for s in &self.segments {
            out.push_str(&s.leading);
            out.push_str(&s.text);
        }
        out.push_str(&self.trailing);
        out
    }

    /// The script's rules for the editor; ids are `s<segment index>`.
    pub fn rules(&self) -> Vec<FilterRule> {
        let mut out = Vec::new();
        for (i, s) in self.segments.iter().enumerate() {
            let (name, raw, data) = match &s.kind {
                Kind::Require(_) => continue,
                Kind::Rule(d) => (rule_name(&s.leading), None, d.clone()),
                Kind::Raw => (
                    rule_name(&s.leading),
                    Some(s.text.clone()),
                    RuleData { enabled: true, match_mode: "all".into(), conditions: vec![], actions: vec![], stop_processing: false },
                ),
            };
            out.push(FilterRule {
                id: format!("s{i}"),
                name: name.unwrap_or_else(|| default_name(&s.text)),
                enabled: data.enabled,
                priority: out.len() as i64,
                conditions: data.conditions,
                match_mode: data.match_mode,
                actions: data.actions,
                stop_processing: data.stop_processing,
                created_at: String::new(),
                updated_at: String::new(),
                raw,
                agent: is_agent(&s.leading),
                version: Some(segment_version(s)),
            });
        }
        out
    }

    fn index(&self, id: &str) -> Result<usize, String> {
        id.strip_prefix('s')
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|&i| i < self.segments.len() && !matches!(self.segments[i].kind, Kind::Require(_)))
            .ok_or_else(|| "Filter rule not found".to_string())
    }

    /// Append a rule; returns its id.
    pub fn add(&mut self, edit: RuleEdit) -> Result<String, String> {
        let eol = self.eol;
        let sep = if self.segments.is_empty() && self.trailing.trim().is_empty() { "" } else { eol };
        self.segments.push(Segment { leading: format!("{sep}{eol}"), text: String::new(), kind: Kind::Raw });
        let i = self.segments.len() - 1;
        if let Err(e) = self.apply_edit(i, edit) {
            self.segments.pop();
            return Err(e);
        }
        // A `require` may have been inserted first; the new rule is still the last one.
        Ok(format!("s{}", self.segments.len() - 1))
    }

    /// Add a rule before every other one, but after the spam rules at the top:
    /// the rule named `keep_first` (the junk senders, which must win) and the
    /// user's own spam tests (`X-Spam-*` headers, `spamtest`, `virustest`), so
    /// spam with a forged sender is still junked. Returns its id.
    pub fn add_first(&mut self, edit: RuleEdit, keep_first: Option<&str>) -> Result<String, String> {
        let after = self
            .segments
            .iter()
            .filter(|s| !matches!(s.kind, Kind::Require(_)))
            .take_while(|s| keep_first.is_some_and(|n| rule_name(&s.leading).as_deref() == Some(n)) || is_spam_test(&s.text))
            .count();
        let id = self.add(edit)?;
        let mut ids: Vec<String> = self.rules().into_iter().map(|r| r.id).collect();
        ids.retain(|x| *x != id);
        ids.insert(after, id);
        self.reorder(&ids)?;
        Ok(self.rules()[after].id.clone())
    }

    pub fn update(&mut self, id: &str, edit: RuleEdit) -> Result<(), String> {
        let i = self.index(id)?;
        // Untouched rules keep their exact text.
        if let (RuleEdit::Structured { name, data }, Kind::Rule(old)) = (&edit, &self.segments[i].kind)
            && old == data
            && rule_name(&self.segments[i].leading).as_deref() == Some(name.as_str())
        {
            return Ok(());
        }
        self.apply_edit(i, edit)
    }

    fn apply_edit(&mut self, i: usize, edit: RuleEdit) -> Result<(), String> {
        let (name, text, kind) = match edit {
            RuleEdit::Structured { name, data } => {
                let text = self.eol_text(&generate_rule(&data)?);
                (name, text, Kind::Rule(data))
            }
            RuleEdit::Raw { name, text } => {
                let text = self.eol_text(text.trim());
                let kind = classify(&text);
                (name, text, kind)
            }
        };
        let eol = self.eol;
        let seg = &mut self.segments[i];
        seg.leading = set_rule_name(&seg.leading, &name, eol);
        seg.text = text;
        seg.kind = kind;
        self.ensure_requires();
        Ok(())
    }

    /// Mark the rule `id` as an AI agent's (a [`AGENT_MARK`] line before its name).
    pub fn mark_agent(&mut self, id: &str) -> Result<(), String> {
        let i = self.index(id)?;
        let eol = self.eol;
        let seg = &mut self.segments[i];
        if is_agent(&seg.leading) {
            return Ok(());
        }
        let mut lines: Vec<String> = seg.leading.split('\n').map(str::to_string).collect();
        let cr = if eol == "\r\n" { "\r" } else { "" };
        match lines.iter().rposition(|l| l.trim().starts_with("# rule:[")) {
            Some(pos) => lines.insert(pos, format!("{AGENT_MARK}{cr}")),
            None => {
                // No name line: the mark goes last, right before the command.
                let last = lines.len() - 1;
                lines.insert(last, format!("{AGENT_MARK}{cr}"));
            }
        }
        seg.leading = lines.join("\n");
        Ok(())
    }

    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        let i = self.index(id)?;
        self.segments.remove(i);
        Ok(())
    }

    /// Put the rules in the given id order (requires stay first).
    pub fn reorder(&mut self, ids: &[String]) -> Result<(), String> {
        let mut order = Vec::new();
        for id in ids {
            let i = self.index(id)?;
            if !order.contains(&i) {
                order.push(i);
            }
        }
        let rule_idx: Vec<usize> = (0..self.segments.len()).filter(|&i| !matches!(self.segments[i].kind, Kind::Require(_))).collect();
        for i in &rule_idx {
            if !order.contains(i) {
                order.push(*i);
            }
        }
        let mut new: Vec<Segment> = self.segments.iter().filter(|s| matches!(s.kind, Kind::Require(_))).cloned().collect();
        for i in order {
            new.push(self.segments[i].clone());
        }
        self.segments = new;
        Ok(())
    }

    /// Add (`blocked`) or remove a sender in the rule `rule_name`, which files mail from
    /// its senders into `folder` and stops. The rule is created when needed and kept
    /// first, so it wins over other rules; it is deleted when its last sender goes.
    /// Returns whether the script changed.
    pub fn set_sender_blocked(&mut self, rule_name: &str, address: &str, folder: &str, blocked: bool) -> Result<bool, String> {
        let address = address.trim().to_lowercase();
        if address.is_empty() || !address.contains('@') {
            return Err("Not an e-mail address".into());
        }
        let existing = self.rules().into_iter().find(|r| r.name == rule_name);
        if existing.as_ref().is_some_and(|r| r.raw.is_some()) {
            return Err(format!("The rule \"{rule_name}\" is no longer a plain sender list; edit it in the filter settings"));
        }
        let is_addr = |c: &FilterCondition| c.field == "from" && c.op == "equals" && c.value.eq_ignore_ascii_case(&address);

        let mut changed = true;
        let id = match (existing, blocked) {
            (None, false) => return Ok(false),
            (Some(r), false) => {
                if !r.conditions.iter().any(is_addr) {
                    return Ok(false);
                }
                let conditions: Vec<FilterCondition> = r.conditions.into_iter().filter(|c| !is_addr(c)).collect();
                if conditions.is_empty() {
                    self.delete(&r.id)?;
                } else {
                    let data = RuleData { enabled: r.enabled, match_mode: "any".into(), conditions, actions: r.actions, stop_processing: r.stop_processing };
                    self.update(&r.id, RuleEdit::Structured { name: r.name, data })?;
                }
                return Ok(true);
            }
            (Some(r), true) => {
                if r.conditions.iter().any(is_addr) {
                    changed = false;
                    r.id
                } else {
                    let mut conditions = r.conditions;
                    conditions.push(FilterCondition { field: "from".into(), op: "equals".into(), value: address.clone() });
                    let data = RuleData { enabled: r.enabled, match_mode: "any".into(), conditions, actions: r.actions, stop_processing: r.stop_processing };
                    self.update(&r.id, RuleEdit::Structured { name: r.name, data })?;
                    // update() may have inserted a require first; find the rule again.
                    self.rules().into_iter().find(|x| x.name == rule_name).map(|x| x.id).ok_or("rule vanished")?
                }
            }
            (None, true) => self.add(RuleEdit::Structured {
                name: rule_name.to_string(),
                data: RuleData {
                    enabled: true,
                    match_mode: "any".into(),
                    conditions: vec![FilterCondition { field: "from".into(), op: "equals".into(), value: address.clone() }],
                    actions: vec![FilterAction { action_type: "move".into(), action_value: Some(folder.to_string()) }],
                    stop_processing: true,
                },
            })?,
        };

        // Keep the rule first.
        let mut ids: Vec<String> = self.rules().into_iter().map(|r| r.id).collect();
        if ids.first() != Some(&id) {
            ids.retain(|x| *x != id);
            ids.insert(0, id);
            self.reorder(&ids)?;
            changed = true;
        }
        Ok(changed)
    }

    /// Make sure the `require` covers what the structured rules use.
    fn ensure_requires(&mut self) {
        let mut needed: Vec<&str> = Vec::new();
        for s in &self.segments {
            if let Kind::Rule(d) = &s.kind {
                for a in &d.actions {
                    let ext = match a.action_type.as_str() {
                        "move" => "fileinto",
                        "mark_read" | "mark_starred" | "tag" => "imap4flags",
                        _ => continue,
                    };
                    if !needed.contains(&ext) {
                        needed.push(ext);
                    }
                }
            }
        }
        let existing: Vec<String> = self
            .segments
            .iter()
            .filter_map(|s| if let Kind::Require(r) = &s.kind { Some(r.clone()) } else { None })
            .flatten()
            .collect();
        let missing: Vec<&str> = needed.into_iter().filter(|n| !existing.iter().any(|e| e == n)).collect();
        if missing.is_empty() {
            return;
        }
        let mut all = existing.clone();
        all.extend(missing.iter().map(|s| s.to_string()));
        let text = format!("require [{}];", all.iter().map(|e| format!("\"{e}\"")).collect::<Vec<_>>().join(", "));
        if let Some(seg) = self.segments.iter_mut().find(|s| matches!(s.kind, Kind::Require(_))) {
            seg.text = text;
            seg.kind = Kind::Require(all);
        } else {
            let eol = self.eol;
            if let Some(first) = self.segments.first_mut()
                && !first.leading.starts_with(['\n', '\r'])
            {
                first.leading = format!("{eol}{}", first.leading);
            }
            self.segments.insert(0, Segment { leading: String::new(), text, kind: Kind::Require(all) });
        }
    }
}

// ---------------------------------------------------------------------------
// Rule names (Roundcube convention)
// ---------------------------------------------------------------------------

/// The comment that marks a rule an AI agent made (MCP `filters.write`); agents
/// may change or delete only rules with it. Other Sieve editors may drop it, which
/// makes the rule the user's own: a mark can be lost, never gained.
pub const AGENT_MARK: &str = "# rave:agent";

/// A rule's version (see `FilterRule::version`): a hash of its name, marks
/// and text as they are in the script.
fn segment_version(s: &Segment) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.leading.trim().hash(&mut h);
    s.text.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// A rule that sorts out spam by the server's verdict (`X-Spam-Flag`,
/// `X-Spam-Status`, `X-Spam-Level`, `spamtest`, `virustest`).
fn is_spam_test(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    let test = t.split('{').next().unwrap_or("");
    test.contains("x-spam") || test.contains("spamtest") || test.contains("virustest")
}

fn is_agent(leading: &str) -> bool {
    leading.lines().any(|l| l.trim() == AGENT_MARK)
}

fn rule_name(leading: &str) -> Option<String> {
    leading.lines().rev().find_map(|l| {
        let l = l.trim();
        l.strip_prefix("# rule:[").and_then(|r| r.strip_suffix(']')).map(|n| n.to_string())
    })
}

fn set_rule_name(leading: &str, name: &str, eol: &str) -> String {
    let line = format!("# rule:[{}]", name.replace(['\n', '\r', ']'], " "));
    if rule_name(leading).is_some() {
        let mut lines: Vec<String> = leading.split('\n').map(str::to_string).collect();
        if let Some(pos) = lines.iter().rposition(|l| l.trim().starts_with("# rule:[")) {
            // Keep the line's own ending (a CR before the split LF).
            let cr = if lines[pos].ends_with('\r') { "\r" } else { "" };
            lines[pos] = format!("{line}{cr}");
        }
        lines.join("\n")
    } else {
        // Keep the separation before the command, then name it.
        let trimmed = leading.trim_end_matches([' ', '\t']);
        let base = if trimmed.is_empty() || trimmed.ends_with('\n') { trimmed.to_string() } else { format!("{trimmed}{eol}") };
        format!("{base}{line}{eol}")
    }
}

fn default_name(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    let short: String = first.chars().take(40).collect();
    if short.is_empty() { "Sieve".to_string() } else { short }
}

// ---------------------------------------------------------------------------
// Splitting into top-level commands
// ---------------------------------------------------------------------------

/// Skip one string, comment or `text:` block starting at `i`; returns the index after
/// it, or None when nothing to skip starts there.
fn skip_lexeme(b: &[u8], i: usize) -> Option<usize> {
    match b[i] {
        b'"' => {
            let mut j = i + 1;
            while j < b.len() {
                match b[j] {
                    b'\\' => j += 2,
                    b'"' => return Some(j + 1),
                    _ => j += 1,
                }
            }
            Some(b.len())
        }
        b'#' => Some(b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |p| i + p + 1)),
        b'/' if b.get(i + 1) == Some(&b'*') => {
            Some(find(b, i + 2, b"*/").map_or(b.len(), |p| p + 2))
        }
        b't' | b'T' if starts_with_ci(&b[i..], b"text:") && (i == 0 || !is_ident(b[i - 1])) => {
            // Multi-line string: up to a line holding only ".".
            let mut j = b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |p| i + p + 1);
            while j < b.len() {
                let end = b[j..].iter().position(|&c| c == b'\n').map_or(b.len(), |p| j + p);
                let line = &b[j..end];
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                if line == b"." {
                    return Some((end + 1).min(b.len()));
                }
                j = end + 1;
            }
            Some(b.len())
        }
        _ => None,
    }
}

fn find(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    (from..b.len().saturating_sub(pat.len() - 1)).find(|&k| &b[k..k + pat.len()] == pat)
}

fn starts_with_ci(b: &[u8], pat: &[u8]) -> bool {
    b.len() >= pat.len() && b[..pat.len()].eq_ignore_ascii_case(pat)
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Index of the next significant byte at or after `i` (skipping whitespace/comments).
fn skip_space(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
        } else if (b[i] == b'#' || (b[i] == b'/' && b.get(i + 1) == Some(&b'*'))) && let Some(j) = skip_lexeme(b, i) {
            i = j;
        } else {
            break;
        }
    }
    i
}

/// `(leading, command)` pairs and the trailing text.
fn split_commands(src: &str) -> (Vec<(String, String)>, String) {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let start = skip_space(b, pos);
        if start >= b.len() {
            return (out, src[pos..].to_string());
        }
        let mut i = start;
        let mut depth: i32 = 0;
        let end = loop {
            if i >= b.len() {
                break b.len();
            }
            if let Some(j) = skip_lexeme(b, i) {
                i = j;
                continue;
            }
            match b[i] {
                b'{' | b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b'}' => {
                    depth -= 1;
                    if depth <= 0 {
                        let next = skip_space(b, i + 1);
                        let word: Vec<u8> = b[next..].iter().take_while(|&&c| is_ident(c)).copied().collect();
                        if !(word.eq_ignore_ascii_case(b"elsif") || word.eq_ignore_ascii_case(b"else")) {
                            break i + 1;
                        }
                    }
                }
                b';' if depth <= 0 => break i + 1,
                _ => {}
            }
            i += 1;
        };
        out.push((src[pos..start].to_string(), src[start..end].to_string()));
        pos = end;
    }
}

// ---------------------------------------------------------------------------
// Recognising rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Tag(String),
    Str(String),
    Num(u64),
    Open(char),
    Close(char),
    Comma,
    Semi,
}

fn tokenize(src: &str) -> Option<Vec<Tok>> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'#' || (c == b'/' && b.get(i + 1) == Some(&b'*')) {
            i = skip_lexeme(b, i)?;
        } else if c == b'"' {
            let end = skip_lexeme(b, i)?;
            let inner = &src[i + 1..end.saturating_sub(1).max(i + 1)];
            let mut s = String::new();
            let mut chars = inner.chars();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(n) = chars.next() {
                        s.push(n);
                    }
                } else {
                    s.push(ch);
                }
            }
            out.push(Tok::Str(s));
            i = end;
        } else if starts_with_ci(&b[i..], b"text:") {
            return None; // multi-line strings: leave the rule raw
        } else if c == b':' {
            let j = i + 1 + b[i + 1..].iter().take_while(|&&c| is_ident(c)).count();
            out.push(Tok::Tag(src[i..j].to_ascii_lowercase()));
            i = j;
        } else if c.is_ascii_digit() {
            let j = i + b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            let mut n: u64 = src[i..j].parse().ok()?;
            let mut k = j;
            match b.get(j).map(|c| c.to_ascii_uppercase()) {
                Some(b'K') => { n *= 1024; k += 1; }
                Some(b'M') => { n *= 1024 * 1024; k += 1; }
                Some(b'G') => { n *= 1024 * 1024 * 1024; k += 1; }
                _ => {}
            }
            out.push(Tok::Num(n));
            i = k;
        } else if is_ident(c) {
            let j = i + b[i..].iter().take_while(|&&c| is_ident(c) || c == b'.').count();
            out.push(Tok::Ident(src[i..j].to_ascii_lowercase()));
            i = j;
        } else {
            out.push(match c {
                b'(' | b'[' | b'{' => Tok::Open(c as char),
                b')' | b']' | b'}' => Tok::Close(c as char),
                b',' => Tok::Comma,
                b';' => Tok::Semi,
                _ => return None,
            });
            i += 1;
        }
    }
    Some(out)
}

#[derive(Debug)]
enum Arg {
    Tag(String),
    Strs(Vec<String>),
    Num(u64),
}

#[derive(Debug)]
enum Test {
    AnyOf(Vec<Test>),
    AllOf(Vec<Test>),
    Not(Box<Test>),
    Simple(String, Vec<Arg>),
}

struct P {
    t: Vec<Tok>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.t.get(self.i).cloned();
        self.i += 1;
        t
    }
    fn eat(&mut self, t: &Tok) -> Option<()> {
        (self.next()? == *t).then_some(())
    }

    fn test(&mut self) -> Option<Test> {
        let Tok::Ident(name) = self.next()? else { return None };
        match name.as_str() {
            "anyof" | "allof" => {
                self.eat(&Tok::Open('('))?;
                let mut list = vec![self.test()?];
                while self.peek() == Some(&Tok::Comma) {
                    self.next();
                    list.push(self.test()?);
                }
                self.eat(&Tok::Close(')'))?;
                Some(if name == "anyof" { Test::AnyOf(list) } else { Test::AllOf(list) })
            }
            "not" => Some(Test::Not(Box::new(self.test()?))),
            _ => Some(Test::Simple(name, self.args()?)),
        }
    }

    fn args(&mut self) -> Option<Vec<Arg>> {
        let mut args = Vec::new();
        loop {
            match self.peek() {
                Some(Tok::Tag(_)) => {
                    let Some(Tok::Tag(t)) = self.next() else { unreachable!() };
                    args.push(Arg::Tag(t));
                }
                Some(Tok::Str(_)) => {
                    let Some(Tok::Str(s)) = self.next() else { unreachable!() };
                    args.push(Arg::Strs(vec![s]));
                }
                Some(Tok::Num(_)) => {
                    let Some(Tok::Num(n)) = self.next() else { unreachable!() };
                    args.push(Arg::Num(n));
                }
                Some(Tok::Open('[')) => {
                    self.next();
                    let mut list = Vec::new();
                    loop {
                        match self.next()? {
                            Tok::Str(s) => list.push(s),
                            _ => return None,
                        }
                        match self.next()? {
                            Tok::Comma => continue,
                            Tok::Close(']') => break,
                            _ => return None,
                        }
                    }
                    args.push(Arg::Strs(list));
                }
                _ => return Some(args),
            }
        }
    }
}

/// Recognise an editable rule in one command; None leaves it raw.
fn classify(text: &str) -> Kind {
    let trimmed = text.trim_start();
    if trimmed.to_ascii_lowercase().starts_with("require") {
        let list = tokenize(text)
            .map(|t| t.into_iter().filter_map(|t| if let Tok::Str(s) = t { Some(s) } else { None }).collect())
            .unwrap_or_default();
        return Kind::Require(list);
    }
    match parse_rule(text) {
        Some(d) => Kind::Rule(d),
        None => Kind::Raw,
    }
}

fn parse_rule(text: &str) -> Option<RuleData> {
    // Roundcube's disabled form: `if false # <test>` with the block on the next lines.
    let (enabled, test_src, body_src) = {
        let first_end = text.find('\n').unwrap_or(text.len());
        let first = &text[..first_end];
        let lower = first.trim_start().to_ascii_lowercase();
        if lower.starts_with("if false") && let Some(hash) = first.find('#') {
            (false, first[hash + 1..].to_string(), text[first_end..].to_string())
        } else {
            (true, String::new(), String::new())
        }
    };

    let (test, body) = if enabled {
        let toks = tokenize(text)?;
        let mut p = P { t: toks, i: 0 };
        if p.next()? != Tok::Ident("if".into()) {
            return None;
        }
        let test = p.test()?;
        let body: Vec<Tok> = p.t[p.i..].to_vec();
        (test, body)
    } else {
        let mut p = P { t: tokenize(&test_src)?, i: 0 };
        let test = p.test()?;
        if p.i != p.t.len() {
            return None;
        }
        (test, tokenize(&body_src)?)
    };

    // Block: { command; ... }
    if body.first() != Some(&Tok::Open('{')) || body.last() != Some(&Tok::Close('}')) {
        return None;
    }
    let inner = &body[1..body.len() - 1];
    let (actions, stop) = parse_actions(inner)?;

    let (match_mode, conditions) = match test {
        Test::AnyOf(list) => {
            let mut conds = Vec::new();
            for t in &list {
                conds.extend(test_conditions(t, true)?);
            }
            ("any", conds)
        }
        Test::AllOf(list) => {
            let mut conds = Vec::new();
            for t in &list {
                let c = test_conditions(t, false)?;
                if c.len() != 1 {
                    return None;
                }
                conds.extend(c);
            }
            ("all", conds)
        }
        // `if true`: every message (a rule without conditions).
        Test::Simple(name, args) if name == "true" && args.is_empty() => ("all", Vec::new()),
        t => {
            let conds = test_conditions(&t, true)?;
            (if conds.len() > 1 { "any" } else { "all" }, conds)
        }
    };
    if actions.is_empty() {
        return None;
    }
    Some(RuleData { enabled, match_mode: match_mode.into(), conditions, actions, stop_processing: stop })
}

fn parse_actions(toks: &[Tok]) -> Option<(Vec<FilterAction>, bool)> {
    let mut actions = Vec::new();
    let mut stop = false;
    let mut p = P { t: toks.to_vec(), i: 0 };
    while p.peek().is_some() {
        if stop {
            return None; // anything after stop: leave raw
        }
        let Tok::Ident(cmd) = p.next()? else { return None };
        let args = p.args()?;
        p.eat(&Tok::Semi)?;
        let one_str = |args: &[Arg]| -> Option<String> {
            match args {
                [Arg::Strs(v)] if v.len() == 1 => Some(v[0].clone()),
                _ => None,
            }
        };
        match cmd.as_str() {
            "fileinto" => {
                let folder = one_str(&args)?;
                // INBOX is case-insensitive in IMAP; the folder list calls it "INBOX".
                let folder = if folder.eq_ignore_ascii_case("inbox") { "INBOX".to_string() } else { imap_utf7::encode(&folder) };
                actions.push(FilterAction { action_type: "move".into(), action_value: Some(folder) });
            }
            "addflag" | "setflag" => {
                // `addflag "a b"` and `addflag ["a", "b"]` are the same; a variable
                // name as first argument (two arguments) leaves the rule raw.
                let [Arg::Strs(flags)] = args.as_slice() else { return None };
                for f in flags.iter().flat_map(|f| f.split_whitespace()) {
                    let action = match f.to_ascii_lowercase().as_str() {
                        "\\seen" => FilterAction { action_type: "mark_read".into(), action_value: None },
                        "\\flagged" => FilterAction { action_type: "mark_starred".into(), action_value: None },
                        _ if crate::tag_keywords::is_tag_keyword(f) => {
                            FilterAction { action_type: "tag".into(), action_value: Some(f.to_string()) }
                        }
                        _ => return None,
                    };
                    if !actions.contains(&action) {
                        actions.push(action);
                    }
                }
            }
            "discard" if args.is_empty() => actions.push(FilterAction { action_type: "delete".into(), action_value: None }),
            "redirect" => actions.push(FilterAction { action_type: "forward".into(), action_value: Some(one_str(&args)?) }),
            "stop" if args.is_empty() => stop = true,
            _ => return None,
        }
    }
    Some((actions, stop))
}

fn field_of(header: &str) -> Option<&'static str> {
    match header.to_ascii_lowercase().as_str() {
        "subject" => Some("subject"),
        "from" => Some("from"),
        "to" => Some("to"),
        "cc" => Some("cc"),
        _ => None,
    }
}

/// `:matches` patterns the editor can show: `*x*`, `x*`, `*x` without other wildcards.
fn glob_op(pattern: &str) -> Option<(&'static str, String)> {
    let starts = pattern.starts_with('*');
    let ends = pattern.ends_with('*') && pattern.len() > 1;
    let core = pattern.trim_start_matches('*').trim_end_matches('*');
    if core.is_empty() || core.contains(['*', '?']) {
        return None;
    }
    let op = match (starts, ends) {
        (true, true) => "contains",
        (false, true) => "starts_with",
        (true, false) => "ends_with",
        (false, false) => "equals",
    };
    Some((op, core.to_string()))
}

/// Conditions for one test. `allow_list`: several keys become several (ORed) conditions.
fn test_conditions(t: &Test, allow_list: bool) -> Option<Vec<FilterCondition>> {
    let (negated, t) = match t {
        Test::Not(inner) => (true, inner.as_ref()),
        other => (false, other),
    };
    let Test::Simple(name, args) = t else { return None };
    let tags: Vec<&str> = args.iter().filter_map(|a| if let Arg::Tag(t) = a { Some(t.as_str()) } else { None }).collect();
    let strs: Vec<&Vec<String>> = args.iter().filter_map(|a| if let Arg::Strs(s) = a { Some(s) } else { None }).collect();
    let nums: Vec<u64> = args.iter().filter_map(|a| if let Arg::Num(n) = a { Some(*n) } else { None }).collect();
    let cond = |field: &str, op: &str, value: String| FilterCondition { field: field.into(), op: op.into(), value };

    match name.as_str() {
        "header" | "address" => {
            let [headers, keys] = strs.as_slice() else { return None };
            let [header] = headers.as_slice() else { return None };
            let field = field_of(header)?;
            let mut part = "all";
            let mut mtype = ":is";
            for tag in &tags {
                match *tag {
                    ":all" | ":domain" if name == "address" => part = if *tag == ":domain" { "domain" } else { "all" },
                    ":contains" | ":is" | ":matches" => mtype = tag,
                    _ => return None,
                }
            }
            if keys.len() > 1 && (!allow_list || negated) {
                return None;
            }
            let mut out = Vec::new();
            for key in keys.iter() {
                let (op, value) = match (part, mtype) {
                    ("domain", ":contains") => ("domain_contains", key.clone()),
                    ("domain", ":is") => ("domain_equals", key.clone()),
                    ("domain", _) => return None,
                    (_, ":contains") => ("contains", key.clone()),
                    (_, ":is") => ("equals", key.clone()),
                    (_, _) => glob_op(key)?,
                };
                let op = match (negated, op) {
                    (false, op) => op,
                    (true, "contains") => "not_contains",
                    (true, "equals") => "not_equals",
                    _ => return None,
                };
                out.push(cond(field, op, value));
            }
            Some(out)
        }
        "exists" if !negated => {
            let [headers] = strs.as_slice() else { return None };
            (headers.len() == 1 && headers[0].eq_ignore_ascii_case("in-reply-to")).then(|| vec![cond("is_reply", "contains", String::new())])
        }
        "size" if !negated => {
            let [n] = nums.as_slice() else { return None };
            let op = match tags.as_slice() {
                [":over"] => "greater_than",
                [":under"] => "less_than",
                _ => return None,
            };
            Some(vec![cond("size", op, n.to_string())])
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Generating rules
// ---------------------------------------------------------------------------

fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn glob(s: &str) -> String {
    s.replace('\\', "\\\\").replace('*', "\\*").replace('?', "\\?")
}

fn condition_sieve(c: &FilterCondition) -> Result<String, String> {
    let v = &c.value;
    let test = match c.field.as_str() {
        "is_reply" => return Ok("exists \"In-Reply-To\"".into()),
        "has_attachment" => return Ok("header :contains \"Content-Type\" \"multipart/mixed\"".into()),
        "size" => {
            let n: u64 = v.trim().parse().map_err(|_| format!("Size must be a number of bytes: {v}"))?;
            return match c.op.as_str() {
                "greater_than" => Ok(format!("size :over {n}")),
                "less_than" => Ok(format!("size :under {n}")),
                op => Err(format!("Unsupported size comparison: {op}")),
            };
        }
        "subject" | "from" | "to" | "cc" => {
            let field = c.field.as_str();
            // "Contains" on From looks at the whole header, the name as well as
            // the address, as Rave's own filters and a search by name do.
            let whole = field == "subject" || (field == "from" && matches!(c.op.as_str(), "contains" | "not_contains"));
            let kind = if whole { "header" } else { "address" };
            match c.op.as_str() {
                "contains" => format!("{kind} :contains {} {}", q(field), q(v)),
                "not_contains" => format!("not {kind} :contains {} {}", q(field), q(v)),
                "equals" => format!("{kind} :is {} {}", q(field), q(v)),
                "not_equals" => format!("not {kind} :is {} {}", q(field), q(v)),
                "starts_with" => format!("{kind} :matches {} {}", q(field), q(&format!("{}*", glob(v)))),
                "ends_with" => format!("{kind} :matches {} {}", q(field), q(&format!("*{}", glob(v)))),
                "domain_contains" if kind == "address" => format!("address :domain :contains {} {}", q(field), q(v)),
                "domain_equals" if kind == "address" => format!("address :domain :is {} {}", q(field), q(v)),
                op => return Err(format!("\"{op}\" on {field} cannot be written as Sieve")),
            }
        }
        f => return Err(format!("Conditions on \"{f}\" cannot be written as Sieve (server-side filters only see headers)")),
    };
    Ok(test)
}

fn generate_rule(d: &RuleData) -> Result<String, String> {
    if d.actions.is_empty() {
        return Err("A rule needs at least one action".into());
    }
    let conds = d.conditions.iter().map(condition_sieve).collect::<Result<Vec<_>, _>>()?;
    let joiner = if d.match_mode == "any" { "anyof" } else { "allof" };

    // Flags first: imap4flags applies the current flags when a message is filed,
    // so an `addflag` after `fileinto` would miss the filed copy.
    let is_flag = |a: &&FilterAction| matches!(a.action_type.as_str(), "mark_read" | "mark_starred" | "tag");
    let ordered = d.actions.iter().filter(is_flag).chain(d.actions.iter().filter(|a| !is_flag(a)));

    let mut body = String::new();
    for a in ordered {
        let line = match a.action_type.as_str() {
            "move" => {
                let folder = a.action_value.as_deref().filter(|f| !f.is_empty()).ok_or("Move needs a folder")?;
                format!("fileinto {};", q(&imap_utf7::decode(folder)))
            }
            "mark_read" => "addflag \"\\\\Seen\";".into(),
            "mark_starred" => "addflag \"\\\\Flagged\";".into(),
            "tag" => {
                let kw = a.action_value.as_deref().filter(|k| crate::tag_keywords::is_tag_keyword(k)).ok_or("Tag needs a tag")?;
                format!("addflag {};", q(kw))
            }
            "delete" => "discard;".into(),
            "forward" => {
                let to = a.action_value.as_deref().filter(|f| !f.is_empty()).ok_or("Forward needs an address")?;
                format!("redirect {};", q(to))
            }
            t => return Err(format!("The \"{t}\" action cannot be written as Sieve")),
        };
        body.push_str("    ");
        body.push_str(&line);
        body.push('\n');
    }
    if d.stop_processing {
        body.push_str("    stop;\n");
    }

    let test = if conds.is_empty() {
        "true".to_string()
    } else if conds.len() == 1 && d.enabled {
        conds[0].clone()
    } else if d.enabled {
        format!("{joiner} (\n    {}\n)", conds.join(",\n    "))
    } else if conds.len() == 1 {
        conds[0].clone()
    } else {
        format!("{joiner} ({})", conds.join(", "))
    };

    Ok(if d.enabled {
        format!("if {test}\n{{\n{body}}}")
    } else {
        format!("if false # {test}\n{{\n{body}}}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUNDCUBE: &str = r#"require ["fileinto"];

# rule:[Flytta till Receipts]
if anyof (
    header :contains "subject" "Scanned document",
    header :contains "subject" "Receipts"
) {
    fileinto "Receipts";
    stop;
}

# rule:[Flytta till Receipts Bank]
if allof (
    header :contains "subject" "Your invoice",
    address :is "from" "no-reply@bank.example"
) {
  fileinto "Receipts";
   stop;
}

# rule:[Flytta till Köp]
if anyof (
    address :domain :contains "from" "shop.example",
    header :matches "subject" "*amazon*"
) {
    fileinto "Köp";
    stop;
}

# rule:[Semester]
if header :contains "subject" "x" {
    vacation :days 1 "Borta";
}
"#;

    #[test]
    fn untouched_script_round_trips_exactly() {
        let s = Script::parse(ROUNDCUBE);
        assert_eq!(s.to_text(), ROUNDCUBE);
    }

    #[test]
    fn recognises_rules_names_and_raw_blocks() {
        let rules = Script::parse(ROUNDCUBE).rules();
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0].name, "Flytta till Receipts");
        assert_eq!(rules[0].match_mode, "any");
        assert_eq!(rules[0].conditions.len(), 2);
        assert!(rules[0].stop_processing);
        assert_eq!(rules[1].match_mode, "all");
        assert_eq!(rules[1].conditions[1].op, "equals");
        assert_eq!(rules[2].conditions[0].op, "domain_contains");
        assert_eq!(rules[2].conditions[1].op, "contains");
        assert_eq!(rules[2].conditions[1].value, "amazon");
        assert_eq!(rules[2].actions[0].action_value.as_deref(), Some("K&APY-p"));
        assert!(rules[3].raw.is_some(), "vacation stays raw");
        assert_eq!(rules[3].name, "Semester");
    }

    #[test]
    fn editing_one_rule_leaves_the_others_byte_identical() {
        let mut s = Script::parse(ROUNDCUBE);
        let rules = s.rules();
        let mut data = RuleData {
            enabled: rules[0].enabled,
            match_mode: rules[0].match_mode.clone(),
            conditions: rules[0].conditions.clone(),
            actions: rules[0].actions.clone(),
            stop_processing: rules[0].stop_processing,
        };
        // Same content: nothing changes.
        s.update(&rules[0].id, RuleEdit::Structured { name: rules[0].name.clone(), data: data.clone() }).unwrap();
        assert_eq!(s.to_text(), ROUNDCUBE);

        data.conditions.push(FilterCondition { field: "subject".into(), op: "contains".into(), value: "Kvitto".into() });
        s.update(&rules[0].id, RuleEdit::Structured { name: "Receipts".into(), data }).unwrap();
        let out = s.to_text();
        assert!(out.contains("# rule:[Receipts]\nif anyof (\n    header :contains \"subject\" \"Scanned document\",\n    header :contains \"subject\" \"Receipts\",\n    header :contains \"subject\" \"Kvitto\"\n)\n{\n    fileinto \"Receipts\";\n    stop;\n}"));
        // The other rules are untouched, including their odd indentation.
        assert!(out.contains("  fileinto \"Receipts\";\n   stop;"));
        assert!(out.contains("fileinto \"Köp\";"));
        // And the result parses back to the same rule.
        let again = Script::parse(&out).rules();
        assert_eq!(again[0].conditions.len(), 3);
        assert_eq!(again[0].name, "Receipts");
    }

    #[test]
    fn from_contains_is_a_header_test_so_the_name_counts_too() {
        let mut s = Script::parse("");
        let cond = |op: &str, value: &str| FilterCondition { field: "from".into(), op: op.into(), value: value.into() };
        let id = s
            .add(RuleEdit::Structured {
                name: "Alice".into(),
                data: RuleData {
                    enabled: true,
                    match_mode: "all".into(),
                    conditions: vec![cond("contains", "Alice Smith"), cond("not_contains", "Bob"), cond("equals", "alice@example.com")],
                    actions: vec![FilterAction { action_type: "move".into(), action_value: Some("Friends".into()) }],
                    stop_processing: false,
                },
            })
            .unwrap();
        let out = s.to_text();
        assert!(out.contains("header :contains \"from\" \"Alice Smith\""), "{out}");
        assert!(out.contains("not header :contains \"from\" \"Bob\""), "{out}");
        assert!(out.contains("address :is \"from\" \"alice@example.com\""), "{out}");
        let rules = Script::parse(&out).rules();
        assert_eq!(rules[0].id, id);
        assert_eq!(rules[0].conditions, vec![cond("contains", "Alice Smith"), cond("not_contains", "Bob"), cond("equals", "alice@example.com")]);
    }

    #[test]
    fn disabled_rules_use_the_roundcube_form() {
        let mut s = Script::parse("require [\"fileinto\"];\n");
        let id = s
            .add(RuleEdit::Structured {
                name: "Av".into(),
                data: RuleData {
                    enabled: false,
                    match_mode: "any".into(),
                    conditions: vec![
                        FilterCondition { field: "from".into(), op: "contains".into(), value: "a@b".into() },
                        FilterCondition { field: "from".into(), op: "domain_contains".into(), value: "c.se".into() },
                    ],
                    actions: vec![FilterAction { action_type: "move".into(), action_value: Some("K&APY-p".into()) }],
                    stop_processing: true,
                },
            })
            .unwrap();
        let out = s.to_text();
        assert!(out.contains("# rule:[Av]\nif false # anyof (header :contains \"from\" \"a@b\", address :domain :contains \"from\" \"c.se\")\n{\n    fileinto \"Köp\";\n    stop;\n}"), "{out}");
        let rules = Script::parse(&out).rules();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, id);
        assert!(!rules[0].enabled);
        assert_eq!(rules[0].conditions.len(), 2);
    }

    #[test]
    fn adds_missing_requires_and_handles_empty_scripts() {
        let mut s = Script::parse("");
        s.add(RuleEdit::Structured {
            name: "Läst".into(),
            data: RuleData {
                enabled: true,
                match_mode: "all".into(),
                conditions: vec![FilterCondition { field: "subject".into(), op: "starts_with".into(), value: "[spam*".into() }],
                actions: vec![
                    FilterAction { action_type: "mark_read".into(), action_value: None },
                    FilterAction { action_type: "move".into(), action_value: Some("Spam".into()) },
                ],
                stop_processing: false,
            },
        })
        .unwrap();
        let out = s.to_text();
        assert!(out.starts_with("require [\"imap4flags\", \"fileinto\"];") || out.starts_with("require [\"fileinto\", \"imap4flags\"];"), "{out}");
        assert!(out.contains(r#"header :matches "subject" "[spam\\**""#), "{out}");
        let rules = Script::parse(&out).rules();
        assert_eq!(rules.len(), 1);
    }

    #[test]
    fn reorder_and_delete() {
        let mut s = Script::parse(ROUNDCUBE);
        let ids: Vec<String> = s.rules().iter().map(|r| r.id.clone()).collect();
        s.reorder(&[ids[2].clone(), ids[0].clone(), ids[1].clone(), ids[3].clone()]).unwrap();
        let names: Vec<String> = s.rules().iter().map(|r| r.name.clone()).collect();
        assert_eq!(names, ["Flytta till Köp", "Flytta till Receipts", "Flytta till Receipts Bank", "Semester"]);
        assert!(s.to_text().starts_with("require [\"fileinto\"];"));
        let first = s.rules()[0].id.clone();
        s.delete(&first).unwrap();
        assert_eq!(s.rules().len(), 3);
        assert!(!s.to_text().contains("shop.example"));
    }

    #[test]
    fn unsupported_conditions_are_rejected_not_dropped() {
        let mut s = Script::parse("");
        let err = s
            .add(RuleEdit::Structured {
                name: "Body".into(),
                data: RuleData {
                    enabled: true,
                    match_mode: "all".into(),
                    conditions: vec![FilterCondition { field: "body".into(), op: "contains".into(), value: "x".into() }],
                    actions: vec![FilterAction { action_type: "delete".into(), action_value: None }],
                    stop_processing: false,
                },
            })
            .unwrap_err();
        assert!(err.contains("body"));
    }

    #[test]
    fn if_true_is_a_rule_for_every_message() {
        let src = "require [\"fileinto\"];\n\n# rule:[Flytta till Inbox]\nif true {\n    fileinto \"Inbox\";\n}\n";
        let mut s = Script::parse(src);
        let r = &s.rules()[0];
        assert!(r.raw.is_none());
        assert!(r.conditions.is_empty());
        assert_eq!(r.actions[0].action_value.as_deref(), Some("INBOX"), "matches the IMAP folder list");
        let data = RuleData { enabled: true, match_mode: "all".into(), conditions: vec![], actions: r.actions.clone(), stop_processing: true };
        s.update(&r.id.clone(), RuleEdit::Structured { name: r.name.clone(), data }).unwrap();
        assert!(s.to_text().contains("if true\n{\n    fileinto \"INBOX\";\n    stop;\n}"));
    }

    #[test]
    fn crlf_scripts_stay_crlf_and_names_keep_their_line() {
        let src = "require [\"fileinto\"];\r\n\r\n# rule:[Monitoring]\r\nif anyof (\r\n    address :is \"from\" \"root@backup.example.org\",\r\n    header :contains \"subject\" \"Disk alert\"\r\n) {\r\n    fileinto \"Monitoring\";\r\n    stop;\r\n}\r\n";
        let mut s = Script::parse(src);
        assert_eq!(s.to_text(), src);
        let r = s.rules()[0].clone();
        let mut conditions = r.conditions.clone();
        conditions.push(FilterCondition { field: "from".into(), op: "contains".into(), value: "nas@example.org".into() });
        let data = RuleData { enabled: true, match_mode: r.match_mode.clone(), conditions, actions: r.actions.clone(), stop_processing: true };
        s.update(&r.id, RuleEdit::Structured { name: r.name.clone(), data }).unwrap();
        let out = s.to_text();
        assert!(!out.replace("\r\n", "").contains('\n'), "no bare LF: {out:?}");
        assert!(out.contains("# rule:[Monitoring]\r\nif anyof (\r\n"));
        let id = s.add(RuleEdit::Structured { name: "Ny".into(), data: RuleData { enabled: true, match_mode: "all".into(), conditions: vec![], actions: r.actions.clone(), stop_processing: false } }).unwrap();
        s.update(&id, RuleEdit::Raw { name: "Ny".into(), text: "if true {\n    keep;\n}".into() }).unwrap();
        assert!(!s.to_text().replace("\r\n", "").contains('\n'));
        assert_eq!(Script::parse(&s.to_text()).rules().len(), 2);
    }

    #[test]
    fn blocking_senders_keeps_one_rule_first() {
        let mut s = Script::parse(ROUNDCUBE);
        assert!(s.set_sender_blocked("Spam senders", "Bad@Spam.example", "Spam", true).unwrap());
        assert!(s.set_sender_blocked("Spam senders", "worse@spam.example", "Spam", true).unwrap());
        assert!(!s.set_sender_blocked("Spam senders", "bad@spam.example", "Spam", true).unwrap(), "already blocked");
        let rules = s.rules();
        assert_eq!(rules[0].name, "Spam senders");
        assert_eq!(rules[0].conditions.len(), 2);
        assert_eq!(rules[0].match_mode, "any");
        assert!(rules[0].stop_processing);
        let out = s.to_text();
        assert!(out.contains("address :is \"from\" \"bad@spam.example\""), "{out}");
        assert!(out.find("Spam senders").unwrap() < out.find("Receipts").unwrap_or(usize::MAX), "first");
        assert_eq!(Script::parse(&out).rules().len(), 5);

        // Unblocking removes the address, and the rule with its last address.
        assert!(s.set_sender_blocked("Spam senders", "bad@spam.example", "Spam", false).unwrap());
        assert_eq!(s.rules()[0].conditions.len(), 1);
        assert!(s.set_sender_blocked("Spam senders", "worse@spam.example", "Spam", false).unwrap());
        assert!(s.rules().iter().all(|r| r.name != "Spam senders"));
        assert!(!s.set_sender_blocked("Spam senders", "worse@spam.example", "Spam", false).unwrap());
        assert!(s.set_sender_blocked("Spam senders", "not-an-address", "Spam", true).is_err());
    }

    #[test]
    fn tag_actions_write_addflag_before_fileinto_and_parse_back() {
        let mut s = Script::parse("");
        let data = RuleData {
            enabled: true,
            match_mode: "all".into(),
            conditions: vec![FilterCondition { field: "subject".into(), op: "contains".into(), value: "Kvitto".into() }],
            // The editor's order puts the move first; the flag must still land on the filed copy.
            actions: vec![
                FilterAction { action_type: "move".into(), action_value: Some("Receipts".into()) },
                FilterAction { action_type: "tag".into(), action_value: Some("$label2".into()) },
            ],
            stop_processing: true,
        };
        let id = s.add(RuleEdit::Structured { name: "Kvitton".into(), data }).unwrap();
        let out = s.to_text();
        assert!(out.starts_with("require [\"fileinto\", \"imap4flags\"];"), "{out}");
        assert!(out.contains("{\n    addflag \"$label2\";\n    fileinto \"Receipts\";\n    stop;\n}"), "{out}");

        let rules = Script::parse(&out).rules();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, id);
        assert!(rules[0].raw.is_none());
        let types: Vec<(&str, Option<&str>)> =
            rules[0].actions.iter().map(|a| (a.action_type.as_str(), a.action_value.as_deref())).collect();
        assert_eq!(types, [("tag", Some("$label2")), ("move", Some("Receipts"))]);
    }

    #[test]
    fn roundcube_flag_actions_become_tags() {
        let src = "require [\"fileinto\",\"imap4flags\"];\n# rule:[Flaggor]\nif header :contains \"subject\" \"x\" {\n    setflag [\"\\\\Seen\", \"work\"];\n    addflag \"$label1 later\";\n    fileinto \"Arkiv\";\n}\n";
        let r = &Script::parse(src).rules()[0];
        assert!(r.raw.is_none(), "{r:?}");
        let types: Vec<(&str, Option<&str>)> = r.actions.iter().map(|a| (a.action_type.as_str(), a.action_value.as_deref())).collect();
        assert_eq!(
            types,
            [("mark_read", None), ("tag", Some("work")), ("tag", Some("$label1")), ("tag", Some("later")), ("move", Some("Arkiv"))]
        );
        // System flags it can't show, or a variable name, keep the rule raw.
        assert!(Script::parse("if true { addflag \"\\\\Deleted\"; }").rules()[0].raw.is_some());
        assert!(Script::parse("if true { addflag \"flagvar\" \"work\"; }").rules()[0].raw.is_some());
    }

    #[test]
    fn tag_actions_need_a_keyword() {
        let mut s = Script::parse("");
        let err = s
            .add(RuleEdit::Structured {
                name: "T".into(),
                data: RuleData {
                    enabled: true,
                    match_mode: "all".into(),
                    conditions: vec![],
                    actions: vec![FilterAction { action_type: "tag".into(), action_value: Some("bad word".into()) }],
                    stop_processing: false,
                },
            })
            .unwrap_err();
        assert!(err.contains("Tag"));
    }

    #[test]
    fn raw_edits_are_kept_verbatim() {
        let mut s = Script::parse(ROUNDCUBE);
        let id = s.rules()[3].id.clone();
        s.update(&id, RuleEdit::Raw { name: "Semester 2".into(), text: "if true { keep; }".into() }).unwrap();
        let out = s.to_text();
        assert!(out.contains("# rule:[Semester 2]\nif true { keep; }"));
        assert!(Script::parse(&out).rules()[3].raw.is_some());
    }

    #[test]
    fn the_agent_mark_survives_edits_and_round_trips() {
        let mut s = Script::parse(ROUNDCUBE);
        assert!(s.rules().iter().all(|r| !r.agent), "a user's script has no agent rules");
        let data = RuleData {
            enabled: true,
            match_mode: "all".into(),
            conditions: vec![FilterCondition { field: "from".into(), op: "contains".into(), value: "shop@example.com".into() }],
            actions: vec![FilterAction { action_type: "move".into(), action_value: Some("Receipts".into()) }],
            stop_processing: false,
        };
        let id = s.add(RuleEdit::Structured { name: "Shop".into(), data: data.clone() }).unwrap();
        s.mark_agent(&id).unwrap();
        s.mark_agent(&id).unwrap();
        let out = s.to_text();
        assert_eq!(out.matches(AGENT_MARK).count(), 1, "{out}");
        assert!(out.contains("\n# rave:agent\n# rule:[Shop]\nif "), "{out:?}");
        // A rename in Rave keeps the mark; only that rule has it.
        let mut s = Script::parse(&out);
        let rules = s.rules();
        assert_eq!(rules.iter().filter(|r| r.agent).map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Shop"]);
        s.update(&id, RuleEdit::Structured { name: "Shop 2".into(), data }).unwrap();
        let again = Script::parse(&s.to_text()).rules();
        assert!(again.iter().find(|r| r.id == id).is_some_and(|r| r.agent && r.name == "Shop 2"));
    }

    #[test]
    fn a_rule_added_first_goes_above_the_others_but_below_the_junk_senders() {
        let mv = |name: &str, from: &str, folder: &str| RuleEdit::Structured {
            name: name.into(),
            data: RuleData {
                enabled: true,
                match_mode: "all".into(),
                conditions: vec![FilterCondition { field: "from".into(), op: "contains".into(), value: from.into() }],
                actions: vec![FilterAction { action_type: "move".into(), action_value: Some(folder.into()) }],
                stop_processing: true,
            },
        };
        let mut s = Script::parse("");
        s.add(mv("Everything home", "example.com", "INBOX")).unwrap();
        let id = s.add_first(mv("News", "news@example.com", "News"), Some("Spam senders")).unwrap();
        let names: Vec<String> = s.rules().into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["News", "Everything home"]);
        assert_eq!(s.rules().iter().find(|r| r.id == id).unwrap().name, "News", "the id is the new rule's");

        s.set_sender_blocked("Spam senders", "spam@example.org", "Junk", true).unwrap();
        let id = s.add_first(mv("Shop", "shop@example.com", "Receipts"), Some("Spam senders")).unwrap();
        let names: Vec<String> = s.rules().into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["Spam senders", "Shop", "News", "Everything home"]);
        assert_eq!(s.rules().iter().find(|r| r.id == id).unwrap().name, "Shop");
        // The text is in that order too, after the require.
        let text = s.to_text();
        assert!(text.trim_start().starts_with("require"), "{text}");
        let pos = |n: &str| text.find(&format!("# rule:[{n}]")).unwrap();
        assert!(pos("Spam senders") < pos("Shop") && pos("Shop") < pos("News") && pos("News") < pos("Everything home"), "{text}");
    }

    #[test]
    fn a_rule_added_first_stays_below_hand_written_spam_tests() {
        let src = "require [\"fileinto\"];\n\nif header :contains \"X-Spam-Flag\" \"YES\" {\n    fileinto \"Junk\";\n    stop;\n}\n\n# rule:[Home]\nif address :domain :is \"from\" \"example.com\" {\n    fileinto \"INBOX\";\n}\n";
        let mut s = Script::parse(src);
        let edit = RuleEdit::Structured {
            name: "Shop".into(),
            data: RuleData {
                enabled: true,
                match_mode: "all".into(),
                conditions: vec![FilterCondition { field: "from".into(), op: "contains".into(), value: "shop@example.com".into() }],
                actions: vec![FilterAction { action_type: "move".into(), action_value: Some("Receipts".into()) }],
                stop_processing: true,
            },
        };
        s.add_first(edit, Some("Spam senders")).unwrap();
        let rules = s.rules();
        assert!(rules[0].conditions.first().is_some_and(|c| c.value == "YES") || rules[0].raw.is_some(), "{rules:?}");
        assert_eq!(rules[1].name, "Shop");
        assert_eq!(rules[2].name, "Home");
    }

    /// Settings open in one tab; a filter made first on the phone shifts
    /// every id: the old tab's id now names another rule, and its version
    /// tells.
    #[test]
    fn ids_shift_with_a_rule_added_first_but_versions_tell() {
        let mut s = Script::parse(ROUNDCUBE);
        let listed = s.rules();
        let edit = RuleEdit::Structured {
            name: "New".into(),
            data: RuleData {
                enabled: true,
                match_mode: "all".into(),
                conditions: vec![FilterCondition { field: "from".into(), op: "contains".into(), value: "a@example.com".into() }],
                actions: vec![FilterAction { action_type: "mark_read".into(), action_value: None }],
                stop_processing: false,
            },
        };
        s.add_first(edit, None).unwrap();
        let now = s.rules();
        let old = &listed[1];
        let same_id = now.iter().find(|r| r.id == old.id).unwrap();
        assert_ne!(same_id.name, old.name, "the id names another rule now");
        assert_ne!(same_id.version, old.version);
        let moved = now.iter().find(|r| r.name == old.name).unwrap();
        assert_eq!(moved.version, old.version, "the rule itself keeps its version");
        assert!(old.version.is_some());
    }
}
