use super::*;
use crate::db::pool::open_test_db;

fn admin(ids: &[&str]) -> Scope {
    Scope { direct: ids.iter().map(|id| TrustedId { id: id.to_string(), by: TrustedBy::Admin }).collect(), fetched: None }
}

fn gmail_scope() -> Scope {
    Scope {
        direct: vec![TrustedId { id: "mx.example.com".into(), by: TrustedBy::Admin }],
        fetched: Some(FetchedScope {
            account_id: 7,
            name: "Gmail".into(),
            trusted: provider_ids("google", "imap.gmail.com").into_iter().map(|id| TrustedId { id, by: TrustedBy::Provider }).collect(),
        }),
    }
}

const DMARC_FAIL: &str = "Return-Path: <bob@example.org>\r\n\
Authentication-Results: mx.example.com;\r\n\
\tdkim=fail (signature did not verify) header.d=example.org;\r\n\
\tspf=fail smtp.mailfrom=example.org;\r\n\
\tdmarc=fail (p=reject) header.from=example.org\r\n\
Received: from relay.example.net (relay.example.net [192.0.2.7])\r\n\
\tby mx.example.com with ESMTPS id abc\r\n\
Authentication-Results: mx.example.com; dkim=pass header.d=example.org; dmarc=pass header.from=example.org\r\n\
From: Bob <bob@example.org>\r\n\
Subject: Hello\r\n";

#[test]
fn the_newest_header_of_a_trusted_server_is_read() {
    let sel = select(DMARC_FAIL, &admin(&["mx.example.com"]));
    assert!(sel.checked);
    assert_eq!(sel.trusted_by, Some(TrustedBy::Admin));
    assert_eq!(sel.authserv_id.as_deref(), Some("mx.example.com"));
    // The forged "pass" further down (written by the sender) is ignored.
    assert_eq!(sel.results.dmarc.as_ref().unwrap().result, Outcome::Fail);
    assert_eq!(sel.results.dkim[0].result, Outcome::Fail);
    let w = warnings("Bob", "bob@example.org", &sel, &Known::default());
    assert_eq!(w, vec![TrustWarning::DmarcFail { domain: Some("example.org".into()) }]);
}

#[test]
fn nothing_is_believed_without_trust() {
    let sel = select(DMARC_FAIL, &Scope::default());
    assert!(!sel.checked);
    assert_eq!(sel.candidate.as_deref(), Some("mx.example.com"));
    assert!(sel.results.dmarc.is_none());
    // No DMARC warning from a header nobody vouches for.
    assert!(warnings("Bob", "bob@example.org", &sel, &Known::default()).is_empty());
}

#[test]
fn only_the_topmost_header_counts() {
    // The receiving server wrote none: the topmost is the sender's own, and a
    // header naming the trusted server below it is not looked at.
    let raw = "Authentication-Results: spoof.example.net; dmarc=pass header.from=example.org\r\n\
               Authentication-Results: mx.example.com; dmarc=pass header.from=example.org\r\n\
               From: alice@example.org\r\n";
    let sel = select(raw, &admin(&["mx.example.com"]));
    assert!(!sel.checked);
    assert_eq!(sel.candidate.as_deref(), Some("spoof.example.net"));
    // No header at all.
    let sel = select("From: alice@example.org\r\nSubject: x\r\n", &admin(&["mx.example.com"]));
    assert_eq!(sel, Selection::default());
}

#[test]
fn same_registrable_domain_matches() {
    let raw = "Authentication-Results: mx2.example.com; dmarc=pass header.from=example.org\r\n";
    assert!(select(raw, &admin(&["mx1.example.com"])).checked);
    assert!(!select(raw, &admin(&["mx1.example.net"])).checked);
    assert!(id_matches(Some("MX.Example.com"), "mx.example.com"));
    assert!(!id_matches(None, "mx.example.com"));
    assert!(id_matches(None, ""));
    assert!(!id_matches(Some("mx.example.com"), ""));
}

