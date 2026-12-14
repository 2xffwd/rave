use super::*;
use crate::db::filters::{CreateFilterRule, FilterAction, FilterCondition};
use crate::db::pool::open_test_db;

const NOW: i64 = 1_800_000_000;

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Files mail from `sender` into `target` `n` times, a day apart, ending at `end`.
fn file(conn: &Connection, sender: &str, kind: Kind, target: &str, n: usize, end: i64) {
    for i in (0..n).rev() {
        record(conn, &s(&[sender]), kind, target, end - i as i64 * DAY).unwrap();
    }
}

fn keys(c: &[Candidate]) -> Vec<(&str, bool)> {
    c.iter().map(|c| (c.suggestion.key.as_str(), c.suggestion.by_domain)).collect()
}

fn rule(conditions: Vec<(&str, &str, &str)>, action: (&str, &str)) -> CreateFilterRule {
    CreateFilterRule {
        name: "r".into(),
        enabled: true,
        priority: 0,
        conditions: conditions
            .into_iter()
            .map(|(f, o, v)| FilterCondition { field: f.into(), op: o.into(), value: v.into() })
            .collect(),
        match_mode: "all".into(),
        actions: vec![FilterAction { action_type: action.0.into(), action_value: Some(action.1.into()) }],
        stop_processing: false,
    }
}

#[test]
fn freemail_domains_are_known() {
    for d in ["gmail.com", "GoogleMail.com", "hotmail.se", "hotmail.co.uk", "live.com", "yahoo.co.jp", "outlook.com", "gmx.de", "web.de", "proton.me", "icloud.com"] {
        assert!(is_freemail(d), "{d}");
    }
    for d in ["example.com", "hotmailer.com", "mygmail.com", "shop.example.se", "live", "yahoo"] {
        assert!(!is_freemail(d), "{d}");
    }
}

#[test]
fn sender_and_domain_needs_an_address() {
    assert_eq!(sender_and_domain(" News@Shop.Example.com "), Some(("news@shop.example.com".into(), "shop.example.com".into())));
    assert_eq!(sender_and_domain("<a@b.se>"), Some(("a@b.se".into(), "b.se".into())));
    assert_eq!(sender_and_domain("no address"), None);
    assert_eq!(sender_and_domain("@example.com"), None);
    assert_eq!(sender_and_domain("a@localhost"), None);
}

#[test]
fn one_request_counts_once_per_sender() {
    let conn = open_test_db();
    record(&conn, &s(&["a@shop.example", "A@shop.example", "b@shop.example"]), Kind::Folder, "Shop", NOW).unwrap();
    let times: Vec<String> = conn
        .prepare("SELECT times FROM filter_learning ORDER BY sender")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(times, vec![NOW.to_string(), NOW.to_string()]);
}

#[test]
fn three_times_to_the_same_folder_suggests_the_sender() {
    let conn = open_test_db();
    file(&conn, "news@shop.example", Kind::Folder, "Shop", 2, NOW);
    assert!(candidates(&conn, &s(&["news@shop.example"]), Kind::Folder, "Shop", NOW).unwrap().is_empty());
    file(&conn, "news@shop.example", Kind::Folder, "Shop", 1, NOW);
    let c = candidates(&conn, &s(&["news@shop.example"]), Kind::Folder, "Shop", NOW).unwrap();
    assert_eq!(keys(&c), vec![("news@shop.example", false)]);
    assert_eq!(c[0].suggestion.count, 3);
    assert_eq!(c[0].suggestion.kind, "folder");
    assert_eq!(c[0].suggestion.target, "Shop");
}

#[test]
fn only_the_last_30_days_count() {
    let conn = open_test_db();
    file(&conn, "news@shop.example", Kind::Folder, "Shop", 2, NOW - 40 * DAY);
    file(&conn, "news@shop.example", Kind::Folder, "Shop", 2, NOW);
    assert!(candidates(&conn, &s(&["news@shop.example"]), Kind::Folder, "Shop", NOW).unwrap().is_empty());
}

#[test]
fn under_80_percent_to_one_place_is_no_pattern() {
    let conn = open_test_db();
    file(&conn, "news@shop.example", Kind::Folder, "Shop", 3, NOW);
    file(&conn, "news@shop.example", Kind::Folder, "Receipts", 1, NOW - DAY / 2);
    // 3 of 4 = 75 %.
    assert!(candidates(&conn, &s(&["news@shop.example"]), Kind::Folder, "Shop", NOW).unwrap().is_empty());
    file(&conn, "news@shop.example", Kind::Folder, "Shop", 1, NOW);
    // 4 of 5 = 80 %.
    assert_eq!(keys(&candidates(&conn, &s(&["news@shop.example"]), Kind::Folder, "Shop", NOW).unwrap()), vec![("news@shop.example", false)]);
}

