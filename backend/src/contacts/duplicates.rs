//! Likely duplicate contacts (Contacts → Duplicates).
//!
//! Each pair of contacts that share something gets a score from its
//! evidence (the same address, phone number, photo, a similar name, the same
//! birthday or company), with guards against the usual false positives:
//! people of one family or company share an address and a phone, so two
//! contacts whose given names differ are never suggested, and a value shared
//! by three or more contacts (a switchboard, `info@`, a family address) is no
//! evidence at all. Pairs are only made of contacts sharing a blocking key
//! (an address, the end of a phone number, a photo, a name), never all
//! pairs. Pairs from 50 points are suggested, joined into groups; from 80 a
//! group is *likely*. Pairs the user said are not duplicates are remembered
//! (`contact_dup_dismissals`, V116) and never suggested again.
//!
//! Merging itself is [`super::merge`].

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::db::contacts::{Contact, Entry, PostalAddress};

/// From this score a pair is shown (*possible*).
pub const POSSIBLE: i32 = 50;
/// From this score a pair is *likely*.
pub const LIKELY: i32 = 80;
/// A group larger than this is a shared value the guards missed: shown as its pairs.
const MAX_GROUP: usize = 6;
/// A blocking key held by more contacts is not used to make pairs.
pub(crate) const MAX_BUCKET: usize = 20;
/// Digits two numbers must share at their end when one has no country code.
const MIN_PHONE_SUFFIX: usize = 8;

// ---------------------------------------------------------------------------
// Normalisation
// ---------------------------------------------------------------------------

/// Local parts shared by the people of a company: weak evidence.
const ROLE_LOCALS: &[&str] =
    &["info", "kontakt", "contact", "hello", "office", "support", "noreply", "no-reply", "admin", "sales", "faktura", "ekonomi", "order", "bokning", "post"];

/// An email address as compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Address {
    /// Lower case, the domain in ASCII (IDNA) without a trailing dot.
    pub exact: String,
    /// Gmail's own form (dots and a `+tag` of the local part dropped, `googlemail.com` as `gmail.com`).
    pub gmail: Option<String>,
    /// Without its `+tag` (other domains; not every provider delivers those).
    pub base: String,
    /// A role address (`info@`, `support@`...).
    pub role: bool,
}

pub(crate) fn address(raw: &str) -> Option<Address> {
    let s = raw.trim().to_lowercase();
    let (local, domain) = s.rsplit_once('@')?;
    let domain = domain.trim_end_matches('.');
    if local.is_empty() || domain.is_empty() {
        return None;
    }
    let domain = match url::Host::parse(domain) {
        Ok(url::Host::Domain(d)) => d,
        _ => domain.to_string(),
    };
    let untagged = local.split('+').next().filter(|b| !b.is_empty()).unwrap_or(local);
    let gmail = matches!(domain.as_str(), "gmail.com" | "googlemail.com").then(|| format!("{}@gmail.com", untagged.replace('.', "")));
    Some(Address { exact: format!("{local}@{domain}"), gmail, base: format!("{untagged}@{domain}"), role: ROLE_LOCALS.contains(&untagged) })
}

/// A phone number as compared: its digits, and whether they start with a
/// country calling code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Phone {
    pub digits: String,
    pub intl: bool,
}

/// A phone number however written (`+46 70-000 00 01`, `0046…`,
/// `070-000 00 01`, `+46 (0)70…`); a national one with a trunk `0` gets the
/// default country calling code `country` when there is one. `None`: not a
/// number (letters, too few digits).
pub(crate) fn phone(raw: &str, country: Option<&str>) -> Option<Phone> {
    let s = raw.trim();
    let s = s.strip_prefix("tel:").unwrap_or(s).replace("(0)", "");
    if !s.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || matches!(c, '+' | '-' | '.' | '/' | '(' | ')')) {
        return None;
    }
    let digits: String = s.chars().filter(char::is_ascii_digit).collect();
    let (digits, intl) = if s.trim_start().starts_with('+') {
        (digits, true)
    } else if let Some(rest) = digits.strip_prefix("00") {
        (rest.to_string(), true)
    } else if let (Some(cc), Some(rest)) = (country, digits.strip_prefix('0')) {
        (format!("{cc}{rest}"), true)
    } else {
        (digits, false)
    };
    (digits.len() >= 6).then_some(Phone { digits, intl })
}

/// Whether two numbers are the same: equal when both have a country code,
/// else the shorter (trunk `0` dropped) ends the longer, with at least
/// [`MIN_PHONE_SUFFIX`] digits.
pub(crate) fn same_phone(a: &Phone, b: &Phone) -> bool {
    if a.intl && b.intl {
        return a.digits == b.digits;
    }
    let (x, y) = (a.digits.trim_start_matches('0'), b.digits.trim_start_matches('0'));
    let (short, long) = if x.len() <= y.len() { (x, y) } else { (y, x) };
    short.len() >= MIN_PHONE_SUFFIX && long.ends_with(short)
}

