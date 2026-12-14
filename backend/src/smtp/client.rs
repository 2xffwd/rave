//! SMTP client abstraction and real implementation.

use async_trait::async_trait;
use tracing::warn;

use crate::error::ConnectError;

// Import and re-export types for backward compatibility
pub use crate::smtp::error::SmtpError;
pub use crate::smtp::types::{AttachmentData, PgpMode, PgpSendParams, SendableMessage, SmtpCredentials};

// ---------------------------------------------------------------------------
// Trait definition
// ---------------------------------------------------------------------------

/// Abstraction over SMTP operations.
///
/// Every method receives explicit connection parameters so that the trait
/// remains stateless — no persistent connections are held.
///
/// The `Send + Sync` bounds allow implementations to be shared across
/// Tokio tasks and stored in `Arc`.
#[async_trait]
pub trait SmtpClient: Send + Sync {
    /// Send an email message. Returns the generated Message-ID on success.
    async fn send_message(
        &self,
        creds: &SmtpCredentials,
        message: &SendableMessage,
    ) -> Result<String, SmtpError>;

    /// Connect and log in (SMTP AUTH) without sending anything.
    async fn test_login(&self, creds: &SmtpCredentials) -> Result<(), SmtpError>;
}

/// The SMTP transport for these credentials. The configured server uses the
/// pre-built TLS parameters (custom CA, connect address); other servers
/// (identities sending through another account) use the system roots.
fn build_transport(
    creds: &SmtpCredentials,
) -> Result<lettre::AsyncSmtpTransport<lettre::Tokio1Executor>, SmtpError> {
    use lettre::transport::smtp::authentication::{Credentials, Mechanism};
    use lettre::transport::smtp::client::Tls;
    use lettre::{AsyncSmtpTransport, Tokio1Executor};

    let smtp_creds = Credentials::new(creds.email.clone(), creds.password.clone());
    let starttls = creds.starttls.unwrap_or(creds.port == 587);
    let builder = if creds.tls {
        // When custom TLS params are available (including any extra trusted cert),
        // use builder_dangerous to connect to connect_host for TCP while the
        // params carry the correct SNI hostname and cert trust settings.
        // Without custom params, fall back to lettre's relay helpers which use
        // the host for both TCP and SNI with system CA roots.
        if let Some(params) = creds.tls_params.clone() {
            let tls_mode = if starttls { Tls::Required(params) } else { Tls::Wrapper(params) };
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&creds.connect_host).tls(tls_mode)
        } else if starttls {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&creds.host).map_err(|e| {
                warn!(error = %e, host = creds.host, "SMTP STARTTLS relay setup failed");
                SmtpError::ConnectionFailed(ConnectError::TlsHandshake)
            })?
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&creds.host).map_err(|e| {
                warn!(error = %e, host = creds.host, "SMTP TLS relay setup failed");
                SmtpError::ConnectionFailed(ConnectError::TlsHandshake)
            })?
        }
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&creds.connect_host)
    };
    let mut builder = builder
        .port(creds.port)
        .credentials(smtp_creds)
        .timeout(Some(std::time::Duration::from_secs(60)));
    if creds.xoauth2 {
        builder = builder.authentication(vec![Mechanism::Xoauth2]);
    }
    Ok(builder.build())
}

/// Classify a lettre error.
fn map_send_error(e: lettre::transport::smtp::Error, host: &str) -> SmtpError {
    if e.is_tls() {
        warn!(error = %e, host = host, "SMTP TLS error");
        SmtpError::ConnectionFailed(ConnectError::TlsHandshake)
    } else if e.is_timeout() {
        warn!(host = host, "SMTP connection timed out");
        SmtpError::ConnectionFailed(ConnectError::Timeout)
    } else if e.is_transport_shutdown() {
        warn!(error = %e, host = host, "SMTP transport shutdown unexpectedly");
        SmtpError::ConnectionFailed(ConnectError::Unreachable)
    } else {
        let msg = e.to_string();
        if msg.to_lowercase().contains("authentication")
            || msg.to_lowercase().contains("credentials")
            || msg.to_lowercase().contains("auth")
        {
            warn!(error = %e, host = host, "SMTP authentication failed");
            SmtpError::AuthenticationFailed
        } else if e.is_permanent() {
            warn!(error = %e, host = host, "SMTP send permanently rejected");
            SmtpError::Rejected(msg)
        } else if msg.to_lowercase().contains("connect")
            || msg.to_lowercase().contains("dns")
            || msg.to_lowercase().contains("resolve")
        {
            warn!(error = %e, host = host, "SMTP connection failed");
            SmtpError::ConnectionFailed(ConnectError::Unreachable)
        } else {
            warn!(error = %e, host = host, "SMTP send failed");
            SmtpError::SendFailed(msg)
        }
    }
}


// ---------------------------------------------------------------------------
// PGP/MIME wrapping helpers
// ---------------------------------------------------------------------------

