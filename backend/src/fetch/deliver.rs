//! Delivering a fetched message into the user's mailbox here.
//!
//! - LMTP (when `LMTP_HOST` is set and the account applies filters): Dovecot
//!   delivers it like any incoming mail, running the user's active Sieve
//!   script, quota and duplicate checks (which also decides the folder).
//! - IMAP APPEND otherwise, with the user's own login: into INBOX (or the
//!   account's "deliver to folder", created when missing), or Junk for
//!   remote spam, keeping the remote arrival time (INTERNALDATE) and the
//!   `\Seen`, `\Flagged` and `\Answered` flags. No server-side filters run then
//!   (Rave's own rules do, when they are kept in Rave rather than in Sieve).
//! - Remote spam goes to Junk by APPEND when a login is at hand, so the
//!   user's filters do not pull it back into the inbox; without one it goes
//!   over LMTP like the rest.
//!
//! One header is added at the top, `X-Rave-Fetched-From: <account name>`,
//! with `X-Rave-Fetch-Token: <token>` right below it: a random value made for
//! this delivery and kept in the ledger row (V134). The sender check
//! (`crate::sender_trust`) believes the source server's results only when the
//! token matches the ledger, since anyone can write the first line into mail
//! they send.
//! Headers added above the existing ones do not break DKIM: a signature
//! covers only the headers its `h=` lists, found from the bottom up.
//!
//! Over LMTP the remote flags travel in a second header, `X-Rave-Flags:
//! seen flagged answered` (those the message has), which a Sieve script the
//! mail server runs before the user's own (`sieve_before`, set up by the
//! stack and the LXC install, see docs/other-accounts.md) turns into
//! `addflag`; the user's `fileinto` and keep then store them. Any copy of
//! the header the message already carries is removed first, so a sender
//! cannot have their mail arrive read.

use super::lmtp::{self, LmtpOutcome};
use super::remote::RemoteMeta;
use super::{codes, FetchError, FetchService};
use crate::imap::client::ImapCredentials;

/// Which remote folder a message came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Inbox,
    Spam,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Inbox => "inbox",
            Role::Spam => "spam",
        }
    }
}

/// How a message was delivered (the ledger's `result`).
#[derive(Debug, Clone, PartialEq)]
pub enum Delivered {
    Lmtp,
    Append,
    /// Refused for good (5xx), e.g. too large; not tried again.
    Rejected(String),
}

impl Delivered {
    pub fn ledger_result(&self) -> String {
        match self {
            Delivered::Lmtp => "lmtp".into(),
            Delivered::Append => "append".into(),
            Delivered::Rejected(why) => format!("rejected: {why}"),
        }
    }
}

/// Everything delivery needs about the user and the account.
pub struct Target<'a> {
    pub user_hash: &'a str,
    /// The account's display name, for the added header.
    pub account_name: &'a str,
    pub apply_filters: bool,
    /// The user's login here (LMTP recipient).
    pub local_login: &'a str,
    /// The user's IMAP login for APPEND, when the server has one.
    pub local_creds: Option<&'a ImapCredentials>,
    /// Deliver to this local folder instead of INBOX (by APPEND, created when
    /// missing; with LMTP and filters the Sieve script decides instead).
    pub deliver_folder: Option<&'a str>,
}

/// The header line added at the top: printable ASCII only, no line breaks.
pub fn fetched_from_header(account_name: &str) -> Vec<u8> {
    format!("X-Rave-Fetched-From: {}\r\n", fetched_from_value(account_name)).into_bytes()
}

/// The header with the delivery's trust token, right below
/// `X-Rave-Fetched-From`.
pub const TOKEN_HEADER: &str = "X-Rave-Fetch-Token";

/// The lines added at the top of a fetched message: the account's name and,
/// with one, the delivery's trust token (hex, as the ledger makes it).
pub fn fetched_headers(account_name: &str, token: Option<&str>) -> Vec<u8> {
    let mut out = fetched_from_header(account_name);
    if let Some(t) = token.filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric())) {
        out.extend(format!("{TOKEN_HEADER}: {t}\r\n").into_bytes());
    }
    out
}

