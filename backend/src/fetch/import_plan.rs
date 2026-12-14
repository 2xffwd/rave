//! Which folders of an IMAP account "Import the whole account" brings in
//! (`import_imap`), and where each one goes here.
//!
//! - A folder's role comes from its SPECIAL-USE attribute (`\Sent`,
//!   `\Archive`, `\Drafts`, `\Junk`, `\Trash`), else, for a role no folder
//!   has an attribute for, from a well-known name at the top or under INBOX
//!   (`Sent Items`, `Deleted Messages`, `Skickat`, `INBOX.Junk`, ...).
//!   INBOX is the inbox. Virtual folders (`\All`, `\Flagged`) and folders
//!   that cannot be opened (`\Noselect`) are left out: their mail is in the
//!   real folders.
//! - Inbox → the inbox here; Sent, Archive, Junk, Trash → the folder here
//!   with the same use (made when missing: Sent, Archive, Junk, Trash).
//!   Drafts are not imported (drafts at the source are not final mail; they
//!   are counted).
//! - Every other folder goes to a folder here by its name, made when missing,
//!   with its hierarchy (the source's delimiter becomes the one here, names
//!   are decoded from modified UTF-7 and encoded again). The INBOX level of
//!   servers that keep every folder under it (`INBOX.Work`, Courier and
//!   cPanel) is dropped (kept when a folder of that name is at the top
//!   too, so `Work` and `INBOX.Work` do not merge); a folder under a special one goes under that one's
//!   folder here (`Sent Items/2019` → `Sent/2019`). An optional prefix puts
//!   them under one folder here (`Old mail/Work`), so they do not mix with
//!   folders of the same name that are here already.
//! - Chosen by default: everything but Junk and Trash (which can be ticked):
//!   not the folders with that role, nor a second one with such a name
//!   (`INBOX.Deleted Messages` beside `INBOX.Trash`, an old `Trash` beside
//!   Outlook's `Deleted Items`), nor any folder under one of them (deleted
//!   folders live under the Trash), nor one that would land in the Trash or
//!   Junk here or under it.

use std::collections::{HashMap, HashSet};

use super::remote::RemoteFolder;
use crate::imap::types::ImapFolder;
use crate::imap_utf7;

/// What a source folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Inbox,
    Sent,
    Archive,
    Drafts,
    Junk,
    Trash,
    Other,
}

impl Role {
    /// The order folders are imported and listed in.
    fn rank(self) -> u8 {
        match self {
            Role::Inbox => 0,
            Role::Sent => 1,
            Role::Archive => 2,
            Role::Other => 3,
            Role::Junk => 4,
            Role::Trash => 5,
            Role::Drafts => 6,
        }
    }

    /// Chosen unless the user unticks it.
    pub fn chosen_by_default(self) -> bool {
        !matches!(self, Role::Junk | Role::Trash)
    }

    fn special_use(self) -> Option<&'static str> {
        Some(match self {
            Role::Sent => "\\Sent",
            Role::Archive => "\\Archive",
            Role::Drafts => "\\Drafts",
            Role::Junk => "\\Junk",
            Role::Trash => "\\Trash",
            Role::Inbox | Role::Other => return None,
        })
    }

    /// The folder made here when none has the use.
    fn default_name(self) -> &'static str {
        match self {
            Role::Sent => "Sent",
            Role::Archive => "Archive",
            Role::Drafts => "Drafts",
            Role::Junk => "Junk",
            Role::Trash => "Trash",
            Role::Inbox => "INBOX",
            Role::Other => "",
        }
    }
}

const SPECIAL: [Role; 5] = [Role::Sent, Role::Archive, Role::Drafts, Role::Junk, Role::Trash];

