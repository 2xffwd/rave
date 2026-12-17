//! The notebook's rows: the tree with clones and no cycles, the trash with
//! clones elsewhere, links and backlinks, revisions and conflicts, tags,
//! attachments sharing the Files blobs, day notes, hidden notes, the export
//! and a Trilium import.

use std::collections::HashSet;
use std::io::Write;

use super::db::*;
use crate::db::pool::open_test_db;

const T: i64 = 1_800_000_000;

fn note(c: &rusqlite::Connection, parent: Option<&str>, title: &str) -> String {
    create(c, &NewNote { parent: parent.map(str::to_string), title: title.into(), by: "web".into(), ..Default::default() }, T).unwrap().id
}

fn titles(c: &rusqlite::Connection, parent: Option<&str>) -> Vec<String> {
    children(c, parent).unwrap().into_iter().map(|k| k.note.title).collect()
}

#[test]
fn notes_go_in_order_and_move() {
    let c = open_test_db();
    let a = note(&c, None, "A");
    let b = note(&c, None, "B");
    let first = create(&c, &NewNote { title: "First".into(), index: Some(0), by: "web".into(), ..Default::default() }, T).unwrap();
    assert_eq!(titles(&c, None), ["First", "A", "B"]);
    let x = note(&c, Some(&a), "x");
    let kids = children(&c, None).unwrap();
    assert_eq!(kids[1].children, 1);
    // Move x to the top, between First and A.
    let e = live_entries(&c, &x).unwrap()[0].id;
    move_entry(&c, e, None, Some(1)).unwrap();
    assert_eq!(titles(&c, None), ["First", "x", "A", "B"]);
    assert!(titles(&c, Some(&a)).is_empty());
    // Reorder within the same parent.
    let eb = live_entries(&c, &b).unwrap()[0].id;
    move_entry(&c, eb, None, Some(0)).unwrap();
    assert_eq!(titles(&c, None), ["B", "First", "x", "A"]);
    assert!(matches!(create(&c, &NewNote { parent: Some("nope".into()), title: "y".into(), by: "web".into(), ..Default::default() }, T), Err(NotebookError::NotFound)));
    let _ = first;
}

#[test]
fn clones_are_places_and_cycles_are_refused() {
    let c = open_test_db();
    let p = note(&c, None, "Projects");
    let g = note(&c, Some(&p), "Garden");
    let s = note(&c, Some(&g), "Seeds");
    let w = note(&c, None, "Week");
    let e = clone_to(&c, &s, Some(&w), None, Some("This week")).unwrap();
    assert_eq!(e.prefix.as_deref(), Some("This week"));
    assert_eq!(titles(&c, Some(&w)), ["Seeds"]);
    assert_eq!(children(&c, Some(&w)).unwrap()[0].places, 2);
    let places = paths(&c, &s).unwrap();
    let shown: Vec<Vec<String>> = places.iter().map(|(_, p)| p.iter().map(|(_, t)| t.clone()).collect()).collect();
    assert_eq!(shown, vec![vec!["Projects".to_string(), "Garden".to_string()], vec!["Week".to_string()]]);
    // Once per parent.
    assert_eq!(clone_to(&c, &s, Some(&w), None, None), Err(NotebookError::Exists));
    // Never below itself, also through a clone.
    assert_eq!(clone_to(&c, &p, Some(&s), None, None), Err(NotebookError::Cycle));
    assert_eq!(clone_to(&c, &p, Some(&p), None, None), Err(NotebookError::Cycle));
    let ep = live_entries(&c, &p).unwrap()[0].id;
    assert_eq!(move_entry(&c, ep, Some(&g), None).map(|_| ()), Err(NotebookError::Cycle));
    clone_to(&c, &w, Some(&g), None, None).unwrap();
    // Week is below Garden now: Garden may not go below Week.
    let eg = live_entries(&c, &g).unwrap()[0].id;
    assert_eq!(move_entry(&c, eg, Some(&w), None).map(|_| ()), Err(NotebookError::Cycle));
}

#[test]
fn removing_a_place_keeps_the_note_until_the_last_and_the_trash_respects_clones() {
    let c = open_test_db();
    let p = note(&c, None, "Projects");
    let a = note(&c, Some(&p), "A");
    let b = note(&c, Some(&a), "B");
    let shared = note(&c, Some(&a), "Shared");
    let other = note(&c, None, "Other");
    clone_to(&c, &shared, Some(&other), None, None).unwrap();
    // Remove Shared from A: it stays in Other.
    let in_a = live_entries(&c, &shared).unwrap().into_iter().find(|e| e.parent_id.as_deref() == Some(&a)).unwrap();
    assert!(remove_entry(&c, in_a.id, T).unwrap().is_empty());
    clone_to(&c, &shared, Some(&a), None, None).unwrap();
    // Trash Projects: A and B go, Shared stays (it is in Other too).
    let gone = trash(&c, &p, T + 1).unwrap();
    assert_eq!(gone.iter().cloned().collect::<HashSet<_>>(), [p.clone(), a.clone(), b.clone()].into_iter().collect());
    assert!(get(&c, &shared).unwrap().trashed_at.is_none());
    assert_eq!(live_entries(&c, &shared).unwrap().len(), 1, "its place below A is not live");
    assert_eq!(titles(&c, None), ["Other"]);
    let t = list_trash(&c).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!((t[0].0.title.as_str(), t[0].1), ("Projects", 3));
    // Only what the user trashed restores.
    assert_eq!(restore(&c, &a), Err(NotebookError::NotInTrash));
    restore(&c, &p).unwrap();
    assert_eq!(titles(&c, Some(&a)), ["B", "Shared"]);
    // The last place of B: removing it trashes it.
    let eb = live_entries(&c, &b).unwrap()[0].id;
    assert_eq!(remove_entry(&c, eb, T + 2).unwrap(), vec![b.clone()]);
    // Its parent gone for good: it comes back at the top.
    trash(&c, &a, T + 3).unwrap();
    let shas = empty_trash(&c, Some(std::slice::from_ref(&a))).unwrap();
    assert!(shas.is_empty());
    assert!(get(&c, &a).is_err());
    restore(&c, &b).unwrap();
    assert!(titles(&c, None).contains(&"B".to_string()));
    // Shared survived A's deletion (it is in Other).
    assert_eq!(titles(&c, Some(&other)), ["Shared"]);
}

#[test]
fn links_and_backlinks_follow_the_bodies() {
    let c = open_test_db();
    let a = note(&c, None, "Shopping list");
    let b = note(&c, None, "Plan");
    let n = update(&c, &b, &NoteChange { body: Some(format!("See [list](note:{a}) and [[Shopping list]] and [[Nowhere]]")), by: "web".into(), ..Default::default() }, T).unwrap();
    assert_eq!(outgoing(&c, &b).unwrap(), vec![a.clone()]);
    assert_eq!(backlinks(&c, &a).unwrap().into_iter().map(|n| n.id).collect::<Vec<_>>(), vec![b.clone()]);
    // A link in code does not count; the body changed, the links follow.
    update(&c, &b, &NoteChange { body: Some("`[[Shopping list]]`".into()), if_match: Some(n.etag), by: "web".into(), ..Default::default() }, T + 1).unwrap();
    assert!(backlinks(&c, &a).unwrap().is_empty());
    // A trashed note's links do not show.
    update(&c, &b, &NoteChange { body: Some(format!("[x](note:{a})")), by: "web".into(), ..Default::default() }, T + 2).unwrap();
    trash(&c, &b, T + 3).unwrap();
    assert!(backlinks(&c, &a).unwrap().is_empty());
}

/// The note's revision bodies, newest first.
fn rev_bodies(c: &rusqlite::Connection, id: &str) -> Vec<String> {
    revisions(c, id).unwrap().into_iter().map(|r| revision(c, id, r.id).unwrap().body).collect()
}

