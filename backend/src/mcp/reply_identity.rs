//! The identity to reply from, as the web picks it: a port of
//! `replyIdentityId` in frontend/src/lib/replyIdentity.ts, case for case
//! (but the web's last hint, the account being read, which an agent has
//! not), so an agent's reply draft goes out from the address a human's reply
//! would.
//!
//! 1. an identity whose address is in To or Cc;
//! 2. the same compared loosely ([`loose_address`]: sub-addresses dropped,
//!    Gmail without dots);
//! 3. one of the mailbox's own identities on the domain of an address in To
//!    or Cc (never a public provider's, [`PUBLIC_DOMAINS`], here and in 6);
//! 4. the connected account the message belongs to (the server's
//!    `fetched_from`, else the `X-Rave-Fetched-From` header): its identity
//!    the mail was delivered to (`Delivered-To`, `X-Original-To`), else the
//!    one with the account's own address, else the account's first, else any
//!    with that address;
//! 5. an identity the mail was delivered to;
//! 6. any identity on the domain of an address in To or Cc;
//! 7. `None`: the default identity.

use crate::db::identities::Identity;

/// A connected account, as far as the reply identity goes.
pub struct ReplyAccount {
    pub id: i64,
    pub name: String,
    pub username: String,
}

/// `anna+news@example.com` → `anna@example.com` (lower case).
pub fn strip_plus(email: &str) -> String {
    let lower = email.trim().to_lowercase();
    let Some(at) = lower.rfind('@') else { return lower };
    let (local, domain) = lower.split_at(at);
    match local.find('+') {
        Some(plus) => format!("{}{domain}", &local[..plus]),
        None => lower,
    }
}

/// The first value of a header in a raw header block (folded lines joined),
/// matched without regard to case, as `extractHeader` in the web.
pub fn extract_header(raw_headers: &str, name: &str) -> Option<String> {
    let mut unfolded = String::with_capacity(raw_headers.len());
    for line in raw_headers.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with([' ', '\t']) && !unfolded.is_empty() {
            unfolded.push(' ');
            unfolded.push_str(line.trim_start());
        } else {
            if !unfolded.is_empty() {
                unfolded.push('\n');
            }
            unfolded.push_str(line);
        }
    }
    unfolded.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.eq_ignore_ascii_case(name)).then(|| value.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// An address compared loosely: [`strip_plus`], and Gmail's without dots,
/// as gmail.com (the web's `looseAddress`).
pub fn loose_address(email: &str) -> String {
    let stripped = strip_plus(email.trim().trim_start_matches('<').trim_end_matches('>'));
    match stripped.rsplit_once('@') {
        Some((local, "gmail.com" | "googlemail.com")) => format!("{}@gmail.com", local.replace('.', "")),
        _ => stripped,
    }
}

/// Every address in the `name` headers of a header block, top to bottom.
fn header_addresses(raw_headers: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for line in raw_headers.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match lines.last_mut() {
            Some(last) if line.starts_with([' ', '\t']) => {
                last.push(' ');
                last.push_str(line.trim_start());
            }
            _ => lines.push(line.to_string()),
        }
    }
    for line in lines {
        let Some((key, value)) = line.split_once(':') else { continue };
        if !key.trim().eq_ignore_ascii_case(name) {
            continue;
        }
        for word in value.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | ',' | ';' | '"')) {
            if word.contains('@') {
                out.push(word.to_lowercase());
            }
        }
    }
    out
}

/// Public mail providers: another address on the same domain says nothing
/// about which of yours the mail was for (the web's `PUBLIC_DOMAINS`).
const PUBLIC_DOMAINS: &[&str] = &[
    "gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "msn.com", "yahoo.com", "ymail.com", "icloud.com",
    "me.com", "mac.com", "aol.com", "proton.me", "protonmail.com", "pm.me", "gmx.com", "gmx.net", "gmx.de", "web.de", "mail.com",
    "zoho.com", "fastmail.com", "tutanota.com", "tuta.io", "yandex.ru", "yandex.com", "ya.ru", "mail.ru", "inbox.ru", "list.ru",
    "bk.ru", "rambler.ru", "qq.com", "163.com",
];

fn domain_of(address: &str) -> String {
    address.rsplit_once('@').map_or(address, |(_, d)| d).trim().to_lowercase()
}

