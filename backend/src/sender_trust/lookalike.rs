//! Look-alike sender domains: `paypa1.com` for `paypal.com`, `exarnple.com`
//! for `example.com`, Cyrillic `аpple.com` for `apple.com`.
//!
//! A domain is compared with the domains the user knows (their own, the ones
//! they write to, their contacts') and a short list of brands that phishing
//! often copies. Both sides are first reduced to a "skeleton": international
//! names decoded, letters that look alike (Cyrillic and Greek homoglyphs,
//! `0`/`o`, `1`/`l`, `rn`/`m`, `vv`/`w`) mapped to one Latin letter. The same
//! skeleton is a homoglyph look-alike; one edit apart (a letter added, left
//! out, changed or two swapped) is a typo look-alike. The letter pairs count
//! only in names of six characters or more, and a sender on a brand or a
//! well-known mail provider (`ymail.com` next to `gmail.com`) is no
//! look-alike.

use serde::Serialize;

/// Brands that phishing mail copies most, kept short on purpose: the domains
/// the user corresponds with are the main list.
pub const BRANDS: &[&str] = &[
    "paypal.com",
    "apple.com",
    "icloud.com",
    "google.com",
    "gmail.com",
    "microsoft.com",
    "outlook.com",
    "office.com",
    "amazon.com",
    "netflix.com",
    "facebook.com",
    "instagram.com",
    "linkedin.com",
    "dropbox.com",
    "docusign.com",
    "adobe.com",
    "spotify.com",
    "fedex.com",
    "dhl.com",
    "coinbase.com",
];

/// Real mail providers' domains that are a letter or a look-alike away from
/// another well-known one (`ymail.com`, `email.com` and `gmail.com`): a
/// sender on one of these, or on a brand, is never called a look-alike.
pub const WELL_KNOWN: &[&str] = &[
    "aol.com",
    "email.com",
    "fastmail.com",
    "gmx.com",
    "gmx.de",
    "gmx.net",
    "googlemail.com",
    "hey.com",
    "hotmail.com",
    "live.com",
    "mac.com",
    "mail.com",
    "mail.ru",
    "me.com",
    "msn.com",
    "proton.me",
    "protonmail.com",
    "rocketmail.com",
    "t-online.de",
    "tutanota.com",
    "web.de",
    "yahoo.com",
    "yandex.com",
    "yandex.ru",
    "ymail.com",
    "zoho.com",
];

/// Whether a registrable domain is a brand or a well-known mail provider.
pub fn well_known(domain: &str) -> bool {
    BRANDS.iter().chain(WELL_KNOWN).any(|d| d.eq_ignore_ascii_case(domain))
}

/// Why a domain looks like another.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum LookalikeReason {
    /// Written with characters that look the same (another script, `1` for `l`).
    Homoglyph,
    /// One letter added, left out, changed or two swapped.
    OneEdit,
    /// Latin mixed with Cyrillic or Greek letters in one name.
    MixedScript,
}

/// The Latin letter a look-alike character stands for (lower case).
fn fold_char(c: char) -> char {
    match c {
        // Cyrillic
        'а' => 'a',
        'в' => 'b',
        'с' | 'ϲ' => 'c',
        'ԁ' => 'd',
        'е' | 'ё' | 'ҽ' => 'e',
        'һ' => 'h',
        'і' | 'ї' | 'ӏ' => 'i',
        'ј' => 'j',
        'к' => 'k',
        'м' => 'm',
        'н' => 'h',
        'о' => 'o',
        'р' => 'p',
        'ԛ' => 'q',
        'ѕ' => 's',
        'т' => 't',
        'ս' => 'u',
        'ѵ' => 'v',
        'ԝ' => 'w',
        'х' => 'x',
        'у' => 'y',
        // Greek
        'α' => 'a',
        'β' => 'b',
        'ε' => 'e',
        'η' => 'n',
        'ι' => 'i',
        'κ' => 'k',
        'ν' => 'v',
        'ο' => 'o',
        'ρ' => 'p',
        'τ' => 't',
        'υ' => 'u',
        'χ' => 'x',
        // Latin look-alikes and digits
        'ı' | 'í' | 'ì' | 'ï' | 'î' => 'i',
        'ɡ' => 'g',
        'ɩ' => 'l',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        '0' => 'o',
        '1' | '|' => 'l',
        '5' => 's',
        _ => c,
    }
}