#[test]
fn revisions_conflicts_and_restore() {
    let c = open_test_db();
    let id = note(&c, None, "Draft");
    let n = update(&c, &id, &NoteChange { body: Some("one".into()), by: "web".into(), ..Default::default() }, T).unwrap();
    assert!(revisions(&c, &id).unwrap().is_empty(), "an empty body (a title only) is not kept");
    // The first text is kept (there is no revision yet); a save right
    // after another by the same client makes none.
    let n = update(&c, &id, &NoteChange { body: Some("twoo".into()), if_match: Some(n.etag), by: "web".into(), ..Default::default() }, T + 5).unwrap();
    let n = update(&c, &id, &NoteChange { body: Some("two".into()), if_match: Some(n.etag), by: "web".into(), ..Default::default() }, T + 6).unwrap();
    assert_eq!(rev_bodies(&c, &id), ["one"]);
    // Ten minutes on: what was there becomes a revision.
    let n = update(&c, &id, &NoteChange { body: Some("three".into()), if_match: Some(n.etag.clone()), by: "web".into(), ..Default::default() }, T + REVISION_INTERVAL + 10).unwrap();
    assert_eq!(rev_bodies(&c, &id)[0], "two");
    // A stale save is kept as a conflict revision, nothing else changes.
    let stale = update(&c, &id, &NoteChange { body: Some("from an old tab".into()), if_match: Some("old".into()), by: "web".into(), ..Default::default() }, T + 700);
    let Err(NotebookError::Conflict(rid)) = stale else { panic!("{stale:?}") };
    assert_eq!(revision(&c, &id, rid).unwrap().reason, "conflict");
    assert_eq!(get(&c, &id).unwrap().body, "three");
    // An agent's write always keeps what was there.
    let before = revisions(&c, &id).unwrap().len();
    update(&c, &id, &NoteChange { body: Some("agent".into()), if_match: Some(n.etag), by: "mcp:t1".into(), snapshot: Some("agent"), ..Default::default() }, T + 701).unwrap();
    assert_eq!(revisions(&c, &id).unwrap().len(), before + 1);
    // Restore: the current text is kept first.
    let two = revisions(&c, &id).unwrap().into_iter().find(|r| revision(&c, &id, r.id).unwrap().body == "two").unwrap();
    let n = restore_revision(&c, &id, two.id, "web", T + 800).unwrap();
    assert_eq!(n.body, "two");
    assert_eq!(rev_bodies(&c, &id)[0], "agent");
    // An imported original (HTML) is to look at only.
    let h = keep_revision(&c, &id, Kept { title: "Draft", body: "<p>x</p>", format: "html", by: "import", reason: "import" }, T).unwrap();
    assert!(matches!(restore_revision(&c, &id, h, "web", T + 900), Err(NotebookError::Invalid(_))));
}

#[test]
fn bodies_are_sanitised_on_save() {
    let c = open_test_db();
    let n = create(&c, &NewNote { title: "x".into(), body: "<script>alert(1)</script> <mark>ok</mark>".into(), by: "web".into(), ..Default::default() }, T).unwrap();
    assert_eq!(n.body, "&lt;script>alert(1)&lt;/script> <mark>ok</mark>");
    // A code note is source, kept as it is.
    let code = create(&c, &NewNote { title: "c".into(), body: "<script>".into(), kind: Some("code".into()), lang: Some("html".into()), by: "web".into(), ..Default::default() }, T).unwrap();
    assert_eq!(code.body, "<script>");
    assert!(matches!(create(&c, &NewNote { title: "x".into(), kind: Some("canvas".into()), by: "web".into(), ..Default::default() }, T), Err(NotebookError::Invalid(_))));
}

#[test]
fn day_notes_are_made_under_the_journal_once() {
    let c = open_test_db();
    let (d, made) = day_note_or_create(&c, "2026-12-16", "Journal", "web", T).unwrap();
    assert!(made);
    assert_eq!(d.title, "16 - Wednesday");
    let (again, made) = day_note_or_create(&c, "2026-12-16", "Journal", "web", T).unwrap();
    assert!(!made);
    assert_eq!(again.id, d.id);
    let (other, _) = day_note_or_create(&c, "2026-12-01", "Journal", "web", T).unwrap();
    let path: Vec<String> = paths(&c, &other.id).unwrap()[0].1.iter().map(|(_, t)| t.clone()).collect();
    assert_eq!(path, ["Journal", "2026", "12 - December"]);
    assert_eq!(titles(&c, None), ["Journal"]);
    assert_eq!(days_with_notes(&c, "2026-12-01", "2026-12-31").unwrap().len(), 2);
    assert_eq!(date_of(&c, &d.id).unwrap().as_deref(), Some("2026-12-16"));
    assert!(day_note(&c, "2026-13-01").is_err());
    // A day note in the trash: a new one is made.
    trash(&c, &d.id, T).unwrap();
    let (fresh, made) = day_note_or_create(&c, "2026-12-16", "Journal", "web", T).unwrap();
    assert!(made && fresh.id != d.id);
}

/// Days, months and years added out of order go in date order, as in
/// Trilium's sorted calendar; other notes in between stay where they are.
#[test]
fn day_notes_go_in_date_order() {
    let c = open_test_db();
    let (dec, _) = day_note_or_create(&c, "2026-12-16", "Journal", "web", T).unwrap();
    let month = paths(&c, &dec.id).unwrap()[0].1.last().unwrap().0.clone();
    note(&c, Some(&month), "Plans");
    for d in ["2026-12-01", "2026-12-24", "2026-12-09", "2026-03-05", "2025-11-20", "2026-06-11"] {
        day_note_or_create(&c, d, "Journal", "web", T).unwrap();
    }
    let root = journal_root_id(&c).unwrap().unwrap();
    assert_eq!(titles(&c, Some(&root)), ["2025", "2026"]);
    let year = paths(&c, &month).unwrap()[0].1.last().unwrap().0.clone();
    assert_eq!(titles(&c, Some(&year)), ["03 - March", "06 - June", "12 - December"]);
    assert_eq!(titles(&c, Some(&month)), ["01 - Tuesday", "09 - Wednesday", "16 - Wednesday", "Plans", "24 - Thursday"]);
}

#[test]
fn hidden_notes_hide_what_is_below_them() {
    let c = open_test_db();
    let private = note(&c, None, "Private");
    let inner = note(&c, Some(&private), "Diary");
    let open = note(&c, None, "Open");
    update(&c, &private, &NoteChange { hidden: Some(true), by: "web".into(), ..Default::default() }, T).unwrap();
    let h = hidden_ids(&c).unwrap();
    assert!(h.contains(&private) && h.contains(&inner) && !h.contains(&open));
    // A clone of an open note below a hidden one hides it too (privacy first).
    clone_to(&c, &open, Some(&private), None, None).unwrap();
    assert!(hidden_ids(&c).unwrap().contains(&open));
}

fn att<'a>(note: &'a str, name: &'a str, sha: &'a str, size: u64) -> NewAttachment<'a> {
    NewAttachment { note, id: None, name, mime: "image/png", sha256: sha, size, by: "web" }
}