/// A file attachment. A forwarded message (`message/rfc822`) keeps its own
/// bytes as 7bit or 8bit, as RFC 2046 asks (mail programs do not decode
/// quoted-printable or base64 around a message: Thunderbird then loses its
/// parts), with CRLF line ends. One that cannot go so (a line over 998
/// octets or a NUL byte, which no mail may have, 8-bit text that is not
/// UTF-8, or any 8-bit text inside OpenPGP, `seven_bit`) goes as a plain
/// file, base64 `application/octet-stream` under its .eml name: RFC 2046
/// allows no other encoding for `message/rfc822`. Inside OpenPGP every other
/// file is base64 too.
pub(crate) fn attachment_part(filename: &str, data: &[u8], content_type: &str, seven_bit: bool) -> lettre::message::SinglePart {
    use lettre::message::{header::ContentTransferEncoding, header::ContentType, Attachment, Body};
    let ct: ContentType = content_type.parse().unwrap_or(ContentType::TEXT_PLAIN);
    let attachment = Attachment::new(filename.to_string());
    if content_type.trim().to_ascii_lowercase().starts_with("message/rfc822") {
        let crlf = crlf_line_ends(data);
        // lettre's own choice wants lines under 76 characters for 7bit, so a
        // message with base64 parts (76 and CRLF) would become quoted-printable.
        let encoding = match message_encoding(&crlf) {
            Some(true) => Some(ContentTransferEncoding::SevenBit),
            Some(false) if !seven_bit && std::str::from_utf8(&crlf).is_ok() => Some(ContentTransferEncoding::EightBit),
            _ => None,
        };
        if let Some(encoding) = encoding {
            return attachment.body(Body::dangerous_pre_encoded(crlf, encoding), ct);
        }
        let file = ContentType::parse("application/octet-stream").unwrap_or(ContentType::TEXT_PLAIN);
        return match Body::new_with_encoding(data.to_vec(), ContentTransferEncoding::Base64) {
            Ok(body) => attachment.body(body, file),
            Err(_) => attachment.body(data.to_vec(), file),
        };
    }
    if seven_bit && let Ok(body) = Body::new_with_encoding(data.to_vec(), ContentTransferEncoding::Base64) {
        return attachment.body(body, ct);
    }
    attachment.body(data.to_vec(), ct)
}

/// The bytes with every line ending in CRLF (a lone LF or CR becomes one).
fn crlf_line_ends(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 50);
    let mut i = 0;
    while i < data.len() {
        match data[i] {
            b'\r' if data.get(i + 1) == Some(&b'\n') => {
                out.extend_from_slice(b"\r\n");
                i += 2;
                continue;
            }
            b'\r' | b'\n' => out.extend_from_slice(b"\r\n"),
            b => out.push(b),
        }
        i += 1;
    }
    if !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Whether CRLF-ended bytes may go as they are: `Some(true)` for 7bit (ASCII),
/// `Some(false)` for 8bit, `None` with a NUL byte or a line over 998 octets.
fn message_encoding(crlf: &[u8]) -> Option<bool> {
    if crlf.contains(&0) || crlf.split(|&b| b == b'\n').any(|line| line.len() > 999) {
        return None;
    }
    Some(crlf.is_ascii())
}

/// The `text/calendar` part for an iCalendar object, with `method=` from its METHOD.
pub(crate) fn calendar_part(ics: &str) -> lettre::message::SinglePart {
    let method = ics
        .lines()
        .find_map(|l| l.trim().strip_prefix("METHOD:"))
        .unwrap_or("PUBLISH")
        .trim()
        .to_string();
    let ct = lettre::message::header::ContentType::parse(&format!("text/calendar; charset=UTF-8; method={method}"))
        .unwrap_or(lettre::message::header::ContentType::TEXT_PLAIN);
    lettre::message::SinglePart::builder().content_type(ct).body(ics.to_string())
}

/// Domain for a generated Message-ID: the sender's domain, or the SMTP host when the
/// sender has none (should not happen for a parsed mailbox, but never emit `<...@>`).
fn message_id_domain<'a>(from_domain: &'a str, smtp_host: &'a str) -> &'a str {
    if from_domain.is_empty() { smtp_host } else { from_domain }
}

/// Normalize line endings to CRLF.
fn to_crlf(s: &str) -> String {
    // One pass (an armored message can be large): a lone CR or LF becomes CRLF.
    let mut out = String::with_capacity(s.len() + s.len() / 60 + 2);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    out
}

/// Extract envelope headers from formatted RFC 822 bytes, stripping MIME-specific
/// headers (Content-Type, MIME-Version) so they can be replaced by PGP variants.
fn filter_envelope_headers(raw: &str) -> String {
    let (headers_str, _) = raw
        .split_once("\r\n\r\n")
        .or_else(|| raw.split_once("\n\n"))
        .unwrap_or((raw, ""));

    let mut result: Vec<&str> = Vec::new();
    let mut skip_continuation = false;

    for line in headers_str.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        // Folded continuation lines start with whitespace.
        if line.starts_with(' ') || line.starts_with('\t') {
            if !skip_continuation {
                result.push(line);
            }
            continue;
        }
        let lower = line.to_ascii_lowercase();
        skip_continuation = lower.starts_with("content-type:")
            || lower.starts_with("mime-version:");
        if !skip_continuation {
            result.push(line);
        }
    }

    result.join("\r\n")
}

/// The body of a message sent with OpenPGP, under its headers, before
/// `wrap_pgp_mime` replaces it: the signed or encrypted body (from the
/// client) holds the text, HTML, inline images and attachments, so they are
/// not built here as well (attachments up to `PGP_REQUEST_LIMIT`). Only a
/// signature from an older client, which covered the text alone, needs it.
pub(crate) fn pgp_headers_only(pgp: &PgpSendParams, text: &str) -> lettre::message::MultiPart {
    use lettre::message::{header::ContentType, MultiPart, SinglePart};
    let text = if matches!(pgp.mode, PgpMode::Sign) && pgp.signed_part.is_none() { text } else { "" };
    MultiPart::alternative().singlepart(SinglePart::builder().content_type(ContentType::TEXT_PLAIN).body(text.to_string()))
}

