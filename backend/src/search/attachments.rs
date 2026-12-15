//! Attachment names and contents for the search index: which attachments are
//! read (by Rave itself, the built-in OCR or Tika: `search::extract`), the
//! text that comes back (capped per message), and what to record about the
//! message (indexed, try again later, or wait for Tika).

use std::time::Instant;

use crate::imap::types::ImapAttachment;
use crate::search::engine::{AttachmentFields, AttachmentText};
use crate::search::extract::{ExtractError, Extractor};
use crate::search::tika::effective_type;

/// Most attachment text indexed per message.
pub const MAX_TEXT_PER_MESSAGE: usize = 1024 * 1024;

/// What became of a message's attachments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Every attachment that should be read was read (or cannot be read at
    /// all): `count` of them gave text.
    Done { count: u32 },
    /// Some attachment failed in a way worth another try (timeout, Tika
    /// error): retry later with backoff. Text extracted so far is indexed.
    Retry { count: u32 },
    /// Tika is down, or time ran out before the attachments were read: not
    /// the message's fault, nothing is recorded and it is done later.
    Deferred,
    /// The built-in OCR had no free worker in time (other files, maybe other
    /// users', were being read): nothing is recorded, not even for the
    /// message at the head of the backlog, since it was never tried.
    Waiting,
}

/// The names of the attachments worth indexing: those with a file name,
/// except images embedded in the HTML (they have a Content-ID).
pub fn attachment_names(attachments: &[ImapAttachment]) -> Vec<String> {
    attachments
        .iter()
        .filter(|a| !(a.content_id.is_some() && a.content_type.to_ascii_lowercase().starts_with("image/")))
        .filter_map(|a| a.filename.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string))
        .collect()
}

/// Whether the attachment is read (type allowed, size within limits).
pub fn wanted(tika: &Extractor, content_type: &str, filename: Option<&str>, size: u64) -> bool {
    tika.allows(&effective_type(content_type, filename), size)
}

/// An attachment in a message's cached list (`attachments_json`).
#[derive(serde::Deserialize)]
struct Meta {
    filename: Option<String>,
    #[serde(default)]
    content_type: String,
    #[serde(default)]
    size: u64,
}

/// The `LIKE` patterns that find HEIC/HEIF attachments in the cached lists
/// (`has_heic` decides).
pub const HEIC_LIKE: [&str; 3] = ["%heic%", "%heif%", "%.hif\"%"];

/// Whether a cached attachment list has a HEIC/HEIF picture the built-in
/// OCR reads: after an upgrade to a build that reads them, such messages are
/// read again (`crate::ocr::adds_only_heic`).
pub fn has_heic(ocr: &crate::ocr::Ocr, attachments_json: &str) -> bool {
    let Ok(list) = serde_json::from_str::<Vec<Meta>>(attachments_json) else { return false };
    list.iter().any(|m| {
        let ct = effective_type(&m.content_type, m.filename.as_deref());
        matches!(ct.as_str(), "image/heic" | "image/heif" | "image/heic-sequence" | "image/heif-sequence") && ocr.allows(&ct, m.size)
    })
}

/// Whether a message whose attachments were read before (or given up on)
/// is worth reading again with today's Tika setup: it was given up on (the
/// timeout may be longer now), or it has more attachments Tika would read
/// than gave text (one gave none, or was not sent then: an image before
/// OCR). Without the attachment list, it is read again to find out.
pub fn worth_reading_again(tika: &Extractor, given_up: bool, with_text: u32, attachments_json: Option<&str>) -> bool {
    if given_up {
        return true;
    }
    let Some(list) = attachments_json.and_then(|j| serde_json::from_str::<Vec<Meta>>(j).ok()) else {
        return true;
    };
    let readable = list.iter().filter(|m| tika.allows(&effective_type(&m.content_type, m.filename.as_deref()), m.size)).count();
    readable > with_text as usize
}

/// The names of the attachments that already have text in the index: read
/// again, those are not sent to Tika a second time.
pub fn names_with_text(texts: &[AttachmentText]) -> std::collections::HashSet<String> {
    texts.iter().filter(|t| !t.text.is_empty() && !t.name.is_empty()).map(|t| t.name.clone()).collect()
}

/// The texts kept from the index followed by the new ones (attachments read
/// again), within `MAX_TEXT_PER_MESSAGE`.
pub fn merge_texts(kept: Vec<AttachmentText>, new: Vec<AttachmentText>) -> Vec<AttachmentText> {
    let mut used: usize = kept.iter().map(|t| t.text.len() + 1).sum();
    let mut out = kept;
    for t in new {
        if out.iter().any(|k| k.name == t.name && k.text == t.text) {
            continue;
        }
        if used + t.text.len() + 1 > MAX_TEXT_PER_MESSAGE {
            break;
        }
        used += t.text.len() + 1;
        out.push(t);
    }
    out
}