#[test]
fn attachments_share_the_files_blobs_and_quota() {
    let c = open_test_db();
    let n = note(&c, None, "Pics");
    let sha = "ab".repeat(32);
    let a = add_attachment(&c, att(&n, "a.png", &sha, 10), Some(100), T).unwrap();
    // The same bytes again count once; the quota stops new bytes.
    add_attachment(&c, att(&n, "b.png", &sha, 10), Some(100), T).unwrap();
    assert_eq!(add_attachment(&c, att(&n, "big", &"cd".repeat(32), 95), Some(100), T).map(|_| ()), Err(NotebookError::OverQuota));
    assert_eq!(crate::files::db::usage(&c).unwrap().used, 10);
    assert_eq!(crate::files::db::usage(&c).unwrap().trash, 0, "not trash in Files' eyes");
    assert!(crate::files::db::blob_shas(&c).unwrap().contains(&sha), "the Files orphan sweep knows it");
    assert!(delete_attachment(&c, &a.id).unwrap().is_empty(), "still used");
    trash(&c, &n, T).unwrap();
    assert_eq!(empty_trash(&c, None).unwrap(), vec![sha]);
    assert_eq!(crate::files::db::usage(&c).unwrap().used, 0);
}

#[test]
fn tags_and_the_index_view() {
    let c = open_test_db();
    crate::db::tags::create_tag(&c, "t1", "Home", "#fff").unwrap();
    let n = note(&c, None, "Garden");
    let sig0 = index_sigs(&c).unwrap()[&n].clone();
    set_tag(&c, &n, "t1", true).unwrap();
    assert_ne!(index_sigs(&c).unwrap()[&n], sig0, "a tag changes what the index holds");
    assert_eq!(index_docs(&c, std::slice::from_ref(&n)).unwrap()[0].tags, ["Home"]);
    assert_eq!(with_tag(&c, "t1").unwrap().len(), 1);
    assert_eq!(set_tag(&c, &n, "nope", true), Err(NotebookError::NotFound));
    trash(&c, &n, T).unwrap();
    assert!(index_sigs(&c).unwrap().is_empty());
}

#[test]
fn maintenance_prunes_revisions_and_the_old_trash() {
    let c = open_test_db();
    let n = note(&c, None, "Old");
    for i in 0..5 {
        keep_revision(&c, &n, Kept { title: "Old", body: &format!("v{i}"), format: "markdown", by: "web", reason: "interval" }, T - 40 * 86_400 + i * 60).unwrap();
    }
    let gone = note(&c, None, "Gone");
    trash(&c, &gone, T - 31 * 86_400).unwrap();
    let m = maintain(&c, T).unwrap();
    assert_eq!(m.purged, 1);
    assert_eq!(m.revisions, 0, "the newest 20 of old ones stay");
    assert!(get(&c, &gone).is_err());
}

#[test]
fn theme_colours_are_cleaned_once_with_a_revision() {
    let c = open_test_db();
    let themed = note(&c, None, "Pasted code");
    let real = note(&c, None, "Real colours");
    let body = "<span style=\"color:#f8f8f2;background-color:#272822\">ls -la</span> and <span style=\"color:#e03131\">red</span>\n";
    let kept = "<span style=\"color:#e03131\">red</span> <mark>hi</mark>\n";
    update(&c, &themed, &NoteChange { body: Some(body.into()), by: "web".into(), ..Default::default() }, T - 100).unwrap();
    update(&c, &real, &NoteChange { body: Some(kept.into()), by: "web".into(), ..Default::default() }, T - 100).unwrap();
    let before = get(&c, &themed).unwrap();
    let real_before = get(&c, &real).unwrap();
    let revs_real = revisions(&c, &real).unwrap().len();

    let m = maintain(&c, T).unwrap();
    assert_eq!(m.colours, 1);
    let after = get(&c, &themed).unwrap();
    assert_eq!(after.body, "ls -la and <span style=\"color:#e03131\">red</span>\n");
    assert_ne!(after.etag, before.etag);
    assert_eq!(after.modified_at, before.modified_at);
    let rev = revisions(&c, &themed).unwrap().into_iter().find(|r| r.reason == "colours").unwrap();
    let rev = revision(&c, &themed, rev.id).unwrap();
    assert_eq!(rev.body, body);
    assert!(rev.pinned);
    // A note without theme colours is not touched.
    assert_eq!(get(&c, &real).unwrap(), real_before);
    assert_eq!(revisions(&c, &real).unwrap().len(), revs_real);

    // Once only: a theme colour written later stays.
    update(&c, &themed, &NoteChange { body: Some(body.into()), by: "web".into(), ..Default::default() }, T + 10).unwrap();
    assert_eq!(maintain(&c, T + 20).unwrap().colours, 0);
    assert_eq!(get(&c, &themed).unwrap().body, body);
}

// ---------------------------------------------------------------------------
// Export and the Trilium import
// ---------------------------------------------------------------------------

#[test]
fn export_writes_markdown_with_clones_and_relative_links() {
    let c = open_test_db();
    let root = note(&c, None, "Projects");
    let a = note(&c, Some(&root), "Garden: plan");
    let b = note(&c, Some(&root), "Seeds");
    update(&c, &a, &NoteChange { body: Some(format!("Buy [seeds](note:{b}).\n")), by: "web".into(), ..Default::default() }, T).unwrap();
    clone_to(&c, &b, Some(&a), None, None).unwrap();
    let mut buf = std::io::Cursor::new(Vec::new());
    let out = super::export::write_zip(&c, Some(&root), &|_| None, &mut buf).unwrap();
    assert_eq!((out.notes, out.clones), (3, 1));
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(buf.into_inner())).unwrap();
    let names: HashSet<String> = zip.file_names().filter_map(Result::ok).map(|n| n.to_string()).collect();
    for n in ["Projects.md", "Projects/Garden_ plan.md", "Projects/Seeds.md", "Projects/Garden_ plan/Seeds.md", "rave-notebook.json"] {
        assert!(names.contains(n), "{n} in {names:?}");
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("Projects/Garden_ plan.md").unwrap(), &mut text).unwrap();
    // Seeds is met first below Garden (depth first): written whole there.
    assert!(text.contains("](<Garden_ plan/Seeds.md>)"), "{text}");
    assert!(text.starts_with("---\nid: "));
    let mut stub = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("Projects/Seeds.md").unwrap(), &mut stub).unwrap();
    assert!(stub.contains("clone_of:"), "{stub}");
}

const SKETCH: &str = "{\"type\":\"excalidraw\",\"elements\":[{\"text\":\"a < b & c\"}]}";
const IDEAS: &str = "{\"nodeData\":{\"topic\":\"Root\",\"children\":[]}}";