pub(crate) fn phone_key(p: &Phone) -> String {
    p.digits[p.digits.len().saturating_sub(MIN_PHONE_SUFFIX)..].to_string()
}

/// Country calling codes of two digits (E.164 codes are prefix-free: `1`
/// and `7` are the only ones of one digit, the rest of three).
const TWO_DIGIT_CODES: &[&str] = &[
    "20", "27", "30", "31", "32", "33", "34", "36", "39", "40", "41", "43", "44", "45", "46", "47", "48", "49", "51", "52", "53", "54", "55",
    "56", "57", "58", "60", "61", "62", "63", "64", "65", "66", "81", "82", "84", "86", "90", "91", "92", "93", "94", "95", "98",
];

/// The country calling code an international number starts with.
pub(crate) fn calling_code(digits: &str) -> Option<&str> {
    if digits.len() < 8 || !digits.is_ascii() {
        return None;
    }
    let len = match digits.as_bytes()[0] {
        b'0' => return None,
        b'1' | b'7' => 1,
        _ if TWO_DIGIT_CODES.contains(&&digits[..2]) => 2,
        _ => 3,
    };
    Some(&digits[..len])
}

/// Letters folded for comparison (Latin-1 and Latin Extended-A: the Nordic
/// and German ones and their neighbours); anything else kept as it is.
fn fold_char(c: char, out: &mut String) {
    let s = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => "i",
        'ł' | 'ľ' | 'ĺ' => "l",
        'ñ' | 'ń' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ř' => "r",
        'ś' | 'š' | 'ş' => "s",
        'ß' => "ss",
        'ť' | 'ţ' => "t",
        'þ' => "th",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => "u",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => {
            out.push(c);
            return;
        }
    };
    out.push_str(s);
}

/// A word folded: lower case, letters as [`fold_char`], and the German and
/// Danish spellings without the letter (`ae`, `oe`, `ue`) as the letter's
/// base, so "Jönsson", "Jonsson" and "Joensson" meet, and "Müller" and
/// "Mueller". Only letters and digits are kept.
pub(crate) fn fold(word: &str) -> String {
    let mut out = String::new();
    for c in word.chars().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()) {
        fold_char(c, &mut out);
    }
    out.replace("ae", "a").replace("oe", "o").replace("ue", "u")
}

/// Titles left out of names.
const TITLES: &[&str] = &["dr", "mr", "mrs", "ms", "prof", "jr", "sr"];

/// A name as compared: its words folded, in order, titles left out; a
/// "Last, First" name turned around. Empty for a name that is only an
/// address or a phone number (what other apps put in a nameless card).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Name {
    pub tokens: Vec<String>,
}

impl Name {
    fn is_initial(t: &str) -> bool {
        t.chars().count() == 1
    }

    /// The words that are not initials, sorted.
    fn words(&self) -> BTreeSet<&str> {
        self.tokens.iter().filter(|t| !Self::is_initial(t)).map(String::as_str).collect()
    }

    fn sorted(&self) -> String {
        let mut t: Vec<&str> = self.tokens.iter().map(String::as_str).collect();
        t.sort_unstable();
        t.join(" ")
    }
}

/// `s` without what is in brackets ("Anna Berg (work)").
fn without_brackets(s: &str) -> String {
    let mut depth = 0usize;
    s.chars()
        .filter(|&c| match c {
            '(' | '[' => {
                depth += 1;
                false
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect()
}

pub(crate) fn name(raw: &str) -> Name {
    let s = without_brackets(raw.trim());
    let s = s.trim();
    if s.is_empty() || s.contains('@') || phone(s, None).is_some() {
        return Name::default();
    }
    // "Berg, Anna": one comma, letters on both sides.
    let turned;
    let s = match s.split_once(',') {
        Some((last, first))
            if !first.contains(',')
                && [last, first].iter().all(|p| !p.trim().is_empty() && p.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '-' || c == '\'')) =>
        {
            turned = format!("{} {}", first.trim(), last.trim());
            turned.as_str()
        }
        _ => s,
    };
    let tokens = s
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '.' | ','))
        .map(fold)
        .filter(|t| !t.is_empty() && !TITLES.contains(&t.as_str()))
        .collect();
    Name { tokens }
}