/// Well-known names (lower case) of folders without SPECIAL-USE.
fn known_names(role: Role) -> &'static [&'static str] {
    match role {
        Role::Sent => &[
            "sent", "sent items", "sent messages", "sent mail", "sent-mail", "skickat", "skickade objekt", "skickade meddelanden",
            "gesendet", "gesendete elemente", "gesendete objekte", "envoyés", "éléments envoyés", "enviados", "elementos enviados",
            "posta inviata", "inviata", "verzonden", "verzonden items", "lähetetyt", "sendt", "sendte elementer", "отправленные",
        ],
        Role::Drafts => &["drafts", "draft", "utkast", "entwürfe", "brouillons", "borradores", "bozze", "concepten", "luonnokset", "kladder", "черновики"],
        Role::Junk => &[
            "junk", "spam", "junk e-mail", "junk email", "junk mail", "bulk mail", "skräppost", "skräp", "courrier indésirable",
            "correo no deseado", "posta indesiderata", "ongewenste e-mail", "roskaposti", "uønsket e-post", "спам",
        ],
        Role::Trash => &[
            "trash", "deleted items", "deleted messages", "bin", "papperskorg", "papperskorgen", "borttaget", "borttagna objekt",
            "papierkorb", "gelöschte elemente", "gelöschte objekte", "corbeille", "éléments supprimés", "papelera",
            "elementos eliminados", "cestino", "posta eliminata", "prullenbak", "verwijderde items", "roskakori", "papirkurv",
            "slettede elementer", "корзина", "удаленные",
        ],
        Role::Archive => &["archive", "archives", "arkiv", "archiv", "archivio", "archivo", "archief", "arkisto", "архив"],
        Role::Inbox | Role::Other => &[],
    }
}

/// A folder's path: its name decoded and split at the delimiter.
fn path_of(name: &str, delimiter: Option<&str>) -> Vec<String> {
    let decoded = imap_utf7::decode(name);
    let parts: Vec<String> = match delimiter.filter(|d| !d.is_empty()) {
        Some(d) => decoded.split(d).map(str::to_string).collect(),
        None => vec![decoded],
    };
    parts.into_iter().map(|p| p.chars().filter(|c| !c.is_control()).collect::<String>()).filter(|p| !p.is_empty()).collect()
}

/// The path without the INBOX level of servers that keep everything under it.
fn below_inbox(path: &[String]) -> &[String] {
    match path {
        [first, rest @ ..] if !rest.is_empty() && first.eq_ignore_ascii_case("INBOX") => rest,
        _ => path,
    }
}

/// Whether a folder can be imported from: selectable, and not a virtual
/// folder that shows mail of the others.
fn importable(f: &RemoteFolder) -> bool {
    !["\\Noselect", "\\NonExistent", "\\All", "\\Flagged"].iter().any(|a| f.has(a))
}

/// The role of each importable folder of the source, in import order.
pub fn roles(folders: &[RemoteFolder]) -> Vec<(RemoteFolder, Role)> {
    let usable: Vec<&RemoteFolder> = folders.iter().filter(|f| importable(f)).collect();
    let mut role_of: HashMap<String, Role> = HashMap::new();
    for f in &usable {
        if f.name.eq_ignore_ascii_case("INBOX") {
            role_of.insert(f.name.clone(), Role::Inbox);
        }
    }
    for role in SPECIAL {
        let attr = role.special_use().unwrap_or_default();
        let marked: Vec<&&RemoteFolder> = usable.iter().filter(|f| f.has(attr) && !role_of.contains_key(&f.name)).collect();
        if !marked.is_empty() {
            for f in marked {
                role_of.insert(f.name.clone(), role);
            }
            continue;
        }
        // No folder says it: the first with a well-known name.
        let names = known_names(role);
        let found = usable.iter().find(|f| {
            if role_of.contains_key(&f.name) {
                return false;
            }
            let path = path_of(&f.name, f.delimiter.as_deref());
            let top = below_inbox(&path);
            top.len() == 1 && names.contains(&top[0].to_lowercase().as_str())
        });
        if let Some(f) = found {
            role_of.insert(f.name.clone(), role);
        }
    }
    let mut out: Vec<(RemoteFolder, Role)> = usable.into_iter().map(|f| (f.clone(), role_of.get(&f.name).copied().unwrap_or(Role::Other))).collect();
    out.sort_by(|(a, ra), (b, rb)| ra.rank().cmp(&rb.rank()).then_with(|| imap_utf7::decode(&a.name).to_lowercase().cmp(&imap_utf7::decode(&b.name).to_lowercase())));
    out
}

/// The folders here with a use, and the delimiter here.
#[derive(Debug, Clone, Default)]
pub struct Here {
    pub delimiter: String,
    pub inbox: String,
    /// Role → the folder here (raw name), for the roles that have one.
    pub special: HashMap<Role, String>,
    /// Every folder here (raw names, lower case).
    pub names: HashSet<String>,
}