const FETCHED: &str = "Return-Path: <alice@example.com>\r\n\
Delivered-To: alice@example.com\r\n\
X-Rave-Fetched-From: Gmail\r\n\
Delivered-To: alice@gmail.example\r\n\
Received: by 2002:a05::1 with SMTP id x\r\n\
ARC-Authentication-Results: i=1; mx.google.com; dkim=pass header.d=example.org\r\n\
Authentication-Results: mx.google.com;\r\n\
\tdkim=pass header.i=@example.org header.s=s1 header.b=AbC;\r\n\
\tspf=pass (google.com: domain of bob@example.org designates 192.0.2.1 as permitted sender) smtp.mailfrom=bob@example.org;\r\n\
\tdmarc=pass (p=NONE sp=NONE dis=NONE) header.from=example.org\r\n\
From: Bob <bob@example.org>\r\n";

#[test]
fn fetched_mail_reads_the_source_servers_header() {
    let sel = select(FETCHED, &gmail_scope());
    assert!(sel.checked);
    assert_eq!(sel.trusted_by, Some(TrustedBy::Provider));
    assert_eq!(sel.via_account.as_deref(), Some("Gmail"));
    assert_eq!(sel.account_id, Some(7));
    assert_eq!(sel.results.dmarc.as_ref().unwrap().result, Outcome::Pass);
    assert_eq!(sel.results.dkim[0].domain.as_deref(), Some("example.org"));
    assert_eq!(sel.results.spf.as_ref().unwrap().domain.as_deref(), Some("example.org"));
}

#[test]
fn fetched_mail_needs_the_ledger() {
    // The same headers without a confirmed fetch account (a sender wrote the
    // X-Rave-Fetched-From line): the direct rule, Google not trusted there.
    let mut scope = gmail_scope();
    scope.fetched = None;
    let sel = select(FETCHED, &scope);
    assert!(!sel.checked);
    assert_eq!(sel.candidate.as_deref(), Some("mx.google.com"));
    assert_eq!(sel.account_id, None);
}

#[test]
fn a_header_above_the_fetch_line_means_direct_mail() {
    let raw = format!("Authentication-Results: mx.example.com; dmarc=fail header.from=example.org\r\n{FETCHED}");
    let sel = select(&raw, &gmail_scope());
    assert!(sel.checked);
    assert_eq!(sel.trusted_by, Some(TrustedBy::Admin));
    assert_eq!(sel.via_account, None);
    assert_eq!(sel.results.dmarc.unwrap().result, Outcome::Fail);
}

#[test]
fn microsoft_headers_without_an_id() {
    let raw = "X-Rave-Fetched-From: Work\r\n\
               Authentication-Results: spf=pass (sender IP is 192.0.2.1) smtp.mailfrom=example.org; dkim=pass (signature was verified) header.d=example.org;dmarc=pass action=none header.from=example.org;compauth=pass reason=100\r\n\
               From: bob@example.org\r\n\
               X-MS-Exchange-Organization-AuthAs: Anonymous\r\n";
    let scope = Scope {
        direct: vec![],
        fetched: Some(FetchedScope {
            account_id: 3,
            name: "Work".into(),
            trusted: provider_ids("microsoft", "outlook.office365.com").into_iter().map(|id| TrustedId { id, by: TrustedBy::Provider }).collect(),
        }),
    };
    let sel = select(raw, &scope);
    assert!(sel.checked);
    assert_eq!(sel.authserv_id, None);
    assert_eq!(sel.results.dmarc.unwrap().result, Outcome::Pass);
    assert!(provider_ids("password", "imap.example.com").is_empty());
}

fn known() -> Known {
    Known {
        own_domains: ["example.com".to_string()].into(),
        own_addresses: ["alice@example.com".to_string()].into(),
        correspondent_domains: Arc::new(["example.org".to_string(), "example.net".to_string()].into()),
        name_contacts: vec![],
        written_to_sender: false,
    }
}