/// A domain with every look-alike character as its Latin letter: decoded,
/// lower case.
fn fold(domain: &str) -> String {
    let (unicode, _) = idna::domain_to_unicode(domain.trim().trim_end_matches('.'));
    unicode.to_lowercase().chars().map(fold_char).collect()
}

/// Letter pairs that look like one letter: `rn`→`m`, `vv`→`w`, `cl`→`d`.
fn fold_pairs(folded: &str) -> String {
    folded.replace("rn", "m").replace("vv", "w").replace("cl", "d")
}


/// Whether one label mixes Latin letters with Cyrillic or Greek ones (after
/// decoding): legitimate names in those scripts do not use Latin letters.
pub fn mixed_script(domain: &str) -> bool {
    let (unicode, _) = idna::domain_to_unicode(domain.trim());
    unicode.split('.').any(|label| {
        let latin = label.chars().any(|c| c.is_ascii_alphabetic());
        let other = label.chars().any(|c| (0x0370..=0x052F).contains(&(c as u32)));
        latin && other
    })
}

/// Damerau–Levenshtein distance (optimal string alignment), capped: returns
/// `cap + 1` as soon as the distance is known to be larger.
fn edit_distance(a: &[char], b: &[char], cap: usize) -> usize {
    if a.len().abs_diff(b.len()) > cap {
        return cap + 1;
    }
    let (n, m) = (a.len(), b.len());
    let mut prev2 = vec![0usize; m + 1];
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(prev2[j - 2] + 1);
            }
            cur[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > cap {
            return cap + 1;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m]
}

/// The part of a registrable domain before its public suffix (`example` of
/// `example.co.uk`); the whole domain when the suffix is not known.
fn name_part(domain: &str) -> &str {
    psl::suffix(domain.as_bytes())
        .and_then(|s| std::str::from_utf8(s.as_bytes()).ok())
        .and_then(|s| domain.strip_suffix(s))
        .map_or(domain, |n| n.trim_end_matches('.'))
}

/// Shortest name (before the suffix) a one-edit look-alike is looked for:
/// shorter names are a letter apart from too many real ones.
const MIN_EDIT_NAME: usize = 5;

/// Shortest name (before the suffix) that is a look-alike only through the
/// letter pairs (`rn` for `m`): short real names hit them by chance
/// (`modern` and `modem`... are both real, but short ones far more often).
const MIN_PAIR_NAME: usize = 6;