/// Wrap the inner email bytes in a PGP/MIME envelope per RFC 3156.
pub(crate) fn wrap_pgp_mime(inner_bytes: &[u8], pgp: &PgpSendParams) -> Result<Vec<u8>, String> {
    let raw = std::str::from_utf8(inner_bytes)
        .map_err(|e| format!("Message bytes are not valid UTF-8: {e}"))?;

    let envelope_headers = filter_envelope_headers(raw);
    // Not a line of the signed part's own (its parts have boundaries too).
    let boundary = loop {
        let b = format!("----pgpboundary{}", uuid::Uuid::new_v4().simple());
        if !pgp.signed_part.as_deref().is_some_and(|p| p.contains(&b)) {
            break b;
        }
    };

    let wrapped = match pgp.mode {
        PgpMode::Sign => {
            let sig = pgp.signature.as_deref()
                .ok_or_else(|| "PGP sign mode requires a signature".to_string())?;
            // Armor from openpgp.js ends its lines in LF alone; SMTP needs CRLF.
            let sig = to_crlf(sig);

            // Part 1 is the MIME part the client signed, byte for byte (RFC
            // 3156: headers included). Older clients signed only the text,
            // which this rebuilds (receivers could not verify that) with the
            // transfer encoding it has, so they read it decoded.
            let part: std::borrow::Cow<str> = match pgp.signed_part.as_deref() {
                Some(part) => part.into(),
                None => {
                    let (encoding, text) = extract_text_body(raw);
                    let encoding = encoding.map(|e| format!("Content-Transfer-Encoding: {e}\r\n")).unwrap_or_default();
                    format!("Content-Type: text/plain; charset=utf-8\r\n{encoding}\r\n{}", to_crlf(&text)).into()
                }
            };

            format!(
                "{envelope_headers}\r\n\
                 MIME-Version: 1.0\r\n\
                 Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; \
                 micalg={micalg}; boundary=\"{boundary}\"\r\n\
                 \r\n\
                 --{boundary}\r\n\
                 {part}\r\n\
                 --{boundary}\r\n\
                 Content-Type: application/pgp-signature\r\n\
                 Content-Description: OpenPGP digital signature\r\n\
                 \r\n\
                 {sig}\r\n\
                 --{boundary}--\r\n",
                micalg = pgp.micalg,
            )
        }
        PgpMode::Encrypt => {
            let ct = pgp.ciphertext.as_deref()
                .ok_or_else(|| "PGP encrypt mode requires ciphertext".to_string())?;
            // Armor from openpgp.js ends its lines in LF alone: SMTP servers
            // read that as one line and refuse it past 1000 characters.
            let ct = to_crlf(ct);

            format!(
                "{envelope_headers}\r\n\
                 MIME-Version: 1.0\r\n\
                 Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; \
                 boundary=\"{boundary}\"\r\n\
                 \r\n\
                 --{boundary}\r\n\
                 Content-Type: application/pgp-encrypted\r\n\
                 Content-Description: PGP/MIME version identification\r\n\
                 \r\n\
                 Version: 1\r\n\
                 \r\n\
                 --{boundary}\r\n\
                 Content-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\
                 Content-Description: OpenPGP encrypted message\r\n\
                 Content-Disposition: inline; filename=\"encrypted.asc\"\r\n\
                 \r\n\
                 {ct}\r\n\
                 --{boundary}--\r\n",
            )
        }
    };

    Ok(wrapped.into_bytes())
}

/// Extract the plain-text body from raw RFC 822 bytes for use as Part 1 of
/// a multipart/signed message, as it is encoded there, and its
/// Content-Transfer-Encoding (None: 7bit). Empty if not found.
fn extract_text_body(raw: &str) -> (Option<String>, String) {
    fn split_head(s: &str) -> (&str, &str) {
        s.split_once("\r\n\r\n").or_else(|| s.split_once("\n\n")).unwrap_or((s, ""))
    }
    fn encoding(head: &str) -> Option<String> {
        head.lines()
            .find_map(|l| l.split_once(':').filter(|(n, _)| n.trim().eq_ignore_ascii_case("content-transfer-encoding")))
            .map(|(_, v)| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
    }
    /// The multipart boundary the head's Content-Type names (folded or not).
    fn boundary(head: &str) -> Option<String> {
        let unfolded = head.replace("\r\n ", " ").replace("\r\n\t", " ").replace("\n ", " ").replace("\n\t", " ");
        let ct = unfolded.lines().find(|l| l.split_once(':').is_some_and(|(n, _)| n.trim().eq_ignore_ascii_case("content-type")))?;
        let at = ct.to_ascii_lowercase().find("boundary=")? + "boundary=".len();
        let value = &ct[at..];
        let value = match value.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next()?,
            None => value.split(|c: char| c == ';' || c.is_whitespace()).next()?,
        };
        Some(value.to_string()).filter(|b| !b.is_empty())
    }
    let (head, body) = split_head(raw);

    // For multipart bodies, the first text/plain part, to the boundary line
    // (not to any line starting with "--": a "-- " signature delimiter or an
    // "-----Original Message-----" line is text). For simple single-part, the
    // body IS the text.
    if let Some(start) = body.find("Content-Type: text/plain") {
        let (part_head, part_body) = split_head(&body[start..]);
        let end = boundary(head)
            .and_then(|b| {
                let line = format!("\n--{b}");
                part_body.find(&format!("\r{line}")).or_else(|| part_body.find(&line))
            })
            .unwrap_or(part_body.len());
        return (encoding(part_head), part_body[..end].to_string());
    }
    (encoding(head), body.to_string())
}

// ---------------------------------------------------------------------------
// Real implementation backed by lettre
// ---------------------------------------------------------------------------