#[test]
fn a_known_contact_shows_nothing_extra() {
    let mut k = known();
    k.name_contacts = vec!["bob@example.org".into()];
    let sel = select(FETCHED, &gmail_scope());
    assert!(warnings("Bob", "bob@example.org", &sel, &k).is_empty());
    let t = evaluate(FETCHED, "Bob", "bob@example.org", &gmail_scope(), &k);
    assert!(t.checked && t.warnings.is_empty());
}

#[test]
fn mail_claiming_to_be_from_the_user_is_evaluated() {
    // A forged "from yourself" (extortion spam): the trusted server's DMARC
    // fail shows, as for anyone else.
    let raw = "Authentication-Results: mx.example.com; spf=fail smtp.mailfrom=example.com; dmarc=fail header.from=example.com\r\n\
               From: Alice <alice@example.com>\r\n";
    let t = evaluate(raw, "Alice", "Alice@Example.com", &admin(&["mx.example.com"]), &known());
    assert!(t.checked);
    assert_eq!(t.warnings, vec![TrustWarning::DmarcFail { domain: Some("example.com".into()) }]);
    // Without a trusted server: not checked (shown so).
    let t = evaluate(raw, "Alice", "alice@example.com", &Scope::default(), &known());
    assert!(!t.checked && t.warnings.is_empty());
}

#[test]
fn look_alike_domains() {
    let sel = Selection::default();
    assert_eq!(
        warnings("PayPal", "service@paypa1.com", &sel, &known()),
        vec![TrustWarning::LookalikeDomain { domain: "paypa1.com".into(), like: Some("paypal.com".into()), reason: LookalikeReason::Homoglyph }]
    );
    assert_eq!(
        warnings("Bob", "bob@exarnple.org", &sel, &known()),
        vec![TrustWarning::LookalikeDomain { domain: "exarnple.org".into(), like: Some("example.org".into()), reason: LookalikeReason::Homoglyph }]
    );
    assert_eq!(
        warnings("Bob", "bob@exampel.net", &sel, &known()),
        vec![TrustWarning::LookalikeDomain { domain: "exampel.net".into(), like: Some("example.net".into()), reason: LookalikeReason::OneEdit }]
    );
    // A subdomain of a known domain is that domain.
    assert!(warnings("Bob", "bob@mail.example.org", &sel, &known()).is_empty());
    // Someone new and unlike anyone.
    assert!(warnings("Carol", "carol@unrelated.example", &sel, &known()).is_empty());
}

#[test]
fn display_names_that_pretend() {
    let sel = Selection::default();
    // Another address in the name.
    assert_eq!(
        warnings("bob@example.org", "x@unrelated.example", &sel, &known()),
        vec![TrustWarning::NameShowsAddress { address: "bob@example.org".into() }]
    );
    // Its own address in the name is fine.
    assert!(warnings("x@unrelated.example", "x@unrelated.example", &sel, &known()).is_empty());
    // A contact's name from another address.
    let mut k = known();
    k.name_contacts = vec!["bob@example.org".into()];
    assert_eq!(
        warnings("Bob", "bob@unrelated.example", &sel, &k),
        vec![TrustWarning::NameMatchesContact { contact: "bob@example.org".into() }]
    );
    // ... unless the user writes to that address too.
    k.written_to_sender = true;
    assert!(warnings("Bob", "bob@unrelated.example", &sel, &k).is_empty());
    // The user's own domain in the name.
    assert_eq!(
        warnings("example.com IT support", "it@unrelated.example", &sel, &known()),
        vec![TrustWarning::NameMentionsOwnDomain { domain: "example.com".into() }]
    );
    assert!(warnings("notexample.com news", "it@unrelated.example", &sel, &known()).is_empty());
    assert!(warnings("example.com IT support", "it@example.com", &sel, &known()).is_empty());
}

