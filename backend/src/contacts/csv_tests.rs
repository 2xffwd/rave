use super::*;

fn rows(text: &str) -> Vec<Vec<String>> {
    read(text.as_bytes()).unwrap()
}

fn emails(c: &CsvContact) -> Vec<&str> {
    c.fields.emails.iter().map(|e| e.value.as_str()).collect()
}

fn phones(c: &CsvContact) -> Vec<&str> {
    c.fields.phones.iter().map(|e| e.value.as_str()).collect()
}

const GOOGLE: &str = "First Name,Middle Name,Last Name,Organization Name,Birthday,Notes,Labels,E-mail 1 - Label,E-mail 1 - Value,E-mail 2 - Label,E-mail 2 - Value,Phone 1 - Label,Phone 1 - Value,Phone 2 - Label,Phone 2 - Value,Address 1 - Label,Address 1 - Formatted,Address 1 - Street,Address 1 - City,Address 1 - Region,Address 1 - Postal Code,Address 1 - Country\r\n\
Alice,B.,Example,Example Inc,1990-05-17,\"Met at the fair, 2024\nSecond line\",* myContacts ::: Friends ::: * starred ::: Tennis club,* Home,alice@example.com,Work,alice@work.example.com,Mobile,+46 70 123 45 67,Work Fax,+46 8 123 456,Home,,Main Street 1,Springfield,,12345,Sweden\r\n\
Bob,,Sample,,--12-24,,* myContacts,,bob@example.com ::: bob2@example.com,,,Custom label,555-0100,,,,,,,,,\r\n";

#[test]
fn reads_googles_layout() {
    let r = rows(GOOGLE);
    let d = detect(&r[0]);
    assert_eq!(d.layout, Some(Layout::Google));
    let cs = contacts(&r);
    assert_eq!(cs.len(), 2);
    let a = &cs[0];
    assert_eq!(a.fields.name, "Alice B. Example");
    assert_eq!(a.fields.company, "Example Inc");
    assert_eq!(a.fields.birthday, "1990-05-17");
    assert_eq!(a.fields.notes, "Met at the fair, 2024\nSecond line");
    assert_eq!(a.groups, vec!["Friends", "Tennis club"]);
    assert!(a.starred);
    assert_eq!(emails(a), vec!["alice@example.com", "alice@work.example.com"]);
    assert_eq!(a.fields.emails[0].kind, Kind::of(&["home"]));
    assert_eq!(a.fields.emails[1].kind, Kind::of(&["work"]));
    assert_eq!(phones(a), vec!["+46 70 123 45 67", "+46 8 123 456"]);
    assert_eq!(a.fields.phones[0].kind, Kind::of(&["cell"]));
    assert_eq!(a.fields.phones[1].kind, Kind::of(&["work", "fax"]));
    assert_eq!(a.fields.addresses.len(), 1);
    let ad = &a.fields.addresses[0];
    assert_eq!((ad.street.as_str(), ad.city.as_str(), ad.postal_code.as_str(), ad.country.as_str()), ("Main Street 1", "Springfield", "12345", "Sweden"));
    assert_eq!(ad.kind, Kind::of(&["home"]));

    let b = &cs[1];
    assert_eq!(b.fields.name, "Bob Sample");
    assert_eq!(b.fields.birthday, "--12-24");
    assert!(b.groups.is_empty() && !b.starred);
    // Google's several values in one cell.
    assert_eq!(emails(b), vec!["bob@example.com", "bob2@example.com"]);
    assert_eq!(b.fields.phones[0].kind.label, "Custom label");
}

#[test]
fn reads_googles_older_layout() {
    let text = "Name,Given Name,Additional Name,Family Name,Group Membership,E-mail 1 - Type,E-mail 1 - Value,Phone 1 - Type,Phone 1 - Value,Organization 1 - Name\n\
Carol Example,Carol,,Example,* My Contacts ::: Book club,* Work,carol@example.com,Home,555-0101,Example Ltd\n";
    let r = rows(text);
    assert_eq!(detect(&r[0]).layout, Some(Layout::Google));
    let c = &contacts(&r)[0];
    assert_eq!(c.fields.name, "Carol Example");
    assert_eq!(c.groups, vec!["Book club"]);
    assert_eq!(emails(c), vec!["carol@example.com"]);
    assert_eq!(c.fields.emails[0].kind, Kind::of(&["work"]));
    assert_eq!(c.fields.phones[0].kind, Kind::of(&["home"]));
    assert_eq!(c.fields.company, "Example Ltd");
}

