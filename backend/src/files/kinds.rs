//! What kind of file something is (the `type:` filter and the icons), and
//! which mail attachments are mail machinery rather than files.

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// `docs`, `sheets`, `slides`, `pdf`, `images` or `other`: by the name's
/// extension, then by the content type.
pub fn kind_of(name: &str, content_type: &str) -> &'static str {
    let ct = content_type.to_ascii_lowercase();
    match ext_of(name).as_str() {
        "docx" | "doc" | "odt" | "rtf" | "txt" | "md" => "docs",
        "xlsx" | "xls" | "ods" | "csv" => "sheets",
        "pptx" | "ppt" | "odp" => "slides",
        "pdf" => "pdf",
        // Pictures, also those only the editor (PhotoCraft) opens:
        // Photoshop, other editors' files, camera raw, HDR and the rest.
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "heif" | "hif" | "avif" | "svg" | "bmp" | "dib" | "tif" | "tiff" | "ico" | "tga" | "qoi" | "pcx"
        | "jp2" | "jpf" | "jpx" | "j2k" | "j2c" | "jpc"
        | "dds" | "xpm" | "pbm" | "pgm" | "ppm" | "psd" | "psb" | "psdt" | "pcraft" | "ora" | "kra" | "krz" | "xcf" | "pdn" | "exr" | "hdr" | "pfm" | "dpx"
        | "cin" | "fits" | "fit" | "fts" | "dng" | "cr2" | "cr3" | "nef" | "nrw" | "arw" | "pef" | "orf" | "rw2" | "raf" => "images",
        _ if ct.starts_with("image/") => "images",
        _ if ct == "application/pdf" => "pdf",
        _ => "other",
    }
}

/// The kind a `type:` value names (also a few other words for them).
pub fn parse_kind(value: &str) -> Option<&'static str> {
    match value.to_ascii_lowercase().as_str() {
        "docs" | "doc" | "document" | "documents" => Some("docs"),
        "sheets" | "sheet" | "spreadsheet" | "spreadsheets" => Some("sheets"),
        "slides" | "slide" | "presentation" | "presentations" => Some("slides"),
        "pdf" | "pdfs" => Some("pdf"),
        "images" | "image" | "photo" | "photos" => Some("images"),
        "other" => Some("other"),
        _ => None,
    }
}

/// Attachments that are mail machinery, not files someone keeps: calendar
/// invitations, contact cards, signatures, keys, Outlook's TNEF wrapper and
/// delivery reports. They stay on their message and out of the Mail
/// attachments place.
pub fn is_mail_part(name: &str, content_type: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    matches!(
        ext_of(name).as_str(),
        "ics" | "ical" | "ifb" | "vcs" | "vcf" | "vcard" | "asc" | "sig" | "gpg" | "pgp" | "p7s" | "p7m" | "p7c" | "dat"
    ) || ct.starts_with("text/calendar")
        || ct.starts_with("text/vcard")
        || ct.starts_with("text/x-vcard")
        || ct.starts_with("application/pgp")
        || ct.starts_with("application/pkcs7")
        || ct.starts_with("application/x-pkcs7")
        || ct == "application/ms-tnef"
        || ct.starts_with("message/delivery-status")
        || ct.starts_with("message/disposition-notification")
}

/// The content type to keep for an uploaded file: from its name (what the
/// browser sends is only a hint, used when the name says nothing).
pub fn mime_for(name: &str, sent: Option<&str>) -> String {
    if let Some(m) = mime_guess::from_path(name).first() {
        return m.essence_str().to_string();
    }
    sent.map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .filter(|s| s.parse::<mime_guess::mime::Mime>().is_ok())
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_extension_then_type() {
        assert_eq!(kind_of("Report.DOCX", ""), "docs");
        assert_eq!(kind_of("budget.xlsx", "application/octet-stream"), "sheets");
        assert_eq!(kind_of("scan", "application/pdf"), "pdf");
        assert_eq!(kind_of("photo", "image/png"), "images");
        assert_eq!(kind_of("Poster.PSD", "application/octet-stream"), "images");
        assert_eq!(kind_of("big.psb", ""), "images");
        assert_eq!(kind_of("IMG_1.CR3", "application/octet-stream"), "images");
        assert_eq!(kind_of("scan.JP2", "application/octet-stream"), "images");
        assert_eq!(kind_of("archive.zip", "application/zip"), "other");
        assert_eq!(parse_kind("Spreadsheets"), Some("sheets"));
        assert_eq!(parse_kind("nope"), None);
    }

    #[test]
    fn mail_machinery_is_not_a_file() {
        assert!(is_mail_part("invite.ics", "text/calendar; method=REQUEST"));
        assert!(is_mail_part("meeting", "text/calendar"));
        assert!(is_mail_part("alice.vcf", "text/vcard"));
        assert!(is_mail_part("signature.asc", "application/pgp-signature"));
        assert!(is_mail_part("smime.p7s", "application/pkcs7-signature"));
        assert!(is_mail_part("winmail.dat", "application/ms-tnef"));
        assert!(!is_mail_part("Report.docx", "application/octet-stream"));
        assert!(!is_mail_part("notes.txt", "text/plain"));
    }

    #[test]
    fn types_come_from_the_name() {
        assert_eq!(mime_for("a.pdf", Some("text/html")), "application/pdf");
        assert_eq!(mime_for("page.html", None), "text/html");
        assert_eq!(mime_for("noext", Some("image/png; x=y")), "image/png");
        assert_eq!(mime_for("noext", Some("not a type")), "application/octet-stream");
        assert_eq!(mime_for("noext", None), "application/octet-stream");
    }
}
