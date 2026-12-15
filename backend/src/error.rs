use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::fmt;

/// The kind of connection failure that occurred when trying to reach a mail server.
///
/// Used inside `AuthResult::ServerUnreachable`, `ImapError::ConnectionFailed`,
/// and `SmtpError::ConnectionFailed` so that friendly messages are produced at
/// the error origin rather than forwarding raw OS/TLS error strings to clients.
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectError {
    /// TCP connection was refused - wrong port or server not listening.
    ConnectionRefused,
    /// Connection attempt timed out.
    Timeout,
    /// TLS handshake failed - certificate may be invalid or untrusted.
    TlsHandshake,
    /// Server could not be reached - DNS failure, routing issue, or dropped connection.
    Unreachable,
    /// Server sent an unexpected or malformed response.
    BadServerResponse,
    /// The connection worked, but the server's response could not be parsed
    /// (a server that does not follow the IMAP grammar).
    Protocol,
}

impl ConnectError {
    /// Classify a `std::io::Error` into the appropriate variant.
    pub fn from_io(e: &std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::ConnectionRefused => ConnectError::ConnectionRefused,
            std::io::ErrorKind::TimedOut => ConnectError::Timeout,
            _ if is_imap_parse_error(e) => ConnectError::Protocol,
            _ => ConnectError::Unreachable,
        }
    }
}

/// The marker async-imap puts in the I/O error it returns when a response
/// does not parse (`"{nom error:?} during parsing of {response:?}"`).
const PARSE_MARKER: &str = " during parsing of ";

/// Whether an I/O error from async-imap is really a response it could not parse.
pub fn is_imap_parse_error(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::Other && e.to_string().contains(PARSE_MARKER)
}

/// At most this many characters of a server's response go into a log line.
const LOG_EXCERPT: usize = 200;

/// An I/O error from an IMAP connection, readable in a log line.
///
/// async-imap's parse errors hold nom's error with the unparsed input as a
/// byte array (`input: [42, 32, ...]`) and the whole response: they become
/// `unparsable IMAP response (<nom code>) at "<where it failed>" in "<response>"`,
/// both as lossy UTF-8 and cut to a couple of hundred characters. Other errors
/// are shown as they are.
pub fn describe_io(e: &std::io::Error) -> String {
    let text = e.to_string();
    let Some((nom, response)) = text.split_once(PARSE_MARKER) else {
        return text;
    };
    let code = nom
        .split_once("code: ")
        .map(|(_, rest)| rest.split(|c: char| !c.is_alphanumeric()).next().unwrap_or(""))
        .filter(|c| !c.is_empty())
        .unwrap_or("?");
    let at = nom
        .split_once("input: [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(list, _)| {
            let bytes: Vec<u8> = list.split(',').filter_map(|b| b.trim().parse::<u8>().ok()).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        });
    // The response is Debug of a string: drop its quotes, keep its escapes.
    let response = response.trim().trim_start_matches('"').trim_end_matches('"');
    match at {
        Some(at) => format!(
            "unparsable IMAP response ({code}) at {:?} in \"{}\"",
            excerpt(&at),
            excerpt(response)
        ),
        None => format!("unparsable IMAP response ({code}): \"{}\"", excerpt(response)),
    }
}

/// The first `LOG_EXCERPT` characters, with an ellipsis when cut.
fn excerpt(s: &str) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(LOG_EXCERPT).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnectError::ConnectionRefused => {
                write!(f, "Connection refused - check the server address and port")
            }
            ConnectError::Timeout => {
                write!(f, "Connection timed out - the server did not respond")
            }
            ConnectError::TlsHandshake => {
                write!(
                    f,
                    "Could not establish a secure connection - the server's TLS certificate may be invalid or untrusted"
                )
            }
            ConnectError::Unreachable => {
                write!(
                    f,
                    "Could not reach the server - check your network and server settings"
                )
            }
            ConnectError::BadServerResponse => {
                write!(f, "The server returned an unexpected response")
            }
            ConnectError::Protocol => {
                write!(
                    f,
                    "The server answered in a way Rave could not read - please report the server software it runs"
                )
            }
        }
    }
}

impl ConnectError {
    /// The error code for this failure (see [`codes`]), for the client to translate.
    pub fn code(&self) -> &'static str {
        match self {
            ConnectError::ConnectionRefused => codes::SERVER_CONNECTION_REFUSED,
            ConnectError::Timeout => codes::SERVER_TIMEOUT,
            ConnectError::TlsHandshake => codes::SERVER_TLS_FAILED,
            ConnectError::Unreachable => codes::SERVER_UNREACHABLE,
            ConnectError::BadServerResponse => codes::SERVER_BAD_RESPONSE,
            ConnectError::Protocol => codes::SERVER_PROTOCOL,
        }
    }
}