/// The known domain `domain` looks like, and how; `None` when it looks like
/// none of them (or is one of them). Both are registrable domains in ASCII
/// (punycode) form, lower case. With `suffix_swaps` false the same name under
/// another suffix (`example.se` for `example.de`) is no typo: one company
/// often has several country domains. For the brands it is (`paypal.co`).
pub fn find<'a>(domain: &str, known: impl IntoIterator<Item = &'a str>, suffix_swaps: bool) -> Option<(String, LookalikeReason)> {
    let folded = fold(domain);
    let sk: Vec<char> = fold_pairs(&folded).chars().collect();
    let name = name_part(domain);
    let long_enough = name.chars().count() >= MIN_EDIT_NAME;
    let pairs_ok = name.chars().count() >= MIN_PAIR_NAME;
    let mut typo: Option<String> = None;
    for k in known {
        if k.eq_ignore_ascii_case(domain) {
            continue;
        }
        let kfolded = fold(k);
        let ksk: Vec<char> = fold_pairs(&kfolded).chars().collect();
        // The same with single characters folded, or (long enough) with
        // the letter pairs too.
        if kfolded == folded || (pairs_ok && ksk == sk) {
            return Some((k.to_string(), LookalikeReason::Homoglyph));
        }
        if ksk == sk {
            continue;
        }
        let kname = name_part(k);
        if typo.is_none()
            && long_enough
            && kname.chars().count() >= MIN_EDIT_NAME
            && (suffix_swaps || kname != name)
            && edit_distance(&sk, &ksk, 1) == 1
        {
            typo = Some(k.to_string());
        }
    }
    typo.map(|k| (k, LookalikeReason::OneEdit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homoglyphs_and_digits() {
        assert_eq!(find("paypa1.com", BRANDS.iter().copied(), true), Some(("paypal.com".into(), LookalikeReason::Homoglyph)));
        assert_eq!(find("exarnple.com", ["example.com"], false), Some(("example.com".into(), LookalikeReason::Homoglyph)));
        // Cyrillic а in punycode.
        let cyr = idna::domain_to_ascii("pаypal.com").unwrap();
        assert!(cyr.starts_with("xn--"));
        assert_eq!(find(&cyr, BRANDS.iter().copied(), true), Some(("paypal.com".into(), LookalikeReason::Homoglyph)));
        assert!(mixed_script(&cyr));
        assert!(!mixed_script("example.com"));
        // An all-Cyrillic name is not mixed (but may still be a homoglyph).
        assert!(!mixed_script(&idna::domain_to_ascii("пример.рф").unwrap()));
    }

    #[test]
    fn one_edit_variants() {
        for d in ["exampel.com", "exmple.com", "examples.com", "exbmple.com"] {
            assert_eq!(find(d, ["example.com"], false), Some(("example.com".into(), LookalikeReason::OneEdit)), "{d}");
        }
        // Another suffix: a typo of a brand, a sister domain of a correspondent.
        assert_eq!(find("paypal.co", BRANDS.iter().copied(), true), Some(("paypal.com".into(), LookalikeReason::OneEdit)));
        assert_eq!(find("example.co", ["example.com"], false), None);
        assert_eq!(find("example.se", ["example.de"], false), None);
        assert_eq!(find("paypall.com", BRANDS.iter().copied(), true), Some(("paypal.com".into(), LookalikeReason::OneEdit)));
    }

    #[test]
    fn letter_pairs_need_a_longer_name() {
        // "rn" for "m" in a long name is a look-alike...
        assert_eq!(find("exarnple.com", ["example.com"], false), Some(("example.com".into(), LookalikeReason::Homoglyph)));
        // ... in a short one too likely by chance.
        assert_eq!(find("bc1rn.com", ["bclm.com"], false), None);
        assert_eq!(find("clue.com", ["due.com"], false), None);
        // Single characters fold at any length.
        assert_eq!(find("app1e.com", BRANDS.iter().copied(), true), Some(("apple.com".into(), LookalikeReason::Homoglyph)));
    }

    #[test]
    fn well_known_providers() {
        assert!(well_known("ymail.com") && well_known("Email.com") && well_known("gmail.com"));
        assert!(!well_known("gmall.com"));
    }

    #[test]
    fn unrelated_known_and_short_names_are_left_alone() {
        assert_eq!(find("example.com", ["example.com"], false), None);
        assert_eq!(find("example.org", ["example.net"], false), None);
        assert_eq!(find("sample.com", ["example.com"], false), None);
        // Too short for the one-edit rule.
        assert_eq!(find("abd.com", ["abc.com"], false), None);
        assert_eq!(find("dhk.com", BRANDS.iter().copied(), true), None);
        assert_eq!(find("mail.com", BRANDS.iter().copied(), true), None);
        assert_eq!(find("mail.example.org", ["example.org"], false), None);
    }

    #[test]
    fn distance() {
        let d = |a: &str, b: &str| edit_distance(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>(), 1);
        assert_eq!(d("abc", "abc"), 0);
        assert_eq!(d("abc", "acb"), 1);
        assert_eq!(d("abc", "abcd"), 1);
        assert_eq!(d("abc", "xyz"), 2);
        assert_eq!(d("abcdef", "a"), 2);
    }
}