/// Jaro-Winkler similarity of two strings (1.0: the same).
pub(crate) fn jaro_winkler(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.is_empty() || b.is_empty() {
        return if a == b { 1.0 } else { 0.0 };
    }
    let window = (a.len().max(b.len()) / 2).saturating_sub(1);
    let (mut a_hit, mut b_hit) = (vec![false; a.len()], vec![false; b.len()]);
    let mut matches = 0usize;
    for i in 0..a.len() {
        let (lo, hi) = (i.saturating_sub(window), (i + window + 1).min(b.len()));
        for j in lo..hi {
            if !b_hit[j] && a[i] == b[j] {
                a_hit[i] = true;
                b_hit[j] = true;
                matches += 1;
                break;
            }
        }
    }
    if matches == 0 {
        return 0.0;
    }
    let (mut k, mut half_transpositions) = (0usize, 0usize);
    for i in (0..a.len()).filter(|&i| a_hit[i]) {
        while !b_hit[k] {
            k += 1;
        }
        if a[i] != b[k] {
            half_transpositions += 1;
        }
        k += 1;
    }
    let m = matches as f64;
    let jaro = (m / a.len() as f64 + m / b.len() as f64 + (m - (half_transpositions / 2) as f64) / m) / 3.0;
    let prefix = a.iter().zip(&b).take(4).take_while(|(x, y)| x == y).count() as f64;
    jaro + prefix * 0.1 * (1.0 - jaro)
}

fn full_birthday(b: &str) -> bool {
    b.len() == 10 && b.as_bytes()[0].is_ascii_digit()
}

// ---------------------------------------------------------------------------
// Scoring
// ---------------------------------------------------------------------------

/// Why a pair is suggested (UI chips, tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    SameEmail,
    SamePhone,
    SamePhoto,
    SameName,
    SimilarName,
    SameBirthday,
}

/// A contact as compared.
pub(crate) struct Prepared {
    addresses: Vec<Address>,
    phones: Vec<Phone>,
    photo: String,
    name: Name,
    company: String,
    birthday: String,
    /// A company's card (no name, or the company's name as its name).
    company_card: bool,
}

pub(crate) fn prepare(c: &Contact, country: Option<&str>) -> Prepared {
    let name = name(&c.name);
    let company = fold(&c.company);
    let mut addresses: Vec<Address> = Vec::new();
    for a in std::iter::once(c.email.as_str()).chain(c.emails.iter().map(|e| e.value.as_str())).filter_map(address) {
        if !addresses.iter().any(|x| x.exact == a.exact) {
            addresses.push(a);
        }
    }
    let mut phones: Vec<Phone> = Vec::new();
    for p in c.phones.iter().filter_map(|p| phone(&p.value, country)) {
        if !phones.contains(&p) {
            phones.push(p);
        }
    }
    let company_card = !company.is_empty() && (name.tokens.is_empty() || name.tokens.concat() == company);
    Prepared { addresses, phones, photo: c.photo.clone(), name, company, birthday: c.birthday.clone(), company_card }
}

/// A person in a chat as compared with contacts: their name there and the
/// phone numbers they are known by.
pub(crate) fn prepare_person(shown: &str, phones: Vec<Phone>) -> Prepared {
    Prepared { addresses: Vec::new(), phones, photo: String::new(), name: name(shown), company: String::new(), birthday: String::new(), company_card: false }
}

impl Prepared {
    pub(crate) fn phones(&self) -> &[Phone] {
        &self.phones
    }

    /// Their given names differ (see [`given_names_differ`]).
    pub(crate) fn given_names_differ(&self, other: &Prepared) -> bool {
        given_names_differ(&self.name, &other.name)
    }

    /// How their names agree, if they do.
    pub(crate) fn name_reason(&self, other: &Prepared) -> Option<Reason> {
        name_points(&self.name, &other.name).1
    }
}

/// The blocking keys of a contact: pairs are made only of contacts that share one.
pub(crate) fn keys(p: &Prepared) -> Vec<String> {
    let mut k = Vec::new();
    for a in &p.addresses {
        k.push(format!("e:{}", a.exact));
        k.extend(a.gmail.as_ref().map(|g| format!("g:{g}")));
        k.push(format!("t:{}", a.base));
    }
    k.extend(p.phones.iter().map(|ph| format!("p:{}", phone_key(ph))));
    if !p.photo.is_empty() {
        k.push(format!("ph:{}", p.photo));
    }
    if !p.name.words().is_empty() {
        k.push(format!("n:{}", p.name.words().into_iter().collect::<Vec<_>>().join(" ")));
    }
    if p.name.tokens.len() >= 2 {
        let (first, last) = (&p.name.tokens[0], &p.name.tokens[p.name.tokens.len() - 1]);
        k.push(format!("s:{last} {}", first.chars().next().unwrap_or_default()));
    }
    k.sort_unstable();
    k.dedup();
    k
}

/// Values (blocking keys of addresses, phones and photos) held by three or
/// more contacts whose names do not all agree: a switchboard, `info@`, a
/// family's address. They are no evidence. One person saved three times
/// (all named alike) is not held back by it.
pub(crate) fn shared_values(prepared: &[Prepared], buckets: &HashMap<String, Vec<usize>>) -> HashSet<String> {
    buckets
        .iter()
        .filter(|(k, v)| v.len() >= 3 && !k.starts_with("n:") && !k.starts_with("s:"))
        .filter(|(_, v)| {
            let names: HashSet<String> = v.iter().map(|&i| prepared[i].name.sorted()).filter(|n| !n.is_empty()).collect();
            names.len() > 1
        })
        .map(|(k, _)| k.clone())
        .collect()
}