pub fn reply_identity_id(
    recipients: &[String],
    raw_headers: Option<&str>,
    fetched_from: Option<&str>,
    identities: &[Identity],
    accounts: &[ReplyAccount],
) -> Option<i64> {
    if identities.is_empty() {
        return None;
    }
    let recipients: Vec<String> = recipients.iter().map(|a| a.trim().to_lowercase()).collect();

    if let Some(i) = identities.iter().find(|i| recipients.contains(&i.email.trim().to_lowercase())) {
        return Some(i.id);
    }

    let loose: Vec<String> = recipients.iter().map(|r| loose_address(r)).collect();
    if let Some(i) = identities.iter().find(|i| loose.contains(&loose_address(&i.email))) {
        return Some(i.id);
    }

    let domains: Vec<String> =
        recipients.iter().filter(|r| r.contains('@')).map(|r| domain_of(r)).filter(|d| !PUBLIC_DOMAINS.contains(&d.as_str())).collect();
    let same_domain = |own_only: bool| {
        domains.iter().find_map(|d| identities.iter().find(|i| (!own_only || i.account_id.is_none()) && domain_of(&i.email) == *d))
    };
    if let Some(i) = same_domain(true) {
        return Some(i.id);
    }

    let raw = raw_headers.unwrap_or("");
    let delivered: Vec<String> = header_addresses(raw, "Delivered-To")
        .into_iter()
        .chain(header_addresses(raw, "X-Original-To"))
        .map(|a| loose_address(&a))
        .collect();
    let delivered_to = |pool: &[&Identity]| pool.iter().find(|i| delivered.contains(&loose_address(&i.email))).map(|i| i.id);

    let header = extract_header(raw, "X-Rave-Fetched-From");
    for source in [fetched_from.map(str::to_string), header].into_iter().flatten() {
        let Some(account) = accounts.iter().find(|a| crate::fetch::deliver::fetched_from_value(&a.name) == source) else { continue };
        let own = loose_address(&account.username);
        let of_account: Vec<&Identity> = identities.iter().filter(|i| i.account_id == Some(account.id)).collect();
        let found = delivered_to(&of_account)
            .or_else(|| of_account.iter().find(|i| loose_address(&i.email) == own).map(|i| i.id))
            .or_else(|| of_account.first().map(|i| i.id))
            .or_else(|| identities.iter().find(|i| loose_address(&i.email) == own).map(|i| i.id));
        if found.is_some() {
            return found;
        }
    }

    let all: Vec<&Identity> = identities.iter().collect();
    delivered_to(&all).or_else(|| same_domain(false).map(|i| i.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(id: i64, email: &str, account_id: Option<i64>) -> Identity {
        Identity {
            id,
            display_name: String::new(),
            email: email.into(),
            signature_html: String::new(),
            is_default: id == 1,
            created_at: String::new(),
            updated_at: String::new(),
            account_id,
            reply_to: String::new(),
        }
    }

    fn ids() -> Vec<Identity> {
        vec![
            identity(1, "anna@example.com", None),
            identity(2, "support@example.com", None),
            identity(3, "anna@other.example", Some(7)),
            identity(4, "sales@other.example", Some(7)),
        ]
    }

    // The same cases as frontend/src/lib/__tests__ for replyIdentityId.
    #[test]
    fn an_identity_among_the_recipients_wins() {
        let to = vec!["Support@Example.com".to_string()];
        assert_eq!(reply_identity_id(&to, None, None, &ids(), &[]), Some(2));
    }

    #[test]
    fn sub_addresses_are_dropped_next() {
        let to = vec!["support+tickets@example.com".to_string()];
        assert_eq!(reply_identity_id(&to, None, None, &ids(), &[]), Some(2));
    }

    #[test]
    fn the_fetching_account_decides_otherwise() {
        let accounts = [ReplyAccount { id: 7, name: "Other mail".into(), username: "anna@other.example".into() }];
        let headers = "X-Rave-Fetched-From: Other mail\r\nSubject: Hi\r\n";
        let to = vec!["list@lists.example".to_string()];
        assert_eq!(reply_identity_id(&to, Some(headers), None, &ids(), &accounts), Some(3));
        let accounts = [ReplyAccount { id: 7, name: "Other mail".into(), username: "nobody@other.example".into() }];
        assert_eq!(reply_identity_id(&to, Some(headers), None, &ids(), &accounts), Some(3), "the account's first identity");
        assert_eq!(reply_identity_id(&to, None, None, &ids(), &accounts), None, "the default");
        assert_eq!(reply_identity_id(&to, Some(headers), None, &[], &accounts), None);
    }

    #[test]
    fn headers_are_found_folded_and_in_any_case() {
        let raw = "Subject: A\r\nmessage-id:\r\n <x@example.com>\r\nTo: b@example.com\r\n";
        assert_eq!(extract_header(raw, "Message-ID").as_deref(), Some("<x@example.com>"));
        assert_eq!(extract_header(raw, "References"), None);
        assert_eq!(strip_plus("A+b@Example.com"), "a@example.com");
    }

    #[test]
    fn the_account_the_server_puts_it_under_without_the_header() {
        let accounts = [ReplyAccount { id: 7, name: "Other mail".into(), username: "anna@other.example".into() }];
        let to = vec!["list@lists.example".to_string()];
        assert_eq!(reply_identity_id(&to, Some("Subject: x\r\n"), Some("Other mail"), &ids(), &accounts), Some(3));
        // Of its addresses, the one the mail was delivered to.
        let raw = "Delivered-To: <Sales@Other.example>\r\n";
        assert_eq!(reply_identity_id(&to, Some(raw), Some("Other mail"), &ids(), &accounts), Some(4));
        assert_eq!(reply_identity_id(&to, None, Some("Removed"), &ids(), &accounts), None);
    }

    #[test]
    fn delivered_to_domains_and_gmail_dots() {
        let to = vec!["list@lists.example".to_string()];
        let raw = "X-Original-To:\r\n support+x@example.com\r\n";
        assert_eq!(reply_identity_id(&to, Some(raw), None, &ids(), &[]), Some(2));
        // The mailbox's own domain first, then any.
        assert_eq!(reply_identity_id(&["info@example.com".to_string()], None, None, &ids(), &[]), Some(1));
        assert_eq!(reply_identity_id(&["info@other.example".to_string()], None, None, &ids(), &[]), Some(3));
        assert_eq!(loose_address("A.N.N.A+x@GoogleMail.com"), "anna@gmail.com");
        let mut gmail = ids();
        gmail.push(identity(9, "anna.berg@gmail.com", Some(8)));
        assert_eq!(reply_identity_id(&["annaberg@gmail.com".to_string()], None, None, &gmail, &[]), Some(9));
        // Someone else's Gmail address points nowhere.
        assert_eq!(reply_identity_id(&["someone@gmail.com".to_string()], None, None, &gmail, &[]), None);
    }
}