#[test]
fn reads_outlooks_layout() {
    let text = "\"Title\",\"First Name\",\"Middle Name\",\"Last Name\",\"Suffix\",\"Company\",\"E-mail Address\",\"E-mail Type\",\"E-mail Display Name\",\"E-mail 2 Address\",\"Business Phone\",\"Home Phone\",\"Mobile Phone\",\"Business Fax\",\"Business Street\",\"Business City\",\"Business State\",\"Business Postal Code\",\"Business Country/Region\",\"Birthday\",\"Notes\",\"Categories\"\r\n\
\"\",\"Dave\",\"\",\"Sample\",\"\",\"Sample AB\",\"dave@example.com\",\"SMTP\",\"Dave Sample (dave@example.com)\",\"dave@example.org\",\"555-0102\",\"\",\"555-0103\",\"555-0104\",\"Office Road 2\",\"Metropolis\",\"NY\",\"10001\",\"USA\",\"5/17/1985\",\"\",\"Customers;Golf\"\r\n\
\"\",\"Erin\",\"\",\"\",\"\",\"\",\"erin@example.com\",\"SMTP\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"0/0/00\",\"\",\"\"\r\n";
    let r = rows(text);
    assert_eq!(detect(&r[0]).layout, Some(Layout::Outlook));
    let cs = contacts(&r);
    let d = &cs[0];
    assert_eq!(d.fields.name, "Dave Sample");
    assert_eq!(d.fields.company, "Sample AB");
    assert_eq!(emails(d), vec!["dave@example.com", "dave@example.org"]);
    assert_eq!(phones(d), vec!["555-0102", "555-0103", "555-0104"]);
    assert_eq!(d.fields.phones[0].kind, Kind::of(&["work"]));
    assert_eq!(d.fields.phones[1].kind, Kind::of(&["cell"]));
    assert_eq!(d.fields.phones[2].kind, Kind::of(&["work", "fax"]));
    let ad = &d.fields.addresses[0];
    assert_eq!((ad.street.as_str(), ad.city.as_str(), ad.region.as_str()), ("Office Road 2", "Metropolis", "NY"));
    assert_eq!(ad.kind, Kind::of(&["work"]));
    assert_eq!(d.fields.birthday, "1985-05-17");
    assert_eq!(d.groups, vec!["Customers", "Golf"]);
    assert_eq!(cs[1].fields.name, "Erin");
    assert_eq!(cs[1].fields.birthday, "", "Outlook's empty date");
}

#[test]
fn reads_a_plain_layout_in_any_case() {
    let r = rows("name,email,phone\nFrank Example,frank@example.com,555-0105\n,,\nGrace Example,,555-0106\n");
    assert_eq!(detect(&r[0]).layout, Some(Layout::Plain));
    let cs = contacts(&r);
    assert_eq!(cs.len(), 2, "the empty row is no contact");
    assert_eq!(cs[0].fields.name, "Frank Example");
    assert_eq!(emails(&cs[0]), vec!["frank@example.com"]);
    assert_eq!(phones(&cs[1]), vec!["555-0106"]);
    let r = rows("Full Name,E-Mail,Telephone,Company,Groups\nHeidi Example,heidi@example.com,555-0107,Example Inc,\"Friends, Family\"\n");
    assert_eq!(detect(&r[0]).layout, Some(Layout::Plain));
    let c = &contacts(&r)[0];
    assert_eq!(c.fields.company, "Example Inc");
    assert_eq!(c.groups, vec!["Friends", "Family"]);
}

#[test]
fn an_unknown_layout_suggests_what_it_can_and_reads_by_the_mapping() {
    let text = "Förnamn;Efternamn;E-post;Mobil;Anteckning\nIvan;Example;ivan@example.com;555-0108;\"Notes; with a semicolon\"\n";
    let r = rows(text);
    let d = detect(&r[0]);
    assert_eq!(d.layout, None);
    assert_eq!(d.suggested().columns, vec![Field::Ignore; 5]);
    let m = Mapping { columns: vec![Field::FirstName, Field::LastName, Field::Email, Field::Phone, Field::Notes], header: true };
    let cs = contacts_mapped(&r, &m);
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].fields.name, "Ivan Example");
    assert_eq!(emails(&cs[0]), vec!["ivan@example.com"]);
    assert_eq!(phones(&cs[0]), vec!["555-0108"]);
    assert_eq!(cs[0].fields.notes, "Notes; with a semicolon");
    // Without a header row the first row is a contact too.
    let cs = contacts_mapped(&r, &Mapping { header: false, ..m });
    assert_eq!(cs.len(), 2);
}

#[test]
fn suggests_the_columns_it_knows() {
    let r = rows("Name,Email,Shoe size\nJudy,judy@example.com,38\n");
    let d = detect(&r[0]);
    assert_eq!(d.layout, Some(Layout::Plain));
    assert_eq!(d.suggested().columns, vec![Field::Name, Field::Email, Field::Ignore]);
}

#[test]
fn encodings_utf8_with_and_without_bom_utf16_and_windows_1252() {
    let text = "name,email\nÅsa Öberg,asa@example.com\n";
    let mut bom = b"\xEF\xBB\xBF".to_vec();
    bom.extend_from_slice(text.as_bytes());
    let (latin, _, _) = encoding_rs::WINDOWS_1252.encode(text);
    let mut utf16 = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    for bytes in [text.as_bytes().to_vec(), bom, latin.into_owned(), utf16] {
        let r = read(&bytes).unwrap();
        assert_eq!(detect(&r[0]).layout, Some(Layout::Plain), "{:?}", r[0]);
        assert_eq!(contacts(&r)[0].fields.name, "Åsa Öberg");
    }
    // Windows-1252's own characters in 0x80–0x9F (€, curly quotes).
    assert_eq!(decode(b"\x80 \x93x\x94"), "€ \u{201c}x\u{201d}");
}