#[test]
fn id_lists() {
    assert_eq!(parse_id_list(" MX.example.com, mx2.example.com  mail.example.com,,"), vec!["mx.example.com", "mx2.example.com", "mail.example.com"]);
    assert!(parse_id_list("").is_empty());
}

// --- The database side ------------------------------------------------------

fn add_fetch_account(conn: &Connection, name: &str, auth: &str, host: &str) -> i64 {
    conn.execute(
        "INSERT INTO fetch_accounts (name, host, username, auth, password_enc, created_at, updated_at) VALUES (?1, ?2, 'alice', ?3, x'00', 0, 0)",
        params![name, host, auth],
    )
    .unwrap();
    conn.last_insert_rowid()
}

/// The trust token of the ledger rows `add_ledger` writes.
const TOK: &str = "0123456789abcdef0123456789abcdef";

fn add_ledger(conn: &Connection, account: i64, key: &str, result: &str) {
    conn.execute(
        "INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result, trust_token) VALUES (?1, 'INBOX', 1, 1, ?2, 1, 0, ?3, ?4)",
        params![account, key, result, TOK],
    )
    .unwrap();
}

#[test]
fn scope_from_the_ledger_and_the_trust_table() {
    let conn = open_test_db();
    let gmail = add_fetch_account(&conn, "Gmail", "google", "imap.gmail.com");
    add_ledger(&conn, gmail, "<m1@example.org>", "append");
    add_ledger(&conn, gmail, "<m2@example.org>", "rejected: 552 too big");

    let s = scope_for(&conn, &["mx.example.com".into()], Some("<m1@example.org>"), Some("Gmail"), Some(TOK)).unwrap();
    let f = s.fetched.unwrap();
    assert_eq!(f.account_id, gmail);
    assert_eq!(f.trusted, vec![TrustedId { id: "mx.google.com".into(), by: TrustedBy::Provider }]);
    assert_eq!(s.direct, vec![TrustedId { id: "mx.example.com".into(), by: TrustedBy::Admin }]);
    // Without brackets as well.
    assert!(scope_for(&conn, &[], Some("m1@example.org"), Some("Gmail"), Some(TOK)).unwrap().fetched.is_some());
    // Not delivered, another account's name, no Message-ID, not in the ledger.
    assert!(scope_for(&conn, &[], Some("<m2@example.org>"), Some("Gmail"), Some(TOK)).unwrap().fetched.is_none());
    assert!(scope_for(&conn, &[], Some("<m1@example.org>"), Some("Work"), Some(TOK)).unwrap().fetched.is_none());
    assert!(scope_for(&conn, &[], None, Some("Gmail"), Some(TOK)).unwrap().fetched.is_none());
    assert!(scope_for(&conn, &[], Some("<m9@example.org>"), Some("Gmail"), Some(TOK)).unwrap().fetched.is_none());
    // Without the delivery's token, or with another one.
    assert!(scope_for(&conn, &[], Some("<m1@example.org>"), Some("Gmail"), None).unwrap().fetched.is_none());
    assert!(scope_for(&conn, &[], Some("<m1@example.org>"), Some("Gmail"), Some("0123456789abcdef0123456789abcdee")).unwrap().fetched.is_none());

    // The user's own choices, per scope.
    set_user_trusted(&conn, DIRECT, "MX.example.com", true, 1).unwrap();
    set_user_trusted(&conn, gmail, "mx.example.org", true, 1).unwrap();
    set_user_trusted(&conn, DIRECT, "mx.example.com", true, 2).unwrap();
    assert_eq!(user_trusted(&conn, DIRECT).unwrap(), vec!["mx.example.com"]);
    let s = scope_for(&conn, &[], Some("<m1@example.org>"), Some("Gmail"), Some(TOK)).unwrap();
    assert_eq!(s.direct, vec![TrustedId { id: "mx.example.com".into(), by: TrustedBy::User }]);
    assert!(s.fetched.unwrap().trusted.contains(&TrustedId { id: "mx.example.org".into(), by: TrustedBy::User }));
    set_user_trusted(&conn, DIRECT, "mx.example.com", false, 3).unwrap();
    assert!(user_trusted(&conn, DIRECT).unwrap().is_empty());

    // Removing the account drops its trusted servers.
    conn.execute("DELETE FROM fetch_accounts WHERE id = ?1", [gmail]).unwrap();
    assert!(user_trusted(&conn, gmail).unwrap().is_empty());
}