/// A small Trilium-like export: a top note with a text child (HTML with a
/// link, a picture attachment, a colour and a todo list), a code note, an
/// image note, a canvas note, a clone, labels and a day note.
fn trilium_zip(dir: &std::path::Path) -> std::path::PathBuf {
    let meta: serde_json::Value = serde_json::from_str(r##"{
        "formatVersion": 2,
        "appVersion": "0.108.1",
        "files": [{
            "isClone": false, "noteId": "rootAAAA", "notePath": ["rootAAAA"], "title": "Home base", "notePosition": 10,
            "prefix": null, "isExpanded": true, "type": "text", "mime": "text/html", "format": "html",
            "dataFileName": "Home base.html", "dirFileName": "Home base",
            "attributes": [{ "type": "label", "name": "calendarRoot", "value": "", "isInheritable": false, "position": 10 }],
            "attachments": [],
            "children": [
                {
                    "isClone": false, "noteId": "textBBBB", "notePath": ["rootAAAA", "textBBBB"], "title": "Recipes", "notePosition": 10,
                    "prefix": "Food", "type": "text", "mime": "text/html", "format": "html", "dataFileName": "Recipes.html",
                    "attributes": [
                        { "type": "label", "name": "cooking", "value": "" },
                        { "type": "label", "name": "rating", "value": "5" },
                        { "type": "relation", "name": "seeAlso", "value": "codeCCCC" },
                        { "type": "label", "name": "iconClass", "value": "bx bx-food" }
                    ],
                    "attachments": [{ "attachmentId": "attDDDD", "title": "photo.png", "role": "image", "mime": "image/png", "dataFileName": "Recipes_photo.png" }]
                },
                {
                    "isClone": false, "noteId": "codeCCCC", "notePath": ["rootAAAA", "codeCCCC"], "title": "Script", "notePosition": 20,
                    "type": "code", "mime": "text/x-python", "dataFileName": "Script.py",
                    "attributes": [{ "type": "label", "name": "excludeFromLlm", "value": "" }]
                },
                {
                    "isClone": false, "noteId": "imgEEEE", "notePath": ["rootAAAA", "imgEEEE"], "title": "Diagram", "notePosition": 30,
                    "type": "image", "mime": "image/png", "dataFileName": "Diagram.png"
                },
                {
                    "isClone": false, "noteId": "canvFFFF", "notePath": ["rootAAAA", "canvFFFF"], "title": "Sketch", "notePosition": 40,
                    "type": "canvas", "mime": "application/json", "dataFileName": "Sketch.json",
                    "attachments": [{ "attachmentId": "canvSvg1", "title": "canvas-export.svg", "role": "image", "mime": "image/svg+xml", "dataFileName": "Sketch_canvas-export.svg" }]
                },
                {
                    "isClone": false, "noteId": "mindHHHH", "notePath": ["rootAAAA", "mindHHHH"], "title": "Ideas", "notePosition": 41,
                    "type": "mindMap", "mime": "application/json", "dataFileName": "Ideas.json"
                },
                {
                    "isClone": false, "noteId": "relIIIII", "notePath": ["rootAAAA", "relIIIII"], "title": "Family", "notePosition": 42,
                    "type": "relationMap", "mime": "application/json", "dataFileName": "Family.json"
                },
                {
                    "isClone": false, "noteId": "bookJJJJ", "notePath": ["rootAAAA", "bookJJJJ"], "title": "Shelf", "notePosition": 43,
                    "type": "book", "mime": ""
                },
                {
                    "isClone": false, "noteId": "webKKKKK", "notePath": ["rootAAAA", "webKKKKK"], "title": "Site", "notePosition": 44,
                    "type": "webView", "mime": "", "attributes": [{ "type": "label", "name": "webViewSrc", "value": "https://example.com" }]
                },
                {
                    "isClone": false, "noteId": "dayGGGG", "notePath": ["rootAAAA", "dayGGGG"], "title": "16 - Wednesday", "notePosition": 50,
                    "type": "text", "mime": "text/html", "format": "html", "dataFileName": "16 - Wednesday.html",
                    "attributes": [{ "type": "label", "name": "dateNote", "value": "2026-12-16" }],
                    "children": [
                        { "isClone": true, "noteId": "textBBBB", "notePath": ["rootAAAA", "dayGGGG", "textBBBB"], "title": "Recipes", "prefix": "Today", "dataFileName": "Recipes.clone.html" }
                    ]
                }
            ]
        },
        { "noImport": true, "dataFileName": "navigation.html" },
        { "noImport": true, "dataFileName": "index.html" },
        { "noImport": true, "dataFileName": "style.css" }]
    }"##).unwrap();
    let path = dir.join("export.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let o = zip::write::SimpleFileOptions::default();
    let mut put = |name: &str, data: &[u8]| {
        z.start_file(name, o).unwrap();
        z.write_all(data).unwrap();
    };
    put("!!!meta.json", meta.to_string().as_bytes());
    put("Home base.html", b"<html><head><title>Home base</title></head><body><div class=\"content\"><h1>Home base</h1><div class=\"ck-content\"><p>Start here. See <a href=\"Home%20base/Recipes.html\">recipes</a> and <a href=\"#root/rootAAAA/missingX\">gone</a>.</p></div></div></body></html>");
    put(
        "Home base/Recipes.html",
        b"<div class=\"ck-content\"><h2>Soup</h2><p><span style=\"color:hsl(0,75%,60%);font-size:20px\">Hot</span> soup.</p>\
          <figure class=\"image\"><img src=\"Recipes_photo.png\" alt=\"Bowl\"></figure>\
          <ul class=\"todo-list\"><li><label class=\"todo-list__label\"><input type=\"checkbox\" checked=\"checked\" disabled=\"disabled\"><span class=\"todo-list__label__description\">Buy leeks</span></label></li></ul>\
          <p>The <a href=\"Script.py\">script</a>.</p><script>alert(1)</script></div>",
    );
    put("Home base/Recipes_photo.png", b"\x89PNG\r\n\x1a\nfake-photo");
    put("Home base/Script.py", b"print('hi')\n");
    put("Home base/Diagram.png", b"\x89PNG\r\n\x1a\nfake-diagram");
    put("Home base/Sketch.json", SKETCH.as_bytes());
    put("Home base/Sketch_canvas-export.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
    put("Home base/Ideas.json", IDEAS.as_bytes());
    put("Home base/Family.json", b"{\"notes\":[]}");
    put("Home base/16 - Wednesday.html", b"<p>A good day.</p>");
    // An HTML export's own pages (noImport): not notes.
    put("navigation.html", b"<ul><li><a href=\"Home%20base.html\">Home base</a></li></ul>");
    put("index.html", b"<frameset></frameset>");
    put("style.css", b"body {}");
    z.finish().unwrap();
    path
}

struct MemSink(std::sync::Mutex<Vec<(String, String, usize)>>);

impl super::trilium::Sink for MemSink {
    fn put(&self, conn: &rusqlite::Connection, note: &str, att: &str, name: &str, mime: &str, data: &mut dyn std::io::Read) -> Result<bool, String> {
        use sha2::Digest;
        let mut buf = Vec::new();
        data.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        if buf.len() as u64 > self.max() {
            return Ok(false);
        }
        let data = buf;
        let sha: String = sha2::Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
        add_attachment(conn, NewAttachment { note, id: Some(att), name, mime, sha256: &sha, size: data.len() as u64, by: "import" }, None, T).map_err(|e| format!("{e:?}"))?;
        self.0.lock().unwrap().push((note.to_string(), name.to_string(), data.len()));
        Ok(true)
    }
    fn max(&self) -> u64 {
        1 << 20
    }
}

#[test]
fn a_trilium_export_is_imported_with_clones_links_tags_and_attachments() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = trilium_zip(dir.path());
    let c = open_test_db();
    let target = note(&c, None, "Imported");
    let sink = MemSink(Default::default());
    let mut seen = Vec::new();
    let (s, root) = super::trilium::import(&c, &path, Some(&target), &sink, &mut |d, t| seen.push((d, t)), T).unwrap();
    assert_eq!(s.notes, 10);
    assert_eq!(s.clones, 1);
    assert_eq!(s.attachments, 6, "the photo, the image note's picture, the canvas data and its picture, the mind map, the relation map");
    assert_eq!(s.unsupported, 5, "canvas, mind map, relation map, collection, web view");
    assert_eq!(s.lossy, 1, "the font size");
    assert_eq!(s.lossy_titles, ["Recipes"]);
    assert_eq!(s.broken_links, 1);
    assert_eq!(s.day_notes, 1);
    assert_eq!(seen.last(), Some(&(11, 11)));
    let root = root.unwrap();
    assert_eq!(titles(&c, Some(&target)), ["Home base"]);
    assert_eq!(titles(&c, Some(&root)), ["Recipes", "Script", "Diagram", "Sketch", "Ideas", "Family", "Shelf", "Site", "16 - Wednesday"]);

    let kids = children(&c, Some(&root)).unwrap();
    let id_of = |t: &str| kids.iter().find(|k| k.note.title == t).unwrap().note.id.clone();
    let (recipes, script, day) = (id_of("Recipes"), id_of("Script"), id_of("16 - Wednesday"));
    // The home page links to Recipes (a relative link), the broken one is text.
    let home = get(&c, &root).unwrap();
    assert_eq!(home.body, format!("Start here. See [recipes](note:{recipes}) and gone.\n"));
    assert_eq!(backlinks(&c, &recipes).unwrap()[0].id, root);
    // Recipes: Markdown with the colour kept, the picture an attachment, the
    // todo a checkbox, the code note linked, no script; its prefix kept.
    let r = get(&c, &recipes).unwrap();
    let att = attachments_of(&c, &recipes).unwrap();
    assert_eq!(att[0].name, "photo.png");
    assert_eq!(
        r.body,
        format!(
            "## Soup\n\n<span style=\"color:hsl(0,75%,60%)\">Hot</span> soup.\n\n![Bowl](attachment:{})\n\n- [x] Buy leeks\n\nThe [script](note:{script}).\n",
            att[0].id
        )
    );
    assert_eq!(kids[0].entry.prefix.as_deref(), Some("Food"));
    assert_eq!(revisions(&c, &recipes).unwrap()[0].format, "html", "the lossy note keeps its original");
    // Labels: a tag, attributes (the relation pointing at the new note).
    assert_eq!(tags_of(&c, std::slice::from_ref(&recipes)).unwrap()[&recipes][0].name, "cooking");
    let attrs = attributes(&c, &recipes).unwrap();
    assert!(attrs.contains(&Attribute { kind: "label".into(), name: "rating".into(), value: "5".into() }));
    assert!(attrs.contains(&Attribute { kind: "relation".into(), name: "seeAlso".into(), value: script.clone() }));
    assert!(attrs.iter().any(|a| a.name == "iconClass"));
    // The code note, hidden from agents.
    let code = get(&c, &script).unwrap();
    assert_eq!((code.kind.as_str(), code.lang.as_deref(), code.body.as_str(), code.hidden), ("code", Some("python"), "print('hi')\n", true));
    // The image note shows its picture; the canvas says what it was.
    let diagram = get(&c, &id_of("Diagram")).unwrap();
    assert!(diagram.body.starts_with("![Diagram](attachment:"));
    // Types not shown yet: the type kept, the content attached verbatim.
    let sketch = get(&c, &id_of("Sketch")).unwrap();
    assert_eq!((sketch.kind.as_str(), sketch.source_type.as_str()), ("text", "canvas"));
    assert!(sketch.body.starts_with("Canvas from Trilium — opens in a later version: [Sketch.excalidraw](attachment:"), "{}", sketch.body);
    let mut kept: Vec<(String, String)> = attachments_of(&c, &sketch.id).unwrap().into_iter().map(|a| (a.name, a.mime)).collect();
    kept.sort();
    assert_eq!(kept, [("Sketch.excalidraw".to_string(), "application/json".to_string()), ("canvas-export.svg".to_string(), "image/svg+xml".to_string())]);
    let stored: HashSet<(String, usize)> = sink.0.lock().unwrap().iter().map(|(_, n, len)| (n.clone(), *len)).collect();
    assert!(stored.contains(&("Sketch.excalidraw".to_string(), SKETCH.len())) && stored.contains(&("Ideas.mindmap.json".to_string(), IDEAS.len())));
    let ideas = get(&c, &id_of("Ideas")).unwrap();
    assert_eq!(ideas.source_type, "mindMap");
    assert!(ideas.body.contains("Mind map from Trilium") && ideas.body.contains("Ideas.mindmap.json"));
    assert_eq!(attachments_of(&c, &id_of("Family")).unwrap()[0].name, "Family.relationmap.json");
    let shelf = get(&c, &id_of("Shelf")).unwrap();
    assert_eq!((shelf.source_type.as_str(), shelf.body.as_str()), ("book", "Collection from Trilium — opens in a later version.\n"));
    let site = get(&c, &id_of("Site")).unwrap();
    assert_eq!(site.source_type, "webView");
    assert!(attributes(&c, &site.id).unwrap().iter().any(|a| a.name == "webViewSrc" && a.value == "https://example.com"));
    assert_eq!(get(&c, &recipes).unwrap().source_type, "text");
    assert_eq!(get(&c, &script).unwrap().source_type, "code");
    // The journal: the calendar root and the day note.
    assert_eq!(journal_root_id(&c).unwrap().as_deref(), Some(root.as_str()));
    assert_eq!(day_note(&c, "2026-12-16").unwrap().unwrap().id, day);
    // The clone: Recipes is below the day too, with its prefix.
    let below_day = children(&c, Some(&day)).unwrap();
    assert_eq!(below_day[0].note.id, recipes);
    assert_eq!(below_day[0].entry.prefix.as_deref(), Some("Today"));
    assert_eq!(below_day[0].places, 2);
}

#[test]
fn not_a_trilium_export_is_refused() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("x.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    z.start_file("a.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    z.finish().unwrap();
    let c = open_test_db();
    let sink = MemSink(Default::default());
    let err = super::trilium::import(&c, &path, None, &sink, &mut |_, _| {}, T).unwrap_err();
    assert!(err.contains("!!!meta.json"), "{err}");
    std::fs::write(&path, b"not a zip").unwrap();
    assert!(super::trilium::import(&c, &path, None, &sink, &mut |_, _| {}, T).is_err());
}

/// Mermaid diagrams and code come through the import, a save and the export
/// byte for byte: `<`, `>`, `&`, `-->` and indentation untouched.
#[test]
fn mermaid_and_code_survive_import_save_and_export_verbatim() {
    const DIAGRAM: &str = "graph TD\n    A[\"a < b & c > d\"] --> B{ok?}\n      B -->|yes| C<br/>end\n\tB -.-> D & E\n";
    let meta = r##"{"formatVersion":2,"files":[{"noteId":"topAAAA1","title":"Diagrams","type":"text","mime":"text/html","format":"html",
        "dataFileName":"Diagrams.html","dirFileName":"Diagrams","children":[
        {"noteId":"merBBBB1","title":"Flow","notePosition":10,"type":"mermaid","mime":"text/mermaid","dataFileName":"Flow.txt"},
        {"noteId":"txtCCCC1","title":"Embedded","notePosition":20,"type":"text","mime":"text/html","format":"html","dataFileName":"Embedded.html"},
        {"noteId":"codDDDD1","title":"As code","notePosition":30,"type":"code","mime":"text/vnd.mermaid","dataFileName":"As code.mermaid"},
        {"noteId":"pyEEEEE1","title":"Script","notePosition":40,"type":"code","mime":"text/x-python","dataFileName":"Script.py"}]}]}"##;
    let escaped = DIAGRAM.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let embedded = format!("<p>Before</p><pre><code class=\"language-mermaid\">{escaped}</code></pre><p>After</p>");
    let python = "if a < b and c > d:\n    print(\"&\")  # --> done\n";
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("m.zip");
    {
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (name, data) in [
            ("!!!meta.json", meta.as_bytes()),
            ("Diagrams.html", b"<p>Top</p>".as_slice()),
            ("Diagrams/Flow.txt", DIAGRAM.as_bytes()),
            ("Diagrams/Embedded.html", embedded.as_bytes()),
            ("Diagrams/As code.mermaid", DIAGRAM.as_bytes()),
            ("Diagrams/Script.py", python.as_bytes()),
        ] {
            z.start_file(name, o).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    let c = open_test_db();
    let sink = MemSink(Default::default());
    let (_, root) = super::trilium::import(&c, &path, None, &sink, &mut |_, _| {}, T).unwrap();
    let root = root.unwrap();
    let kids = children(&c, Some(&root)).unwrap();
    let body = |t: &str| get(&c, &kids.iter().find(|k| k.note.title == t).unwrap().note.id).unwrap();
    let block = format!("```mermaid\n{}\n```\n", DIAGRAM.strip_suffix('\n').unwrap());
    assert_eq!(body("Flow").body, block);
    assert_eq!(body("As code").body, block, "a mermaid code note is a mermaid block");
    assert_eq!(body("As code").kind, "text");
    assert_eq!(body("Embedded").body, format!("Before\n\n{}\nAfter\n", block));
    let py = body("Script");
    assert_eq!((py.kind.as_str(), py.lang.as_deref(), py.body.as_str()), ("code", Some("python"), python));
    // Saved again as they are: unchanged (the sanitiser leaves code alone).
    for t in ["Flow", "Embedded"] {
        let n = body(t);
        let saved = update(&c, &n.id, &NoteChange { body: Some(n.body.clone()), title: Some(format!("{t}!")), if_match: Some(n.etag.clone()), by: "web".into(), ..Default::default() }, T + 1).unwrap();
        assert_eq!(saved.body, n.body, "{t}");
    }
    // The export writes them byte for byte.
    let mut buf = std::io::Cursor::new(Vec::new());
    super::export::write_zip(&c, Some(&root), &|_| None, &mut buf).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(buf.into_inner())).unwrap();
    let read = |zip: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>, name: &str| {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut zip.by_name(name).unwrap(), &mut s).unwrap();
        s
    };
    assert!(read(&mut zip, "Diagrams/Flow!.md").ends_with(&block));
    assert!(read(&mut zip, "Diagrams/Embedded!.md").contains(&block));
    assert!(read(&mut zip, "Diagrams/Script.md").contains(&format!("```python\n{}```\n", python)));
}