#[test]
fn separators_comma_semicolon_and_tab() {
    assert_eq!(separator("a,b;c,d"), b',');
    assert_eq!(separator("a;b;c,d"), b';');
    assert_eq!(separator("a\tb\tc"), b'\t');
    assert_eq!(separator("\"a;b;c\",d"), b',', "inside quotes it does not count");
    assert_eq!(separator("name"), b',');
    for text in ["name;email;phone\r\nKim;kim@example.com;555-0109\r\n", "name\temail\tphone\nKim\tkim@example.com\t555-0109\n"] {
        let c = &contacts(&rows(text))[0];
        assert_eq!(c.fields.name, "Kim");
        assert_eq!(emails(c), vec!["kim@example.com"]);
    }
}

#[test]
fn an_empty_file_has_no_contacts_and_a_broken_quote_no_panic() {
    assert!(contacts(&rows("")).is_empty());
    assert!(contacts(&rows("name,email\n")).is_empty());
    // An unterminated quote reads to the end (the csv crate's way): no panic.
    let _ = read(b"name,email\n\"Open,quote@example.com\n");
}

#[test]
fn birthdays_in_the_forms_exports_write() {
    assert_eq!(birthday_of("1990-05-17"), "1990-05-17");
    assert_eq!(birthday_of("--05-17"), "--05-17");
    assert_eq!(birthday_of("5/17/1990"), "1990-05-17");
    assert_eq!(birthday_of("17/5/1990"), "1990-05-17");
    assert_eq!(birthday_of("17.5.1990"), "1990-05-17");
    assert_eq!(birthday_of("1990/5/17"), "1990-05-17");
    assert_eq!(birthday_of("0/0/00"), "");
    assert_eq!(birthday_of("soon"), "");
}

fn contact(name: &str, email: &str) -> Contact {
    Contact { id: name.to_string(), name: name.to_string(), email: email.to_string(), ..Contact::default() }
}

#[test]
fn export_reads_back_as_it_was() {
    let mut a = contact("Alice B. Example", "alice@example.com");
    a.email_kind = Kind::of(&["home"]);
    a.emails = vec![Entry::new("alice@work.example.com", &["work"])];
    a.phones = vec![Entry::new("+46 70 123 45 67", &["cell"]), Entry { value: "555-0100".into(), kind: Kind { types: vec![], label: "Boat".into() } }];
    a.company = "Example, Inc".into();
    a.notes = "Line one, with a comma\nLine \"two\"; quoted".into();
    a.birthday = "--02-29".into();
    a.is_favorite = true;
    a.addresses = vec![PostalAddress { street: "Main Street 1\nFlat 2".into(), city: "Springfield".into(), postal_code: "12345".into(), country: "Sweden".into(), kind: Kind::of(&["home"]), ..Default::default() }];
    let mut b = contact("", "");
    b.company = "Example Plumbing".into();
    b.phones = vec![Entry::from("555-0110")];
    let c = contact("Åsa", "asa@example.com");

    let bytes = write_google(&[(a.clone(), vec!["Friends".into(), "Tennis club".into()]), (b.clone(), vec![]), (c, vec!["Family".into()])]).unwrap();
    assert!(bytes.starts_with(b"\xEF\xBB\xBFFirst Name,"));
    let r = read(&bytes).unwrap();
    assert_eq!(detect(&r[0]).layout, Some(Layout::Google));
    let cs = contacts(&r);
    assert_eq!(cs.len(), 3);
    let x = &cs[0];
    assert_eq!(x.fields.name, a.name);
    assert_eq!(emails(x), vec!["alice@example.com", "alice@work.example.com"]);
    assert_eq!(x.fields.emails[0].kind, a.email_kind);
    assert_eq!(x.fields.emails[1].kind, a.emails[0].kind);
    assert_eq!(x.fields.phones, a.phones);
    assert_eq!(x.fields.company, a.company);
    assert_eq!(x.fields.notes, a.notes);
    assert_eq!(x.fields.birthday, a.birthday);
    assert_eq!(x.fields.addresses, a.addresses);
    assert_eq!(x.groups, vec!["Friends", "Tennis club"]);
    assert!(x.starred);
    let y = &cs[1];
    assert_eq!(y.fields.name, "");
    assert_eq!(y.fields.company, "Example Plumbing");
    assert_eq!(phones(y), vec!["555-0110"]);
    assert_eq!(cs[2].fields.name, "Åsa");
    assert_eq!(cs[2].groups, vec!["Family"]);
}

#[test]
fn export_of_no_contacts_is_a_header() {
    let bytes = write_google(&[]).unwrap();
    let r = read(&bytes).unwrap();
    assert_eq!(r.len(), 1);
    assert!(r[0].contains(&"E-mail 1 - Value".to_string()));
}