/// Production SMTP client that uses `lettre`.
///
/// This is a stateless unit struct — every method creates a fresh connection,
/// performs the operation, and disconnects.
pub struct RealSmtpClient;

#[async_trait]
impl SmtpClient for RealSmtpClient {
    async fn test_login(&self, creds: &SmtpCredentials) -> Result<(), SmtpError> {
        let transport = build_transport(creds)?;
        match transport.test_connection().await {
            Ok(true) => Ok(()),
            Ok(false) => Err(SmtpError::ConnectionFailed(ConnectError::BadServerResponse)),
            Err(e) => Err(map_send_error(e, &creds.host)),
        }
    }

    async fn send_message(
        &self,
        creds: &SmtpCredentials,
        message: &SendableMessage,
    ) -> Result<String, SmtpError> {
        use lettre::message::{
            header::ContentType, Attachment, Mailbox, MessageBuilder, MultiPart, SinglePart,
        };
        use lettre::AsyncTransport;

        // Build the email message.
        let from_mailbox: Mailbox = message
            .from
            .parse()
            .map_err(|e: lettre::address::AddressError| SmtpError::SendFailed(e.to_string()))?;

        // Generate a unique Message-ID in the sender's own domain. The SMTP host is often an
        // internal name (e.g. a relay on the LAN), and a Message-ID in a domain that does not
        // exist publicly scores worse with spam filters.
        let message_id = format!(
            "<{}.{}@{}>",
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4(),
            message_id_domain(from_mailbox.email.domain(), &creds.host)
        );

        let mut builder: MessageBuilder = lettre::Message::builder()
            .from(from_mailbox)
            .subject(&message.subject)
            .message_id(Some(message_id.clone()));

        // Add To recipients.
        for addr in &message.to {
            let mailbox: Mailbox = addr
                .parse()
                .map_err(|_: lettre::address::AddressError| SmtpError::InvalidAddress(addr.clone()))?;
            builder = builder.to(mailbox);
        }

        // Add CC recipients.
        for addr in &message.cc {
            let mailbox: Mailbox = addr
                .parse()
                .map_err(|_: lettre::address::AddressError| SmtpError::InvalidAddress(addr.clone()))?;
            builder = builder.cc(mailbox);
        }

        // Add BCC recipients.
        for addr in &message.bcc {
            let mailbox: Mailbox = addr
                .parse()
                .map_err(|_: lettre::address::AddressError| SmtpError::InvalidAddress(addr.clone()))?;
            builder = builder.bcc(mailbox);
        }

        // Reply-To of the sending identity (skipped if it does not parse).
        if let Some(mailbox) = message.reply_to.as_deref().and_then(|r| r.parse::<Mailbox>().ok()) {
            builder = builder.reply_to(mailbox);
        }

        // Add In-Reply-To header.
        if let Some(ref irt) = message.in_reply_to {
            builder = builder.in_reply_to(irt.clone());
        }

        // Add References header.
        if let Some(ref refs) = message.references {
            builder = builder.references(refs.clone());
        }

        // RFC 3834: automated replies must identify themselves to prevent loops.
        if message.auto_submitted {
            use lettre::message::header::{HeaderName, HeaderValue};
            let name = HeaderName::new_from_ascii_str("Auto-Submitted");
            builder = builder.raw_header(HeaderValue::new(name, "auto-replied".to_string()));
        }

        if message.filter_forward {
            use lettre::message::header::{HeaderName, HeaderValue};
            let name = HeaderName::new_from_ascii_str(crate::smtp::types::FILTER_FORWARD_HEADER);
            builder = builder.raw_header(HeaderValue::new(name, "yes".to_string()));
        }

        // OpenPGP: the signed or encrypted body replaces everything below the
        // headers, so only those are built (not the attachments once more).
        if let Some(ref pgp) = message.pgp {
            let email = builder
                .multipart(pgp_headers_only(pgp, &message.text_body))
                .map_err(|e| SmtpError::SendFailed(e.to_string()))?;
            let transport = build_transport(creds)?;
            let pgp_bytes = wrap_pgp_mime(&email.formatted(), pgp).map_err(SmtpError::SendFailed)?;
            transport
                .send_raw(email.envelope(), &pgp_bytes)
                .await
                .map_err(|e| map_send_error(e, &creds.host))?;
            return Ok(message_id);
        }

        // Separate inline images (those with content_id referenced in HTML)
        // from regular file attachments.
        let html_body = message.html_body.as_deref().unwrap_or("");
        let (inline_atts, file_atts): (Vec<_>, Vec<_>) =
            message.attachments.iter().partition(|att| {
                att.content_id
                    .as_ref()
                    .is_some_and(|cid| html_body.contains(&format!("cid:{cid}")))
            });

        // Build the body part(s).
        let body_part = if let Some(ref html) = message.html_body {
            if inline_atts.is_empty() {
                MultiPart::alternative()
                    .singlepart(
                        SinglePart::builder()
                            .content_type(ContentType::TEXT_PLAIN)
                            .body(message.text_body.clone()),
                    )
                    .singlepart(
                        SinglePart::builder()
                            .content_type(ContentType::TEXT_HTML)
                            .body(html.clone()),
                    )
            } else {
                let mut related = MultiPart::related().singlepart(
                    SinglePart::builder()
                        .content_type(ContentType::TEXT_HTML)
                        .body(html.clone()),
                );
                for att in &inline_atts {
                    let ct: ContentType = att
                        .content_type
                        .parse()
                        .unwrap_or(ContentType::TEXT_PLAIN);
                    let cid = att.content_id.as_deref().unwrap_or("unknown");
                    let inline_part =
                        Attachment::new_inline(cid.to_string()).body(att.data.clone(), ct);
                    related = related.singlepart(inline_part);
                }

                MultiPart::alternative()
                    .singlepart(
                        SinglePart::builder()
                            .content_type(ContentType::TEXT_PLAIN)
                            .body(message.text_body.clone()),
                    )
                    .multipart(related)
            }
        } else {
            MultiPart::alternative().singlepart(
                SinglePart::builder()
                    .content_type(ContentType::TEXT_PLAIN)
                    .body(message.text_body.clone()),
            )
        };

        // A calendar object (iMIP) is one more alternative of the body, with its
        // METHOD repeated in the content type, as calendar programs expect.
        let body_part = match &message.calendar {
            Some(ics) => body_part.singlepart(calendar_part(ics)),
            None => body_part,
        };

        // Build the final email — wrap in mixed multipart if there are file attachments.
        let email = if file_atts.is_empty() {
            builder
                .multipart(body_part)
                .map_err(|e| SmtpError::SendFailed(e.to_string()))?
        } else {
            let mut mixed = MultiPart::mixed().multipart(body_part);
            for att in &file_atts {
                mixed = mixed.singlepart(attachment_part(&att.filename, &att.data, &att.content_type, false));
            }
            builder
                .multipart(mixed)
                .map_err(|e| SmtpError::SendFailed(e.to_string()))?
        };

        let transport = build_transport(creds)?;

        transport.send(email).await.map_err(|e| map_send_error(e, &creds.host))?;

        Ok(message_id)
    }
}

