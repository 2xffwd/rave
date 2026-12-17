//! A subtree of the notebook as a zip of Markdown files, for the user to
//! keep or open in another Markdown app:
//!
//! - every note is `<Title>.md` with a front matter (id, title, icon, tags,
//!   template, created, modified), its children in the folder `<Title>/`
//!   beside it;
//! - a note in several places (a clone) is written whole in the first place
//!   met and as a short file pointing at it (`clone_of`) in the others;
//! - attachments are in `<Title>.assets/`, and links to notes and
//!   attachments in the bodies are rewritten to relative paths;
//! - `rave-notebook.json` lists every note with its id, path, places, tags,
//!   labels and relations (the icon `iconEmoji`, `template`, Trilium's) and
//!   attachments (what a later import back into Rave needs).

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::Connection;

use super::db::{self, NotebookError, R};

/// Most notes one export takes.
pub const MAX_NOTES: usize = 50_000;

/// The name an export's zip starts with in the user's data directory
/// while it is written and sent (`notebook-export-<uuid>.zip`).
pub const TEMP_PREFIX: &str = "notebook-export-";

/// A file or folder name from a title: no path separators, control or
/// reserved characters, at most 100 characters, never empty or dots only.
pub fn file_name(title: &str) -> String {
    let mut s: String = title
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .take(100)
        .collect();
    s = s.trim().trim_matches('.').trim().to_string();
    if s.is_empty() { "Untitled".to_string() } else { s }
}

#[derive(Debug, Clone)]
struct Planned {
    id: String,
    /// The `.md` file (`A/B/Title.md`).
    path: String,
    /// The folder of its children and assets' base (`A/B/Title`).
    base: String,
    /// Written whole (else a clone stub pointing at `first`).
    first: Option<String>,
}

fn unique(taken: &mut HashSet<String>, dir: &str, name: &str, ext: &str) -> String {
    let mut n = 1;
    loop {
        let candidate = if n == 1 { format!("{name}{ext}") } else { format!("{name} ({n}){ext}") };
        let key = format!("{dir}/{candidate}").to_lowercase();
        if taken.insert(key) {
            return candidate;
        }
        n += 1;
    }
}

/// The relative path from the folder `from_dir` to `to`.
fn relative(from_dir: &str, to: &str) -> String {
    let a: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let b: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<&str> = vec![".."; a.len() - common];
    parts.extend(&b[common..]);
    parts.join("/")
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\]\((note|attachment):([A-Za-z0-9_-]{1,64})([) ])").expect("valid regex"));

fn yaml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " "))
}

fn date(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default()
}

/// What an export holds.
#[derive(Debug, Default, PartialEq)]
pub struct Exported {
    pub notes: usize,
    pub clones: usize,
    pub attachments: usize,
}

