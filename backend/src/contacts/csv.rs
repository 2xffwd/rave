//! Contacts as CSV, the format Gmail, Outlook, spreadsheets and CRMs export.
//!
//! Reading ([`read`], [`detect`], [`contacts`]): the file's text whatever its
//! encoding (UTF-8 with or without a byte-order mark, UTF-16 with one,
//! else Windows-1252 as older Outlook exports), its separator (comma,
//! semicolon as Excel writes in many locales, or tab) and its layout by the
//! header row: Google Contacts (`First Name`, `E-mail 1 - Value`, `Labels`,
//! …, and the older `Given Name`, `Group Membership`, …), Outlook
//! (`E-mail Address`, `Business Phone`, `Categories`, …) or a plain one
//! (`name,email,phone`). Another layout is read with a [`Mapping`] the user
//! chose: one [`Field`] per column.
//!
//! Writing ([`write_google`]): Google's layout, so the file goes straight
//! back into Gmail or a spreadsheet.
//!
//! What a row becomes is a [`CsvContact`]: the contact's [`Fields`] (as the
//! vCard import has them), its groups (`Labels` / `Categories`) and whether
//! it is starred (Google's `* starred` label). Matching them to contacts
//! already there is the import's (`routes::contacts`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::contacts::vcard::{normalize_birthday, Fields, MAX_ADDRESS_PART_CHARS, MAX_EMAIL_CHARS, MAX_ENTRIES, MAX_NOTE_CHARS, MAX_PHONE_CHARS, MAX_TEXT_CHARS};
use crate::db::contacts::{Contact, Entry, Kind, PostalAddress};

/// Rows the mapping step shows of a file it does not know.
pub const PREVIEW_ROWS: usize = 5;
/// Most columns read of a row (a spreadsheet's stray far-right cell).
const MAX_COLUMNS: usize = 500;
/// Most groups read of one contact.
const MAX_GROUPS: usize = 50;

/// What a column holds, as the user maps a file Rave does not know (the
/// mapping step) and as a known layout's columns are offered there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Ignore,
    Name,
    FirstName,
    LastName,
    Email,
    Phone,
    Company,
    Notes,
    Groups,
    Birthday,
}

/// How to read a file: what each column holds (by position; columns
/// beyond the list are ignored) and whether its first row is a header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub columns: Vec<Field>,
    #[serde(default = "yes")]
    pub header: bool,
}

fn yes() -> bool {
    true
}

/// The layouts known by their header row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Google,
    Outlook,
    Plain,
}

/// A part of a postal address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The whole address in one value (Google's `Formatted`): the street
    /// when there are no parts.
    Formatted,
    Street,
    /// Lines of the street after the first (Outlook's `Street 2`, `Street
    /// 3`, Google's `Extended Address`) and the post-office box.
    Line,
    City,
    Region,
    PostalCode,
    Country,
}

/// What a column of a known layout holds. Numbered entries (Google's
/// `E-mail 1 - Value`) have their slot, so the slot's `Label` column gives
/// the kind; Outlook's say their kind in the header (`Business Phone`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Col {
    Ignore,
    Name,
    Prefix,
    First,
    Middle,
    Last,
    Suffix,
    Company,
    Notes,
    /// Google's `Labels`: separated by ` ::: ` only.
    Labels,
    /// Groups separated by `;` (Outlook's `Categories`) or commas.
    Groups,
    Birthday,
    Email { slot: u32, kind: &'static [&'static str] },
    EmailLabel(u32),
    Phone { slot: u32, kind: &'static [&'static str] },
    PhoneLabel(u32),
    Address { slot: u32, kind: &'static [&'static str], part: Part },
    AddressLabel(u32),
}

impl From<Field> for Col {
    fn from(f: Field) -> Self {
        match f {
            Field::Ignore => Col::Ignore,
            Field::Name => Col::Name,
            Field::FirstName => Col::First,
            Field::LastName => Col::Last,
            Field::Email => Col::Email { slot: 0, kind: &[] },
            Field::Phone => Col::Phone { slot: 0, kind: &[] },
            Field::Company => Col::Company,
            Field::Notes => Col::Notes,
            Field::Groups => Col::Groups,
            Field::Birthday => Col::Birthday,
        }
    }
}

