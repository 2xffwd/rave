//! The XML of WebDAV requests (`propfind`, `propertyupdate`, `lockinfo`),
//! read with `roxmltree` (no DTDs, so no entities to expand; bodies are
//! capped before parsing), and of the answers, written as text with every
//! value escaped.

use crate::dav::escape;

pub const NS: &str = "DAV:";

/// A property name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name {
    pub ns: String,
    pub local: String,
}

impl Name {
    pub fn dav(local: &str) -> Self {
        Name { ns: NS.into(), local: local.into() }
    }

    pub fn is_dav(&self) -> bool {
        self.ns == NS
    }

    /// An empty element of this name (in a 404 propstat, a propname answer).
    pub fn empty(&self) -> String {
        if self.is_dav() {
            format!("<D:{}/>", self.local)
        } else if self.ns.is_empty() {
            format!("<{} xmlns=\"\"/>", self.local)
        } else {
            format!("<x:{} xmlns:x=\"{}\"/>", self.local, escape(&self.ns))
        }
    }
}

/// What a PROPFIND asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Propfind {
    /// Every live property (and those `include` names).
    All(Vec<Name>),
    /// Property names only.
    Names,
    Props(Vec<Name>),
}

fn name_of(n: roxmltree::Node) -> Name {
    Name { ns: n.tag_name().namespace().unwrap_or_default().to_string(), local: n.tag_name().name().to_string() }
}

fn is(n: &roxmltree::Node, local: &str) -> bool {
    n.is_element() && n.tag_name().name() == local && n.tag_name().namespace() == Some(NS)
}

fn parse(body: &[u8]) -> Result<roxmltree::Document<'_>, ()> {
    let text = std::str::from_utf8(body).map_err(|_| ())?;
    let doc = roxmltree::Document::parse(text).map_err(|_| ())?;
    // A prefix bound to no namespace (`xmlns:a=""`) is not namespace-well-formed XML.
    if doc.descendants().any(|n| n.namespaces().any(|ns| ns.name().is_some() && ns.uri().is_empty())) {
        return Err(());
    }
    Ok(doc)
}

fn blank(body: &[u8]) -> bool {
    body.iter().all(u8::is_ascii_whitespace)
}

/// Most property names one PROPFIND may ask for (`prop` and `include`
/// together). Clients ask for a dozen or two; each name that is not found is
/// written again for every entry of the answer, so an unbounded list would
/// let one request build an answer of gigabytes.
pub const MAX_PROPS: usize = 100;

/// Why a PROPFIND body is refused (400).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadPropfind {
    /// Not a `propfind`.
    Invalid,
    /// More than [`MAX_PROPS`] property names.
    TooMany,
}

/// A PROPFIND body (empty: all properties).
pub fn propfind(body: &[u8]) -> Result<Propfind, BadPropfind> {
    if blank(body) {
        return Ok(Propfind::All(Vec::new()));
    }
    let doc = parse(body).map_err(|_| BadPropfind::Invalid)?;
    let root = doc.root_element();
    if !is(&root, "propfind") {
        return Err(BadPropfind::Invalid);
    }
    let mut include = Vec::new();
    let mut found = None;
    let mut count = 0;
    let mut names = |c: roxmltree::Node| -> Result<Vec<Name>, BadPropfind> {
        let list: Vec<Name> = c.children().filter(|p| p.is_element()).map(name_of).collect();
        count += list.len();
        if count > MAX_PROPS {
            return Err(BadPropfind::TooMany);
        }
        Ok(list)
    };
    for c in root.children().filter(|c| c.is_element()) {
        if is(&c, "allprop") {
            found = Some(Propfind::All(Vec::new()));
        } else if is(&c, "propname") {
            found = Some(Propfind::Names);
        } else if is(&c, "prop") {
            found = Some(Propfind::Props(names(c)?));
        } else if is(&c, "include") {
            include.extend(names(c)?);
        }
    }
    match found {
        Some(Propfind::All(_)) => Ok(Propfind::All(include)),
        Some(other) => Ok(other),
        None => Err(BadPropfind::Invalid),
    }
}

/// The property names a PROPPATCH sets or removes, in order. `Err`: not a
/// `propertyupdate` (400).
pub fn proppatch(body: &[u8]) -> Result<Vec<Name>, ()> {
    let doc = parse(body)?;
    let root = doc.root_element();
    if !is(&root, "propertyupdate") {
        return Err(());
    }
    let mut names = Vec::new();
    for op in root.children().filter(|c| is(c, "set") || is(c, "remove")) {
        for prop in op.children().filter(|c| is(c, "prop")) {
            names.extend(prop.children().filter(|p| p.is_element()).map(name_of));
        }
    }
    Ok(names)
}

/// A LOCK request's `lockinfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockInfo {
    pub exclusive: bool,
    /// The `owner` element's content, written again with its own namespaces.
    pub owner: Option<String>,
}

/// Largest `owner` kept, in bytes of XML.
const MAX_OWNER: usize = 4096;