/// The name evidence of a pair: points and its reason.
fn name_points(a: &Name, b: &Name) -> (i32, Option<Reason>) {
    if a.tokens.is_empty() || b.tokens.is_empty() {
        return (0, None);
    }
    if a.sorted() == b.sorted() {
        return if a.tokens.len() >= 2 { (40, Some(Reason::SameName)) } else { (10, Some(Reason::SameName)) };
    }
    let (wa, wb) = (a.words(), b.words());
    let shared = wa.intersection(&wb).count();
    if shared >= 2 && (wa.is_subset(&wb) || wb.is_subset(&wa)) {
        return (25, Some(Reason::SimilarName));
    }
    // "A. Berg" and "Anna Berg".
    if a.tokens.len() >= 2 && b.tokens.len() >= 2 && a.tokens.last() == b.tokens.last() {
        let (fa, fb) = (&a.tokens[0], &b.tokens[0]);
        if (Name::is_initial(fa) && fb.starts_with(fa.as_str())) || (Name::is_initial(fb) && fa.starts_with(fb.as_str())) {
            return (15, Some(Reason::SimilarName));
        }
    }
    if jaro_winkler(&a.tokens.join(" "), &b.tokens.join(" ")) >= 0.93 {
        return (20, Some(Reason::SimilarName));
    }
    (0, None)
}

/// Both have two or more words in their names and their given names differ
/// (the first word: not the same, not in the other's name, not an initial of
/// it, not a typo of it): "Anna Berg" and "Erik Berg" are two people however
/// much else they share.
fn given_names_differ(a: &Name, b: &Name) -> bool {
    if a.tokens.len() < 2 || b.tokens.len() < 2 {
        return false;
    }
    let (fa, fb) = (&a.tokens[0], &b.tokens[0]);
    fa != fb
        && !b.tokens.contains(fa)
        && !a.tokens.contains(fb)
        && !(Name::is_initial(fa) && fb.starts_with(fa.as_str()))
        && !(Name::is_initial(fb) && fa.starts_with(fb.as_str()))
        && jaro_winkler(fa, fb) < 0.85
}