#[test]
fn folders_and_tags_are_counted_apart() {
    let conn = open_test_db();
    file(&conn, "news@shop.example", Kind::Folder, "Shop", 3, NOW);
    file(&conn, "news@shop.example", Kind::Tag, "tag-1", 3, NOW);
    assert_eq!(keys(&candidates(&conn, &s(&["news@shop.example"]), Kind::Folder, "Shop", NOW).unwrap()).len(), 1);
    let c = candidates(&conn, &s(&["news@shop.example"]), Kind::Tag, "tag-1", NOW).unwrap();
    assert_eq!(keys(&c), vec![("news@shop.example", false)]);
    assert_eq!(c[0].suggestion.kind, "tag");
}

#[test]
fn a_domain_needs_two_senders() {
    let conn = open_test_db();
    file(&conn, "a@corp.example", Kind::Folder, "Corp", 3, NOW);
    assert_eq!(keys(&candidates(&conn, &s(&["a@corp.example"]), Kind::Folder, "Corp", NOW).unwrap()), vec![("a@corp.example", false)]);
    file(&conn, "b@corp.example", Kind::Folder, "Corp", 1, NOW);
    let c = candidates(&conn, &s(&["b@corp.example"]), Kind::Folder, "Corp", NOW).unwrap();
    // The domain first; b alone has filed once only.
    assert_eq!(keys(&c), vec![("corp.example", true)]);
    assert_eq!(c[0].suggestion.sender, "b@corp.example");
    assert_eq!(c[0].suggestion.count, 4);
    assert_eq!(c[0].senders, s(&["a@corp.example", "b@corp.example"]));
    // Filed by a: the domain, then a.
    let c = candidates(&conn, &s(&["a@corp.example"]), Kind::Folder, "Corp", NOW).unwrap();
    assert_eq!(keys(&c), vec![("corp.example", true), ("a@corp.example", false)]);
}

#[test]
fn a_domain_whose_senders_go_different_ways_is_no_pattern() {
    let conn = open_test_db();
    file(&conn, "a@corp.example", Kind::Folder, "Corp", 3, NOW);
    file(&conn, "b@corp.example", Kind::Folder, "Corp", 1, NOW);
    file(&conn, "c@corp.example", Kind::Folder, "Other", 3, NOW);
    let c = candidates(&conn, &s(&["a@corp.example"]), Kind::Folder, "Corp", NOW).unwrap();
    assert_eq!(keys(&c), vec![("a@corp.example", false)]);
}

#[test]
fn never_a_webmail_domain() {
    let conn = open_test_db();
    file(&conn, "alice@gmail.com", Kind::Folder, "Friends", 3, NOW);
    file(&conn, "bob@gmail.com", Kind::Folder, "Friends", 3, NOW);
    let c = candidates(&conn, &s(&["bob@gmail.com"]), Kind::Folder, "Friends", NOW).unwrap();
    assert_eq!(keys(&c), vec![("bob@gmail.com", false)]);
}

#[test]
fn dismissed_and_paused_keys_are_not_offered() {
    let conn = open_test_db();
    file(&conn, "a@corp.example", Kind::Folder, "Corp", 3, NOW);
    file(&conn, "b@corp.example", Kind::Folder, "Corp", 3, NOW);
    let all = || candidates(&conn, &s(&["a@corp.example"]), Kind::Folder, "Corp", NOW).unwrap();
    assert_eq!(keys(&all()), vec![("corp.example", true), ("a@corp.example", false)]);

    // Shown: paused for a week.
    mark_shown(&conn, "corp.example", NOW).unwrap();
    assert_eq!(keys(&all()), vec![("a@corp.example", false)]);
    assert!(dismissed(&conn).unwrap().is_empty(), "a pause is not a dismissal");
    let later = NOW + PAUSE_DAYS * DAY;
    assert_eq!(candidates(&conn, &s(&["a@corp.example"]), Kind::Folder, "Corp", later).unwrap().len(), 2);

    // Not for this domain: the sender may still be offered.
    dismiss(&conn, "Corp.Example", NOW).unwrap();
    assert_eq!(keys(&all()), vec![("a@corp.example", false)]);
    // Not for this sender: nothing for it, not even its domain.
    undismiss(&conn, "corp.example").unwrap();
    dismiss(&conn, "a@corp.example", NOW + 1).unwrap();
    assert!(all().is_empty());
    assert_eq!(dismissed(&conn).unwrap(), vec![DismissedSender { key: "a@corp.example".into(), at: NOW + 1 }]);
    // Showing it again does not lift a dismissal.
    mark_shown(&conn, "a@corp.example", NOW).unwrap();
    assert_eq!(dismissed(&conn).unwrap().len(), 1);
    assert!(undismiss(&conn, "a@corp.example").unwrap());
    assert!(!undismiss(&conn, "a@corp.example").unwrap());
    assert_eq!(all().len(), 2);
}