#[test]
fn icons_are_emoji_labels_and_trilium_icons_show_as_emoji() {
    let c = open_test_db();
    let a = note(&c, None, "Garden");
    let b = note(&c, None, "Imported");
    let d = note(&c, None, "Plain");
    set_icon(&c, &a, Some(" 🌱 ")).unwrap();
    assert_eq!(attributes(&c, &a).unwrap(), [Attribute { kind: "label".into(), name: ICON.into(), value: "🌱".into() }]);
    // Set again: replaced, not added.
    set_icon(&c, &a, Some("🌻")).unwrap();
    assert_eq!(attributes(&c, &a).unwrap().len(), 1);
    // Family and flag sequences are one icon; text is not.
    for ok in ["👨‍👩‍👧", "🇸🇪", "1️⃣", "❤️"] {
        assert_eq!(clean_icon(ok).as_deref(), Ok(ok));
    }
    for bad in ["", "ab", "<b>", "🌱 🌻", &"🌱".repeat(9)] {
        assert!(clean_icon(bad).is_err(), "{bad}");
    }
    // Trilium's iconClass: a known boxicon is an emoji, an unknown one none.
    add_attribute(&c, &b, &Attribute { kind: "label".into(), name: ICON_CLASS.into(), value: "bx bx-folder".into() }, 0).unwrap();
    add_attribute(&c, &d, &Attribute { kind: "label".into(), name: ICON_CLASS.into(), value: "bx bx-unheard-of".into() }, 0).unwrap();
    let icons = icons_of(&c, &[a.clone(), b.clone(), d.clone()]).unwrap();
    assert_eq!((icons.get(&a).map(String::as_str), icons.get(&b).map(String::as_str), icons.get(&d)), (Some("🌻"), Some("📁"), None));
    assert_eq!(boxicon_emoji("bx bxs-star"), Some("⭐"));
    // An emoji wins over the Trilium icon; removing the icon takes both.
    set_icon(&c, &b, Some("📚")).unwrap();
    assert_eq!(icons_of(&c, std::slice::from_ref(&b)).unwrap()[&b], "📚");
    set_icon(&c, &b, None).unwrap();
    assert!(icons_of(&c, std::slice::from_ref(&b)).unwrap().is_empty());
    assert!(attributes(&c, &b).unwrap().is_empty());
    // Not on a note in the trash.
    trash(&c, &d, T).unwrap();
    assert_eq!(set_icon(&c, &d, Some("🌱")), Err(NotebookError::Trashed));
}

