use crate::db::filters::{FilterRule, FilterCondition, FilterAction};

/// Returns true if the rule can be fully represented as a Sieve script: it
/// has conditions and each of its conditions and actions has a Sieve form.
/// Rules with `body`, `subject_or_body` or regex conditions, `tag` actions or no conditions
/// must stay in the IDLE path (a rule that left one out would be broader in
/// Sieve, or missing from it while IDLE skipped it).
pub fn is_sieve_capable(rule: &FilterRule) -> bool {
    !rule.conditions.is_empty()
        && rule.conditions.iter().all(|c| condition_to_sieve(c).is_some())
        && rule.actions.iter().all(|a| action_to_sieve(a, "Trash").is_some())
}

/// Generate a Sieve script from all enabled, Sieve-capable rules. Delete
/// files into `trash`, the account's trash folder (its IMAP name, as the
/// folder list has it), as Rave's own filters do.
pub fn generate_sieve_script(rules: &[FilterRule], trash: &str) -> String {
    let capable: Vec<&FilterRule> = rules
        .iter()
        .filter(|r| r.enabled && is_sieve_capable(r))
        .collect();

    if capable.is_empty() {
        return "# rav-filters\n".to_string();
    }

    let needs_fileinto = capable.iter().any(|r| {
        r.actions.iter().any(|a| a.action_type == "move" || a.action_type == "delete")
    });
    let needs_imap4flags = capable.iter().any(|r| {
        r.actions.iter().any(|a| a.action_type == "mark_read" || a.action_type == "mark_starred")
    });

    let mut out = String::new();

    let mut exts: Vec<&str> = Vec::new();
    if needs_fileinto { exts.push("fileinto"); }
    if needs_imap4flags { exts.push("imap4flags"); }

    if !exts.is_empty() {
        out.push_str("require [");
        let quoted: Vec<String> = exts.iter().map(|e| format!("\"{}\"", e)).collect();
        out.push_str(&quoted.join(", "));
        out.push_str("];\n\n");
    }

    for rule in &capable {
        let conditions: Vec<String> = rule.conditions
            .iter()
            .filter_map(condition_to_sieve)
            .collect();

        if conditions.is_empty() {
            continue;
        }

        let test = if conditions.len() == 1 {
            format!("allof({})", conditions[0])
        } else if rule.match_mode == "any" {
            format!("anyof({})", conditions.join(", "))
        } else {
            format!("allof({})", conditions.join(", "))
        };

        out.push_str(&format!("if {} {{\n", test));

        for action in &rule.actions {
            if let Some(line) = action_to_sieve(action, trash) {
                out.push_str(&format!("    {}\n", line));
            }
        }

        if rule.stop_processing {
            out.push_str("    stop;\n");
        }

        out.push_str("}\n\n");
    }

    out
}

fn field_to_header(field: &str) -> Option<&'static str> {
    match field {
        "from" => Some("From"),
        "to" => Some("To"),
        "cc" => Some("Cc"),
        "subject" => Some("Subject"),
        _ => None,
    }
}