// ---------------------------------------------------------------------------
// Mock implementation (test-only)
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "mock.rs"]
pub mod mock;

#[cfg(test)]
mod message_id_tests {
    use super::message_id_domain;

    #[test]
    fn uses_sender_domain() {
        assert_eq!(message_id_domain("example.se", "relay.lan"), "example.se");
    }

    #[test]
    fn falls_back_to_smtp_host() {
        assert_eq!(message_id_domain("", "relay.lan"), "relay.lan");
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::*;
    use crate::smtp::types::{PgpMode, PgpSendParams};

    fn inner_message(body: &str) -> Vec<u8> {
        format!(
            "From: alice@example.com\r\n\
             To: bob@example.com\r\n\
             Subject: Test\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             MIME-Version: 1.0\r\n\
             \r\n\
             {body}"
        )
        .into_bytes()
    }

    #[test]
    fn sign_produces_multipart_signed_structure() {
        let params = PgpSendParams {
            mode: PgpMode::Sign,
            signature: Some("-----BEGIN PGP SIGNATURE-----\nSIGDATA\n-----END PGP SIGNATURE-----".into()),
            ciphertext: None,
            micalg: "pgp-sha256".into(),
            signed_part: None,
        };
        let output = wrap_pgp_mime(&inner_message("Hello"), &params).unwrap();
        let text = std::str::from_utf8(&output).unwrap();

        assert!(text.contains("multipart/signed"), "must be multipart/signed");
        assert!(text.contains("protocol=\"application/pgp-signature\""), "must carry pgp-signature protocol");
        assert!(text.contains("micalg=pgp-sha256"), "must carry micalg");
        assert!(text.contains("Content-Type: application/pgp-signature"), "must have signature part");
        assert!(text.contains("SIGDATA"), "must include signature body");
        // Envelope headers kept, MIME headers replaced.
        assert!(text.contains("From: alice@example.com"));
        assert!(!text.contains("MIME-Version: 1.0\r\nContent-Type: text/plain"), "inner MIME-Version must be stripped");
    }

    #[test]
    fn sign_sends_the_signed_part_byte_for_byte() {
        let part = "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nGr=C3=BC=C3=9Fe\r\n=46rom here";
        let params = PgpSendParams {
            mode: PgpMode::Sign,
            signature: Some("-----BEGIN PGP SIGNATURE-----\nSIGDATA\n-----END PGP SIGNATURE-----".into()),
            ciphertext: None,
            micalg: "pgp-sha512".into(),
            signed_part: Some(part.into()),
        };
        let output = wrap_pgp_mime(&inner_message("something else"), &params).unwrap();
        let text = std::str::from_utf8(&output).unwrap();
        let boundary = text.split("boundary=\"").nth(1).unwrap().split('"').next().unwrap();
        // What the receiver verifies: between the first boundary line and the CRLF before the next.
        let first = text.split(&format!("--{boundary}\r\n")).nth(1).unwrap();
        let signed = first.strip_suffix("\r\n").unwrap_or(first);
        assert_eq!(signed, part);
        assert!(text.contains("micalg=pgp-sha512"));
        assert!(!text.contains("something else"));
    }

    #[test]
    fn encrypt_produces_multipart_encrypted_structure() {
        let params = PgpSendParams {
            mode: PgpMode::Encrypt,
            signature: None,
            ciphertext: Some("-----BEGIN PGP MESSAGE-----\nCIPHER\n-----END PGP MESSAGE-----".into()),
            micalg: "pgp-sha256".into(),
            signed_part: None,
        };
        let output = wrap_pgp_mime(&inner_message("Secret"), &params).unwrap();
        let text = std::str::from_utf8(&output).unwrap();

        assert!(text.contains("multipart/encrypted"), "must be multipart/encrypted");
        assert!(text.contains("protocol=\"application/pgp-encrypted\""), "must carry pgp-encrypted protocol");
        assert!(text.contains("Content-Type: application/pgp-encrypted\r\n"), "must have version part");
        assert!(text.contains("Version: 1"), "must include RFC 3156 version header");
        assert!(text.contains("Content-Type: application/octet-stream"), "must have ciphertext part");
        assert!(text.contains("CIPHER"), "must include ciphertext body");
    }

    /// Every line ends in CRLF and stays within SMTP's 998 characters.
    fn assert_smtp_lines(text: &str) {
        assert!(!text.replace("\r\n", "").contains('\n'), "bare LF in the message");
        assert!(!text.replace("\r\n", "").contains('\r'), "bare CR in the message");
        assert!(text.split("\r\n").all(|l| l.len() <= 998), "a line over 998 characters");
    }

    #[test]
    fn to_crlf_ends_every_line_in_crlf_once() {
        assert_eq!(to_crlf("a\nb\r\nc\rd\r\n\re"), "a\r\nb\r\nc\r\nd\r\n\r\ne");
        assert_eq!(to_crlf("Grüße\n"), "Grüße\r\n");
    }

    #[test]
        fn armor_with_lf_line_ends_goes_out_in_crlf_lines() {
        // openpgp.js armors in 64-character lines ending in LF alone; a large
        // message (attachments) was one 1000+ character line to the server.
        let armor = |kind: &str| {
            let body = vec!["A".repeat(64); 200].join("\n");
            format!("-----BEGIN PGP {kind}-----\n\n{body}\n=ABCD\n-----END PGP {kind}-----\n")
        };
        let encrypt = PgpSendParams {
            mode: PgpMode::Encrypt,
            signature: None,
            ciphertext: Some(armor("MESSAGE")),
            micalg: "pgp-sha256".into(),
            signed_part: None,
        };
        let out = wrap_pgp_mime(&inner_message("Secret"), &encrypt).unwrap();
        assert_smtp_lines(std::str::from_utf8(&out).unwrap());

        let sign = PgpSendParams {
            mode: PgpMode::Sign,
            signature: Some(armor("SIGNATURE")),
            ciphertext: None,
            micalg: "pgp-sha256".into(),
            signed_part: Some("Content-Type: text/plain; charset=us-ascii\r\n\r\nHello\r\n".into()),
        };
        let out = wrap_pgp_mime(&inner_message("Hello"), &sign).unwrap();
        assert_smtp_lines(std::str::from_utf8(&out).unwrap());
    }

    #[test]
    fn sign_without_signature_returns_err() {
        let params = PgpSendParams {
            mode: PgpMode::Sign,
            signature: None,
            ciphertext: None,
            micalg: "pgp-sha256".into(),
            signed_part: None,
        };
        assert!(wrap_pgp_mime(&inner_message("Hi"), &params).is_err());
    }

    #[test]
    fn encrypt_without_ciphertext_returns_err() {
        let params = PgpSendParams {
            mode: PgpMode::Encrypt,
            signature: None,
            ciphertext: None,
            micalg: "pgp-sha256".into(),
            signed_part: None,
        };
        assert!(wrap_pgp_mime(&inner_message("Hi"), &params).is_err());
    }

    #[test]
    fn non_utf8_inner_returns_err() {
        let params = PgpSendParams {
            mode: PgpMode::Sign,
            signature: Some("SIG".into()),
            ciphertext: None,
            micalg: "pgp-sha256".into(),
            signed_part: None,
        };
        // 0xFF is not valid UTF-8.
        assert!(wrap_pgp_mime(&[0xFF, 0xFE], &params).is_err());
    }
}

#[cfg(test)]
mod auth_tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// A fake SMTP server (no TLS) that accepts AUTH PLAIN for user/pass and
    /// AUTH XOAUTH2 for user/token; it reports the AUTH lines it got.
    async fn fake_smtp() -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
        use base64::Engine;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let (r, mut w) = tokio::io::split(sock);
                    let mut lines = BufReader::new(r).lines();
                    w.write_all(b"220 fake ESMTP\r\n").await.unwrap();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let upper = line.to_ascii_uppercase();
                        let reply: &[u8] = if upper.starts_with("EHLO") {
                            b"250-fake\r\n250 AUTH PLAIN LOGIN XOAUTH2\r\n"
                        } else if upper.starts_with("AUTH") {
                            let _ = tx.send(line.clone());
                            let arg = line.split(' ').nth(2).unwrap_or("");
                            let decoded = base64::engine::general_purpose::STANDARD.decode(arg).unwrap_or_default();
                            let ok = decoded == b"\0user\0pass" || decoded == b"user=user\x01auth=Bearer token\x01\x01";
                            if ok { b"235 2.7.0 Accepted\r\n" } else { b"535 5.7.8 Authentication credentials invalid\r\n" }
                        } else if upper.starts_with("QUIT") {
                            let _ = w.write_all(b"221 bye\r\n").await;
                            break;
                        } else {
                            b"250 OK\r\n"
                        };
                        w.write_all(reply).await.unwrap();
                    }
                });
            }
        });
        (port, rx)
    }

    fn creds(port: u16, password: &str, xoauth2: bool) -> SmtpCredentials {
        SmtpCredentials {
            host: "127.0.0.1".into(),
            connect_host: "127.0.0.1".into(),
            port,
            tls: false,
            email: "user".into(),
            password: password.into(),
            tls_params: None,
            starttls: None,
            xoauth2,
        }
    }

    #[tokio::test]
    async fn auth_success_and_failure() {
        let (port, mut seen) = fake_smtp().await;
        RealSmtpClient.test_login(&creds(port, "pass", false)).await.unwrap();
        assert!(seen.recv().await.unwrap().starts_with("AUTH PLAIN"));
        let err = RealSmtpClient.test_login(&creds(port, "wrong", false)).await.unwrap_err();
        assert!(matches!(err, SmtpError::AuthenticationFailed), "{err}");
    }

    #[tokio::test]
    async fn oauth_logins_use_xoauth2() {
        let (port, mut seen) = fake_smtp().await;
        RealSmtpClient.test_login(&creds(port, "token", true)).await.unwrap();
        assert!(seen.recv().await.unwrap().starts_with("AUTH XOAUTH2"));
    }
}