#[test]
fn a_note_from_a_template_copies_text_icon_tags_and_what_is_below() {
    let c = open_test_db();
    crate::db::tags::create_tag(&c, "t1", "Work", "#fff").unwrap();
    let tpl = create(&c, &NewNote { title: "Meeting".into(), body: "## Agenda\n\n![x](attachment:PIC)\n".into(), by: "web".into(), ..Default::default() }, T).unwrap().id;
    add_attachment(&c, NewAttachment { note: &tpl, id: Some("PIC"), name: "x.png", mime: "image/png", sha256: &"ab".repeat(32), size: 10, by: "web" }, None, T).unwrap();
    set_icon(&c, &tpl, Some("📋")).unwrap();
    set_tag(&c, &tpl, "t1", true).unwrap();
    add_attribute(&c, &tpl, &Attribute { kind: "label".into(), name: "status".into(), value: "open".into() }, 5).unwrap();
    set_template(&c, &tpl, Some(true), None).unwrap();
    let notes = note(&c, Some(&tpl), "Notes");
    let actions = note(&c, Some(&tpl), "Actions");
    let deep = note(&c, Some(&notes), "Deep");
    // A note twice below the template (a clone) is a clone in the copy.
    clone_to(&c, &deep, Some(&actions), None, None).unwrap();
    assert_eq!(templates(&c).unwrap().iter().map(|(n, day)| (n.title.as_str(), *day)).collect::<Vec<_>>(), [("Meeting", false)]);

    let work = note(&c, None, "Work");
    let n = create_from_template(&c, &tpl, Some(&work), None, None, "web", T).unwrap();
    assert_eq!(n.title, "Meeting", "titled after the template");
    let attrs = attributes(&c, &n.id).unwrap();
    assert_eq!(icon_of(&attrs).as_deref(), Some("📋"));
    assert!(attrs.iter().any(|a| a.name == "status") && !attrs.iter().any(|a| a.name == TEMPLATE), "{attrs:?}");
    assert_eq!(tags_of(&c, std::slice::from_ref(&n.id)).unwrap()[&n.id][0].name, "Work");
    // Its own attachment (the same blob, used twice), linked from its text.
    let atts = attachments_of(&c, &n.id).unwrap();
    assert_eq!(atts.len(), 1);
    assert_ne!(atts[0].id, "PIC");
    assert_eq!(n.body, format!("## Agenda\n\n![x](attachment:{})\n", atts[0].id));
    let blob: i64 = c.query_row("SELECT refcount FROM file_blobs", [], |r| r.get(0)).unwrap();
    assert_eq!(blob, 2);
    assert_eq!(titles(&c, Some(&n.id)), ["Notes", "Actions"]);
    let kids = children(&c, Some(&n.id)).unwrap();
    let copied_deep = children(&c, Some(&kids[0].note.id)).unwrap();
    assert_eq!(copied_deep[0].note.title, "Deep");
    assert_ne!(copied_deep[0].note.id, deep);
    assert_eq!(children(&c, Some(&kids[1].note.id)).unwrap()[0].note.id, copied_deep[0].note.id, "the clone stays a clone");
    assert!(!templates(&c).unwrap().iter().any(|(t, _)| t.id == n.id), "the copy is no template");
    // The template itself is untouched; a given title wins.
    assert_eq!(titles(&c, Some(&tpl)), ["Notes", "Actions"]);
    let named = create_from_template(&c, &tpl, None, None, Some("Monday"), "web", T).unwrap();
    assert_eq!(named.title, "Monday");
    // A note made from the template inside the template does not copy itself.
    let inside = create_from_template(&c, &tpl, Some(&tpl), None, None, "web", T).unwrap();
    assert_eq!(titles(&c, Some(&inside.id)), ["Notes", "Actions"]);
    assert_eq!(titles(&c, Some(&tpl)), ["Notes", "Actions", "Meeting"]);
    // Off again; a note in the trash is not a template there.
    set_template(&c, &tpl, Some(false), None).unwrap();
    assert!(templates(&c).unwrap().is_empty());
    assert_eq!(create_from_template(&c, "nope", None, None, None, "web", T).map(|_| ()), Err(NotebookError::NotFound));
}