/// Escape a value for use inside a Sieve quoted string.
fn escape_sieve(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Escape a value for use in a Sieve :matches glob (additionally escapes * and ?).
fn escape_sieve_glob(s: &str) -> String {
    escape_sieve(s).replace('*', "\\*").replace('?', "\\?")
}

fn condition_to_sieve(cond: &FilterCondition) -> Option<String> {
    match cond.field.as_str() {
        "has_attachment" => {
            return Some("header :contains \"Content-Type\" \"multipart/\"".to_string());
        }
        "is_reply" => {
            return Some("exists \"In-Reply-To\"".to_string());
        }
        "size" => {
            let n: u64 = cond.value.parse().ok()?;
            return match cond.op.as_str() {
                "greater_than" => Some(format!("size :over {}", n)),
                "less_than" => Some(format!("size :under {}", n)),
                _ => None,
            };
        }
        _ => {}
    }

    let header = field_to_header(&cond.field)?;
    let v = &cond.value;
    let address = matches!(cond.field.as_str(), "from" | "to" | "cc");

    // Contains looks at the whole header (name and address); is, starts and
    // ends with compare the address, as Rave's own filters do.
    let test = match cond.op.as_str() {
        "equals" if address => format!("address :is \"{}\" \"{}\"", header, escape_sieve(v)),
        "not_equals" if address => format!("not address :is \"{}\" \"{}\"", header, escape_sieve(v)),
        "starts_with" if address => format!("address :matches \"{}\" \"{}*\"", header, escape_sieve_glob(v)),
        "ends_with" if address => format!("address :matches \"{}\" \"*{}\"", header, escape_sieve_glob(v)),
        "domain_contains" if address => format!("address :domain :contains \"{}\" \"{}\"", header, escape_sieve(v)),
        "domain_equals" if address => format!("address :domain :is \"{}\" \"{}\"", header, escape_sieve(v)),
        "contains" => format!("header :contains \"{}\" \"{}\"", header, escape_sieve(v)),
        "not_contains" => format!("not header :contains \"{}\" \"{}\"", header, escape_sieve(v)),
        "equals" => format!("header :is \"{}\" \"{}\"", header, escape_sieve(v)),
        "not_equals" => format!("not header :is \"{}\" \"{}\"", header, escape_sieve(v)),
        "starts_with" => format!("header :matches \"{}\" \"{}*\"", header, escape_sieve_glob(v)),
        "ends_with" => format!("header :matches \"{}\" \"*{}\"", header, escape_sieve_glob(v)),
        _ => return None,
    };

    Some(test)
}

/// Folder names are UTF-8 in Sieve (`fileinto "Räkningar"`), not the
/// modified UTF-7 of IMAP that the folder list gives.
fn action_to_sieve(action: &FilterAction, trash: &str) -> Option<String> {
    match action.action_type.as_str() {
        "mark_read" => Some("addflag \"\\\\Seen\";".to_string()),
        "mark_starred" => Some("addflag \"\\\\Flagged\";".to_string()),
        "move" => {
            let folder = action.action_value.as_deref()?;
            Some(format!("fileinto \"{}\";", escape_sieve(&crate::imap_utf7::decode(folder))))
        }
        "delete" => Some(format!("fileinto \"{}\";", escape_sieve(&crate::imap_utf7::decode(trash)))),
        "forward" => {
            let addr = action.action_value.as_deref()?;
            Some(format!("redirect \"{}\";", escape_sieve(addr)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(conditions: Vec<(&str, &str, &str)>, actions: Vec<(&str, Option<&str>)>) -> FilterRule {
        FilterRule {
            id: "r1".into(),
            name: "Rule".into(),
            enabled: true,
            priority: 0,
            conditions: conditions
                .into_iter()
                .map(|(field, op, value)| FilterCondition { field: field.into(), op: op.into(), value: value.into() })
                .collect(),
            match_mode: "all".into(),
            actions: actions
                .into_iter()
                .map(|(t, v)| FilterAction { action_type: t.into(), action_value: v.map(str::to_string) })
                .collect(),
            stop_processing: false,
            created_at: String::new(),
            updated_at: String::new(),
            raw: None,
            agent: false,
            version: None,
        }
    }

    #[test]
    fn a_sender_domain_is_an_address_test() {
        let r = rule(vec![("from", "domain_equals", "example.com")], vec![("move", Some("News"))]);
        assert!(is_sieve_capable(&r));
        let script = generate_sieve_script(&[r], "Trash");
        assert!(script.contains("if allof(address :domain :is \"From\" \"example.com\")"), "{script}");
        assert!(script.contains("fileinto \"News\";"), "{script}");
        let r = rule(vec![("to", "domain_contains", "example")], vec![("mark_read", None)]);
        assert!(generate_sieve_script(&[r], "Trash").contains("address :domain :contains \"To\" \"example\""));
    }

    #[test]
    fn from_contains_is_the_whole_header_and_is_the_address() {
        let r = rule(vec![("from", "contains", "Alice Smith"), ("from", "equals", "alice@example.com")], vec![("mark_read", None)]);
        let script = generate_sieve_script(&[r], "Trash");
        assert!(script.contains("header :contains \"From\" \"Alice Smith\""), "{script}");
        assert!(script.contains("address :is \"From\" \"alice@example.com\""), "{script}");
        let r = rule(vec![("to", "ends_with", "@example.com")], vec![("mark_read", None)]);
        assert!(generate_sieve_script(&[r], "Trash").contains("address :matches \"To\" \"*@example.com\""));
    }

    /// Sieve names folders in UTF-8: the folder list's modified UTF-7 name
    /// would make the server file into a new folder named "R&AOQ-kningar".
    #[test]
    fn folders_are_utf8_and_delete_goes_to_the_real_trash() {
        let r = rule(vec![("from", "contains", "bills@example.com")], vec![("move", Some("R&AOQ-kningar"))]);
        let script = generate_sieve_script(&[r], "Trash");
        assert!(script.contains("fileinto \"Räkningar\";"), "{script}");
        let r = rule(vec![("from", "contains", "spam@example.com")], vec![("delete", None)]);
        let script = generate_sieve_script(&[r], "Papperskorgen");
        assert!(script.contains("fileinto \"Papperskorgen\";"), "{script}");
        let r = rule(vec![("from", "contains", "spam@example.com")], vec![("delete", None)]);
        assert!(generate_sieve_script(&[r], "Deleted Items/&AMQ-ldre").contains("fileinto \"Deleted Items/Äldre\";"));
    }

    #[test]
    fn rules_sieve_cannot_hold_stay_in_rave() {
        // Each would be dropped from the script (or made broader) while the
        // IDLE path skipped it as "in Sieve".
        let body = rule(vec![("body", "contains", "invoice")], vec![("move", Some("Bills"))]);
        let regex = rule(vec![("subject", "matches_regex", "^\\[x\\]")], vec![("mark_read", None)]);
        let tag = rule(vec![("from", "contains", "alice")], vec![("tag", Some("t1"))]);
        let text = rule(vec![("subject_or_body", "contains", "invoice")], vec![("move", Some("Bills"))]);
        let none = rule(vec![], vec![("mark_read", None)]);
        let mixed = rule(vec![("from", "contains", "alice"), ("subject", "matches_regex", "x+")], vec![("delete", None)]);
        for r in [&body, &regex, &tag, &none, &mixed, &text] {
            assert!(!is_sieve_capable(r), "{:?}", r.conditions);
        }
        assert_eq!(generate_sieve_script(&[body, regex, tag, none, mixed, text], "Trash"), "# rav-filters\n");
        assert!(is_sieve_capable(&rule(vec![("subject", "contains", "x"), ("size", "greater_than", "100")], vec![("forward", Some("bob@example.com"))])));
    }
}