#[cfg(test)]
mod attachment_part_tests {
    use super::attachment_part;

    fn formatted(filename: &str, data: &[u8], ct: &str) -> String {
        String::from_utf8_lossy(&attachment_part(filename, data, ct, false).formatted()).into_owned()
    }

    #[test]
    fn a_forwarded_message_keeps_its_bytes() {
        let eml = b"From: anna@provider.example\r\nSubject: Hello\r\n\r\nSee you.\r\n";
        let part = formatted("Hello.eml", eml, "message/rfc822");
        assert!(part.contains("Content-Type: message/rfc822"), "{part}");
        assert!(part.contains("Content-Transfer-Encoding: 7bit"), "{part}");
        assert!(part.contains("Subject: Hello\r\n\r\nSee you."), "{part}");
        assert!(part.contains("filename=\"Hello.eml\""), "{part}");
    }

    #[test]
    fn a_forwarded_message_with_a_base64_attachment_stays_7bit() {
        // 76-character base64 lines, as every mail program writes them.
        let line = "A".repeat(76);
        let eml = format!(
            "Subject: Report\r\nContent-Type: multipart/mixed; boundary=\"XYZ\"\r\n\r\n--XYZ\r\nContent-Type: application/pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n{line}\r\n{line}\r\n--XYZ--\r\n"
        );
        let part = formatted("Report.eml", eml.as_bytes(), "message/rfc822");
        assert!(part.contains("Content-Transfer-Encoding: 7bit"), "{part}");
        assert!(part.contains("boundary=\"XYZ\"\r\n"), "{part}");
        assert!(part.contains(&format!("{line}\r\n{line}\r\n--XYZ--")), "{part}");
    }