/// An account's name as `X-Rave-Fetched-From` carries it (and the message
/// cache stores it, `messages.fetched_from`): printable ASCII only, other
/// characters as '?', at most 200 characters, trimmed.
pub fn fetched_from_value(account_name: &str) -> String {
    let name: String = account_name
        .chars()
        .map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '?' })
        .take(200)
        .collect();
    name.trim().to_string()
}

/// The `X-Rave-Fetched-From` value in a header block (the first one), or ""
/// when it has none: the message arrived directly. Only the header section
/// is read.
pub fn fetched_from_in(headers: &[u8]) -> String {
    let text = String::from_utf8_lossy(headers);
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("X-Rave-Fetched-From")
        {
            return fetched_from_value(value);
        }
    }
    String::new()
}

/// The envelope sender for LMTP: the message's Return-Path, else empty.
///
/// Only the header section counts: up to the first empty line (CRLF or bare
/// LF), never the body. A message without one is all header, read at most
/// 64 KB far.
pub fn return_path(raw: &[u8]) -> String {
    let crlf = raw.windows(4).position(|w| w == b"\r\n\r\n");
    let lf = raw.windows(2).position(|w| w == b"\n\n");
    let head_end = match (crlf, lf) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => raw.len().min(64 * 1024),
    };
    let head = String::from_utf8_lossy(&raw[..head_end]);
    for line in head.lines() {
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Return-Path")
        {
            let v = value.trim().trim_start_matches('<').trim_end_matches('>');
            return v.to_string();
        }
    }
    String::new()
}

/// IMAP INTERNALDATE (`"01-Feb-2026 10:00:00 +0100"`).
pub fn imap_internal_date(d: &chrono::DateTime<chrono::FixedOffset>) -> String {
    format!("\"{}\"", d.format("%d-%b-%Y %H:%M:%S %z"))
}

/// The remote flags that carry over.
pub fn kept_flags(meta: &RemoteMeta) -> Vec<&'static str> {
    ["\\Seen", "\\Flagged", "\\Answered"]
        .into_iter()
        .filter(|f| meta.flags.iter().any(|g| g.eq_ignore_ascii_case(f)))
        .collect()
}

/// The header that carries the remote flags over LMTP (see the module
/// docs), or `None` when the message has none of them.
pub fn flags_header(meta: &RemoteMeta) -> Option<Vec<u8>> {
    let words: Vec<String> = kept_flags(meta).iter().map(|f| f.trim_start_matches('\\').to_ascii_lowercase()).collect();
    (!words.is_empty()).then(|| format!("{FLAGS_HEADER}: {}\r\n", words.join(" ")).into_bytes())
}

/// The name of the flags header.
pub const FLAGS_HEADER: &str = "X-Rave-Flags";