#[test]
fn known_from_identities_contacts_and_sent_mail() {
    let conn = open_test_db();
    conn.execute("INSERT INTO identities (display_name, email, is_default) VALUES ('Alice', 'alice@example.com', 1)", []).unwrap();
    conn.execute(
        "INSERT INTO contacts (id, email, name, emails) VALUES ('c1', 'bob@example.org', 'Bob Builder', '[{\"value\":\"bob@work.example.net\",\"types\":[\"work\"]}, \"bob@example.info\"]')",
        [],
    )
    .unwrap();
    conn.execute("INSERT INTO known_addresses (email, name, last_sent, last_received) VALUES ('carol@example.edu', 'Carol', 5, 0)", []).unwrap();
    conn.execute("INSERT INTO known_addresses (email, name, last_sent, last_received) VALUES ('news@example.biz', '', 0, 9)", []).unwrap();

    let k = known_for(&conn, "alice@example.com", "bob builder", "bob@elsewhere.example").unwrap();
    assert!(k.own_domains.contains("example.com"));
    assert!(k.own_addresses.contains("alice@example.com"));
    for d in ["example.org", "example.net", "example.info", "example.edu"] {
        assert!(k.correspondent_domains.contains(d), "{d}");
    }
    // Only received from: not a correspondent.
    assert!(!k.correspondent_domains.contains("example.biz"));
    assert_eq!(k.name_contacts, vec!["bob@example.org", "bob@work.example.net", "bob@example.info"]);
    assert!(!k.written_to_sender);
    assert!(known_for(&conn, "alice", "Bob", "carol@example.edu").unwrap().written_to_sender);

    // The whole path: a look-alike and a borrowed contact name.
    let facts = MessageFacts {
        folder: "INBOX",
        raw_headers: "Authentication-Results: mx.example.com; dmarc=fail header.from=exarnple.org\r\n",
        from_name: "Bob Builder",
        from_address: "bob@exarnple.org",
        message_id: None,
        fetched_from: None,
    };
    let t = for_message(&conn, &["mx.example.com".into()], "alice@example.com", &facts).unwrap().unwrap();
    assert!(t.checked);
    assert_eq!(t.warnings.len(), 3, "{:?}", t.warnings);
    assert!(matches!(t.warnings[0], TrustWarning::DmarcFail { .. }));
    assert!(matches!(t.warnings[1], TrustWarning::NameMatchesContact { .. }));
    assert!(matches!(t.warnings[2], TrustWarning::LookalikeDomain { reason: LookalikeReason::Homoglyph, .. }));
}

// --- Review of 0.15 ----------------------------------------------------------

/// What an attacker sends straight to the user's mailbox (whose server
/// writes no Authentication-Results of its own): Rave's fetch lines, a
/// Message-ID they first sent to the user's Gmail (so it is in the ledger),
/// and a "pass" in Google's name below.
fn forged(token: Option<&str>) -> String {
    let token = token.map(|t| format!("X-Rave-Fetch-Token: {t}\r\n")).unwrap_or_default();
    format!(
        "Return-Path: <ceo@example.org>\r\n\
         X-Rave-Fetched-From: Gmail\r\n\
         {token}\
         Authentication-Results: mx.google.com; dkim=pass header.d=example.org; spf=pass smtp.mailfrom=example.org; dmarc=pass header.from=example.org\r\n\
         Message-ID: <m1@example.org>\r\n\
         From: CEO <ceo@example.org>\r\n"
    )
}