/// Stable error codes for the `code` field of the error envelope.
///
/// The frontend translates errors by code (`errors.server` in its messages)
/// and shows the English `message` for codes it does not know, so a code must
/// not change meaning once it is in use. Errors without a specific code keep
/// the generic one of their kind (`BAD_REQUEST`, `INTERNAL_ERROR`, ...).
pub mod codes {
    // Sign-in
    /// Wrong address or password (also a wrong TOTP code, a locked-out or
    /// passkey-only account: the response must not tell these apart).
    pub const INVALID_CREDENTIALS: &str = "INVALID_CREDENTIALS";
    /// Email or password missing.
    pub const CREDENTIALS_REQUIRED: &str = "CREDENTIALS_REQUIRED";
    /// The account is already signed in in this browser.
    pub const DUPLICATE_ACCOUNT: &str = "DUPLICATE_ACCOUNT";
    /// An administrator disabled the account (after a correct password).
    pub const ACCOUNT_DISABLED: &str = "ACCOUNT_DISABLED";
    /// The user must choose a new password before anything else.
    pub const PASSWORD_CHANGE_REQUIRED: &str = "PASSWORD_CHANGE_REQUIRED";

    // First-run setup (routes/setup.rs)
    /// The first administrator exists (or users do): the page is gone for good.
    pub const SETUP_CLOSED: &str = "SETUP_CLOSED";
    /// The setup code is not the one in the server log.
    pub const SETUP_CODE_INVALID: &str = "SETUP_CODE_INVALID";
    /// RAVE_ADMINS is set and does not name the login.
    pub const SETUP_LOGIN_NOT_ADMIN: &str = "SETUP_LOGIN_NOT_ADMIN";
    /// The first user was made, but the record that makes them administrator
    /// (DATA_DIR/first-admin.json) could not be written (`detail`: the login).
    pub const SETUP_RECORD_FAILED: &str = "SETUP_RECORD_FAILED";
    /// The new password breaks the password rules (PASSWORD_MIN_LENGTH, ...).
    pub const INVALID_NEW_PASSWORD: &str = "INVALID_NEW_PASSWORD";

    // Administration (routes/admin.rs)
    /// Not named in RAVE_ADMINS.
    pub const NOT_ADMIN: &str = "NOT_ADMIN";
    /// No user directory configured, so no administration.
    pub const ADMIN_DISABLED: &str = "ADMIN_DISABLED";
    /// The password (and code) must be entered again first.
    pub const REAUTH_REQUIRED: &str = "REAUTH_REQUIRED";
    /// An administrator without two-step verification (RAVE_ADMIN_REQUIRE_2FA),
    /// or whose session did not go through it.
    pub const ADMIN_2FA_REQUIRED: &str = "ADMIN_2FA_REQUIRED";
    /// Several data directories could belong to the login (or the one found
    /// lacks another's two-step verification): an administrator must look.
    pub const ACCOUNT_NEEDS_ADMIN: &str = "ACCOUNT_NEEDS_ADMIN";
    /// LOGIN_REQUIRE_ADDRESS: the login must be a full email address.
    pub const LOGIN_NOT_ADDRESS: &str = "LOGIN_NOT_ADDRESS";
    /// The authenticator app is set up already: remove it first.
    pub const TOTP_ALREADY_ENROLLED: &str = "TOTP_ALREADY_ENROLLED";
    /// Re-authentication needs the two-step verification code.
    pub const TOTP_REQUIRED: &str = "TOTP_REQUIRED";
    /// Re-authentication needs the second-factor passkey (no TOTP enrolled).
    pub const PASSKEY_REQUIRED: &str = "PASSKEY_REQUIRED";
    /// An administrator cannot do this to themselves or another administrator.
    pub const ADMIN_PROTECTED: &str = "ADMIN_PROTECTED";
    /// The login exists already in the user directory.
    pub const USER_EXISTS: &str = "USER_EXISTS";
    /// No such user in the user directory.
    pub const USER_NOT_FOUND: &str = "USER_NOT_FOUND";
    /// Not a valid login for the user directory.
    pub const INVALID_LOGIN: &str = "INVALID_LOGIN";
    /// The user directory helper failed.
    pub const USER_DIRECTORY_FAILED: &str = "USER_DIRECTORY_FAILED";
    /// Too many user additions, password resets, deletions or exports in a short time.
    pub const RATE_LIMITED: &str = "RATE_LIMITED";
    /// No doveadm API configured: no export or deletion of mail.
    pub const MAIL_ACCESS_UNAVAILABLE: &str = "MAIL_ACCESS_UNAVAILABLE";
    /// The doveadm API failed or could not be reached.
    pub const MAIL_ACCESS_FAILED: &str = "MAIL_ACCESS_FAILED";
    /// The one-time link to a prepared export was used or is too old.
    pub const EXPORT_EXPIRED: &str = "EXPORT_EXPIRED";
    /// A deletion's confirmation was not the user's login.
    pub const CONFIRMATION_MISMATCH: &str = "CONFIRMATION_MISMATCH";
    /// The user is already deleted (waiting for the purge).
    pub const DELETION_PENDING: &str = "DELETION_PENDING";
    /// Restore or purge of a user who is not deleted.
    pub const NOT_PENDING: &str = "NOT_PENDING";