impl Col {
    /// As the mapping step offers it.
    fn field(&self) -> Field {
        match self {
            Col::Name | Col::Prefix | Col::Middle | Col::Suffix => Field::Name,
            Col::First => Field::FirstName,
            Col::Last => Field::LastName,
            Col::Company => Field::Company,
            Col::Notes => Field::Notes,
            Col::Labels | Col::Groups => Field::Groups,
            Col::Birthday => Field::Birthday,
            Col::Email { .. } => Field::Email,
            Col::Phone { .. } => Field::Phone,
            _ => Field::Ignore,
        }
    }
}

/// `E-mail 3 - Value` → (3, "value").
fn numbered<'a>(h: &'a str, prefix: &str) -> Option<(u32, &'a str)> {
    let rest = h.strip_prefix(prefix)?.trim_start();
    let (n, what) = rest.split_once(" - ")?;
    Some((n.trim().parse().ok()?, what.trim()))
}

fn address_part(what: &str) -> Option<Part> {
    Some(match what {
        "formatted" => Part::Formatted,
        "street" => Part::Street,
        "street 2" | "street 3" | "extended address" | "po box" | "address 2" => Part::Line,
        "city" => Part::City,
        "region" | "state" => Part::Region,
        "postal code" | "zip" | "zip code" => Part::PostalCode,
        "country" | "country/region" => Part::Country,
        _ => return None,
    })
}

/// What a header names, in any of the known layouts.
fn col_of(header: &str) -> Col {
    let h = header.trim().trim_start_matches('\u{feff}').trim().to_lowercase();
    let h = h.as_str();
    // Google's numbered entries (new and older exports).
    if let Some((n, what)) = numbered(h, "e-mail").or_else(|| numbered(h, "email")) {
        return match what {
            "value" => Col::Email { slot: n, kind: &[] },
            "label" | "type" => Col::EmailLabel(n),
            _ => Col::Ignore,
        };
    }
    if let Some((n, what)) = numbered(h, "phone") {
        return match what {
            "value" => Col::Phone { slot: n, kind: &[] },
            "label" | "type" => Col::PhoneLabel(n),
            _ => Col::Ignore,
        };
    }
    if let Some((n, what)) = numbered(h, "address") {
        return match what {
            "label" | "type" => Col::AddressLabel(n),
            w => address_part(w).map_or(Col::Ignore, |part| Col::Address { slot: n, kind: &[], part }),
        };
    }
    if let Some((1, "name")) = numbered(h, "organization") {
        return Col::Company;
    }
    // Outlook's postal addresses: Home / Business / Other, each its own slot.
    for (prefix, slot, kind) in [("home ", 1001, &["home"][..]), ("business ", 1002, &["work"][..]), ("other ", 1003, &[][..])] {
        if let Some(what) = h.strip_prefix(prefix)
            && let Some(part) = address_part(what)
        {
            return Col::Address { slot, kind, part };
        }
    }
    match h {
        "name" | "full name" | "display name" | "contact name" | "contact" => Col::Name,
        "name prefix" | "title" | "prefix" => Col::Prefix,
        "first name" | "given name" | "firstname" | "first" => Col::First,
        "middle name" | "additional name" => Col::Middle,
        "last name" | "family name" | "surname" | "lastname" | "last" => Col::Last,
        "name suffix" | "suffix" => Col::Suffix,
        "organization name" | "organization" | "organisation" | "company" | "company name" => Col::Company,
        "notes" | "note" | "comments" => Col::Notes,
        "labels" | "group membership" => Col::Labels,
        "categories" | "groups" | "group" | "tags" => Col::Groups,
        "birthday" | "date of birth" => Col::Birthday,
        "e-mail address" | "email" | "e-mail" | "email address" | "mail" => Col::Email { slot: 1, kind: &[] },
        "e-mail 2 address" | "email 2" => Col::Email { slot: 2, kind: &[] },
        "e-mail 3 address" | "email 3" => Col::Email { slot: 3, kind: &[] },
        "phone" | "telephone" | "phone number" | "tel" => Col::Phone { slot: 0, kind: &[] },
        "primary phone" => Col::Phone { slot: 0, kind: &["main"] },
        "home phone" | "home phone 2" => Col::Phone { slot: 0, kind: &["home"] },
        "business phone" | "business phone 2" | "work phone" => Col::Phone { slot: 0, kind: &["work"] },
        "mobile phone" | "mobile" | "cell phone" | "cell" => Col::Phone { slot: 0, kind: &["cell"] },
        "company main phone" => Col::Phone { slot: 0, kind: &["work", "main"] },
        "home fax" => Col::Phone { slot: 0, kind: &["home", "fax"] },
        "business fax" => Col::Phone { slot: 0, kind: &["work", "fax"] },
        "other fax" | "fax" => Col::Phone { slot: 0, kind: &["fax"] },
        "pager" => Col::Phone { slot: 0, kind: &["pager"] },
        "other phone" | "car phone" | "callback" | "radio phone" | "isdn" | "telex" | "tty/tdd phone" | "assistant's phone" => Col::Phone { slot: 0, kind: &[] },
        _ => Col::Ignore,
    }
}