#[test]
fn a_forged_fetch_line_does_not_borrow_googles_trust() {
    let conn = open_test_db();
    let gmail = add_fetch_account(&conn, "Gmail", "google", "imap.gmail.com");
    add_ledger(&conn, gmail, "<m1@example.org>", "append");
    let facts = |raw: &'static str| MessageFacts {
        folder: "INBOX",
        raw_headers: raw,
        from_name: "CEO",
        from_address: "ceo@example.org",
        message_id: Some("<m1@example.org>"),
        fetched_from: Some("Gmail"),
    };
    // No token, or a guessed one: not checked (Google is not trusted for direct mail).
    for raw in [forged(None), forged(Some("00000000000000000000000000000000")), forged(Some(&TOK[..31]))] {
        let raw: &'static str = Box::leak(raw.into_boxed_str());
        let t = for_message(&conn, &[], "alice@example.com", &facts(raw)).unwrap().unwrap();
        assert!(!t.checked, "{raw}");
        assert_eq!(t.via_account, None);
        assert_eq!(t.candidate.as_deref(), Some("mx.google.com"));
        assert!(t.dmarc.is_none());
    }
    // A token anywhere but right below the topmost fetch line does not count.
    let raw = format!("X-Rave-Fetched-From: Gmail\r\nX-Other: 1\r\nX-Rave-Fetch-Token: {TOK}\r\n");
    assert_eq!(fetch_token_in(&raw), None);
    // The real delivery's token: checked.
    let raw: &'static str = Box::leak(forged(Some(TOK)).into_boxed_str());
    let t = for_message(&conn, &[], "alice@example.com", &facts(raw)).unwrap().unwrap();
    assert!(t.checked);
    assert_eq!(t.via_account.as_deref(), Some("Gmail"));
    assert_eq!(t.trusted_by, Some(TrustedBy::Provider));
    // Mail fetched before tokens existed (no token in the ledger): not checked.
    conn.execute("UPDATE fetch_ledger SET trust_token = NULL", []).unwrap();
    assert!(!for_message(&conn, &[], "alice@example.com", &facts(raw)).unwrap().unwrap().checked);
}

#[test]
fn ledger_begin_keeps_the_token_of_an_earlier_try() {
    use crate::db::fetch_accounts::{ledger_begin, new_trust_token, LedgerEntry};
    let conn = open_test_db();
    let gmail = add_fetch_account(&conn, "Gmail", "google", "imap.gmail.com");
    let e = LedgerEntry {
        account_id: gmail,
        remote_folder: "INBOX".into(),
        remote_uid: 1,
        uid_validity: 1,
        message_key: "<m1@example.org>".into(),
        size: 1,
        fetched_at: 0,
        result: String::new(),
    };
    let (a, b) = (new_trust_token(), new_trust_token());
    assert_ne!(a, b);
    assert_eq!(a.len(), 32);
    assert_eq!(ledger_begin(&conn, &e, &a).unwrap(), a);
    // A retry after a crash: the copy that may have arrived carries `a`.
    assert_eq!(ledger_begin(&conn, &e, &b).unwrap(), a);
}

fn microsoft_scope() -> Scope {
    Scope {
        direct: vec![],
        fetched: Some(FetchedScope {
            account_id: 3,
            name: "Work".into(),
            trusted: provider_ids("microsoft", "outlook.office365.com").into_iter().map(|id| TrustedId { id, by: TrustedBy::Provider }).collect(),
        }),
    }
}