#[test]
fn day_notes_are_made_from_the_day_template() {
    let c = open_test_db();
    let a = create(&c, &NewNote { title: "Day".into(), body: "- [ ] Plan\n".into(), by: "web".into(), ..Default::default() }, T).unwrap().id;
    let b = note(&c, None, "Other day");
    set_icon(&c, &a, Some("📅")).unwrap();
    set_template(&c, &b, None, Some(true)).unwrap();
    // Marking another one takes the mark from the first; both stay templates.
    set_template(&c, &a, None, Some(true)).unwrap();
    assert_eq!(day_template(&c).unwrap().as_deref(), Some(a.as_str()));
    let marked: Vec<(String, bool)> = templates(&c).unwrap().into_iter().map(|(n, d)| (n.title, d)).collect();
    assert_eq!(marked, [("Day".to_string(), true), ("Other day".to_string(), false)]);
    let (d, made) = day_note_or_create(&c, "2026-12-16", "Journal", "web", T).unwrap();
    assert!(made);
    assert_eq!((d.title.as_str(), d.body.as_str()), ("16 - Wednesday", "- [ ] Plan\n"));
    assert_eq!(icons_of(&c, std::slice::from_ref(&d.id)).unwrap()[&d.id], "📅");
    assert_eq!(date_of(&c, &d.id).unwrap().as_deref(), Some("2026-12-16"));
    assert!(!has_label(&c, &d.id, DAY_TEMPLATE).unwrap());
    // Unmarked: plain day notes again.
    set_template(&c, &a, None, Some(false)).unwrap();
    assert_eq!(day_template(&c).unwrap(), None);
    assert!(has_label(&c, &a, TEMPLATE).unwrap());
    let (e, _) = day_note_or_create(&c, "2026-12-17", "Journal", "web", T).unwrap();
    assert_eq!(e.body, "");
}

// ---------------------------------------------------------------------------
// Review fixes: revisions, the trash with clones, the Trilium import's limits
// ---------------------------------------------------------------------------

fn save(c: &rusqlite::Connection, id: &str, body: &str, by: &str, snapshot: Option<&'static str>, at: i64) -> NoteRow {
    let n = get(c, id).unwrap();
    update(c, id, &NoteChange { body: Some(body.into()), if_match: Some(n.etag), by: by.into(), snapshot, ..Default::default() }, at).unwrap()
}

/// Snapshots of an empty body (a note with only its title) and copies of
/// the newest revision only clutter the list (an empty dialog with Restore).
#[test]
fn no_revision_of_an_empty_body_or_of_a_copy_of_the_newest() {
    let c = open_test_db();
    let id = note(&c, None, "Title only");
    update(&c, &id, &NoteChange { title: Some("Renamed".into()), if_match: Some(get(&c, &id).unwrap().etag), by: "web".into(), ..Default::default() }, T).unwrap();
    save(&c, &id, "", "android", None, T + REVISION_INTERVAL + 1);
    save(&c, &id, "first", "web", None, T + 2 * REVISION_INTERVAL);
    assert!(revisions(&c, &id).unwrap().is_empty(), "nothing but empty bodies to keep");
    // A, then B (A kept), back to A at once (no revision), then C later:
    // what is there (A) is the newest revision already.
    save(&c, &id, "B", "web", None, T + 3 * REVISION_INTERVAL);
    save(&c, &id, "first", "web", None, T + 3 * REVISION_INTERVAL + 5);
    save(&c, &id, "C", "web", None, T + 5 * REVISION_INTERVAL);
    assert_eq!(rev_bodies(&c, &id), ["first"]);
    // A restore keeps what is there, as always.
    let rid = revisions(&c, &id).unwrap()[0].id;
    restore_revision(&c, &id, rid, "web", T + 5 * REVISION_INTERVAL + 1).unwrap();
    assert_eq!(rev_bodies(&c, &id), ["C", "first"]);
}

#[test]
fn an_agent_writing_often_makes_one_snapshot_and_a_big_cut_makes_one_too() {
    let c = open_test_db();
    let id = note(&c, None, "Log");
    save(&c, &id, "by hand", "web", None, T);
    // The agent's first write keeps the user's text; its next ones within
    // the interval do not snapshot each time; another token does.
    save(&c, &id, "agent 1", "mcp:t1", Some("agent"), T + 10);
    save(&c, &id, "agent 2", "mcp:t1", Some("agent"), T + 20);
    save(&c, &id, "agent 3", "mcp:t1", Some("agent"), T + 30);
    assert_eq!(rev_bodies(&c, &id), ["by hand"]);
    assert_eq!(revisions(&c, &id).unwrap()[0].reason, "agent");
    save(&c, &id, "agent 4", "mcp:t2", Some("agent"), T + 40);
    assert_eq!(rev_bodies(&c, &id), ["agent 3", "by hand"]);
    // Within the interval, by the same client: a small edit makes none, a
    // save that takes away much (a paragraph deleted by mistake) does.
    let long = "word ".repeat(400);
    save(&c, &id, &long, "web", None, T + 50);
    save(&c, &id, &format!("{long}more"), "web", None, T + 60);
    assert_eq!(revisions(&c, &id).unwrap().len(), 3);
    save(&c, &id, "short", "web", None, T + 70);
    assert_eq!(rev_bodies(&c, &id)[0], format!("{long}more"));
    // The list has sizes, not bodies.
    let list = revisions(&c, &id).unwrap();
    assert!(list.iter().all(|r| r.body.is_empty()));
    assert_eq!(list[0].size, long.len() as i64 + 4);
    assert_eq!(revision(&c, &id, list[0].id).unwrap().size, list[0].size);
}

#[test]
fn conflict_revisions_are_kept_once_and_age_out() {
    let c = open_test_db();
    let id = note(&c, None, "Shared");
    save(&c, &id, "now", "web", None, T);
    let stale = |body: &str, at: i64| match update(&c, &id, &NoteChange { body: Some(body.into()), if_match: Some("old".into()), by: "web".into(), ..Default::default() }, at) {
        Err(NotebookError::Conflict(rid)) => rid,
        other => panic!("{other:?}"),
    };
    // The same stale save sent again (a retry) is one revision.
    let a = stale("from an old tab", T + 1);
    assert_eq!(stale("from an old tab", T + 2), a);
    assert_ne!(stale("edited in the old tab", T + 3), a);
    // A month on, they go (a pinned one stays).
    let old = stale("old one", T + 4);
    pin_revision(&c, &id, old, true).unwrap();
    let conflicts = |c: &rusqlite::Connection| revisions(c, &id).unwrap().into_iter().filter(|r| r.reason == "conflict").count();
    assert_eq!(conflicts(&c), 3);
    maintain(&c, T + CONFLICT_DAYS * 86_400 + 10).unwrap();
    assert_eq!(conflicts(&c), 1);
    // And only the newest ones stay of many.
    for i in 0..(MAX_CONFLICTS + 5) {
        stale(&format!("try {i}"), T + 100 + i as i64);
    }
    maintain(&c, T + 200).unwrap();
    assert_eq!(conflicts(&c), MAX_CONFLICTS + 1, "the newest twenty and the pinned one");
}