/// Write the subtree of `root` (`None`: the whole notebook) into `out` as a
/// zip. `blob`: where an attachment's bytes are (`None`: left out).
pub fn write_zip<W: Write + std::io::Seek>(
    conn: &Connection,
    root: Option<&str>,
    blob: &dyn Fn(&str) -> Option<std::path::PathBuf>,
    out: W,
) -> R<Exported> {
    // Plan: every place met, depth first, in the tree's order.
    let mut taken: HashSet<String> = HashSet::new();
    let mut plan: Vec<Planned> = Vec::new();
    let mut first_path: HashMap<String, String> = HashMap::new();
    let mut stack: Vec<(String, String)> = Vec::new(); // (note, folder)
    match root {
        Some(r) => {
            db::get_live(conn, r)?;
            stack.push((r.to_string(), String::new()));
        }
        None => {
            for c in db::children(conn, None)?.into_iter().rev() {
                stack.push((c.note.id, String::new()));
            }
        }
    }
    while let Some((id, dir)) = stack.pop() {
        if plan.len() >= MAX_NOTES {
            return Err(NotebookError::Invalid("Too many notes for one export"));
        }
        let n = db::get(conn, &id)?;
        let name = file_name(&n.title);
        let file = unique(&mut taken, &dir, &name, ".md");
        let path = if dir.is_empty() { file.clone() } else { format!("{dir}/{file}") };
        let base = path.trim_end_matches(".md").to_string();
        let first = first_path.get(&id).cloned();
        let is_first = first.is_none();
        plan.push(Planned { id: id.clone(), path: path.clone(), base: base.clone(), first: first.clone() });
        if is_first {
            first_path.insert(id.clone(), path);
            // Its folder's name is taken by the folder (no file of that name).
            taken.insert(format!("{dir}/{}", base.rsplit('/').next().unwrap_or("")).to_lowercase());
            for c in db::children(conn, Some(&id))?.into_iter().rev() {
                stack.push((c.note.id, base.clone()));
            }
        }
    }
    // Attachments: in `<base>.assets/` of the note's first place.
    let mut att_path: HashMap<String, String> = HashMap::new();
    let mut atts: Vec<(String, db::AttachmentRow)> = Vec::new();
    for p in plan.iter().filter(|p| p.first.is_none()) {
        let mut names = HashSet::new();
        for a in db::attachments_of(conn, &p.id)? {
            let name = file_name(&a.name);
            let (stem, ext) = match name.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
                _ => (name.clone(), String::new()),
            };
            let file = unique(&mut names, "", &stem, &ext);
            let path = format!("{}.assets/{file}", p.base);
            att_path.insert(a.id.clone(), path.clone());
            atts.push((path, a));
        }
    }
    let mut zip = zip::ZipWriter::new(out);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let ioe = |e: std::io::Error| NotebookError::Db(format!("Export: {e}"));
    let ze = |e: zip::result::ZipError| NotebookError::Db(format!("Export: {e}"));
    let ids: Vec<String> = first_path.keys().cloned().collect();
    let tags = db::tags_of(conn, &ids)?;
    let mut manifest = Vec::new();
    let mut out = Exported::default();
    let mut places: HashMap<String, Vec<String>> = HashMap::new();
    for p in &plan {
        places.entry(p.id.clone()).or_default().push(p.path.clone());
    }
    for p in &plan {
        let n = db::get(conn, &p.id)?;
        let here = dir_of(&p.path);
        let note_tags: Vec<String> = tags.get(&p.id).map(|t| t.iter().map(|t| t.name.clone()).collect()).unwrap_or_default();
        let mut text = String::from("---\n");
        text.push_str(&format!("id: {}\ntitle: {}\n", n.id, yaml_str(&n.title)));
        if let Some(first) = &p.first {
            text.push_str(&format!("clone_of: {}\n---\n\n[{}](<{}>)\n", yaml_str(first), n.title.replace(['[', ']'], ""), relative(here, first)));
            out.clones += 1;
        } else {
            let attrs = db::attributes(conn, &n.id)?;
            if let Some(icon) = db::icon_of(&attrs) {
                text.push_str(&format!("icon: {}\n", yaml_str(&icon)));
            }
            if !note_tags.is_empty() {
                text.push_str(&format!("tags: [{}]\n", note_tags.iter().map(|t| yaml_str(t)).collect::<Vec<_>>().join(", ")));
            }
            if attrs.iter().any(|a| a.kind == "label" && a.name == db::TEMPLATE) {
                text.push_str("template: true\n");
            }
            text.push_str(&format!("created: {}\nmodified: {}\n", date(n.created_at), date(n.modified_at)));
            if n.kind == "code" {
                text.push_str(&format!("kind: code\nlang: {}\n", yaml_str(n.lang.as_deref().unwrap_or(""))));
            }
            text.push_str("---\n\n");
            if n.kind == "code" {
                let fence = "`".repeat(3.max(n.body.split('\n').map(|l| l.bytes().take_while(|b| *b == b'`').count()).max().unwrap_or(0) + 1));
                text.push_str(&format!("{fence}{}\n{}\n{fence}\n", n.lang.as_deref().unwrap_or(""), n.body.trim_end_matches('\n')));
            } else {
                // Links in code (a Mermaid diagram, a snippet) stay as written.
                let code = super::links::code_ranges(&n.body);
                let body = LINK.replace_all(&n.body, |c: &regex::Captures| {
                    if super::links::in_ranges(&code, c.get(0).map_or(0, |m| m.start())) {
                        return c[0].to_string();
                    }
                    let target = match &c[1] {
                        "note" => first_path.get(&c[2]),
                        _ => att_path.get(&c[2]),
                    };
                    match target {
                        Some(t) => format!("](<{}>{}", relative(here, t), &c[3]),
                        None => c[0].to_string(),
                    }
                });
                text.push_str(&body);
            }
            out.notes += 1;
            manifest.push(serde_json::json!({
                "id": n.id, "title": n.title, "path": p.path, "places": places.get(&p.id),
                "kind": n.kind, "lang": n.lang, "tags": note_tags, "created": n.created_at, "modified": n.modified_at,
                "attributes": attrs.iter().map(|a| serde_json::json!({"kind": a.kind, "name": a.name, "value": a.value})).collect::<Vec<_>>(),
                "attachments": atts.iter().filter(|(_, a)| a.note_id == n.id).map(|(path, a)| serde_json::json!({"id": a.id, "name": a.name, "mime": a.mime, "path": path})).collect::<Vec<_>>(),
            }));
        }
        zip.start_file(p.path.as_str(), opts).map_err(ze)?;
        zip.write_all(text.as_bytes()).map_err(ioe)?;
    }
    for (path, a) in &atts {
        let Some(src) = blob(&a.sha256) else { continue };
        let Ok(mut f) = std::fs::File::open(src) else { continue };
        zip.start_file(path.as_str(), opts).map_err(ze)?;
        std::io::copy(&mut f, &mut zip).map_err(ioe)?;
        out.attachments += 1;
    }
    zip.start_file("rave-notebook.json", opts).map_err(ze)?;
    let m = serde_json::json!({ "format": "rave-notebook", "version": 1, "notes": manifest });
    zip.write_all(serde_json::to_string_pretty(&m).unwrap_or_default().as_bytes()).map_err(ioe)?;
    zip.finish().map_err(ze)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_relative_paths() {
        assert_eq!(file_name("a/b: c?"), "a_b_ c_");
        assert_eq!(file_name(" .. "), "Untitled");
        assert_eq!(relative("A/B", "A/C/x.md"), "../C/x.md");
        assert_eq!(relative("", "A/x.md"), "A/x.md");
        assert_eq!(relative("A", "x.md"), "../x.md");
    }
}