    // Connecting to the mail server (see `ConnectError::code`)
    pub const SERVER_UNREACHABLE: &str = "SERVER_UNREACHABLE";
    pub const SERVER_CONNECTION_REFUSED: &str = "SERVER_CONNECTION_REFUSED";
    pub const SERVER_TIMEOUT: &str = "SERVER_TIMEOUT";
    pub const SERVER_TLS_FAILED: &str = "SERVER_TLS_FAILED";
    pub const SERVER_BAD_RESPONSE: &str = "SERVER_BAD_RESPONSE";
    /// Connected, but the server's response could not be parsed (not IMAP as
    /// Rave reads it); worth reporting with the server software.
    pub const SERVER_PROTOCOL: &str = "SERVER_PROTOCOL";

    // Sending
    /// The SMTP server did not accept the stored password.
    pub const SMTP_AUTH_FAILED: &str = "SMTP_AUTH_FAILED";
    /// The SMTP server refused the message for good (5xx); `detail` has its reply.
    pub const SEND_REJECTED: &str = "SEND_REJECTED";
    /// Sending failed otherwise; `detail` has the reason.
    pub const SEND_FAILED: &str = "SEND_FAILED";
    pub const NO_RECIPIENTS: &str = "NO_RECIPIENTS";
    /// A recipient is not an email address; `detail` has it.
    pub const INVALID_RECIPIENT: &str = "INVALID_RECIPIENT";
    pub const EMPTY_MESSAGE: &str = "EMPTY_MESSAGE";
    /// An attachment is over the upload limit; `detail` has the file name.
    pub const ATTACHMENT_TOO_LARGE: &str = "ATTACHMENT_TOO_LARGE";

    // Drafts and storage
    /// The mailbox is over its quota.
    pub const QUOTA_EXCEEDED: &str = "QUOTA_EXCEEDED";
    /// The draft could not be written to the server; `detail` has the reason.
    pub const DRAFT_SAVE_FAILED: &str = "DRAFT_SAVE_FAILED";

    // Folders
    pub const FOLDER_NAME_EMPTY: &str = "FOLDER_NAME_EMPTY";
    pub const FOLDER_NAME_TOO_LONG: &str = "FOLDER_NAME_TOO_LONG";
    pub const FOLDER_NAME_INVALID: &str = "FOLDER_NAME_INVALID";
    /// Inbox, Sent, Drafts, Trash and Junk cannot be renamed or deleted.
    pub const FOLDER_SYSTEM: &str = "FOLDER_SYSTEM";
    pub const FOLDER_EXISTS: &str = "FOLDER_EXISTS";
    /// The IMAP server refused to create/rename/delete; `detail` has its reply.
    pub const FOLDER_CREATE_FAILED: &str = "FOLDER_CREATE_FAILED";
    pub const FOLDER_RENAME_FAILED: &str = "FOLDER_RENAME_FAILED";
    pub const FOLDER_DELETE_FAILED: &str = "FOLDER_DELETE_FAILED";

    // Filters (Sieve)
    /// The Sieve script could not be read (ManageSieve down or refused); `detail` has why.
    pub const SIEVE_UNAVAILABLE: &str = "SIEVE_UNAVAILABLE";
    /// The server did not accept the script; `detail` has its message.
    pub const SIEVE_REJECTED: &str = "SIEVE_REJECTED";
    /// Server-side Sieve is not set up (blocking senders needs it).
    pub const SIEVE_NOT_CONFIGURED: &str = "SIEVE_NOT_CONFIGURED";
    /// The rule cannot be saved as given; `detail` has why.
    pub const FILTER_INVALID: &str = "FILTER_INVALID";
    /// Server-side Sieve mode: the rule at that place in the script is no
    /// longer the one the client listed (the script changed meanwhile).
    pub const FILTER_CHANGED: &str = "FILTER_CHANGED";

