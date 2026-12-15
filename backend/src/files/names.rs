//! File and folder names, and the relative paths an upload of a whole folder
//! brings (`Project/Specs/a.docx`). Checked at the API, before anything is
//! written: names are stored in Unicode NFC (a name typed on a Mac and the
//! same name from Windows are one name), are unique per folder whatever
//! their case ([`name_key`]), and are names every common system can hold,
//! so an export or a later sync client never meets one it cannot write.

use unicode_normalization::UnicodeNormalization;

/// Longest name, in bytes of UTF-8 (what most file systems allow).
pub const MAX_NAME_BYTES: usize = 255;
/// Most folder levels in a relative path (the file's name included).
pub const MAX_DEPTH: usize = 32;

/// Characters no name may have: path separators and what Windows refuses.
const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Names Windows keeps for devices, with or without an extension (the
/// superscript digits too: Windows treats `COM¹` as `COM1`).
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "conin$", "conout$", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9",
    "com¹", "com²", "com³", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9", "lpt¹", "lpt²", "lpt³",
];

/// Characters that are invisible or reorder the text around them: a name
/// with them shows as another (`invoice\u{202E}fdp.exe` as "invoiceexe.pdf")
/// or as a twin of a name already there.
fn hidden(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{061C}')
}

fn refused(c: char) -> bool {
    c.is_control() || hidden(c) || FORBIDDEN.contains(&c)
}

/// Why a name or path is refused (the API's `detail`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    /// `.` or `..`.
    Dots,
    /// A control character, an invisible or text-direction one, or one of
    /// [`FORBIDDEN`].
    BadCharacter,
    /// A device name such as `CON` or `nul.txt`.
    Reserved,
    /// Ends with a space or a dot (Windows drops them).
    BadEnd,
    /// A path that starts with `/`, has an empty level or is too deep.
    BadPath,
}

impl NameError {
    pub fn detail(&self) -> &'static str {
        match self {
            NameError::Empty => "empty",
            NameError::TooLong => "too_long",
            NameError::Dots => "dots",
            NameError::BadCharacter => "bad_character",
            NameError::Reserved => "reserved",
            NameError::BadEnd => "bad_end",
            NameError::BadPath => "bad_path",
        }
    }
}