/// The score of a pair and why (see the module docs and the design's table).
pub(crate) fn score(a: &Prepared, b: &Prepared, shared: &HashSet<String>) -> (i32, BTreeSet<Reason>) {
    let mut reasons = BTreeSet::new();
    let mut email = 0;
    for x in &a.addresses {
        for y in &b.addresses {
            let points = if x.exact == y.exact && !shared.contains(&format!("e:{}", x.exact)) {
                if x.role { 20 } else { 60 }
            } else if x.gmail.is_some() && x.gmail == y.gmail && !shared.contains(&format!("g:{}", x.gmail.as_deref().unwrap_or_default())) {
                50
            } else if x.base == y.base && !shared.contains(&format!("t:{}", x.base)) {
                20
            } else {
                0
            };
            email = email.max(points);
        }
    }
    let phone = if a.phones.iter().any(|x| b.phones.iter().any(|y| same_phone(x, y) && !shared.contains(&format!("p:{}", phone_key(x))))) { 45 } else { 0 };
    let photo = if !a.photo.is_empty() && a.photo == b.photo && !shared.contains(&format!("ph:{}", a.photo)) { 40 } else { 0 };
    if email > 0 {
        reasons.insert(Reason::SameEmail);
    }
    if phone > 0 {
        reasons.insert(Reason::SamePhone);
    }
    if photo > 0 {
        reasons.insert(Reason::SamePhoto);
    }
    let (mut email, mut phone) = (email, phone);
    // A company's card and a person: they share the company's address and number.
    if a.company_card != b.company_card && !(a.name.tokens.is_empty() && a.company.is_empty()) && !(b.name.tokens.is_empty() && b.company.is_empty()) {
        email /= 2;
        phone /= 2;
    }
    let (names, why) = name_points(&a.name, &b.name);
    reasons.extend(why);
    let mut total = email + phone + photo + names;
    if full_birthday(&a.birthday) && full_birthday(&b.birthday) {
        if a.birthday == b.birthday {
            total += 20;
            reasons.insert(Reason::SameBirthday);
        } else {
            total -= 50;
        }
    }
    if !a.company.is_empty() && a.company == b.company {
        total += 5;
    }
    // Names alone (no address, phone or photo shared) are worth a look at
    // most: a full name the same is a possible duplicate, never a likely one.
    if email + phone + photo == 0 {
        total = if names == 40 { (total + 10).min(POSSIBLE) } else { total.min(POSSIBLE) };
    }
    if given_names_differ(&a.name, &b.name) {
        total = total.min(40);
    }
    (total, reasons)
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

/// A suggested pair or group.
#[derive(Debug, Clone, Serialize)]
pub struct Group {
    /// The contacts, the default survivor first.
    pub members: Vec<Contact>,
    /// The best pair's score.
    pub score: i32,
    /// Every member is joined to another by a likely pair.
    pub likely: bool,
    pub reasons: Vec<Reason>,
    /// The members as they are now (hashed): a merge with another token is refused.
    pub token: String,
    /// Can be merged now: all Rave's own, or one address-book contact and
    /// contacts of Rave's own (folded into it, `into_card`).
    pub mergeable: bool,
    /// The first member is an address-book contact that the others are
    /// folded into: it stays as its server has it, what they bring is kept
    /// on it in Rave only.
    pub into_card: bool,
    /// Why it cannot be merged in Rave (yet): `same_book` (two contacts of
    /// one address book), `books` (of different address books or accounts).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<&'static str>,
    /// Contacts of different address books (`blocked` is `books`): linked
    /// as one person instead (`contacts::people`), nothing written to the
    /// books. The first member is the one suggested to show it as.
    pub linkable: bool,
    /// The merged contact as suggested.
    pub defaults: MergeFields,
    /// Fields where the members disagree (a choice to make): `name`,
    /// `company`, `birthday`, `photo`. Only groups without any are merged by
    /// *Merge all likely*.
    pub conflicts: Vec<&'static str>,
}

/// Pairs of contacts (indexes into `contacts`) and their scores, from
/// [`POSSIBLE`] up, but not those in `dismissed`.
pub(crate) fn scored_pairs(contacts: &[Contact], country: Option<&str>, dismissed: &HashSet<(String, String)>) -> Vec<(usize, usize, i32, BTreeSet<Reason>)> {
    let prepared: Vec<Prepared> = contacts.iter().map(|c| prepare(c, country)).collect();
    let mut buckets: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in prepared.iter().enumerate() {
        for k in keys(p) {
            buckets.entry(k).or_default().push(i);
        }
    }
    let shared = shared_values(&prepared, &buckets);
    let mut candidates: HashSet<(usize, usize)> = HashSet::new();
    for v in buckets.values().filter(|v| v.len() >= 2 && v.len() <= MAX_BUCKET) {
        for (n, &i) in v.iter().enumerate() {
            for &j in &v[n + 1..] {
                candidates.insert((i.min(j), i.max(j)));
            }
        }
    }
    let mut out: Vec<_> = candidates
        .into_iter()
        .filter(|&(i, j)| !dismissed.contains(&pair_key(&contacts[i].id, &contacts[j].id)))
        .filter_map(|(i, j)| {
            let (s, why) = score(&prepared[i], &prepared[j], &shared);
            (s >= POSSIBLE).then_some((i, j, s, why))
        })
        .collect();
    out.sort_by_key(|&(i, j, _, _)| (i, j));
    out
}

/// The pairs joined into groups (union-find); a group larger than
/// [`MAX_GROUP`] is shown as its pairs.
pub(crate) fn groups(contacts: &[Contact], country: Option<&str>, dismissed: &HashSet<(String, String)>) -> Vec<Group> {
    let pairs = scored_pairs(contacts, country, dismissed);
    let mut parent: Vec<usize> = (0..contacts.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for &(i, j, _, _) in &pairs {
        let (a, b) = (root(&mut parent, i), root(&mut parent, j));
        parent[a.max(b)] = a.min(b);
    }
    let mut by_root: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(i, j, _, _) in &pairs {
        by_root.entry(root(&mut parent, i)).or_default().push(i);
        by_root.entry(root(&mut parent, j)).or_default().push(j);
    }
    let mut sets: Vec<Vec<usize>> = Vec::new();
    for (_, mut members) in by_root {
        members.sort_unstable();
        members.dedup();
        if members.len() > MAX_GROUP {
            sets.extend(pairs.iter().filter(|(i, _, _, _)| members.contains(i)).map(|&(i, j, _, _)| vec![i, j]));
        } else {
            sets.push(members);
        }
    }
    let mut out: Vec<Group> = sets
        .into_iter()
        .map(|set| {
            let inside: Vec<_> = pairs.iter().filter(|(i, j, _, _)| set.contains(i) && set.contains(j)).collect();
            let likely = set.iter().all(|m| inside.iter().any(|(i, j, s, _)| *s >= LIKELY && (i == m || j == m)));
            let score = inside.iter().map(|(_, _, s, _)| *s).max().unwrap_or(0);
            let reasons: BTreeSet<Reason> = inside.iter().flat_map(|(_, _, _, r)| r.iter().copied()).collect();
            let mut members: Vec<Contact> = set.iter().map(|&i| contacts[i].clone()).collect();
            let survivor = default_survivor(&members);
            members.sort_by_key(|c| c.id != survivor);
            let token = token(&members);
            let (blocked, into_card) = plan(&members);
            let defaults = default_fields(&members, &survivor);
            let conflicts = conflicts(&members);
            Group { members, score, likely, reasons: reasons.into_iter().collect(), token, mergeable: blocked.is_none(), into_card, linkable: blocked == Some("books"), blocked, defaults, conflicts }
        })
        .collect();
    out.sort_by(|a, b| b.likely.cmp(&a.likely).then(b.score.cmp(&a.score)).then_with(|| a.members[0].name.to_lowercase().cmp(&b.members[0].name.to_lowercase())));
    out
}

/// How a group is merged: why it cannot be (two or more address-book
/// contacts: of one book, or of several), and whether the others are folded
/// into its one address-book contact.
pub fn plan(members: &[Contact]) -> (Option<&'static str>, bool) {
    let books: Vec<i64> = members.iter().filter_map(|c| c.book_id).collect();
    match books.as_slice() {
        [] => (None, false),
        [_] => (None, true),
        [first, rest @ ..] if rest.iter().all(|b| b == first) => (Some("same_book"), false),
        _ => (Some("books"), false),
    }
}

/// The members as they are now, hashed (sorted by id): what a merge checks
/// against the preview the user saw.
pub fn token(members: &[Contact]) -> String {
    let mut sorted: Vec<&Contact> = members.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut h = Sha256::new();
    for c in sorted {
        h.update(c.id.as_bytes());
        h.update(serde_json::to_vec(c).unwrap_or_default());
        h.update(c.card_href.as_deref().unwrap_or_default().as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// The merged contact
// ---------------------------------------------------------------------------

/// The fields of a merged contact (the merge dialog's Result column).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MergeFields {
    #[serde(default)]
    pub name: String,
    /// The main address first.
    #[serde(default)]
    pub emails: Vec<Entry>,
    #[serde(default)]
    pub phones: Vec<Entry>,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub birthday: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub addresses: Vec<PostalAddress>,
    /// The member whose photo the merged contact has; empty: none.
    #[serde(default)]
    pub photo_from: String,
}

/// The member that stays by default: the one address-book contact (the
/// others are folded into it); else the one with the most filled in, then
/// the most recently changed, then the oldest id.
pub fn default_survivor(members: &[Contact]) -> String {
    if let (_, true) = plan(members)
        && let Some(card) = members.iter().find(|c| c.book_id.is_some())
    {
        return card.id.clone();
    }
    let filled = |c: &Contact| {
        [!c.name.is_empty(), !c.email.is_empty(), !c.company.is_empty(), !c.notes.is_empty(), !c.birthday.is_empty(), !c.photo.is_empty()]
            .iter()
            .filter(|b| **b)
            .count()
            + c.emails.len()
            + c.phones.len()
            + c.addresses.len()
    };
    members
        .iter()
        .max_by(|a, b| filled(a).cmp(&filled(b)).then(a.updated_at.cmp(&b.updated_at)).then(b.id.cmp(&a.id)))
        .map(|c| c.id.clone())
        .unwrap_or_default()
}

fn has_diacritics(s: &str) -> bool {
    s.chars().any(|c| !c.is_ascii() && c.is_alphabetic())
}

fn last_first(s: &str) -> bool {
    s.contains(',')
}

/// The suggested merged contact: the longest name (ties: with its letters'
/// accents, not "Last, First"); every address, phone and postal address
/// once (the survivor's first, its main address the main one); the
/// survivor's company, else the first; a full birthday before one without
/// the year; notes that differ joined; the survivor's photo, else the first.
pub fn default_fields(members: &[Contact], survivor: &str) -> MergeFields {
    let mut order: Vec<&Contact> = members.iter().collect();
    order.sort_by_key(|c| c.id != survivor);
    let name = order
        .iter()
        .map(|c| c.name.trim())
        .filter(|n| !n.is_empty() && !name(n).tokens.is_empty())
        .enumerate()
        .max_by_key(|(i, n)| (name(n).tokens.concat().chars().count(), has_diacritics(n), !last_first(n), std::cmp::Reverse(*i)))
        .map(|(_, n)| n.to_string())
        .or_else(|| order.iter().map(|c| c.name.trim().to_string()).find(|n| !n.is_empty()))
        .unwrap_or_default();
    let mut emails: Vec<Entry> = Vec::new();
    for c in &order {
        let all = std::iter::once(Entry { value: c.email.clone(), kind: c.email_kind.clone() }).chain(c.emails.iter().cloned());
        for e in all.filter(|e| !e.value.trim().is_empty()) {
            if !emails.iter().any(|x| x.value.eq_ignore_ascii_case(&e.value)) {
                emails.push(e);
            }
        }
    }
    let mut phones: Vec<Entry> = Vec::new();
    for e in order.iter().flat_map(|c| c.phones.iter()) {
        let n = phone(&e.value, None);
        let dup = phones.iter().any(|x| match (&n, phone(&x.value, None)) {
            (Some(a), Some(b)) => same_phone(a, &b) || a.digits == b.digits,
            _ => x.value.trim() == e.value.trim(),
        });
        if !dup && !e.value.trim().is_empty() {
            phones.push(e.clone());
        }
    }
    let mut addresses: Vec<PostalAddress> = Vec::new();
    for a in order.iter().flat_map(|c| c.addresses.iter()) {
        let key = |p: &PostalAddress| [&p.street, &p.city, &p.region, &p.postal_code, &p.country].map(|s| fold(s)).join("|");
        if !addresses.iter().any(|x| key(x) == key(a)) {
            addresses.push(a.clone());
        }
    }
    let company = order.iter().map(|c| c.company.trim()).find(|s| !s.is_empty()).unwrap_or_default().to_string();
    let birthday = order
        .iter()
        .map(|c| c.birthday.as_str())
        .find(|b| full_birthday(b))
        .or_else(|| order.iter().map(|c| c.birthday.as_str()).find(|b| !b.is_empty()))
        .unwrap_or_default()
        .to_string();
    let mut notes: Vec<&str> = Vec::new();
    for n in order.iter().map(|c| c.notes.trim()).filter(|n| !n.is_empty()) {
        if !notes.contains(&n) {
            notes.push(n);
        }
    }
    let photo_from = order.iter().find(|c| !c.photo.is_empty()).map(|c| c.id.clone()).unwrap_or_default();
    // Folded into an address-book contact: its name, company, birthday,
    // notes and photo stay as the card has them.
    if let Some(card) = order.first().filter(|c| c.id == survivor && c.book_id.is_some()) {
        let photo_from = if card.photo.is_empty() { String::new() } else { card.id.clone() };
        return MergeFields {
            name: card.name.clone(),
            emails,
            phones,
            company: card.company.clone(),
            birthday: card.birthday.clone(),
            notes: card.notes.clone(),
            addresses,
            photo_from,
        };
    }
    MergeFields { name, emails, phones, company, birthday, notes: notes.join("\n\n"), addresses, photo_from }
}

/// The fields where the members disagree (see [`Group::conflicts`]).
pub fn conflicts(members: &[Contact]) -> Vec<&'static str> {
    let mut out = Vec::new();
    let names: HashSet<String> = members.iter().map(|c| name(&c.name).sorted()).filter(|n| !n.is_empty()).collect();
    if names.len() > 1 {
        out.push("name");
    }
    let companies: HashSet<String> = members.iter().map(|c| fold(&c.company)).filter(|c| !c.is_empty()).collect();
    if companies.len() > 1 {
        out.push("company");
    }
    // `--MM-DD` agrees with a full date of that day.
    let days: Vec<&str> = members.iter().map(|c| c.birthday.as_str()).filter(|b| !b.is_empty()).collect();
    let day = |b: &str| b.get(b.len().saturating_sub(5)..).unwrap_or(b).to_string();
    let fulls: HashSet<&str> = days.iter().copied().filter(|b| full_birthday(b)).collect();
    if fulls.len() > 1 || days.iter().map(|b| day(b)).collect::<HashSet<_>>().len() > 1 {
        out.push("birthday");
    }
    let photos: HashSet<&str> = members.iter().map(|c| c.photo.as_str()).filter(|p| !p.is_empty()).collect();
    if photos.len() > 1 {
        out.push("photo");
    }
    out
}

// ---------------------------------------------------------------------------
// Storage: dismissals, the default country code
// ---------------------------------------------------------------------------

/// A pair as stored (`a < b`).
pub fn pair_key(x: &str, y: &str) -> (String, String) {
    if x <= y { (x.to_string(), y.to_string()) } else { (y.to_string(), x.to_string()) }
}

pub fn dismissed(conn: &Connection) -> Result<HashSet<(String, String)>, String> {
    let mut st = conn.prepare("SELECT a, b FROM contact_dup_dismissals").map_err(|e| e.to_string())?;
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Not duplicates: every pair of `members` remembered (or, `on` false, forgotten).
pub fn set_dismissed(conn: &Connection, members: &[String], on: bool, now: i64) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    for (n, x) in members.iter().enumerate() {
        for y in &members[n + 1..] {
            if x == y {
                continue;
            }
            let (a, b) = pair_key(x, y);
            if on {
                tx.execute("INSERT OR IGNORE INTO contact_dup_dismissals (a, b, created_at) VALUES (?1, ?2, ?3)", params![a, b, now])
            } else {
                tx.execute("DELETE FROM contact_dup_dismissals WHERE a = ?1 AND b = ?2", params![a, b])
            }
            .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// A dismissed pair whose contacts both still exist.
#[derive(Debug, Clone, Serialize)]
pub struct Dismissed {
    pub members: Vec<Contact>,
    pub created_at: i64,
}

pub fn dismissed_pairs(conn: &Connection) -> Result<Vec<Dismissed>, String> {
    let rows: Vec<(String, String, i64)> = {
        let mut st = conn.prepare("SELECT a, b, created_at FROM contact_dup_dismissals ORDER BY created_at DESC, a, b").map_err(|e| e.to_string())?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    let mut out = Vec::new();
    for (a, b, created_at) in rows {
        if let (Some(x), Some(y)) = (crate::db::contacts::get_contact(conn, &a)?, crate::db::contacts::get_contact(conn, &b)?) {
            out.push(Dismissed { members: vec![x, y], created_at });
        }
    }
    Ok(out)
}

/// `user_meta` key of the default country calling code the user chose.
const PHONE_COUNTRY_KEY: &str = "contacts_phone_country";

/// The default country calling code for national phone numbers: the one the
/// user chose (Settings → Contacts), and the one guessed from their
/// contacts' numbers (the most common among those written with one).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PhoneCountry {
    pub chosen: Option<String>,
    pub guessed: Option<String>,
}

impl PhoneCountry {
    pub fn effective(&self) -> Option<&str> {
        self.chosen.as_deref().or(self.guessed.as_deref())
    }
}

/// The most common calling code among `phones` written internationally.
pub(crate) fn guess_country<'a>(phones: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for p in phones.filter_map(|p| phone(p, None)).filter(|p| p.intl) {
        if let Some(code) = calling_code(&p.digits) {
            *counts.entry(code.to_string()).or_default() += 1;
        }
    }
    counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|(c, _)| c)
}

pub fn phone_country(conn: &Connection, contacts: &[Contact]) -> Result<PhoneCountry, String> {
    let chosen: Option<String> = conn
        .query_row("SELECT value FROM user_meta WHERE key = ?1", [PHONE_COUNTRY_KEY], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let guessed = guess_country(contacts.iter().flat_map(|c| c.phones.iter().map(|p| p.value.as_str())));
    Ok(PhoneCountry { chosen: chosen.filter(|c| valid_country(c)), guessed })
}

/// A country calling code: one to three digits, not starting with 0.
pub fn valid_country(code: &str) -> bool {
    (1..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit()) && !code.starts_with('0')
}

/// Choose the default country calling code (`None`: guess it).
pub fn set_phone_country(conn: &Connection, code: Option<&str>) -> Result<(), String> {
    match code {
        Some(c) => conn.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, ?2)", params![PHONE_COUNTRY_KEY, c]),
        None => conn.execute("DELETE FROM user_meta WHERE key = ?1", [PHONE_COUNTRY_KEY]),
    }
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Every contact, for finding duplicates.
pub fn all_contacts(conn: &Connection) -> Result<Vec<Contact>, String> {
    let mut st = conn
        .prepare(&format!("SELECT {} FROM contacts ORDER BY created_at, id", crate::db::contacts::CONTACT_SELECT_COLS))
        .map_err(|e| e.to_string())?;
    st.query_map([], crate::db::contacts::row_to_contact).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// What the Duplicates view shows.
#[derive(Debug, Clone, Serialize)]
pub struct DuplicatesView {
    pub groups: Vec<Group>,
    pub dismissed: Vec<Dismissed>,
    pub phone_country: PhoneCountry,
}

pub fn view(conn: &Connection) -> Result<DuplicatesView, String> {
    let contacts = all_contacts(conn)?;
    let phone_country = phone_country(conn, &contacts)?;
    // Contacts linked as one person are not duplicates of each other.
    let mut skip = dismissed(conn)?;
    skip.extend(super::people::linked_pairs(conn)?);
    let groups = groups(&contacts, phone_country.effective(), &skip);
    Ok(DuplicatesView { groups, dismissed: dismissed_pairs(conn)?, phone_country })
}

/// Two contacts the user chose to merge (dragged one onto the other, or
/// *Merge with…*), whether suggested or not, as a group for the merge
/// dialog: `survivor` first (the one dropped on; an address-book contact
/// whichever way, the other folded into it), its evidence if any.
/// `None` when either is gone or they are the same.
pub fn preview(conn: &Connection, survivor: &str, other: &str) -> Result<Option<Group>, String> {
    if survivor == other {
        return Ok(None);
    }
    let (Some(a), Some(b)) = (crate::db::contacts::get_contact(conn, survivor)?, crate::db::contacts::get_contact(conn, other)?) else {
        return Ok(None);
    };
    let contacts = all_contacts(conn)?;
    let country = phone_country(conn, &contacts)?;
    let (score, reasons) = self::score(&prepare(&a, country.effective()), &prepare(&b, country.effective()), &HashSet::new());
    // One of them an address-book contact: the other is folded into it,
    // whichever was dropped on which.
    let mut members = vec![a, b];
    let (blocked, into_card) = plan(&members);
    if into_card {
        members.sort_by_key(|c| c.book_id.is_none());
    }
    let survivor = members[0].id.clone();
    Ok(Some(Group {
        score: score.max(0),
        likely: score >= LIKELY,
        reasons: reasons.into_iter().collect(),
        token: token(&members),
        mergeable: blocked.is_none(),
        into_card,
        linkable: blocked == Some("books"),
        blocked,
        defaults: default_fields(&members, &survivor),
        conflicts: conflicts(&members),
        members,
    }))
}

#[cfg(test)]
#[path = "duplicates_tests.rs"]
mod tests;