impl Here {
    pub fn from_list(folders: &[ImapFolder]) -> Self {
        let delimiter = folders.iter().find_map(|f| f.delimiter.clone()).filter(|d| !d.is_empty()).unwrap_or_else(|| "/".into());
        let inbox = folders.iter().find(|f| f.name.eq_ignore_ascii_case("INBOX")).map(|f| f.name.clone()).unwrap_or_else(|| "INBOX".into());
        let mut special = HashMap::new();
        for role in SPECIAL {
            let attr = role.special_use().unwrap_or_default();
            let found = folders.iter().find(|f| f.attributes.iter().any(|a| a.eq_ignore_ascii_case(attr))).or_else(|| {
                folders.iter().find(|f| {
                    let p = path_of(&f.name, Some(&delimiter));
                    p.len() == 1 && known_names(role).contains(&p[0].to_lowercase().as_str())
                })
            });
            if let Some(f) = found {
                special.insert(role, f.name.clone());
            }
        }
        Here { delimiter, inbox, special, names: folders.iter().map(|f| f.name.to_lowercase()).collect() }
    }

    /// The folder here of a role (its default name when there is none yet).
    fn of(&self, role: Role) -> String {
        match role {
            Role::Inbox => self.inbox.clone(),
            r => self.special.get(&r).cloned().unwrap_or_else(|| r.default_name().to_string()),
        }
    }

    /// Whether `name` is here already.
    pub fn has(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }

    /// A path as a folder name here: the delimiter here inside a part becomes `_`.
    fn join(&self, parts: &[String]) -> String {
        parts.iter().map(|p| imap_utf7::encode(&p.replace(self.delimiter.as_str(), "_"))).collect::<Vec<_>>().join(&self.delimiter)
    }
}

/// One source folder as the import plans it (and the browser shows it).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PlanFolder {
    /// As the source lists it (modified UTF-7): the id the browser sends back.
    pub name: String,
    /// Decoded, its levels joined by `/`.
    pub display: String,
    pub role: Role,
    /// The folder here (raw name); `None` for Drafts (not imported).
    pub target: Option<String>,
    /// The folder here, decoded and joined by `/`.
    pub target_display: Option<String>,
    /// Messages in it (EXAMINE), when looked at.
    pub messages: Option<u32>,
    pub chosen: bool,
    /// The target is not here yet and will be made.
    pub new_here: bool,
}

/// Where one source folder goes here (`None`: Drafts, not imported).
/// `specials` are the source's special folders' paths and roles.
/// `taken_at_top`: the paths of the source's folders that are not under INBOX.
fn target(path: &[String], role: Role, specials: &[(Vec<String>, Role)], taken_at_top: &[Vec<String>], here: &Here, prefix: Option<&str>) -> Option<String> {
    match role {
        Role::Drafts => return None,
        Role::Other => {}
        r => return Some(here.of(r)),
    }
    // Under a special folder (not Drafts): under its folder here.
    for k in (1..path.len()).rev() {
        if let Some((_, r)) = specials.iter().find(|(p, r)| *r != Role::Drafts && p.as_slice() == &path[..k]) {
            let base = here.of(*r);
            let rest = here.join(&path[k..]);
            return Some(format!("{base}{}{rest}", here.delimiter));
        }
    }
    // The INBOX level is dropped, unless a folder of that name exists at the
    // top too (`Work` and `INBOX/Work`): then it stays, so the two do not merge.
    let own = if taken_at_top.iter().any(|t| t.as_slice() == below_inbox(path)) && below_inbox(path).len() < path.len() {
        path
    } else {
        below_inbox(path)
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(p) = prefix.map(str::trim).filter(|p| !p.is_empty()) {
        parts.extend(p.split(['/', here.delimiter.chars().next().unwrap_or('/')]).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string));
    }
    parts.extend(own.iter().cloned());
    if parts.is_empty() {
        return Some(here.inbox.clone());
    }
    Some(here.join(&parts))
}

/// Whether a folder's own name (below INBOX) is a well-known Trash or Junk name.
fn unwanted_name(path: &[String]) -> bool {
    let top = below_inbox(path);
    top.len() == 1 && [Role::Junk, Role::Trash].iter().any(|r| known_names(*r).contains(&top[0].to_lowercase().as_str()))
}

fn display(name: &str, delimiter: &str) -> String {
    imap_utf7::decode(name).split(delimiter).collect::<Vec<_>>().join("/")
}