/// The text of a file: UTF-8 (a byte-order mark dropped), UTF-16 with a
/// byte-order mark, else Windows-1252 (older Outlook exports).
pub fn decode(bytes: &[u8]) -> String {
    if let Some((enc, _)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode_with_bom_removal(bytes).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(),
    }
}

/// The separator: whichever of comma, semicolon and tab the first line
/// (outside quotes) has most of; a comma when it has none.
pub fn separator(text: &str) -> u8 {
    let mut counts = [0usize; 3];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' | '\r' if !quoted => break,
            ',' if !quoted => counts[0] += 1,
            ';' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            _ => {}
        }
    }
    let best = (0..3).max_by_key(|&i| (counts[i], std::cmp::Reverse(i))).unwrap_or(0);
    if counts[best] == 0 { b',' } else { b",;\t"[best] }
}

/// A file's rows (the header row first), each cell as written; rows with
/// nothing in them left out.
pub fn read(bytes: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let text = decode(bytes);
    let mut rdr = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(separator(&text))
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for rec in rdr.records() {
        let rec = rec.map_err(|e| format!("Not a CSV file: {e}"))?;
        let row: Vec<String> = rec.iter().take(MAX_COLUMNS).map(str::to_string).collect();
        if row.iter().any(|c| !c.trim().is_empty()) {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// What the header row says of a file: its layout when it is one Rave
/// knows, and the columns as they would be read (offered in the mapping
/// step for one it does not).
pub struct Detected {
    pub layout: Option<Layout>,
    cols: Vec<Col>,
}

impl Detected {
    /// What the mapping step starts from.
    pub fn suggested(&self) -> Mapping {
        Mapping { columns: self.cols.iter().map(Col::field).collect(), header: true }
    }
}

/// The layout of a file by its header row.
pub fn detect(header: &[String]) -> Detected {
    let cols: Vec<Col> = header.iter().map(|h| col_of(h)).collect();
    let has = |names: &[&str]| header.iter().any(|h| names.iter().any(|n| h.trim().trim_start_matches('\u{feff}').eq_ignore_ascii_case(n)));
    let email = cols.iter().any(|c| matches!(c, Col::Email { .. }));
    let phone = cols.iter().any(|c| matches!(c, Col::Phone { .. }));
    let name = cols.iter().any(|c| matches!(c, Col::Name | Col::First | Col::Last));
    let layout = if has(&["E-mail 1 - Value", "Phone 1 - Value", "Labels", "Group Membership", "Given Name"]) && (email || phone || name) {
        Some(Layout::Google)
    } else if has(&["E-mail Address", "Business Phone", "Mobile Phone", "Categories"]) && (email || phone || name) {
        Some(Layout::Outlook)
    } else if email || (name && phone) {
        Some(Layout::Plain)
    } else {
        None
    };
    Detected { layout, cols }
}

/// A row as Rave imports it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CsvContact {
    pub fields: Fields,
    /// Group names (`Labels`, `Categories`), each once.
    pub groups: Vec<String>,
    /// Google's `* starred` label.
    pub starred: bool,
}

fn clip(v: &str, max: usize) -> String {
    v.trim().chars().take(max).collect::<String>().trim_end().to_string()
}

/// A Google or Outlook label as a kind: the known ones as types, another
/// as the user's own label. `* ` (Google's mark of the primary one) and
/// "Other" are no kind.
fn kind_of_label(label: &str) -> Kind {
    let l = label.trim().trim_start_matches('*').trim();
    let types: &[&str] = match l.to_lowercase().as_str() {
        "" | "other" => &[],
        "home" => &["home"],
        "work" | "business" => &["work"],
        "mobile" | "cell" => &["cell"],
        "main" => &["main"],
        "home fax" => &["home", "fax"],
        "work fax" | "business fax" => &["work", "fax"],
        "other fax" | "fax" => &["fax"],
        "pager" => &["pager"],
        _ => return Kind { types: Vec::new(), label: l.to_string() }.cleaned(),
    };
    Kind { types: types.iter().map(|t| t.to_string()).collect(), label: String::new() }.cleaned()
}

/// Several values in one cell: Google's ` ::: ` between them.
fn values(cell: &str) -> impl Iterator<Item = &str> {
    cell.split(":::").map(str::trim).filter(|v| !v.is_empty())
}

/// Groups of a cell: Google's labels with ` ::: ` between them, others
/// with Outlook's `;` (or a comma). Google's own labels (`* myContacts`,
/// `* starred`) are no groups.
fn groups_of(cell: &str, google: bool, out: &mut Vec<String>, starred: &mut bool) {
    let parts: Vec<&str> = if google || cell.contains(":::") { cell.split(":::").collect() } else { cell.split([';', ',']).collect() };
    for g in parts.into_iter().map(str::trim).filter(|g| !g.is_empty()) {
        if let Some(own) = g.strip_prefix('*') {
            if own.trim().eq_ignore_ascii_case("starred") {
                *starred = true;
            }
            continue;
        }
        let g = clip(g, MAX_TEXT_CHARS);
        if out.len() < MAX_GROUPS && !out.iter().any(|x| x.eq_ignore_ascii_case(&g)) {
            out.push(g);
        }
    }
}

/// A birthday as Rave keeps it: `YYYY-MM-DD` (Google's, or `--MM-DD`
/// without a year) or Outlook's `M/D/YYYY` (`D/M/YYYY` when the first
/// number cannot be a month; `0/0/00`: none).
fn birthday_of(v: &str) -> String {
    let v = v.trim();
    let parts: Vec<&str> = v.split(['/', '.']).collect();
    if parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        let n: Vec<u32> = parts.iter().map(|p| p.parse().unwrap_or(0)).collect();
        let (y, m, d) = if parts[0].len() == 4 {
            (n[0], n[1], n[2])
        } else if n[0] > 12 || v.contains('.') {
            (n[2], n[1], n[0])
        } else {
            (n[2], n[0], n[1])
        };
        if y < 1000 {
            return String::new();
        }
        return normalize_birthday(&format!("{y:04}-{m:02}-{d:02}"));
    }
    normalize_birthday(v)
}

/// The contacts of a file's rows (the header row left out when there is
/// one), read as `cols` say.
fn rows_to_contacts(rows: &[Vec<String>], cols: &[Col]) -> Vec<CsvContact> {
    rows.iter().map(|row| row_to_contact(row, cols)).collect()
}

fn row_to_contact(row: &[String], cols: &[Col]) -> CsvContact {
    let cell = |i: usize| row.get(i).map(|s| s.trim()).unwrap_or("");
    // The labels of numbered entries first.
    let mut labels: BTreeMap<(char, u32), &str> = BTreeMap::new();
    for (i, c) in cols.iter().enumerate() {
        match c {
            Col::EmailLabel(n) => labels.insert(('e', *n), cell(i)),
            Col::PhoneLabel(n) => labels.insert(('p', *n), cell(i)),
            Col::AddressLabel(n) => labels.insert(('a', *n), cell(i)),
            _ => None,
        };
    }
    let kind = |k: char, slot: u32, fixed: &[&str]| -> Kind {
        if !fixed.is_empty() {
            return Kind { types: fixed.iter().map(|t| t.to_string()).collect(), label: String::new() }.cleaned();
        }
        labels.get(&(k, slot)).map(|l| kind_of_label(l)).unwrap_or_default()
    };
    let mut out = CsvContact::default();
    let (mut name, mut parts) = (String::new(), [""; 5]);
    let mut addresses: BTreeMap<u32, (Kind, PostalAddress, Vec<String>, String)> = BTreeMap::new();
    for (i, c) in cols.iter().enumerate() {
        let v = cell(i);
        if v.is_empty() {
            continue;
        }
        let join = |had: &mut String, v: &str| {
            if had.is_empty() {
                *had = v.to_string();
            } else {
                had.push(' ');
                had.push_str(v);
            }
        };
        match c {
            Col::Name if name.is_empty() => name = v.to_string(),
            Col::Prefix if parts[0].is_empty() => parts[0] = v,
            Col::First if parts[1].is_empty() => parts[1] = v,
            Col::Middle if parts[2].is_empty() => parts[2] = v,
            Col::Last if parts[3].is_empty() => parts[3] = v,
            Col::Suffix if parts[4].is_empty() => parts[4] = v,
            Col::Company => join(&mut out.fields.company, v),
            Col::Notes => {
                if !out.fields.notes.is_empty() {
                    out.fields.notes.push('\n');
                }
                out.fields.notes.push_str(v);
            }
            Col::Labels => groups_of(v, true, &mut out.groups, &mut out.starred),
            Col::Groups => groups_of(v, false, &mut out.groups, &mut out.starred),
            Col::Birthday if out.fields.birthday.is_empty() => out.fields.birthday = birthday_of(v),
            Col::Email { slot, kind: fixed } => {
                for e in values(v) {
                    if e.chars().count() <= MAX_EMAIL_CHARS && !e.chars().any(char::is_control) {
                        out.fields.emails.push(Entry { value: e.to_string(), kind: kind('e', *slot, fixed) });
                    }
                }
            }
            Col::Phone { slot, kind: fixed } => {
                for p in values(v) {
                    out.fields.phones.push(Entry { value: clip(p, MAX_PHONE_CHARS), kind: kind('p', *slot, fixed) });
                }
            }
            Col::Address { slot, kind: fixed, part } => {
                let a = addresses.entry(*slot).or_insert_with(|| (kind('a', *slot, fixed), PostalAddress::default(), Vec::new(), String::new()));
                let v = clip(v, MAX_ADDRESS_PART_CHARS);
                match part {
                    Part::Formatted => a.3 = v,
                    Part::Street => a.1.street = v,
                    Part::Line => a.2.push(v),
                    Part::City => a.1.city = v,
                    Part::Region => a.1.region = v,
                    Part::PostalCode => a.1.postal_code = v,
                    Part::Country => a.1.country = v,
                }
            }
            _ => {}
        }
    }
    out.fields.name = if name.is_empty() { parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" ") } else { name };
    out.fields.name = clip(&out.fields.name, MAX_TEXT_CHARS);
    out.fields.company = clip(&out.fields.company, MAX_TEXT_CHARS);
    out.fields.notes = clip(&out.fields.notes, MAX_NOTE_CHARS);
    for (_, (kind, mut a, lines, formatted)) in addresses {
        a.street = std::iter::once(a.street).chain(lines).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
        if a.is_empty() {
            a.street = formatted;
        }
        a.kind = kind;
        out.fields.addresses.push(a);
    }
    out.fields = std::mem::take(&mut out.fields).cleaned();
    out.fields.emails.truncate(MAX_ENTRIES);
    out.fields.phones.truncate(MAX_ENTRIES);
    out.fields.addresses.truncate(MAX_ENTRIES);
    out
}