/// Read the attachments worth reading. `deadline`: no new attachment is
/// started after it, and one Tika is still reading then is abandoned
/// (`Deferred`). An attachment for the built-in OCR waits for a worker until
/// then (`Waiting` if none came free) and, once started, runs to the OCR's
/// own timeout.
pub async fn extract(tika: &Extractor, attachments: &[ImapAttachment], deadline: Instant) -> (AttachmentFields, Outcome) {
    let names = attachment_names(attachments);
    if tika.paused() {
        return (AttachmentFields { names, texts: None }, Outcome::Deferred);
    }
    let mut texts: Vec<AttachmentText> = Vec::new();
    let mut used = 0usize;
    let mut retry = false;
    for (i, a) in attachments.iter().enumerate() {
        let ct = effective_type(&a.content_type, a.filename.as_deref());
        if !tika.allows(&ct, a.data.len() as u64) {
            continue;
        }
        if tika.tika_paused() && tika.needs_tika(&ct, a.data.len() as u64) {
            // Only Tika reads it, and Tika is down: the message waits.
            return (AttachmentFields { names, texts: None }, Outcome::Deferred);
        }
        let room = MAX_TEXT_PER_MESSAGE.saturating_sub(used);
        if room < 64 {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return (AttachmentFields { names, texts: None }, Outcome::Deferred);
        }
        let name = a.filename.clone().unwrap_or_else(|| format!("attachment-{}", i + 1));
        match tika.extract_by(&a.data, &ct, room, Some(deadline)).await {
            Ok(text) => {
                if !text.is_empty() {
                    used += text.len() + 1;
                    texts.push(AttachmentText { name, text });
                }
            }
            Err(ExtractError::Busy) => return (AttachmentFields { names, texts: None }, Outcome::Waiting),
            Err(ExtractError::Down(_) | ExtractError::OutOfTime) => return (AttachmentFields { names, texts: None }, Outcome::Deferred),
            Err(e @ ExtractError::Unreadable(_)) => {
                tracing::debug!(attachment = %name, error = %e, "Attachment skipped");
            }
            Err(e) => {
                tracing::info!(attachment = %name, error = %e, "Attachment text extraction failed; will retry");
                retry = true;
            }
        }
    }
    let count = texts.len() as u32;
    let outcome = if retry { Outcome::Retry { count } } else { Outcome::Done { count } };
    (AttachmentFields { names, texts: Some(texts) }, outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::tika::tests::{FakeTika, dead_url, fake_tika, tika};
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    /// Tika alone.
    fn x(t: crate::search::tika::Tika) -> Extractor {
        Extractor::new(None, Some(std::sync::Arc::new(t)), None)
    }

    #[test]
    fn heic_attachments_are_found_in_the_cached_lists() {
        let ocr = crate::search::extract::tests::fake_ocr();
        let heic = r#"[{"filename":"IMG_0042.HEIC","content_type":"application/octet-stream","size":2000000},{"filename":"a.pdf","content_type":"application/pdf","size":10}]"#;
        let heif = r#"[{"filename":"photo","content_type":"image/heif","size":2000000}]"#;
        assert_eq!(has_heic(&ocr, heic), cfg!(feature = "heic"));
        assert_eq!(has_heic(&ocr, heif), cfg!(feature = "heic"));
        assert!(!has_heic(&ocr, r#"[{"filename":"a.jpg","content_type":"image/jpeg","size":2000000}]"#));
        assert!(!has_heic(&ocr, r#"[{"filename":"big.heic","content_type":"image/heic","size":999000000}]"#), "over OCR_MAX_BYTES");
        assert!(!has_heic(&ocr, "not json"));
    }

    #[tokio::test]
    async fn the_built_in_ocr_reads_images_and_scans() {
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let t = std::sync::Arc::new(crate::search::tika::Tika::new(&url, 1_000_000, Duration::from_secs(2), None).unwrap());
        let both = Extractor::new(None, Some(t), Some(crate::search::extract::tests::fake_ocr()));
        let attachments = vec![
            att("scan.jpg", "image/jpeg", b"photo"),
            att("Fax.TIF", "application/octet-stream", b"fax"),
            att("offert.pdf", "application/pdf", b"pdf"),
            att("anim.gif", "image/gif", b"gif"),
        ];
        let (fields, outcome) = extract(&both, &attachments, later()).await;
        assert_eq!(outcome, Outcome::Done { count: 3 });
        let texts: Vec<_> = fields.texts.unwrap().into_iter().map(|t| t.text).collect();
        assert_eq!(texts, ["ocr: photo", "ocr: fax", "extracted: pdf\n\nocr: pdf"]);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "only the PDF's text layer goes to Tika");
    }

    pub(crate) fn att(name: &str, ct: &str, data: &[u8]) -> ImapAttachment {
        ImapAttachment { filename: Some(name.to_string()), content_type: ct.to_string(), size: data.len(), data: data.to_vec(), content_id: None }
    }

    #[tokio::test]
    async fn with_ocr_large_images_are_read_and_small_ones_skipped() {
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let t = x(crate::search::tika::Tika::new(&url, 1_000_000, Duration::from_secs(2), None).unwrap().with_ocr(true, 1000, 0));
        let attachments = vec![
            att("scan.jpg", "image/jpeg", &[b'k'; 1500]),
            att("logo.png", "image/png", &[b'l'; 999]),
            att("Skanning.TIF", "application/octet-stream", &[b't'; 1000]),
            att("anim.gif", "image/gif", &[b'g'; 5000]),
        ];
        let (fields, outcome) = extract(&t, &attachments, later()).await;
        assert_eq!(outcome, Outcome::Done { count: 2 });
        assert_eq!(hits.load(Ordering::SeqCst), 2, "the small logo and the GIF stay here");
        let names: Vec<_> = fields.texts.unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["scan.jpg", "Skanning.TIF"]);
        // Without OCR no image goes, however large.
        let plain = x(crate::search::tika::Tika::new(&url, 1_000_000, Duration::from_secs(2), None).unwrap());
        assert!(!wanted(&plain, "image/jpeg", Some("scan.jpg"), 1_000_000));
        assert!(wanted(&t, "image/jpeg", Some("scan.jpg"), 1000));
    }

    #[test]
    fn which_messages_are_worth_reading_again() {
        let t = x(crate::search::tika::Tika::new("http://tika:9998", 1_000_000, Duration::from_secs(2), None).unwrap());
        let ocr = x(crate::search::tika::Tika::new("http://tika:9998", 1_000_000, Duration::from_secs(2), None).unwrap().with_ocr(true, 1000, 0));
        let json = |items: &[(&str, &str, u64)]| {
            serde_json::to_string(&items.iter().map(|(n, ct, size)| serde_json::json!({"id": "0", "filename": n, "content_type": ct, "size": size, "content_id": null})).collect::<Vec<_>>()).unwrap()
        };
        let pdf_and_photo = json(&[("a.pdf", "application/pdf", 500), ("photo.jpg", "image/jpeg", 50_000)]);
        // Without OCR the photo does not count: the PDF gave text, nothing to gain.
        assert!(!worth_reading_again(&t, false, 1, Some(&pdf_and_photo)));
        // With OCR the photo was never read.
        assert!(worth_reading_again(&ocr, false, 1, Some(&pdf_and_photo)));
        assert!(!worth_reading_again(&ocr, false, 2, Some(&pdf_and_photo)), "both gave text");
        // A PDF that gave nothing (scanned).
        let scan = json(&[("scan.pdf", "application/pdf", 500)]);
        assert!(worth_reading_again(&t, false, 0, Some(&scan)));
        assert!(!worth_reading_again(&t, false, 1, Some(&scan)));
        // A logo below the floor and a zip do not count.
        let small = json(&[("logo.png", "image/png", 999), ("a.zip", "application/zip", 5000)]);
        assert!(!worth_reading_again(&ocr, false, 0, Some(&small)));
        // Given up on, or no list: read again.
        assert!(worth_reading_again(&t, true, 1, Some(&scan)));
        assert!(worth_reading_again(&t, false, 1, None));
        assert!(worth_reading_again(&t, false, 1, Some("not json")));
    }

    #[test]
    fn merged_texts_keep_the_old_and_add_the_new() {
        let text = |n: &str, t: &str| AttachmentText { name: n.into(), text: t.into() };
        let kept = vec![text("a.pdf", "invoice")];
        assert_eq!(names_with_text(&kept).into_iter().collect::<Vec<_>>(), ["a.pdf"]);
        let merged = merge_texts(kept.clone(), vec![text("scan.jpg", "receipt"), text("a.pdf", "invoice")]);
        assert_eq!(merged, [text("a.pdf", "invoice"), text("scan.jpg", "receipt")]);
        let huge = "x".repeat(MAX_TEXT_PER_MESSAGE);
        assert_eq!(merge_texts(kept, vec![text("big.pdf", &huge)]).len(), 1, "within the cap");
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    #[tokio::test]
    async fn rave_reads_documents_while_tika_is_down() {
        let tika = std::sync::Arc::new(tika(&dead_url().await));
        let x = Extractor::new(Some(crate::search::extract::tests::builtin()), Some(tika), None);
        let docx = crate::search::builtin::tests::docx_with("<w:p><w:r><w:t>garden budget</w:t></w:r></w:p>");
        let only_docx = vec![att("plan.docx", "application/octet-stream", &docx)];
        let (fields, outcome) = extract(&x, &only_docx, later()).await;
        assert_eq!(outcome, Outcome::Done { count: 1 });
        assert_eq!(fields.texts.unwrap()[0].text, "garden budget");
        // A type only Tika reads: the message waits for Tika (found down
        // now), and the next one with it does not even try.
        let with_xlsb = vec![att("plan.docx", "application/octet-stream", &docx), att("old.xlsb", "application/vnd.ms-excel.sheet.binary.macroEnabled.12", b"xlsb")];
        assert_eq!(extract(&x, &with_xlsb, later()).await.1, Outcome::Deferred);
        assert!(x.tika_paused() && !x.paused());
        assert_eq!(extract(&x, &with_xlsb, later()).await.1, Outcome::Deferred);
        assert_eq!(extract(&x, &only_docx, later()).await.1, Outcome::Done { count: 1 }, "documents go on");
    }

    #[tokio::test]
    async fn only_allowed_types_and_sizes_are_sent() {
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let t = x(crate::search::tika::Tika::new(&url, 100, Duration::from_secs(2), None).unwrap());
        let attachments = vec![
            att("offert.pdf", "application/pdf", b"pdf words"),
            att("photo.jpg", "image/jpeg", b"jpeg"),
            att("big.pdf", "application/pdf", &[b'a'; 200]),
            att("notes.docx", "application/octet-stream", b"docx words"),
            ImapAttachment { filename: Some("logo.png".into()), content_type: "image/png".into(), size: 3, data: b"png".to_vec(), content_id: Some("logo".into()) },
        ];
        let (fields, outcome) = extract(&t, &attachments, later()).await;
        assert_eq!(outcome, Outcome::Done { count: 2 });
        assert_eq!(hits.load(Ordering::SeqCst), 2, "the image and the oversized PDF stay here");
        assert_eq!(fields.names, ["offert.pdf", "photo.jpg", "big.pdf", "notes.docx"], "embedded images are not listed");
        let texts = fields.texts.unwrap();
        assert_eq!(texts[0].name, "offert.pdf");
        assert_eq!(texts[0].text, "extracted: pdf words");
        assert_eq!(texts[1].name, "notes.docx");
    }

    #[tokio::test]
    async fn failures_decide_retry_or_deferral() {
        let attachments = vec![att("a.pdf", "application/pdf", b"x")];
        let (url, _) = fake_tika(FakeTika::Status(422)).await;
        assert_eq!(extract(&x(tika(&url)), &attachments, later()).await.1, Outcome::Done { count: 0 });
        let (url, _) = fake_tika(FakeTika::Status(500)).await;
        assert_eq!(extract(&x(tika(&url)), &attachments, later()).await.1, Outcome::Retry { count: 0 });
        let (url, _) = fake_tika(FakeTika::Slow(Duration::from_secs(5))).await;
        let slow = x(crate::search::tika::Tika::new(&url, 1024, Duration::from_millis(200), None).unwrap());
        assert_eq!(extract(&slow, &attachments, later()).await.1, Outcome::Retry { count: 0 });
        // Past the deadline the attachment is left for later, not counted as a failure.
        let (url, _) = fake_tika(FakeTika::Slow(Duration::from_secs(5))).await;
        let deadline = Instant::now() + Duration::from_millis(200);
        assert_eq!(extract(&x(tika(&url)), &attachments, deadline).await.1, Outcome::Deferred);
        // Tika down: deferred, and the next message does not even try.
        let down = x(tika(&dead_url().await));
        let (fields, outcome) = extract(&down, &attachments, later()).await;
        assert_eq!(outcome, Outcome::Deferred);
        assert!(fields.texts.is_none(), "existing text is kept");
        assert_eq!(fields.names, ["a.pdf"], "names are indexed anyway");
        assert!(down.paused());
    }

    #[tokio::test]
    async fn queued_behind_other_files_for_the_ocr_is_waiting() {
        let config: crate::config::AppConfig = figment::Figment::new().merge(("ocr_min_image_bytes", 1)).merge(("ocr_concurrency", 1)).extract().unwrap();
        let ocr = std::sync::Arc::new(crate::ocr::Ocr::new("/bin/sh".into(), vec!["-c".into(), "sleep 1; echo ok".into(), "sh".into()], "/x".into(), "eng".into(), &config));
        let x = Extractor::new(None, None, Some(ocr.clone()));
        let attachments = vec![att("scan.jpg", "image/jpeg", b"photo")];
        let deadline = Instant::now() + Duration::from_millis(300);
        let (busy, (fields, outcome)) = tokio::join!(ocr.extract(b"", "image/png", 10), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            extract(&x, &attachments, deadline).await
        });
        assert_eq!(busy.unwrap(), "ok");
        assert_eq!(outcome, Outcome::Waiting, "never tried: no failed attempt");
        assert!(fields.texts.is_none());
    }
}