#[test]
fn an_existing_filter_covers_the_suggestion() {
    let conn = open_test_db();
    file(&conn, "a@corp.example", Kind::Folder, "Corp", 3, NOW);
    file(&conn, "b@corp.example", Kind::Folder, "Corp", 3, NOW);
    let c = candidates(&conn, &s(&["a@corp.example"]), Kind::Folder, "Corp", NOW).unwrap();
    let list = |conn: &Connection| crate::db::filters::list_filters(conn).unwrap();

    // Same sender, another folder: no.
    crate::db::filters::create_filter(&conn, &rule(vec![("from", "contains", "a@corp.example")], ("move", "Other"))).unwrap();
    assert_eq!(pick(c.clone(), &list(&conn)).unwrap().key, "corp.example");
    // A negated condition does not file the sender's mail.
    crate::db::filters::create_filter(&conn, &rule(vec![("from", "not_contains", "a@corp.example")], ("move", "Corp"))).unwrap();
    assert_eq!(pick(c.clone(), &list(&conn)).unwrap().key, "corp.example");
    // The sender's own rule covers the sender, not the domain.
    crate::db::filters::create_filter(&conn, &rule(vec![("from", "contains", "a@corp.example")], ("move", "Corp"))).unwrap();
    let rules = list(&conn);
    assert!(!covered(&rules, &c[0]));
    assert!(covered(&rules, &c[1]));
    assert_eq!(pick(c.clone(), &rules).unwrap().key, "corp.example");
    // A domain rule covers both.
    crate::db::filters::create_filter(&conn, &rule(vec![("from", "domain_equals", "corp.example")], ("move", "Corp"))).unwrap();
    assert_eq!(pick(c.clone(), &list(&conn)), None);

    // Tags: by tag id.
    file(&conn, "n@news.example", Kind::Tag, "tag-1", 3, NOW);
    let t = candidates(&conn, &s(&["n@news.example"]), Kind::Tag, "tag-1", NOW).unwrap();
    crate::db::filters::create_filter(&conn, &rule(vec![("from", "contains", "n@news.example")], ("tag", "tag-2"))).unwrap();
    assert!(pick(t.clone(), &list(&conn)).is_some());
    crate::db::filters::create_filter(&conn, &rule(vec![("from", "equals", "N@news.example")], ("tag", "tag-1"))).unwrap();
    assert!(pick(t, &list(&conn)).is_none());
}

#[test]
fn old_counts_are_pruned() {
    let conn = open_test_db();
    record(&conn, &s(&["old@shop.example"]), Kind::Folder, "Shop", NOW - 100 * DAY).unwrap();
    record(&conn, &s(&["a@shop.example"]), Kind::Folder, "Shop", NOW - 95 * DAY).unwrap();
    record(&conn, &s(&["a@shop.example"]), Kind::Folder, "Shop", NOW).unwrap();
    let rows: Vec<(String, String)> = conn
        .prepare("SELECT sender, times FROM filter_learning ORDER BY sender")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    // The untouched sender's row is gone, the other keeps only its recent time.
    assert_eq!(rows, vec![("a@shop.example".to_string(), NOW.to_string())]);

    // Times are capped per row.
    for i in 0..60 {
        record(&conn, &s(&["a@shop.example"]), Kind::Folder, "Shop", NOW + i).unwrap();
    }
    let times: String = conn.query_row("SELECT times FROM filter_learning", [], |r| r.get(0)).unwrap();
    assert_eq!(times.split(',').count(), 50);
    assert!(times.ends_with(&(NOW + 59).to_string()));

    // Pauses end.
    mark_shown(&conn, "a@shop.example", NOW).unwrap();
    prune(&conn, NOW + PAUSE_DAYS * DAY).unwrap();
    let paused: i64 = conn.query_row("SELECT COUNT(*) FROM filter_suggestion_muted", [], |r| r.get(0)).unwrap();
    assert_eq!(paused, 0);
}

#[test]
fn turning_suggestions_off_forgets_the_counts() {
    let conn = open_test_db();
    assert!(enabled(&conn).unwrap());
    file(&conn, "a@shop.example", Kind::Folder, "Shop", 3, NOW);
    set_enabled(&conn, false).unwrap();
    assert!(!enabled(&conn).unwrap());
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM filter_learning", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
    set_enabled(&conn, true).unwrap();
    assert!(enabled(&conn).unwrap());
}

#[test]
fn standard_folders_are_not_filing() {
    let conn = open_test_db();
    for (name, flags) in [("INBOX", ""), ("Archive", ""), ("Trash", ""), ("Junk", ""), ("Sent", ""), ("Gesendet", "\\Sent"), ("Receipts", ""), ("Work/Clients", "")] {
        crate::db::folders::upsert_folder(
            &conn,
            crate::db::folders::UpsertFolderParams {
                name,
                delimiter: Some("/"),
                parent: None,
                flags_csv: flags,
                is_subscribed: true,
                total_count: 0,
                unread_count: 0,
                uid_validity: 0,
                highest_modseq: 0,
            },
        )
        .unwrap();
    }
    for f in ["INBOX", "Archive", "Trash", "Junk", "Sent", "Gesendet", "[Gmail]/All Mail"] {
        assert!(!is_filing_folder(&conn, f).unwrap(), "{f}");
    }
    for f in ["Receipts", "Work/Clients"] {
        assert!(is_filing_folder(&conn, f).unwrap(), "{f}");
    }
}