/// The contacts of a file in a known layout (by its header row).
pub fn contacts(rows: &[Vec<String>]) -> Vec<CsvContact> {
    let Some((header, rest)) = rows.split_first() else { return Vec::new() };
    rows_to_contacts(rest, &detect(header).cols)
}

/// The contacts of a file read with the user's mapping.
pub fn contacts_mapped(rows: &[Vec<String>], mapping: &Mapping) -> Vec<CsvContact> {
    let cols: Vec<Col> = mapping.columns.iter().map(|f| Col::from(*f)).collect();
    let rows = if mapping.header { rows.get(1..).unwrap_or_default() } else { rows };
    rows_to_contacts(rows, &cols)
}

/// A kind as Google labels it (empty: none).
fn label_of(kind: &Kind) -> String {
    if !kind.label.is_empty() {
        return kind.label.clone();
    }
    let has = |t: &str| kind.types.iter().any(|x| x == t);
    let l = if has("fax") {
        if has("home") { "Home Fax" } else if has("work") { "Work Fax" } else { "Other Fax" }
    } else if has("cell") {
        "Mobile"
    } else if has("pager") {
        "Pager"
    } else if has("main") {
        "Main"
    } else if has("work") {
        "Work"
    } else if has("home") {
        "Home"
    } else {
        ""
    };
    l.to_string()
}