/// Remove every `name:` field (with its folded continuation lines) from the
/// message's header section; the body is not touched. The message comes back
/// unchanged (not copied) when it has none.
pub fn strip_header(raw: Vec<u8>, name: &str) -> Vec<u8> {
    // Each line with its line end: (start, end).
    let mut lines = Vec::new();
    let mut start = 0;
    while start < raw.len() {
        let end = raw[start..].iter().position(|&b| b == b'\n').map_or(raw.len(), |i| start + i + 1);
        let line = &raw[start..end];
        if line == b"\r\n" || line == b"\n" {
            break;
        }
        lines.push((start, end));
        start = end;
    }
    let is_named = |line: &[u8]| {
        line.iter().position(|&b| b == b':').is_some_and(|colon| {
            let field = &line[..colon];
            field.trim_ascii_end().eq_ignore_ascii_case(name.as_bytes())
        })
    };
    let mut drop: Vec<(usize, usize)> = Vec::new();
    let mut dropping = false;
    for &(s, e) in &lines {
        let line = &raw[s..e];
        let continuation = line.first().is_some_and(|&b| b == b' ' || b == b'\t');
        if !continuation {
            dropping = is_named(line);
        }
        if dropping {
            match drop.last_mut() {
                Some(last) if last.1 == s => last.1 = e,
                _ => drop.push((s, e)),
            }
        }
    }
    if drop.is_empty() {
        return raw;
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut at = 0;
    for (s, e) in drop {
        out.extend_from_slice(&raw[at..s]);
        at = e;
    }
    out.extend_from_slice(&raw[at..]);
    out
}

impl FetchService {
    /// Deliver one fetched message. `Err` means try again later.
    /// `token`: the delivery's trust token from the ledger (see the module docs).
    pub async fn deliver(&self, t: &Target<'_>, role: Role, meta: &RemoteMeta, raw: Vec<u8>, token: Option<&str>) -> Result<Delivered, FetchError> {
        let sender = return_path(&raw);
        // The headers go in front of the message in its own buffer (no copy).
        let mut message = raw;
        message.splice(0..0, fetched_headers(t.account_name, token));

        let spam_by_append = role == Role::Spam && t.local_creds.is_some();
        if let Some(lmtp) = self.lmtp_for(t.local_login).filter(|_| t.apply_filters && !spam_by_append) {
            let recipient = lmtp.recipient_for(t.local_login);
            // The remote flags, for the server's sieve_before script; never a
            // copy the message came with.
            let mut message = strip_header(message, FLAGS_HEADER);
            if let Some(header) = flags_header(meta) {
                message.splice(0..0, header);
            }
            return match lmtp::deliver(&lmtp.host, lmtp.port, &sender, &recipient, &message).await {
                Ok(LmtpOutcome::Delivered) => Ok(Delivered::Lmtp),
                Ok(LmtpOutcome::Rejected(why)) => Ok(Delivered::Rejected(why)),
                // Nothing is recorded: every message would be refused alike.
                Ok(LmtpOutcome::Refused(why)) => Err(FetchError::new(
                    codes::RECIPIENT_REFUSED,
                    "The mail server here refused the recipient; check LMTP_RECIPIENT",
                )
                .with_detail(why)),
                Ok(LmtpOutcome::TempFail(why)) if lmtp::is_full(&why) => {
                    Err(FetchError::new(crate::error::codes::QUOTA_EXCEEDED, "Your mailbox is full").with_detail(why))
                }
                Ok(LmtpOutcome::TempFail(why)) | Err(why) => {
                    Err(FetchError::new(codes::DELIVERY_FAILED, "Delivery over LMTP failed").with_detail(why))
                }
            };
        }
        let Some(creds) = t.local_creds else {
            return Err(FetchError::new(
                codes::NEEDS_LOGIN,
                "Fetched mail is stored with your login, which this server keeps only while you are signed in",
            ));
        };
        let folder = match role {
            Role::Inbox => t.deliver_folder.unwrap_or("INBOX").to_string(),
            Role::Spam => {
                crate::db::pool::with_user_db(&self.db, t.user_hash, |c| Ok(crate::db::fetch_accounts::local_junk_folder(c)))
                    .await
                    .unwrap_or_else(|_| "Junk".into())
            }
        };
        let date = meta.internal_date.as_ref().map(imap_internal_date);
        let mut appended = self.local_imap.append_dated(creds, &folder, &message, &kept_flags(meta), date.as_deref()).await;
        if appended.is_err() && role == Role::Inbox && t.deliver_folder.is_some() {
            // The chosen folder may be missing (new, or removed): create it and try again.
            if self.local_imap.create_folder(creds, &folder).await.is_ok() {
                tracing::info!(folder = %folder, "Other accounts: created the folder fetched mail goes into");
            }
            appended = self.local_imap.append_dated(creds, &folder, &message, &kept_flags(meta), date.as_deref()).await;
        }
        match appended {
            Ok(()) => Ok(Delivered::Append),
            Err(crate::imap::error::ImapError::AuthenticationFailed) => {
                self.session_rejected(t.user_hash, &creds.password);
                Err(FetchError::new(codes::NEEDS_LOGIN, "This server rejected your stored login"))
            }
            Err(e) => {
                let text = e.to_string();
                if crate::error::mentions_quota(&text) {
                    // A full mailbox: try again later rather than drop it.
                    return Err(FetchError::new(crate::error::codes::QUOTA_EXCEEDED, "Your mailbox is full"));
                }
                Err(FetchError::new(codes::DELIVERY_FAILED, "Storing the message here failed").with_detail(text))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_is_one_clean_line() {
        assert_eq!(fetched_from_header("Gmail\r\nBcc: x"), b"X-Rave-Fetched-From: Gmail??Bcc: x\r\n".to_vec());
        assert_eq!(fetched_from_header("Jobb åäö"), b"X-Rave-Fetched-From: Jobb ???\r\n".to_vec());
    }

    #[test]
    fn fetched_from_is_read_back_from_the_headers() {
        // Below Dovecot's own headers (LMTP), any case.
        let raw = b"Return-Path: <a@example.com>\r\nDelivered-To: me@example.org\r\nx-rave-fetched-from:  Work mail \r\nFrom: a@example.com\r\n\r\nX-Rave-Fetched-From: Body\r\n";
        assert_eq!(fetched_from_in(raw), "Work mail");
        assert_eq!(fetched_from_in(&fetched_from_header("Jobb åäö")), "Jobb ???");
        // Not in the header section: arrived directly.
        assert_eq!(fetched_from_in(b"From: a@example.com\r\n\r\nX-Rave-Fetched-From: Body\r\n"), "");
        assert_eq!(fetched_from_in(b""), "");
    }

    fn meta(flags: &[&str]) -> RemoteMeta {
        RemoteMeta {
            uid: 1,
            size: 1,
            internal_date: None,
            flags: flags.iter().map(|f| f.to_string()).collect(),
            message_id: None,
            date: String::new(),
            from: String::new(),
            subject: String::new(),
        }
    }

    #[test]
    fn flags_header_names_the_kept_flags() {
        assert_eq!(flags_header(&meta(&["\\Seen", "\\Answered", "\\Deleted", "$label1"])), Some(b"X-Rave-Flags: seen answered\r\n".to_vec()));
        assert_eq!(flags_header(&meta(&["\\flagged"])), Some(b"X-Rave-Flags: flagged\r\n".to_vec()));
        assert_eq!(flags_header(&meta(&["\\Recent"])), None);
        assert_eq!(flags_header(&meta(&[])), None);
    }

    #[test]
    fn strip_header_removes_every_copy_in_the_header_section_only() {
        let raw = b"X-Rave-Flags: seen\r\nFrom: a@example.com\r\nx-rave-flags: seen\r\n flagged\r\n\tanswered\r\nSubject: s\r\nX-Rave-Flags-Other: kept\r\n\r\nX-Rave-Flags: seen\r\n".to_vec();
        assert_eq!(
            strip_header(raw, FLAGS_HEADER),
            b"From: a@example.com\r\nSubject: s\r\nX-Rave-Flags-Other: kept\r\n\r\nX-Rave-Flags: seen\r\n".to_vec()
        );
        // Bare LF, a space before the colon, the last header before the body.
        assert_eq!(strip_header(b"From: a\nX-Rave-Flags : seen\n\nbody\n".to_vec(), FLAGS_HEADER), b"From: a\n\nbody\n".to_vec());
        // None there, or only in the body: unchanged.
        let plain = b"From: a\r\n\r\nX-Rave-Flags: seen\r\n".to_vec();
        assert_eq!(strip_header(plain.clone(), FLAGS_HEADER), plain);
        assert_eq!(strip_header(Vec::new(), FLAGS_HEADER), Vec::<u8>::new());
    }

    #[test]
    fn return_path_and_dates() {
        assert_eq!(return_path(b"Received: x\r\nReturn-Path: <bounce@list.example>\r\nFrom: a\r\n\r\nbody"), "bounce@list.example");
        assert_eq!(return_path(b"From: a\r\n\r\nReturn-Path: <no@body>"), "");
        // Bare-LF line ends: the body is not searched either.
        assert_eq!(return_path(b"From: a\nSubject: s\n\nReturn-Path: <evil@body>\n"), "");
        assert_eq!(return_path(b"Return-Path: <b@list.example>\nFrom: a\n\nbody"), "b@list.example");
        let d = chrono::DateTime::parse_from_rfc3339("2026-02-01T09:05:03+01:00").unwrap();
        assert_eq!(imap_internal_date(&d), "\"01-Feb-2026 09:05:03 +0100\"");
    }
}