/// The name as stored (NFC), or why it cannot be one.
pub fn clean_name(raw: &str) -> Result<String, NameError> {
    let name: String = raw.nfc().collect();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name == "." || name == ".." {
        return Err(NameError::Dots);
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(NameError::TooLong);
    }
    if name.chars().any(refused) {
        return Err(NameError::BadCharacter);
    }
    if name.ends_with(' ') || name.ends_with('.') || name.starts_with(' ') {
        return Err(NameError::BadEnd);
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_lowercase();
    if RESERVED.contains(&stem.as_str()) {
        return Err(NameError::Reserved);
    }
    Ok(name)
}

/// What names are compared by: two names with the same key cannot be in one
/// folder. `name` is already clean (NFC).
pub fn name_key(name: &str) -> String {
    name.to_lowercase().nfc().collect()
}

/// A relative path from a folder upload (`Project/Specs/a.docx`): its levels,
/// each a clean name. Separated by `/` only; no leading `/`, no empty level,
/// no `.` or `..`, at most [`MAX_DEPTH`] levels.
pub fn split_path(raw: &str) -> Result<Vec<String>, NameError> {
    if raw.is_empty() {
        return Err(NameError::Empty);
    }
    if raw.starts_with('/') {
        return Err(NameError::BadPath);
    }
    let levels: Vec<&str> = raw.split('/').collect();
    if levels.len() > MAX_DEPTH {
        return Err(NameError::BadPath);
    }
    levels
        .into_iter()
        .map(|l| match l {
            "" => Err(NameError::BadPath),
            "." | ".." => Err(NameError::Dots),
            l => clean_name(l),
        })
        .collect()
}

/// A name someone else chose (a mail attachment's) made into one that can
/// be stored: refused characters become `_`, spaces and dots at the ends
/// go, a device name gets `_` in front, a long one is cut (keeping its
/// extension). `fallback` when nothing is left.
pub fn sanitize(raw: &str, fallback: &str) -> String {
    let replaced: String = raw.nfc().filter(|c| !hidden(*c)).map(|c| if refused(c) { '_' } else { c }).collect();
    let mut name = replaced.trim_matches(|c| c == ' ' || c == '.').to_string();
    if name.len() > MAX_NAME_BYTES {
        let ext = name.rfind('.').map(|i| name[i..].to_string()).filter(|e| e.len() < 32).unwrap_or_default();
        let mut cut = MAX_NAME_BYTES - ext.len();
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name = format!("{}{ext}", name[..cut].trim_end_matches([' ', '.']));
    }
    if matches!(clean_name(&name), Err(NameError::Reserved)) {
        name = format!("_{name}");
    }
    match clean_name(&name) {
        Ok(n) => n,
        Err(_) => fallback.to_string(),
    }
}

/// `name` with ` (n)` before its extension, for a copy next to one of the
/// same name: `Report.docx` → `Report (2).docx`; `.bashrc` stays whole. The
/// stem is shortened (at a character boundary) so that the result fits in
/// `max` bytes; `None` when not even one character of it would.
pub fn numbered_within(name: &str, n: u32, max: usize) -> Option<String> {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    let suffix = format!(" ({n}){ext}");
    let room = max.checked_sub(suffix.len())?;
    let mut cut = stem.len().min(room);
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    let stem = stem[..cut].trim_end();
    (!stem.is_empty()).then(|| format!("{stem}{suffix}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_names_fit_by_a_shorter_stem() {
        assert_eq!(numbered_within("Report.docx", 2, 255).as_deref(), Some("Report (2).docx"));
        let long = format!("{}.pdf", "å".repeat(126));
        let got = numbered_within(&long, 2, 255).unwrap();
        assert!(got.len() <= 255 && got.ends_with(" (2).pdf") && got.starts_with('å'), "{got}");
        assert_eq!(numbered_within("x.verylongextension", 2, 10), None);
    }

    #[test]
    fn good_names_are_kept_in_nfc() {
        assert_eq!(clean_name("Report.docx").unwrap(), "Report.docx");
        assert_eq!(clean_name("Räkning 2026.pdf").unwrap(), "Räkning 2026.pdf");
        // "a" + combining ring (as macOS writes it) becomes "å".
        assert_eq!(clean_name("a\u{030a}.txt").unwrap(), "\u{e5}.txt");
        assert_eq!(clean_name(".bashrc").unwrap(), ".bashrc");
        assert_eq!(clean_name("console.log").unwrap(), "console.log");
    }

    #[test]
    fn bad_names_are_refused() {
        for (name, why) in [
            ("", NameError::Empty),
            (".", NameError::Dots),
            ("..", NameError::Dots),
            ("a/b", NameError::BadCharacter),
            ("a\\b", NameError::BadCharacter),
            ("a:b", NameError::BadCharacter),
            ("what?", NameError::BadCharacter),
            ("tab\there", NameError::BadCharacter),
            ("nul\0", NameError::BadCharacter),
            ("CON", NameError::Reserved),
            ("nul.txt", NameError::Reserved),
            ("Com1.tar.gz", NameError::Reserved),
            ("CONIN$", NameError::Reserved),
            ("conout$.txt", NameError::Reserved),
            ("COM¹", NameError::Reserved),
            ("lpt³.log", NameError::Reserved),
            ("invoice\u{202E}fdp.exe", NameError::BadCharacter),
            ("a\u{200B}b", NameError::BadCharacter),
            ("\u{FEFF}notes.txt", NameError::BadCharacter),
            ("x\u{2066}y", NameError::BadCharacter),
            ("trailing.", NameError::BadEnd),
            ("trailing ", NameError::BadEnd),
            (" leading", NameError::BadEnd),
        ] {
            assert_eq!(clean_name(name), Err(why), "{name:?}");
        }
        assert_eq!(clean_name(&"x".repeat(256)), Err(NameError::TooLong));
        assert!(clean_name(&"x".repeat(255)).is_ok());
    }

    #[test]
    fn keys_ignore_case_and_normal_form() {
        assert_eq!(name_key("Report.DOCX"), name_key("report.docx"));
        assert_eq!(name_key(&clean_name("A\u{030a}.txt").unwrap()), name_key("å.TXT"));
        assert_ne!(name_key("a.txt"), name_key("b.txt"));
    }

    #[test]
    fn relative_paths() {
        assert_eq!(split_path("Project/Specs/a.docx").unwrap(), ["Project", "Specs", "a.docx"]);
        assert_eq!(split_path("a.docx").unwrap(), ["a.docx"]);
        for bad in ["/etc/passwd", "a//b", "a/", "../a", "a/../b", "./a", ""] {
            assert!(split_path(bad).is_err(), "{bad}");
        }
        assert!(split_path("a\\..\\b").is_err());
        assert!(split_path(&vec!["d"; MAX_DEPTH + 1].join("/")).is_err());
        assert!(split_path(&vec!["d"; MAX_DEPTH].join("/")).is_ok());
    }

    #[test]
    fn sanitized_names() {
        assert_eq!(sanitize("Report: Q4?.pdf", "x"), "Report_ Q4_.pdf");
        assert_eq!(sanitize("  ..hidden.. ", "x"), "hidden");
        assert_eq!(sanitize("CON.txt", "x"), "_CON.txt");
        assert_eq!(sanitize("...", "attachment_1"), "attachment_1");
        assert_eq!(sanitize("invoice\u{202E}fdp.exe", "x"), "invoicefdp.exe");
        assert_eq!(sanitize("a\u{200B}b.txt", "x"), "ab.txt");
        assert_eq!(sanitize("CONIN$.txt", "x"), "_CONIN$.txt");
        let long = format!("{}.docx", "ä".repeat(200));
        let s = sanitize(&long, "x");
        assert!(s.len() <= MAX_NAME_BYTES && s.ends_with(".docx"), "{s}");
    }

    #[test]
    fn numbered_copies() {
        assert_eq!(numbered_within("Report.docx", 2, MAX_NAME_BYTES).unwrap(), "Report (2).docx");
        assert_eq!(numbered_within("Notes", 3, MAX_NAME_BYTES).unwrap(), "Notes (3)");
        assert_eq!(numbered_within(".bashrc", 2, MAX_NAME_BYTES).unwrap(), ".bashrc (2)");
        assert_eq!(numbered_within("a.tar.gz", 2, MAX_NAME_BYTES).unwrap(), "a.tar (2).gz");
    }
}