    // Validation of settings and lists
    pub const NAME_REQUIRED: &str = "NAME_REQUIRED";
    pub const NAME_TOO_LONG: &str = "NAME_TOO_LONG";
    pub const EMAIL_REQUIRED: &str = "EMAIL_REQUIRED";
    /// Another identity already has this address (case-insensitive).
    pub const IDENTITY_EMAIL_EXISTS: &str = "IDENTITY_EMAIL_EXISTS";
    /// A connected account's own address: it goes with the account, not on its own.
    pub const IDENTITY_ACCOUNT_ADDRESS: &str = "IDENTITY_ACCOUNT_ADDRESS";
    /// The default identity: another one is made the default before it is deleted.
    pub const IDENTITY_DEFAULT: &str = "IDENTITY_DEFAULT";
    pub const SUBJECT_TOO_LONG: &str = "SUBJECT_TOO_LONG";
    pub const TEMPLATE_TOO_LARGE: &str = "TEMPLATE_TOO_LARGE";
    /// A settings value the server does not accept; `detail` has the field.
    pub const INVALID_SETTING: &str = "INVALID_SETTING";
    /// The uploaded vCard file is missing or unreadable.
    pub const CONTACTS_IMPORT_INVALID: &str = "CONTACTS_IMPORT_INVALID";

    // App tokens (routes/app_tokens.rs)
    /// The user has as many app tokens as allowed.
    pub const TOKEN_LIMIT: &str = "TOKEN_LIMIT";

    // Tag administration (routes/tag_admin.rs)
    /// Another tag has this name; `detail` has it.
    pub const TAG_EXISTS: &str = "TAG_EXISTS";
    /// A tag job (merge, archive as tags, restore) is running already.
    pub const TAG_JOB_BUSY: &str = "TAG_JOB_BUSY";
    /// "Select all N matching": another job over many messages (a bulk
    /// action or a tag job) is running already.
    pub const BULK_JOB_BUSY: &str = "BULK_JOB_BUSY";
    /// "Select all N matching": deleting for good was not confirmed, or the
    /// messages are not in the trash (they go to the trash first).
    pub const DELETE_NOT_CONFIRMED: &str = "DELETE_NOT_CONFIRMED";
    /// "Select all N matching": the set is not the one the user confirmed
    /// any more (mail came or went); `detail` has the new count.
    pub const BULK_SET_CHANGED: &str = "BULK_SET_CHANGED";
    /// Empty Trash and Junk: the settings were changed since the page loaded them.
    pub const AUTO_EMPTY_CHANGED: &str = "AUTO_EMPTY_CHANGED";
    /// Empty Trash and Junk: a folder turned on or shortened without its preview.
    pub const AUTO_EMPTY_NOT_PREVIEWED: &str = "AUTO_EMPTY_NOT_PREVIEWED";
    /// "Select all N matching" or its Undo: the server renumbered a folder's
    /// messages (UIDVALIDITY changed); `detail` has the folder.
    pub const BULK_FOLDER_RENUMBERED: &str = "BULK_FOLDER_RENUMBERED";
    /// A standard folder (Inbox, Sent, ...) cannot be archived as tags or
    /// restored into; `detail` has the folder.
    pub const FOLDER_NOT_ARCHIVABLE: &str = "FOLDER_NOT_ARCHIVABLE";
    /// There is no archive folder (and it was not to be created).
    pub const ARCHIVE_FOLDER_MISSING: &str = "ARCHIVE_FOLDER_MISSING";
    /// AI agents (MCP) are turned off on this server (`MCP_ENABLED=false`).
    pub const MCP_DISABLED: &str = "MCP_DISABLED";
    /// OAuth for AI agents is off (`MCP_OAUTH_ENABLED=false`, `MCP_ENABLED=false`).
    pub const OAUTH_DISABLED: &str = "OAUTH_DISABLED";
    /// An app's OAuth authorization request is not valid (unknown app, a
    /// redirect URI it did not register, no PKCE); the message says why.
    pub const OAUTH_REQUEST_INVALID: &str = "OAUTH_REQUEST_INVALID";
    /// Webhooks are off on this server (WEBHOOKS_ENABLED=false, DEMO_MODE).
    pub const WEBHOOKS_DISABLED: &str = "WEBHOOKS_DISABLED";
    /// The user has the most webhooks allowed.
    pub const WEBHOOK_LIMIT: &str = "WEBHOOK_LIMIT";
    /// The webhook address is not allowed; `detail`: bad_url | refused | http_not_allowed.
    pub const WEBHOOK_URL_REFUSED: &str = "WEBHOOK_URL_REFUSED";
    /// No Immich server is connected (Settings → Accounts).
    pub const IMMICH_NOT_CONNECTED: &str = "IMMICH_NOT_CONNECTED";
    /// The Immich address is not allowed; `detail`: bad_url | refused | http_not_allowed.
    pub const IMMICH_URL_REFUSED: &str = "IMMICH_URL_REFUSED";
    /// Immich does not know the API key.
    pub const IMMICH_BAD_KEY: &str = "IMMICH_BAD_KEY";
    /// The API key lacks a permission; `detail`: Immich's name for it (`asset.download`).
    pub const IMMICH_PERMISSION: &str = "IMMICH_PERMISSION";
    /// The Immich server could not be reached or failed; `detail`: connect,
    /// timeout, tls, redirect, status <n>.
    pub const IMMICH_UNREACHABLE: &str = "IMMICH_UNREACHABLE";
    /// The address answers, but not as an Immich server.
    pub const IMMICH_NOT_IMMICH: &str = "IMMICH_NOT_IMMICH";
    /// No such photo or album in Immich (or not one the key may see).
    pub const IMMICH_NOT_FOUND: &str = "IMMICH_NOT_FOUND";
    /// An AI agent's own check refused the request (`crate::mcp`: a scope the
    /// token lacks, its send limit). Its message is Rave's, not mail content.
    pub const MCP_REFUSED: &str = "MCP_REFUSED";