    #[test]
    fn a_forwarded_message_gets_crlf_line_ends() {
        let part = formatted("Lf.eml", b"Subject: Lf\n\nOne\nTwo\n", "message/rfc822");
        assert!(part.contains("Subject: Lf\r\n\r\nOne\r\nTwo\r\n"), "{part}");
    }

    #[test]
    fn a_forwarded_message_with_8bit_text_is_8bit() {
        let eml = "Subject: Grüße\r\n\r\nBis bald – Anna\r\n".as_bytes();
        let part = formatted("Gruesse.eml", eml, "message/rfc822");
        assert!(part.contains("Content-Transfer-Encoding: 8bit"), "{part}");
        assert!(part.contains("Bis bald – Anna"), "{part}");
    }

    #[test]
    fn a_forwarded_message_with_overlong_lines_falls_back() {
        let mut eml = b"Subject: Long\r\n\r\n".to_vec();
        eml.extend(std::iter::repeat_n(b'x', 1200));
        let part = formatted("Long.eml", &eml, "message/rfc822");
        assert!(!part.contains("Content-Transfer-Encoding: 7bit"), "{part}");
        assert!(!part.contains("Content-Transfer-Encoding: 8bit"), "{part}");
        assert!(part.contains("Content-Transfer-Encoding: base64"), "{part}");
        // Not base64 under message/rfc822, which RFC 2046 does not allow: a file.
        assert!(part.contains("Content-Type: application/octet-stream"), "{part}");
        assert!(part.contains("filename=\"Long.eml\""), "{part}");
    }

    #[test]
    fn a_forwarded_message_with_8bit_text_not_utf8_goes_as_a_file() {
        // Latin-1 "Grüße": a PGP/MIME body (UTF-8) could not hold it.
        let eml = b"Subject: Gr\xfc\xdfe\r\n\r\nBis bald\r\n";
        let part = formatted("Gruesse.eml", eml, "message/rfc822");
        assert!(part.contains("Content-Type: application/octet-stream"), "{part}");
        assert!(part.contains("Content-Transfer-Encoding: base64"), "{part}");
        assert!(part.contains("filename=\"Gruesse.eml\""), "{part}");
    }

    #[test]
    fn inside_openpgp_an_8bit_message_goes_as_a_file() {
        // 7-bit only there: not 8bit, and not base64 under message/rfc822.
        let eml = "Subject: Grüße\r\n\r\nBis bald\r\n".as_bytes();
        let part = String::from_utf8_lossy(&attachment_part("Gruesse.eml", eml, "message/rfc822", true).formatted()).into_owned();
        assert!(part.contains("Content-Type: application/octet-stream"), "{part}");
        assert!(part.contains("Content-Transfer-Encoding: base64"), "{part}");
        let ascii = attachment_part("Hello.eml", b"Subject: Hello\r\n\r\nHi\r\n", "message/rfc822", true).formatted();
        assert!(String::from_utf8_lossy(&ascii).contains("Content-Transfer-Encoding: 7bit"));
    }

    #[test]
    fn other_files_are_encoded_as_before() {
        let part = formatted("photo.jpg", &[0xff, 0xd8, 0xff, 0x00, 0x10], "image/jpeg");
        assert!(part.contains("Content-Transfer-Encoding: base64"), "{part}");
    }
}