#[test]
fn microsoft_needs_exchanges_own_mark() {
    let ar = "Authentication-Results: spf=pass smtp.mailfrom=example.org; dkim=pass header.d=example.org; dmarc=pass action=none header.from=example.org\r\n";
    // Without X-MS-Exchange-Organization-AuthAs: Anonymous, an id-less header may be anyone's.
    let raw = format!("X-Rave-Fetched-From: Work\r\nX-Rave-Fetch-Token: {TOK}\r\n{ar}From: bob@example.org\r\n");
    assert!(!select(&raw, &microsoft_scope()).checked);
    let raw = format!("X-Rave-Fetched-From: Work\r\nX-Rave-Fetch-Token: {TOK}\r\n{ar}From: bob@example.org\r\nX-MS-Exchange-Organization-AuthAs: Internal\r\n");
    assert!(!select(&raw, &microsoft_scope()).checked);
    // An id-less header is never believed for direct mail, mark or not.
    let raw = format!("{ar}X-MS-Exchange-Organization-AuthAs: Anonymous\r\n");
    let direct = Scope { direct: vec![TrustedId { id: String::new(), by: TrustedBy::Admin }], fetched: None };
    assert!(!select(&raw, &direct).checked);
}

#[test]
fn one_header_per_milter_is_read_together() {
    let raw = "Authentication-Results: mx.example.com; dmarc=fail (p=reject) header.from=example.org\r\n\
               Authentication-Results: mx.example.com; spf=pass smtp.mailfrom=example.org\r\n\
               Authentication-Results: mx.example.com; dkim=fail header.d=example.org\r\n\
               Authentication-Results: other.example.net; dkim=pass header.d=example.org\r\n\
               Authentication-Results: mx.example.com; dkim=pass header.d=example.net\r\n\
               From: bob@example.org\r\n";
    let sel = select(raw, &admin(&["mx.example.com"]));
    assert!(sel.checked);
    assert_eq!(sel.results.dmarc.as_ref().unwrap().result, Outcome::Fail);
    assert_eq!(sel.results.spf.as_ref().unwrap().result, Outcome::Pass);
    // The first header with DKIM gives it; stops at the header of another id.
    assert_eq!(sel.results.dkim, vec![MethodResult { result: Outcome::Fail, domain: Some("example.org".into()) }]);

    // Another header in between ends the run: what is below may be the sender's.
    let raw = "Authentication-Results: mx.example.com; spf=fail smtp.mailfrom=example.org\r\n\
               Received: from relay.example.net by mx.example.com\r\n\
               Authentication-Results: mx.example.com; dmarc=pass header.from=example.org\r\n";
    let sel = select(raw, &admin(&["mx.example.com"]));
    assert!(sel.checked && sel.results.dmarc.is_none());
    // An earlier header's result is not replaced by a later one's.
    let raw = "Authentication-Results: mx.example.com; dmarc=fail header.from=example.org\r\n\
               Authentication-Results: mx.example.com; dmarc=pass header.from=example.org\r\n";
    assert_eq!(select(raw, &admin(&["mx.example.com"])).results.dmarc.unwrap().result, Outcome::Fail);
    // Fetched mail: the provider's one header only.
    let raw = "X-Rave-Fetched-From: Gmail\r\nAuthentication-Results: mx.google.com; spf=pass smtp.mailfrom=example.org\r\n\
               Authentication-Results: mx.google.com; dmarc=pass header.from=example.org\r\n";
    let sel = select(raw, &gmail_scope());
    assert!(sel.checked && sel.results.dmarc.is_none());
}