    // Calendar (routes/calendar.rs)
    /// The repeat rule is refused; `detail` says why (English).
    pub const CALENDAR_RECURRENCE_INVALID: &str = "CALENDAR_RECURRENCE_INVALID";
    /// A meeting someone else organizes (Google, CalDAV), whose guests may not change it.
    pub const CALENDAR_NOT_ORGANIZER: &str = "CALENDAR_NOT_ORGANIZER";
    /// A CalDAV event changed on its server meanwhile; Rave has reloaded it.
    pub const CALENDAR_CONFLICT: &str = "CALENDAR_CONFLICT";
    /// A CalDAV server refused or failed a change; `detail` is the fetch code
    /// (`auth`, `denied`, `connect`...).
    pub const CALENDAR_SERVER_FAILED: &str = "CALENDAR_SERVER_FAILED";
    /// A CardDAV contact changed on its server meanwhile; Rave has reloaded it.
    pub const CONTACT_CONFLICT: &str = "CONTACT_CONFLICT";
    /// A contact with nothing to know it by: it needs a name, an address, a
    /// phone number or a company.
    pub const CONTACT_EMPTY: &str = "CONTACT_EMPTY";
    /// Another contact has the address (one of an address book, or for an
    /// AI agent any): the save would remove it, so it is refused.
    pub const CONTACT_ADDRESS_TAKEN: &str = "CONTACT_ADDRESS_TAKEN";
    /// Contacts to merge changed since they were shown (the preview's
    /// token): reviewed again.
    pub const CONTACT_MERGE_STALE: &str = "CONTACT_MERGE_STALE";
    /// A contact of an address book: not merged in Rave (yet).
    pub const CONTACT_MERGE_NOT_OWN: &str = "CONTACT_MERGE_NOT_OWN";
    /// *Merge all likely*: the contacts disagree on a field; left for review.
    pub const CONTACT_MERGE_CONFLICT: &str = "CONTACT_MERGE_CONFLICT";
    /// A merge undone already, or older than the undo window.
    pub const CONTACT_MERGE_GONE: &str = "CONTACT_MERGE_GONE";
    /// The contact that stayed was changed after the merge: keep the
    /// changes or restore it as before (`mode`).
    pub const CONTACT_MERGE_CHANGED: &str = "CONTACT_MERGE_CHANGED";
    /// The contact that stayed was merged again (`detail`: into which) or
    /// deleted: that is undone first.
    pub const CONTACT_MERGE_LATER: &str = "CONTACT_MERGE_LATER";
    /// A later merge or link of the same contacts (`detail`: its log row)
    /// is still in place: that is undone first.
    pub const CONTACT_UNDO_LATER: &str = "CONTACT_UNDO_LATER";
    /// Contacts to link as one person are not of two or more address books
    /// (contacts of one place are merged instead).
    pub const CONTACT_LINK_NOT_LINKABLE: &str = "CONTACT_LINK_NOT_LINKABLE";
    /// A suggested chat link: the person was linked to a contact since.
    pub const CHAT_LINK_LINKED: &str = "CHAT_LINK_LINKED";
    /// Undoing a suggested chat link: the user linked the person to another
    /// contact since.
    pub const CHAT_LINK_CHANGED: &str = "CHAT_LINK_CHANGED";
    /// Removing chat messages from Rave: more than one request takes
    /// (`detail`: the most).
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub const CHAT_REMOVE_TOO_MANY: &str = "CHAT_REMOVE_TOO_MANY";
}