/// K is below P and Q. Q goes to the trash (K stays: it is below P), then P
/// (taking K along). Restoring Q brings K back too: it has a place again.
#[test]
fn restoring_brings_back_a_clone_another_trash_entry_took_along() {
    let c = open_test_db();
    let p = note(&c, None, "P");
    let q = note(&c, None, "Q");
    let k = note(&c, Some(&p), "K");
    let below_k = note(&c, Some(&k), "Below K");
    clone_to(&c, &k, Some(&q), None, None).unwrap();
    trash(&c, &q, T).unwrap();
    assert!(get(&c, &k).unwrap().trashed_at.is_none());
    let gone = trash(&c, &p, T + 1).unwrap();
    assert!(gone.contains(&k) && gone.contains(&below_k));
    let back = restore(&c, &q).unwrap();
    assert!(back.contains(&k) && back.contains(&below_k), "{back:?}");
    assert_eq!(titles(&c, Some(&q)), ["K"]);
    assert_eq!(titles(&c, Some(&k)), ["Below K"]);
    // Emptying P's entry no longer takes K.
    empty_trash(&c, Some(std::slice::from_ref(&p))).unwrap();
    assert!(get(&c, &k).unwrap().trashed_at.is_none());
    assert!(get(&c, &p).is_err());
}

fn zip_of(dir: &std::path::Path, entries: &[(&str, &[u8])]) -> std::path::PathBuf {
    let path = dir.join("t.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let o = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        z.start_file(*name, o).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
    path
}

/// Two notes naming the same file: read once (the first note's); two
/// notes' attachments on the same path no longer collide on one id.
#[test]
fn a_file_named_by_two_notes_is_read_once() {
    let meta = r##"{"files":[
        {"noteId":"a1","title":"One","type":"text","format":"html","dataFileName":"Same.html",
         "attachments":[{"attachmentId":"x1","title":"pic.png","role":"image","mime":"image/png","dataFileName":"pic.png"}]},
        {"noteId":"a2","title":"Two","type":"text","format":"html","dataFileName":"Same.html",
         "attachments":[{"attachmentId":"x2","title":"pic.png","role":"image","mime":"image/png","dataFileName":"pic.png"}]}]}"##;
    let dir = tempfile::TempDir::new().unwrap();
    let path = zip_of(dir.path(), &[("!!!meta.json", meta.as_bytes()), ("Same.html", b"<p>Shared</p>"), ("pic.png", b"\x89PNG\r\n\x1a\nx")]);
    let c = open_test_db();
    let sink = MemSink(Default::default());
    let (s, _) = super::trilium::import(&c, &path, None, &sink, &mut |_, _| {}, T).unwrap();
    assert_eq!((s.notes, s.attachments, s.skipped), (2, 1, 2), "{s:?}");
    let kids = children(&c, None).unwrap();
    let body = |t: &str| get(&c, &kids.iter().find(|k| k.note.title == t).unwrap().note.id).unwrap().body;
    assert_eq!((body("One").as_str(), body("Two").as_str()), ("Shared\n", ""));
}

#[test]
fn attachment_names_and_types_from_the_zip_are_cleaned() {
    let meta = r##"{"files":[{"noteId":"a1","title":"N","type":"text","format":"html","dataFileName":"N.html",
        "attachments":[
          {"attachmentId":"x1","title":"../../etc/pass\u0000wd.txt","role":"file","mime":"text/plain; charset=utf-8","dataFileName":"a.txt"},
          {"attachmentId":"x2","title":"b.pdf","role":"file","mime":"application/pdf\r\nX-Evil: 1","dataFileName":"b.pdf"}]}]}"##;
    let dir = tempfile::TempDir::new().unwrap();
    let path = zip_of(dir.path(), &[("!!!meta.json", meta.as_bytes()), ("N.html", b"<p>x</p>"), ("a.txt", b"hi"), ("b.pdf", b"%PDF-1.4")]);
    let c = open_test_db();
    let sink = MemSink(Default::default());
    let (_, root) = super::trilium::import(&c, &path, None, &sink, &mut |_, _| {}, T).unwrap();
    let mut atts: Vec<(String, String)> = attachments_of(&c, &root.unwrap()).unwrap().into_iter().map(|a| (a.name, a.mime)).collect();
    atts.sort();
    assert!(atts.iter().all(|(n, _)| !n.contains('/') && !n.contains('\0')), "{atts:?}");
    assert_eq!(atts[0].1, "text/plain", "{atts:?}");
    assert_eq!(atts[1], ("b.pdf".to_string(), "application/pdf".to_string()), "a type with a line break in it is guessed from the name");
}

/// A note whose text is over the body limit comes without it, and without
/// a revision holding the (as large) original.
#[test]
fn an_oversized_note_keeps_no_original() {
    let meta = r##"{"files":[{"noteId":"a1","title":"Huge","type":"text","format":"html","dataFileName":"Huge.html"}]}"##;
    let html = format!("<p><span style=\"font-size:20px\">big</span></p><p>{}</p>", "a".repeat(crate::notebook::MAX_BODY + 10));
    let dir = tempfile::TempDir::new().unwrap();
    let path = zip_of(dir.path(), &[("!!!meta.json", meta.as_bytes()), ("Huge.html", html.as_bytes())]);
    let c = open_test_db();
    let sink = MemSink(Default::default());
    let (s, root) = super::trilium::import(&c, &path, None, &sink, &mut |_, _| {}, T).unwrap();
    let root = root.unwrap();
    assert_eq!(s.skipped, 1);
    assert_eq!(get(&c, &root).unwrap().body, "");
    assert!(revisions(&c, &root).unwrap().is_empty());
}

#[test]
fn an_import_unpacks_within_its_budget_and_meta_entries_are_counted() {
    let meta = r##"{"files":[{"noteId":"a1","title":"N","type":"text","format":"html","dataFileName":"N.html"}]}"##;
    let dir = tempfile::TempDir::new().unwrap();
    let zeros = vec![b'0'; 100_000];
    let path = zip_of(dir.path(), &[("!!!meta.json", meta.as_bytes()), ("N.html", b"<p>x</p>"), ("pad.bin", &zeros)]);
    let c = open_test_db();
    let sink = MemSink(Default::default());
    let err = super::trilium::import_within(&c, &path, None, &sink, &mut |_, _| {}, T, 50_000).unwrap_err();
    assert!(err.contains("unpacks to"), "{err}");
    assert!(super::trilium::import_within(&c, &path, None, &sink, &mut |_, _| {}, T, 200_000).is_ok());
    assert!(super::trilium::budget_for(1) >= 1 << 30);
    // A !!!meta.json of many empty entries stops at the limit.
    let many = format!("{{\"files\":[{}{{}}]}}", "{},".repeat(10));
    assert_eq!(super::trilium::parse_meta(many.as_bytes(), 11).unwrap().files.len(), 11);
    let err = super::trilium::parse_meta(many.as_bytes(), 10).unwrap_err();
    assert!(err.contains("too many"), "{err}");
    let nested = r#"{"files":[{"children":[{},{}],"attributes":[{}]}]}"#;
    assert!(super::trilium::parse_meta(nested.as_bytes(), 4).is_ok());
    assert!(super::trilium::parse_meta(nested.as_bytes(), 3).is_err());
    assert!(super::trilium::parse_meta(r#"{"files":null}"#.as_bytes(), 0).is_ok());
}

/// The job counts as running from the moment it is made (its upload is
/// still coming in): a look at the jobs meanwhile does not end it.
#[test]
fn an_import_job_counts_as_running_from_the_start() {
    let c = open_test_db();
    let user = "a".repeat(64);
    let id = super::trilium::create_job(&c, &user, "x.zip", None, T).unwrap().unwrap();
    assert_eq!(super::trilium::job(&c, &user, id).unwrap().unwrap().state, "running");
    assert_eq!(super::trilium::create_job(&c, &user, "y.zip", None, T).unwrap(), None, "one at a time");
    assert!(!super::trilium::delete_job(&c, &user, id).unwrap(), "a running job stays");
}