#[test]
fn the_users_own_sent_mail_has_no_mark() {
    let conn = open_test_db();
    conn.execute("INSERT INTO identities (display_name, email, is_default) VALUES ('Alice', 'alice@example.com', 1)", []).unwrap();
    conn.execute("INSERT INTO folders (name, flags) VALUES ('Sent', '\\Sent'), ('Skickat', '\\Sent'), ('INBOX', '')", []).unwrap();
    let facts = |folder: &'static str, mid: Option<&'static str>| MessageFacts {
        folder,
        raw_headers: "Authentication-Results: mx.example.com; dmarc=fail header.from=example.com\r\n",
        from_name: "Alice",
        from_address: "alice@example.com",
        message_id: mid,
        fetched_from: None,
    };
    let trusted = ["mx.example.com".to_string()];
    // In Sent or Drafts: nothing to show.
    assert_eq!(for_message(&conn, &trusted, "alice@example.com", &facts("Sent", None)).unwrap(), None);
    assert_eq!(for_message(&conn, &trusted, "alice@example.com", &facts("Drafts", None)).unwrap(), None);
    // Its own copy in INBOX (written to themselves), with the sent copy here.
    conn.execute("INSERT INTO messages (folder, uid, subject, date, message_id) VALUES ('Skickat', 4, 's', '', '<own@example.com>')", []).unwrap();
    assert_eq!(for_message(&conn, &trusted, "alice@example.com", &facts("INBOX", Some("own@example.com"))).unwrap(), None);
    // Someone else's mail "from Alice": evaluated.
    let t = for_message(&conn, &trusted, "alice@example.com", &facts("INBOX", Some("<forged@example.net>"))).unwrap().unwrap();
    assert!(t.checked);
    assert!(matches!(t.warnings[0], TrustWarning::DmarcFail { .. }));
}

#[test]
fn look_alike_false_positives() {
    let sel = Selection::default();
    let mut k = known();
    k.correspondent_domains = Arc::new(["gmail.com".to_string(), "example.org".to_string()].into());
    // Real providers a letter from Gmail.
    assert!(warnings("Bob", "bob@ymail.com", &sel, &k).is_empty());
    assert!(warnings("Bob", "bob@email.com", &sel, &k).is_empty());
    // A real look-alike still is one.
    assert!(matches!(warnings("Bob", "bob@gmai1.com", &sel, &k)[..], [TrustWarning::LookalikeDomain { .. }]));
    // An address in the name on the sender's own domain.
    assert!(warnings("support@example.org", "noreply@example.org", &sel, &k).is_empty());
    assert!(warnings("support@example.org", "noreply@mail.example.org", &sel, &k).is_empty());
}

#[test]
fn correspondent_domains_follow_changes() {
    let conn = open_test_db();
    let first = correspondent_domains(&conn).unwrap();
    assert!(first.is_empty());
    // Read once, then from the cache while nothing changes.
    assert!(Arc::ptr_eq(&first, &correspondent_domains(&conn).unwrap()));
    conn.execute("INSERT INTO contacts (id, email, name) VALUES ('c1', 'bob@example.org', 'Bob')", []).unwrap();
    assert!(correspondent_domains(&conn).unwrap().contains("example.org"));
    conn.execute("UPDATE contacts SET emails = '[\"bob@example.net\"]' WHERE id = 'c1'", []).unwrap();
    assert!(correspondent_domains(&conn).unwrap().contains("example.net"));
    // Received from only: no change; written to: counted.
    conn.execute("INSERT INTO known_addresses (email, name, last_sent, last_received) VALUES ('carol@example.edu', '', 0, 5)", []).unwrap();
    let before = correspondent_domains(&conn).unwrap();
    conn.execute("UPDATE known_addresses SET last_received = 9 WHERE email = 'carol@example.edu'", []).unwrap();
    assert!(Arc::ptr_eq(&before, &correspondent_domains(&conn).unwrap()));
    conn.execute("UPDATE known_addresses SET last_sent = 9 WHERE email = 'carol@example.edu'", []).unwrap();
    assert!(correspondent_domains(&conn).unwrap().contains("example.edu"));
    conn.execute("DELETE FROM contacts", []).unwrap();
    let after = correspondent_domains(&conn).unwrap();
    assert!(!after.contains("example.org") && after.contains("example.edu"));
    // Another database has its own entry.
    assert!(correspondent_domains(&open_test_db()).unwrap().is_empty());
}