/// A LOCK body. `Err`: not a write lock's `lockinfo` (400).
pub fn lockinfo(body: &[u8]) -> Result<LockInfo, ()> {
    let doc = parse(body)?;
    let root = doc.root_element();
    if !is(&root, "lockinfo") {
        return Err(());
    }
    let scope = root.children().find(|c| is(c, "lockscope")).ok_or(())?;
    let exclusive = scope.children().any(|c| is(&c, "exclusive"));
    if !exclusive && !scope.children().any(|c| is(&c, "shared")) {
        return Err(());
    }
    let kind = root.children().find(|c| is(c, "locktype")).ok_or(())?;
    if !kind.children().any(|c| is(&c, "write")) {
        return Err(());
    }
    let owner = root.children().find(|c| is(c, "owner")).map(|o| {
        let mut out = String::new();
        for c in o.children() {
            write_node(&mut out, c, 0);
        }
        out
    });
    Ok(LockInfo { exclusive, owner: owner.filter(|o| o.len() <= MAX_OWNER) })
}

/// A node as XML, each element with its namespace declared on it.
fn write_node(out: &mut String, n: roxmltree::Node, depth: usize) {
    if depth > 16 || out.len() > MAX_OWNER {
        return;
    }
    if n.is_text() {
        out.push_str(&escape(n.text().unwrap_or_default()));
        return;
    }
    if !n.is_element() {
        return;
    }
    let name = n.tag_name();
    let ns = name.namespace().unwrap_or_default();
    out.push_str(&format!("<{} xmlns=\"{}\">", name.name(), escape(ns)));
    for c in n.children() {
        write_node(out, c, depth + 1);
    }
    out.push_str(&format!("</{}>", name.name()));
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

pub const HEAD: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n";

/// One `response` of a multistatus: its href and the properties found
/// (already written XML) and not found.
pub struct Response {
    pub href: String,
    pub found: Vec<String>,
    pub missing: Vec<Name>,
    /// Properties that could not be changed (PROPPATCH), by status line.
    pub other: Vec<(&'static str, Vec<Name>)>,
}

/// The start of a multistatus answer.
pub const MULTISTATUS_OPEN: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">";
/// Its end.
pub const MULTISTATUS_CLOSE: &str = "</D:multistatus>";

pub fn multistatus(responses: &[Response]) -> String {
    let mut out = String::from(MULTISTATUS_OPEN);
    for r in responses {
        write_response(&mut out, r);
    }
    out.push_str(MULTISTATUS_CLOSE);
    out
}

/// One `response` element, added to `out` (a multistatus written in parts).
pub fn write_response(out: &mut String, r: &Response) {
    out.push_str("<D:response><D:href>");
    out.push_str(&escape(&r.href));
    out.push_str("</D:href>");
    if !r.found.is_empty() {
        out.push_str("<D:propstat><D:prop>");
        for p in &r.found {
            out.push_str(p);
        }
        out.push_str("</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>");
    }
    let mut stat = |names: &[Name], status: &str| {
        if names.is_empty() {
            return;
        }
        out.push_str("<D:propstat><D:prop>");
        for n in names {
            out.push_str(&n.empty());
        }
        out.push_str(&format!("</D:prop><D:status>{status}</D:status></D:propstat>"));
    };
    stat(&r.missing, "HTTP/1.1 404 Not Found");
    for (status, names) in &r.other {
        stat(names, status);
    }
    out.push_str("</D:response>");
}

/// An `error` body with one precondition (`lock-token-submitted`, ...).
pub fn error(condition: &str, hrefs: &[String]) -> String {
    let inner = if hrefs.is_empty() {
        String::new()
    } else {
        hrefs.iter().map(|h| format!("<D:href>{}</D:href>", escape(h))).collect()
    };
    if inner.is_empty() {
        format!("{HEAD}<D:error xmlns:D=\"DAV:\"><D:{condition}/></D:error>")
    } else {
        format!("{HEAD}<D:error xmlns:D=\"DAV:\"><D:{condition}>{inner}</D:{condition}></D:error>")
    }
}

/// `activelock` of a lock.
pub fn activelock(lock: &super::locks::Lock) -> String {
    format!(
        "<D:activelock><D:locktype><D:write/></D:locktype><D:lockscope><D:{}/></D:lockscope><D:depth>{}</D:depth>{}<D:timeout>Second-{}</D:timeout><D:locktoken><D:href>{}</D:href></D:locktoken><D:lockroot><D:href>{}</D:href></D:lockroot></D:activelock>",
        if lock.exclusive { "exclusive" } else { "shared" },
        if lock.infinite { "infinity" } else { "0" },
        lock.owner.as_ref().map(|o| format!("<D:owner>{o}</D:owner>")).unwrap_or_default(),
        lock.seconds_left(),
        escape(&lock.token),
        escape(&lock.root),
    )
}

pub fn lockdiscovery(locks: &[super::locks::Lock]) -> String {
    if locks.is_empty() {
        return "<D:lockdiscovery/>".into();
    }
    format!("<D:lockdiscovery>{}</D:lockdiscovery>", locks.iter().map(activelock).collect::<String>())
}

pub const SUPPORTEDLOCK: &str = "<D:supportedlock><D:lockentry><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry><D:lockentry><D:lockscope><D:shared/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry></D:supportedlock>";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn propfind_bodies() {
        assert_eq!(propfind(b"").unwrap(), Propfind::All(vec![]));
        assert_eq!(propfind(br#"<?xml version="1.0"?><propfind xmlns="DAV:"><allprop/></propfind>"#).unwrap(), Propfind::All(vec![]));
        assert_eq!(propfind(br#"<D:propfind xmlns:D="DAV:"><D:propname/></D:propfind>"#).unwrap(), Propfind::Names);
        let p = propfind(br#"<a:propfind xmlns:a="DAV:" xmlns:z="urn:x"><a:prop><a:getetag/><z:color/></a:prop></a:propfind>"#).unwrap();
        assert_eq!(p, Propfind::Props(vec![Name::dav("getetag"), Name { ns: "urn:x".into(), local: "color".into() }]));
        assert!(propfind(b"<propfind/>").is_err(), "no DAV: namespace");
        assert!(propfind(b"<D:propfind xmlns:D=\"DAV:\"></D:propfind>").is_err());
        assert!(propfind(b"<!DOCTYPE x [<!ENTITY a \"b\">]><x>&a;</x>").is_err(), "no DTDs");
        assert!(propfind(b"not xml").is_err());
        assert!(propfind(br#"<D:propfind xmlns:D="DAV:"><D:prop><bar:foo xmlns:bar=""/></D:prop></D:propfind>"#).is_err());
    }

    #[test]
    fn propfind_property_names_are_capped() {
        let body = |prop: usize, include: usize| {
            format!(
                r#"<D:propfind xmlns:D="DAV:">{}{}</D:propfind>"#,
                if prop > 0 { format!("<D:prop>{}</D:prop>", "<a/>".repeat(prop)) } else { "<D:allprop/>".into() },
                if include > 0 { format!("<D:include>{}</D:include>", "<b/>".repeat(include)) } else { String::new() },
            )
        };
        assert!(matches!(propfind(body(MAX_PROPS, 0).as_bytes()), Ok(Propfind::Props(p)) if p.len() == MAX_PROPS));
        assert_eq!(propfind(body(MAX_PROPS + 1, 0).as_bytes()), Err(BadPropfind::TooMany));
        assert!(matches!(propfind(body(0, MAX_PROPS).as_bytes()), Ok(Propfind::All(p)) if p.len() == MAX_PROPS));
        assert_eq!(propfind(body(0, MAX_PROPS + 1).as_bytes()), Err(BadPropfind::TooMany));
        // A 256 KB body of empty elements holds tens of thousands of names.
        assert_eq!(propfind(body(60_000, 0).as_bytes()), Err(BadPropfind::TooMany));
        assert_eq!(propfind(b"not xml"), Err(BadPropfind::Invalid));
    }

    #[test]
    fn lock_and_proppatch_bodies() {
        let l = lockinfo(br#"<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner><D:href>alice &amp; co</D:href></D:owner></D:lockinfo>"#).unwrap();
        assert!(l.exclusive);
        assert_eq!(l.owner.as_deref(), Some(r#"<href xmlns="DAV:">alice &amp; co</href>"#));
        assert!(!lockinfo(br#"<lockinfo xmlns="DAV:"><lockscope><shared/></lockscope><locktype><write/></locktype></lockinfo>"#).unwrap().exclusive);
        assert!(lockinfo(br#"<lockinfo xmlns="DAV:"><lockscope><shared/></lockscope><locktype><read/></locktype></lockinfo>"#).is_err());
        let names = proppatch(br#"<D:propertyupdate xmlns:D="DAV:" xmlns:Z="urn:schemas-microsoft-com:"><D:set><D:prop><Z:Win32LastModifiedTime>x</Z:Win32LastModifiedTime></D:prop></D:set><D:remove><D:prop><D:getetag/></D:prop></D:remove></D:propertyupdate>"#).unwrap();
        assert_eq!(names, vec![Name { ns: "urn:schemas-microsoft-com:".into(), local: "Win32LastModifiedTime".into() }, Name::dav("getetag")]);
    }

    #[test]
    fn answers_escape_values() {
        let r = Response { href: "/dav/files/a&b".into(), found: vec!["<D:getetag>\"1\"</D:getetag>".into()], missing: vec![Name { ns: "urn:x".into(), local: "c".into() }], other: vec![] };
        let x = multistatus(&[r]);
        assert!(x.contains("<D:href>/dav/files/a&amp;b</D:href>"));
        assert!(x.contains(r#"<x:c xmlns:x="urn:x"/></D:prop><D:status>HTTP/1.1 404 Not Found"#));
        roxmltree::Document::parse(&x).unwrap();
        roxmltree::Document::parse(&error("lock-token-submitted", &["/dav/files/a".into()])).unwrap();
    }
}