#[cfg(test)]
mod pgp_send_tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// A fake SMTP server (no TLS, any login) that hands back the envelope
    /// recipients (`RCPT TO`) and the message it got.
    async fn capturing_smtp() -> (u16, tokio::sync::mpsc::UnboundedReceiver<(Vec<String>, String)>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let (r, mut w) = tokio::io::split(sock);
            let mut lines = BufReader::new(r).lines();
            let mut rcpts = Vec::new();
            w.write_all(b"220 fake ESMTP\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let upper = line.to_ascii_uppercase();
                if upper.starts_with("RCPT TO:") {
                    rcpts.push(line[8..].trim().to_string());
                }
                if upper.starts_with("EHLO") {
                    w.write_all(b"250-fake\r\n250-8BITMIME\r\n250 AUTH PLAIN\r\n").await.unwrap();
                } else if upper.starts_with("AUTH") {
                    w.write_all(b"235 2.7.0 Accepted\r\n").await.unwrap();
                } else if upper == "DATA" {
                    w.write_all(b"354 go on\r\n").await.unwrap();
                    let mut data = String::new();
                    while let Ok(Some(l)) = lines.next_line().await {
                        if l == "." {
                            break;
                        }
                        data.push_str(&l);
                        data.push('\n');
                    }
                    let _ = tx.send((std::mem::take(&mut rcpts), data));
                    w.write_all(b"250 queued\r\n").await.unwrap();
                } else if upper.starts_with("QUIT") {
                    let _ = w.write_all(b"221 bye\r\n").await;
                    break;
                } else {
                    w.write_all(b"250 OK\r\n").await.unwrap();
                }
            }
        });
        (port, rx)
    }

    fn creds(port: u16) -> SmtpCredentials {
        SmtpCredentials {
            host: "127.0.0.1".into(),
            connect_host: "127.0.0.1".into(),
            port,
            tls: false,
            email: "user".into(),
            password: "pass".into(),
            tls_params: None,
            starttls: None,
            xoauth2: false,
        }
    }

    fn message(pgp: PgpSendParams) -> SendableMessage {
        SendableMessage {
            from: "alice@example.com".into(),
            to: vec!["bob@example.com".into()],
            cc: vec![],
            bcc: vec![],
            subject: "Bericht".into(),
            text_body: "Hallo".into(),
            html_body: Some("<p>Hallo</p>".into()),
            in_reply_to: None,
            reply_to: None,
            references: None,
            attachments: vec![AttachmentData {
                filename: "Bericht.pdf".into(),
                content_type: "application/pdf".into(),
                data: b"%PDF-1.7".to_vec(),
                content_id: None,
            }],
            auto_submitted: false,
            filter_forward: false,
            pgp: Some(pgp),
            calendar: None,
        }
    }

    fn encrypt() -> PgpSendParams {
        PgpSendParams {
            mode: PgpMode::Encrypt,
            signature: None,
            ciphertext: Some("-----BEGIN PGP MESSAGE-----\nabc\n-----END PGP MESSAGE-----\n".into()),
            micalg: "pgp-sha256".into(),
            signed_part: None,
        }
    }

    #[tokio::test]
    async fn an_encrypted_message_goes_out_with_its_headers_and_the_ciphertext_only() {
        let (port, mut got) = capturing_smtp().await;
        RealSmtpClient.send_message(&creds(port), &message(encrypt())).await.unwrap();
        let (_, data) = got.recv().await.unwrap();
        for needle in ["From: alice@example.com", "To: bob@example.com", "Subject: Bericht", "Message-ID: <", "multipart/encrypted", "-----BEGIN PGP MESSAGE-----"] {
            assert!(data.contains(needle), "{needle}: {data}");
        }
        assert!(!data.contains("Bericht.pdf") && !data.contains("<p>Hallo</p>"), "{data}");
    }

    #[tokio::test]
    async fn a_bcc_recipient_gets_the_message_but_no_bcc_header_goes_out() {
        let (port, mut got) = capturing_smtp().await;
        let message = SendableMessage { bcc: vec!["carol@example.com".into()], ..message(encrypt()) };
        RealSmtpClient.send_message(&creds(port), &message).await.unwrap();
        let (rcpts, data) = got.recv().await.unwrap();
        assert!(rcpts.iter().any(|r| r.contains("carol@example.com")), "{rcpts:?}");
        assert!(rcpts.iter().any(|r| r.contains("bob@example.com")), "{rcpts:?}");
        assert!(!data.to_ascii_lowercase().contains("bcc:") && !data.contains("carol@example.com"), "{data}");
    }

    #[tokio::test]
    async fn a_signature_of_an_older_client_goes_out_over_the_text() {
        let (port, mut got) = capturing_smtp().await;
        let sign = PgpSendParams {
            mode: PgpMode::Sign,
            signature: Some("-----BEGIN PGP SIGNATURE-----\nsig\n-----END PGP SIGNATURE-----\n".into()),
            ciphertext: None,
            micalg: "pgp-sha256".into(),
            signed_part: None,
        };
        RealSmtpClient.send_message(&creds(port), &message(sign)).await.unwrap();
        let (_, data) = got.recv().await.unwrap();
        let boundary = data.split("boundary=\"").nth(1).unwrap().split('"').next().unwrap();
        let first = data.split(&format!("--{boundary}\n")).nth(1).unwrap();
        assert!(first.starts_with("Content-Type: text/plain") && first.contains("Hallo"), "{data}");
        assert!(data.contains("-----BEGIN PGP SIGNATURE-----"), "{data}");
        assert!(!data.contains("Bericht.pdf") && !data.contains("<p>Hallo</p>"), "{data}");
    }
}
