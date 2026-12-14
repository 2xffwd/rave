//! Two Tesseract layouts, one text for the index. Automatic layout (PSM 3)
//! keeps columns apart but can drop whole lines of a rotated or noisy scan;
//! a single block (PSM 6) reads those lines but runs columns together. The
//! page is read with PSM 3; when that gives little text for the ink on the
//! page, it is read with PSM 6 as well and the words PSM 3 missed are added.

/// Characters PSM 3 should find for the glyph-like shapes on the page: when
/// it finds fewer, the page is read again with PSM 6. Tuned on the OCR test
/// set of issue #98 (49 pages): most pages give 0.8 to 1.1 characters per
/// shape, pages where PSM 3 lost lines 0.3 to 0.7. At 0.8 a fifth of the
/// pages get the second pass, for half of what reading every page twice
/// gains (word recall 97.8 % against 97.2 % and 98.3 %).
pub const MIN_CHARS_PER_SHAPE: f64 = 0.8;

/// Pages with fewer glyph-like shapes than this have no text worth a
/// second pass (photos, blank pages).
pub const MIN_SHAPES: u32 = 30;

/// Whether the PSM 3 text is little for `shapes` glyph-like shapes.
pub fn needs_second_pass(psm3_text: &str, shapes: u32) -> bool {
    if shapes < MIN_SHAPES {
        return false;
    }
    let chars = psm3_text.chars().filter(|c| c.is_alphanumeric()).count();
    (chars as f64) < MIN_CHARS_PER_SHAPE * f64::from(shapes)
}

/// The words of `text` (letters and digits), lower-cased.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase)
}

/// `first`, then the words of `second` that `first` does not have (as many
/// times as `second` has them more often), in `second`'s order.
pub fn merge(first: &str, second: &str) -> String {
    let mut have: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for w in words(first) {
        *have.entry(w).or_default() += 1;
    }
    let mut extra: Vec<&str> = Vec::new();
    for w in second.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        match have.get_mut(&w.to_lowercase()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => extra.push(w),
        }
    }
    let first = first.trim_end();
    if extra.is_empty() {
        return first.to_string();
    }
    let mut out = String::with_capacity(first.len() + extra.iter().map(|w| w.len() + 1).sum::<usize>() + 2);
    out.push_str(first);
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&extra.join(" "));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_pass_only_when_little_text_for_the_ink() {
        let full = "Kallelse till årsmöte i föreningen ".repeat(10);
        let shapes = full.chars().filter(|c| c.is_alphanumeric()).count() as u32;
        assert!(!needs_second_pass(&full, shapes), "a clean page");
        assert!(needs_second_pass(&full[..full.len() / 3], shapes), "lines lost");
        assert!(needs_second_pass("", 500), "nothing found");
        assert!(!needs_second_pass("", 10), "a photo without text");
    }

    #[test]
    fn merge_adds_only_missing_words() {
        assert_eq!(merge("Älgjakten börjar", "älgjakten BÖRJAR i september"), "Älgjakten börjar\n\ni september");
        assert_eq!(merge("a b", "b a"), "a b");
        // Counted: a word PSM 6 found twice and PSM 3 once is added once.
        assert_eq!(merge("kr 249", "kr 249 kr 269"), "kr 249\n\nkr 269");
        assert_eq!(merge("", "bara psm6"), "bara psm6");
        assert_eq!(merge("text\n", ""), "text");
    }
}