/// The plan: every importable source folder, its role, where it goes here
/// and whether it is chosen (`choices` from the user; a folder not in them
/// follows its role's default).
pub fn plan(folders: &[RemoteFolder], here: &Here, prefix: Option<&str>, choices: &HashMap<String, bool>) -> Vec<PlanFolder> {
    let with_roles = roles(folders);
    let specials: Vec<(Vec<String>, Role)> = with_roles
        .iter()
        .filter(|(_, r)| !matches!(r, Role::Other | Role::Inbox))
        .map(|(f, r)| (path_of(&f.name, f.delimiter.as_deref()), *r))
        .collect();
    // Trash and Junk at the source: the folders with the role, and every
    // other one with such a name.
    let unwanted: Vec<Vec<String>> = with_roles
        .iter()
        .map(|(f, r)| (path_of(&f.name, f.delimiter.as_deref()), *r))
        .filter(|(path, r)| matches!(r, Role::Junk | Role::Trash) || (*r == Role::Other && unwanted_name(path)))
        .map(|(path, _)| path)
        .collect();
    let at_top: Vec<Vec<String>> = with_roles
        .iter()
        .map(|(f, _)| path_of(&f.name, f.delimiter.as_deref()))
        .filter(|p| p.first().is_some_and(|f| !f.eq_ignore_ascii_case("INBOX")))
        .collect();
    // ... and here (where such mail would land).
    let unwanted_here: Vec<String> = [Role::Junk, Role::Trash].iter().map(|r| here.of(*r).to_lowercase()).collect();
    with_roles
        .into_iter()
        .map(|(f, role)| {
            let path = path_of(&f.name, f.delimiter.as_deref());
            let target = target(&path, role, &specials, &at_top, here, prefix);
            let default = match role {
                Role::Other => {
                    let under_unwanted = (1..=path.len()).any(|k| unwanted.iter().any(|u| u.as_slice() == &path[..k]));
                    let lands_unwanted = target.as_deref().is_some_and(|t| {
                        let t = t.to_lowercase();
                        unwanted_here.iter().any(|u| t == *u || t.starts_with(&format!("{u}{}", here.delimiter.to_lowercase())))
                    });
                    !under_unwanted && !lands_unwanted
                }
                r => r.chosen_by_default(),
            };
            let chosen = role != Role::Drafts && choices.get(&f.name).copied().unwrap_or(default);
            PlanFolder {
                display: display(&f.name, f.delimiter.as_deref().unwrap_or("/")),
                target_display: target.as_deref().map(|t| display(t, &here.delimiter)),
                new_here: target.as_deref().is_some_and(|t| !here.has(t)),
                name: f.name,
                role,
                target,
                messages: None,
                chosen,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rf(name: &str, attrs: &[&str], delim: &str) -> RemoteFolder {
        RemoteFolder { name: name.into(), attributes: attrs.iter().map(|a| a.to_string()).collect(), delimiter: Some(delim.into()) }
    }

    fn here(list: &[(&str, &[&str])]) -> Here {
        Here::from_list(&list.iter().map(|(n, a)| ImapFolder { name: n.to_string(), delimiter: Some("/".into()), attributes: a.iter().map(|x| x.to_string()).collect() }).collect::<Vec<_>>())
    }

    fn by_name<'a>(p: &'a [PlanFolder], name: &str) -> &'a PlanFolder {
        p.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("{name} not planned"))
    }

    /// Dovecot-like source with SPECIAL-USE, nested and non-ASCII folders.
    #[test]
    fn special_use_nested_and_non_ascii() {
        let src = vec![
            rf("INBOX", &[], "/"),
            rf("Sent", &["\\Sent"], "/"),
            rf("Drafts", &["\\Drafts"], "/"),
            rf("Junk", &["\\Junk"], "/"),
            rf("Trash", &["\\Trash"], "/"),
            rf("Work", &["\\HasChildren"], "/"),
            rf("Work/Clients", &[], "/"),
            rf("R&AOQ-kningar", &[], "/"),
            rf("Virtual/All", &["\\All"], "/"),
            rf("Shared", &["\\Noselect"], "/"),
        ];
        let h = here(&[("INBOX", &[]), ("Skickat", &["\\Sent"]), ("Trash", &["\\Trash"])]);
        let p = plan(&src, &h, None, &HashMap::new());
        let names: Vec<&str> = p.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["INBOX", "Sent", "R&AOQ-kningar", "Work", "Work/Clients", "Junk", "Trash", "Drafts"], "order, virtual and \\Noselect left out");
        assert_eq!(by_name(&p, "INBOX").target.as_deref(), Some("INBOX"));
        assert_eq!(by_name(&p, "Sent").target.as_deref(), Some("Skickat"), "the Sent folder here, whatever its name");
        assert!(!by_name(&p, "Sent").new_here);
        assert_eq!(by_name(&p, "Work/Clients").target.as_deref(), Some("Work/Clients"));
        assert!(by_name(&p, "Work/Clients").new_here);
        let r = by_name(&p, "R&AOQ-kningar");
        assert_eq!((r.display.as_str(), r.target.as_deref(), r.target_display.as_deref()), ("Räkningar", Some("R&AOQ-kningar"), Some("Räkningar")));
        // Junk and Trash are offered but not chosen; Drafts are never imported.
        assert!(!by_name(&p, "Junk").chosen && !by_name(&p, "Trash").chosen);
        assert_eq!(by_name(&p, "Junk").target.as_deref(), Some("Junk"));
        assert!(by_name(&p, "Junk").new_here);
        assert_eq!(by_name(&p, "Trash").target.as_deref(), Some("Trash"));
        let d = by_name(&p, "Drafts");
        assert!(!d.chosen && d.target.is_none());
        // The user's choices win.
        let p = plan(&src, &h, None, &HashMap::from([("Trash".to_string(), true), ("Work".to_string(), false), ("Drafts".to_string(), true)]));
        assert!(by_name(&p, "Trash").chosen && !by_name(&p, "Work").chosen && !by_name(&p, "Drafts").chosen);
    }

    /// Outlook / Microsoft 365: SPECIAL-USE without `\All`, English names.
    #[test]
    fn outlook_style_names() {
        let src = vec![
            rf("INBOX", &[], "/"),
            rf("Sent Items", &["\\Sent"], "/"),
            rf("Deleted Items", &["\\Trash"], "/"),
            rf("Junk Email", &["\\Junk"], "/"),
            rf("Drafts", &["\\Drafts"], "/"),
            rf("Archive", &["\\Archive"], "/"),
            rf("Conversation History", &[], "/"),
            rf("Sent Items/2019", &[], "/"),
        ];
        let h = here(&[("INBOX", &[]), ("Sent", &["\\Sent"]), ("Archive", &["\\Archive"])]);
        let p = plan(&src, &h, None, &HashMap::new());
        assert_eq!(by_name(&p, "Sent Items").target.as_deref(), Some("Sent"));
        assert_eq!(by_name(&p, "Archive").target.as_deref(), Some("Archive"));
        assert_eq!(by_name(&p, "Deleted Items").role, Role::Trash);
        assert_eq!(by_name(&p, "Sent Items/2019").target.as_deref(), Some("Sent/2019"), "under the Sent folder here");
        assert_eq!(by_name(&p, "Conversation History").target.as_deref(), Some("Conversation History"));
    }

    /// Courier / cPanel: every folder under INBOX with `.`, no SPECIAL-USE.
    #[test]
    fn inbox_namespace_and_names_without_special_use() {
        let src = vec![
            rf("INBOX", &[], "."),
            rf("INBOX.Sent", &[], "."),
            rf("INBOX.Drafts", &[], "."),
            rf("INBOX.spam", &[], "."),
            rf("INBOX.Trash", &[], "."),
            rf("INBOX.Projects", &[], "."),
            rf("INBOX.Projects.2020", &[], "."),
            rf("INBOX.a/b", &[], "."),
        ];
        let h = here(&[("INBOX", &[])]);
        let p = plan(&src, &h, Some("Old mail"), &HashMap::new());
        assert_eq!(by_name(&p, "INBOX.Sent").role, Role::Sent);
        assert_eq!(by_name(&p, "INBOX.Sent").target.as_deref(), Some("Sent"), "made here, not under the prefix");
        assert_eq!(by_name(&p, "INBOX.spam").role, Role::Junk);
        assert_eq!(by_name(&p, "INBOX.Drafts").role, Role::Drafts);
        assert_eq!(by_name(&p, "INBOX.Projects.2020").target.as_deref(), Some("Old mail/Projects/2020"));
        assert_eq!(by_name(&p, "INBOX.Projects.2020").display, "INBOX/Projects/2020");
        assert_eq!(by_name(&p, "INBOX.a/b").target.as_deref(), Some("Old mail/a_b"), "the delimiter here inside a name");
    }

    /// Every Trash- and Junk-like folder, and what lies under one, is left
    /// unticked: a second one by name, folders under them, and anything
    /// that would land in the Trash or Junk here.
    #[test]
    fn every_trash_and_junk_like_folder_is_unticked() {
        // cPanel/Courier leftovers of several clients, no SPECIAL-USE.
        let src = vec![
            rf("INBOX", &[], "."),
            rf("INBOX.Trash", &[], "."),
            rf("INBOX.Deleted Messages", &[], "."),
            rf("INBOX.spam", &[], "."),
            rf("INBOX.Junk", &[], "."),
            rf("INBOX.Work", &[], "."),
        ];
        let p = plan(&src, &here(&[("INBOX", &[])]), None, &HashMap::new());
        for n in ["INBOX.Trash", "INBOX.Deleted Messages", "INBOX.spam", "INBOX.Junk"] {
            assert!(!by_name(&p, n).chosen, "{n}");
        }
        assert!(by_name(&p, "INBOX.Work").chosen);
        // Outlook: Deleted Items marked, an old Trash, and a deleted folder under it.
        let src = vec![
            rf("INBOX", &[], "/"),
            rf("Deleted Items", &["\\Trash"], "/"),
            rf("Deleted Items/Old project", &[], "/"),
            rf("Trash", &[], "/"),
            rf("Junk Email", &["\\Junk"], "/"),
            rf("Junk Email/Sub", &[], "/"),
            rf("Projects", &[], "/"),
        ];
        let p = plan(&src, &here(&[("INBOX", &[]), ("Trash", &["\\Trash"])]), None, &HashMap::new());
        for n in ["Deleted Items", "Deleted Items/Old project", "Trash", "Junk Email", "Junk Email/Sub"] {
            assert!(!by_name(&p, n).chosen, "{n}");
        }
        assert_eq!(by_name(&p, "Trash").target.as_deref(), Some("Trash"), "it would land in the Trash here");
        assert!(by_name(&p, "Projects").chosen);
        // Ticked by the user: imported as chosen.
        let p = plan(&src, &here(&[("INBOX", &[])]), None, &HashMap::from([("Deleted Items/Old project".to_string(), true)]));
        assert!(by_name(&p, "Deleted Items/Old project").chosen);
        // A name that is the Trash here (not a well-known one) is not ticked either.
        let src = vec![rf("INBOX", &[], "/"), rf("Rubbish", &[], "/"), rf("Rubbish/Old", &[], "/"), rf("Rubbishy", &[], "/")];
        let p = plan(&src, &here(&[("INBOX", &[]), ("Rubbish", &["\\Trash"])]), None, &HashMap::new());
        assert!(!by_name(&p, "Rubbish").chosen && !by_name(&p, "Rubbish/Old").chosen);
        assert!(by_name(&p, "Rubbishy").chosen);
    }

    /// `Work` and `INBOX/Work` on one server stay two folders here.
    #[test]
    fn a_folder_at_the_top_and_one_under_inbox_with_the_same_name_do_not_merge() {
        let src = vec![rf("INBOX", &[], "/"), rf("Work", &[], "/"), rf("INBOX/Work", &[], "/"), rf("INBOX/Other", &[], "/")];
        let p = plan(&src, &here(&[("INBOX", &[])]), None, &HashMap::new());
        assert_eq!(by_name(&p, "Work").target.as_deref(), Some("Work"));
        assert_eq!(by_name(&p, "INBOX/Work").target.as_deref(), Some("INBOX/Work"));
        assert_eq!(by_name(&p, "INBOX/Other").target.as_deref(), Some("Other"), "the INBOX level still goes when nothing clashes");
    }

    /// A SPECIAL-USE folder wins over a well-known name; names only count
    /// when no folder has the attribute.
    #[test]
    fn attributes_win_over_names() {
        let src = vec![rf("INBOX", &[], "/"), rf("Sent", &[], "/"), rf("Gesendet", &["\\Sent"], "/")];
        let p = plan(&src, &here(&[("INBOX", &[])]), None, &HashMap::new());
        assert_eq!(by_name(&p, "Gesendet").role, Role::Sent);
        assert_eq!(by_name(&p, "Sent").role, Role::Other);
        // A nested "Trash" is an ordinary folder.
        let src = vec![rf("INBOX", &[], "/"), rf("Work/Trash", &[], "/")];
        assert_eq!(by_name(&plan(&src, &here(&[("INBOX", &[])]), None, &HashMap::new()), "Work/Trash").role, Role::Other);
    }
}