/// Whether a mail server's reply says the mailbox is over its quota (IMAP
/// `[OVERQUOTA]`, RFC 5530, or the wording servers use without it).
pub fn mentions_quota(reply: &str) -> bool {
    let lower = reply.to_ascii_lowercase();
    lower.contains("overquota") || lower.contains("quota exceeded") || lower.contains("over quota")
}

/// The code for a failed IMAP operation: a connection failure or a full
/// mailbox has its own; anything else gets `otherwise`.
pub fn imap_error_code(e: &crate::imap::error::ImapError, otherwise: &'static str) -> &'static str {
    match e {
        crate::imap::error::ImapError::ConnectionFailed(c) => c.code(),
        other if mentions_quota(&other.to_string()) => codes::QUOTA_EXCEEDED,
        _ => otherwise,
    }
}

/// Structured JSON error envelope returned to clients.
#[derive(Debug, Serialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

/// Body of the error envelope.
#[derive(Debug, Serialize)]
struct ErrorBody {
    code: String,
    message: String,
    status: u16,
    /// Extra text for the translated message (a server's reply, a file name).
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

/// Application-level error type that converts into an Axum response
/// with a structured JSON error envelope.
#[derive(Debug)]
#[allow(dead_code)]
pub enum AppError {
    /// Internal server error (500).
    InternalError(String),
    /// Resource not found (404).
    NotFound(String),
    /// Unauthorized access (401).
    Unauthorized(String),
    /// Bad request (400).
    BadRequest(String),
    /// Service unavailable (503).
    ServiceUnavailable(String),
    /// Any other status, with its own code (413, 415, 422, 502, 504, ...).
    Status {
        status: StatusCode,
        code: &'static str,
        message: String,
    },
    /// `inner` with a specific code (see [`codes`]) in place of its generic
    /// one, and optionally a detail for the translated text. Made with
    /// [`AppError::with_code`]; status and message are `inner`'s.
    Coded {
        code: &'static str,
        detail: Option<String>,
        inner: Box<AppError>,
    },
}

impl AppError {
    /// This error with a specific code (see [`codes`]), keeping its status and message.
    pub fn with_code(self, code: &'static str) -> Self {
        match self {
            AppError::Coded { detail, inner, .. } => AppError::Coded { code, detail, inner },
            other => AppError::Coded { code, detail: None, inner: Box::new(other) },
        }
    }

    /// This error with a detail for the translated text (a server's reply, a
    /// file name). Only sent with a specific code, so call after `with_code`.
    pub fn with_detail(self, detail: impl Into<String>) -> Self {
        match self {
            AppError::Coded { code, inner, .. } => AppError::Coded { code, detail: Some(detail.into()), inner },
            other => other,
        }
    }

    /// The error without its specific code.
    pub fn base(&self) -> &AppError {
        match self {
            AppError::Coded { inner, .. } => inner.base(),
            other => other,
        }
    }

    /// Returns the HTTP status code for this error variant.
    pub fn status_code(&self) -> StatusCode {
        match self {
            AppError::Coded { inner, .. } => inner.status_code(),
            AppError::InternalError(_) => StatusCode::INTERNAL_SERVER_ERROR,
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::ServiceUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            AppError::Status { status, .. } => *status,
        }
    }

    /// Returns the error code string for this error variant.
    pub fn error_code(&self) -> &'static str {
        match self {
            AppError::Coded { code, .. } => code,
            AppError::InternalError(_) => "INTERNAL_ERROR",
            AppError::NotFound(_) => "NOT_FOUND",
            AppError::Unauthorized(_) => "UNAUTHORIZED",
            AppError::BadRequest(_) => "BAD_REQUEST",
            AppError::ServiceUnavailable(_) => "SERVICE_UNAVAILABLE",
            AppError::Status { code, .. } => code,
        }
    }

    /// Returns the human-readable message for this error variant.
    pub fn message(&self) -> &str {
        match self {
            AppError::Coded { inner, .. } => inner.message(),
            AppError::InternalError(msg)
            | AppError::NotFound(msg)
            | AppError::Unauthorized(msg)
            | AppError::BadRequest(msg)
            | AppError::ServiceUnavailable(msg)
            | AppError::Status { message: msg, .. } => msg,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status_code();

        // ServiceUnavailable is returned from many call sites (config checks,
        // pooled IMAP/SMTP errors) that don't log before converting into this
        // type, which left 503s showing up with no trace of why. Log here once,
        // covering every current and future site instead of duplicating a
        // warn! at each one.
        if let AppError::ServiceUnavailable(msg) = self.base() {
            tracing::warn!(message = %msg, code = self.error_code(), "returning 503 Service Unavailable");
        }

        let detail = match &self {
            AppError::Coded { detail, .. } => detail.clone(),
            _ => None,
        };
        let envelope = ErrorEnvelope {
            error: ErrorBody {
                code: self.error_code().to_string(),
                message: self.message().to_string(),
                status: status.as_u16(),
                detail,
            },
        };

        let body = serde_json::to_string(&envelope).unwrap_or_else(|_| {
            r#"{"error":{"code":"INTERNAL_ERROR","message":"Failed to serialize error","status":500}}"#
                .to_string()
        });

        (status, [("content-type", "application/json")], body).into_response()
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.error_code(), self.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn error_to_json(error: AppError) -> (StatusCode, serde_json::Value) {
        let response = error.into_response();
        let status = response.status();
        let body = response.into_body()
            .collect()
            .await
            .expect("body should collect")
            .to_bytes();
        let json: serde_json::Value =
            serde_json::from_slice(&body).expect("body should be valid JSON");
        (status, json)
    }

    #[tokio::test]
    async fn internal_error_returns_500() {
        let (status, json) = error_to_json(AppError::InternalError("something broke".into())).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(json["error"]["code"], "INTERNAL_ERROR");
        assert_eq!(json["error"]["message"], "something broke");
        assert_eq!(json["error"]["status"], 500);
    }

    #[tokio::test]
    async fn not_found_returns_404() {
        let (status, json) = error_to_json(AppError::NotFound("mailbox missing".into())).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], "NOT_FOUND");
        assert_eq!(json["error"]["message"], "mailbox missing");
        assert_eq!(json["error"]["status"], 404);
    }

    #[tokio::test]
    async fn unauthorized_returns_401() {
        let (status, json) = error_to_json(AppError::Unauthorized("bad token".into())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json["error"]["code"], "UNAUTHORIZED");
        assert_eq!(json["error"]["message"], "bad token");
        assert_eq!(json["error"]["status"], 401);
    }

    #[tokio::test]
    async fn bad_request_returns_400() {
        let (status, json) = error_to_json(AppError::BadRequest("invalid input".into())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], "BAD_REQUEST");
        assert_eq!(json["error"]["message"], "invalid input");
        assert_eq!(json["error"]["status"], 400);
    }

    #[tokio::test]
    async fn service_unavailable_returns_503() {
        let (status, json) =
            error_to_json(AppError::ServiceUnavailable("IMAP down".into())).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(json["error"]["code"], "SERVICE_UNAVAILABLE");
        assert_eq!(json["error"]["message"], "IMAP down");
        assert_eq!(json["error"]["status"], 503);
    }

    #[tokio::test]
    async fn coded_error_keeps_status_and_message_with_its_own_code() {
        let err = AppError::BadRequest("Folder name cannot be empty".into()).with_code(codes::FOLDER_NAME_EMPTY);
        let (status, json) = error_to_json(err).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], "FOLDER_NAME_EMPTY");
        assert_eq!(json["error"]["message"], "Folder name cannot be empty");
        assert_eq!(json["error"]["status"], 400);
        assert!(json["error"].get("detail").is_none(), "no detail unless given");
    }

    #[tokio::test]
    async fn coded_error_carries_its_detail() {
        let err = AppError::ServiceUnavailable("Failed to send email: Rejected by server: 554 no".into())
            .with_code(codes::SEND_REJECTED)
            .with_detail("554 no");
        let (status, json) = error_to_json(err).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(json["error"]["code"], "SEND_REJECTED");
        assert_eq!(json["error"]["detail"], "554 no");
        assert!(json["error"]["message"].as_str().unwrap().starts_with("Failed to send email"));
    }

    #[test]
    fn detail_without_a_code_is_dropped_and_a_new_code_keeps_the_detail() {
        let plain = AppError::BadRequest("x".into()).with_detail("d");
        assert!(matches!(plain, AppError::BadRequest(_)));
        let recoded = AppError::BadRequest("x".into())
            .with_code(codes::NAME_REQUIRED)
            .with_detail("d")
            .with_code(codes::NAME_TOO_LONG);
        assert_eq!(recoded.error_code(), "NAME_TOO_LONG");
        assert!(matches!(recoded, AppError::Coded { detail: Some(ref d), .. } if d == "d"));
        assert!(matches!(recoded.base(), AppError::BadRequest(_)));
    }

    #[test]
    fn generic_errors_keep_their_generic_codes() {
        assert_eq!(AppError::BadRequest("x".into()).error_code(), "BAD_REQUEST");
        assert_eq!(AppError::ServiceUnavailable("x".into()).error_code(), "SERVICE_UNAVAILABLE");
    }

    #[test]
    fn connect_errors_have_distinct_codes() {
        let all = [
            ConnectError::ConnectionRefused,
            ConnectError::Timeout,
            ConnectError::TlsHandshake,
            ConnectError::Unreachable,
            ConnectError::BadServerResponse,
            ConnectError::Protocol,
        ];
        let codes: std::collections::HashSet<_> = all.iter().map(ConnectError::code).collect();
        assert_eq!(codes.len(), all.len());
        assert_eq!(ConnectError::Unreachable.code(), "SERVER_UNREACHABLE");
    }

    #[test]
    fn quota_replies_are_recognised() {
        assert!(mentions_quota("NO [OVERQUOTA] Quota exceeded (mailbox for user is full)"));
        assert!(mentions_quota("Mailbox is over quota"));
        assert!(!mentions_quota("NO [ALREADYEXISTS] Mailbox exists"));
        use crate::imap::error::ImapError;
        assert_eq!(imap_error_code(&ImapError::ProtocolError("NO [OVERQUOTA] full".into()), "X"), "QUOTA_EXCEEDED");
        assert_eq!(imap_error_code(&ImapError::ConnectionFailed(ConnectError::Timeout), "X"), "SERVER_TIMEOUT");
        assert_eq!(imap_error_code(&ImapError::ProtocolError("NO".into()), "X"), "X");
    }

    /// An I/O error as async-imap makes it for a response that does not parse.
    fn parse_error(input: &[u8], response: &str) -> std::io::Error {
        std::io::Error::other(format!(
            "Error(Error {{ input: {input:?}, code: Tag }}) during parsing of {:?}",
            response
        ))
    }

    #[test]
    fn a_response_that_does_not_parse_is_a_protocol_error() {
        let e = parse_error(b"(FLAGS \\Seen)\r\n", "* 1 FETCH (UID 7 FLAGS \\Seen)\r\n");
        assert_eq!(ConnectError::from_io(&e), ConnectError::Protocol);
        assert_eq!(ConnectError::from_io(&e).code(), "SERVER_PROTOCOL");
        assert_ne!(ConnectError::from_io(&e).code(), codes::SERVER_UNREACHABLE);
        // A lost connection is still unreachable.
        let eof = std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "bytes remaining in stream");
        assert_eq!(ConnectError::from_io(&eof), ConnectError::Unreachable);
    }

    #[test]
    fn parse_errors_are_logged_as_text_not_bytes() {
        let e = parse_error(b"FLAGS \\Seen)", "* 1 FETCH (UID 7 FLAGS \\Seen)");
        let text = describe_io(&e);
        assert!(text.starts_with("unparsable IMAP response (Tag) at "), "{text}");
        assert!(text.contains("FLAGS"), "{text}");
        assert!(!text.contains("[70, 76"), "{text}");
        // Long responses are cut, invalid UTF-8 is replaced.
        let long = parse_error(&[0xff, b'x'], &"y".repeat(5000));
        let text = describe_io(&long);
        assert!(text.len() < 600, "{}", text.len());
        assert!(text.contains('\u{fffd}') && text.ends_with("...\""), "{text}");
        // Other errors are shown as they are.
        assert_eq!(describe_io(&std::io::Error::other("dns failure")), "dns failure");
    }

    #[test]
    fn connect_error_from_io_connection_refused() {
        let e = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused");
        assert_eq!(ConnectError::from_io(&e), ConnectError::ConnectionRefused);
    }

    #[test]
    fn connect_error_from_io_timed_out() {
        let e = std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out");
        assert_eq!(ConnectError::from_io(&e), ConnectError::Timeout);
    }

    #[test]
    fn connect_error_from_io_other_is_unreachable() {
        let e = std::io::Error::other("dns failure");
        assert_eq!(ConnectError::from_io(&e), ConnectError::Unreachable);
    }

    #[test]
    fn connect_error_display_messages_are_user_friendly() {
        let cases = [
            (ConnectError::ConnectionRefused, "Connection refused"),
            (ConnectError::Timeout, "Connection timed out"),
            (ConnectError::TlsHandshake, "Could not establish a secure connection"),
            (ConnectError::Unreachable, "Could not reach the server"),
            (ConnectError::BadServerResponse, "The server returned an unexpected response"),
        ];
        for (variant, expected_prefix) in cases {
            let msg = variant.to_string();
            assert!(
                msg.starts_with(expected_prefix),
                "expected '{msg}' to start with '{expected_prefix}'"
            );
        }
    }
}