/// First and last name of a name as Google has them: the last word as the
/// last name (so `First Last` reads back as it was written).
fn split_name(name: &str) -> (String, String) {
    let name = name.trim();
    match name.rsplit_once(' ') {
        Some((first, last)) => (first.trim().to_string(), last.to_string()),
        None => (name.to_string(), String::new()),
    }
}

/// Contacts (each with its group names) as a CSV file in Google's layout,
/// with a UTF-8 byte-order mark (so spreadsheets read it as UTF-8) and as
/// many numbered columns as the contact with the most entries needs.
pub fn write_google(contacts: &[(Contact, Vec<String>)]) -> Result<Vec<u8>, String> {
    let emails_of = |c: &Contact| -> Vec<Entry> {
        std::iter::once(Entry { value: c.email.clone(), kind: c.email_kind.clone() })
            .chain(c.emails.iter().cloned())
            .filter(|e| !e.value.trim().is_empty())
            .collect()
    };
    let n_email = contacts.iter().map(|(c, _)| emails_of(c).len()).max().unwrap_or(0).max(1);
    let n_phone = contacts.iter().map(|(c, _)| c.phones.len()).max().unwrap_or(0).max(1);
    let n_addr = contacts.iter().map(|(c, _)| c.addresses.len()).max().unwrap_or(0).max(1);

    let mut header: Vec<String> = ["First Name", "Middle Name", "Last Name", "Organization Name", "Birthday", "Notes", "Labels"].iter().map(|s| s.to_string()).collect();
    for i in 1..=n_email {
        header.push(format!("E-mail {i} - Label"));
        header.push(format!("E-mail {i} - Value"));
    }
    for i in 1..=n_phone {
        header.push(format!("Phone {i} - Label"));
        header.push(format!("Phone {i} - Value"));
    }
    for i in 1..=n_addr {
        for what in ["Label", "Formatted", "Street", "City", "Region", "Postal Code", "Country"] {
            header.push(format!("Address {i} - {what}"));
        }
    }

    let mut w = ::csv::WriterBuilder::new().terminator(::csv::Terminator::CRLF).from_writer(b"\xEF\xBB\xBF".to_vec());
    w.write_record(&header).map_err(|e| e.to_string())?;
    for (c, groups) in contacts {
        let (first, last) = split_name(&c.name);
        let mut labels: Vec<String> = groups.iter().map(|g| g.replace(":::", " ")).collect();
        if c.is_favorite {
            labels.push("* starred".to_string());
        }
        let mut rec = vec![first, String::new(), last, c.company.clone(), c.birthday.clone(), c.notes.clone(), labels.join(" ::: ")];
        let emails = emails_of(c);
        for i in 0..n_email {
            let e = emails.get(i);
            rec.push(e.map(|e| label_of(&e.kind)).unwrap_or_default());
            rec.push(e.map(|e| e.value.trim().to_string()).unwrap_or_default());
        }
        for i in 0..n_phone {
            let p = c.phones.get(i);
            rec.push(p.map(|p| label_of(&p.kind)).unwrap_or_default());
            rec.push(p.map(|p| p.value.clone()).unwrap_or_default());
        }
        for i in 0..n_addr {
            match c.addresses.get(i) {
                Some(a) => {
                    let formatted = [a.street.clone(), [a.postal_code.as_str(), a.city.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" "), a.region.clone(), a.country.clone()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    rec.extend([label_of(&a.kind), formatted, a.street.clone(), a.city.clone(), a.region.clone(), a.postal_code.clone(), a.country.clone()]);
                }
                None => rec.extend(std::iter::repeat_n(String::new(), 7)),
            }
        }
        w.write_record(&rec).map_err(|e| e.to_string())?;
    }
    w.into_inner().map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "csv_tests.rs"]
mod tests;
