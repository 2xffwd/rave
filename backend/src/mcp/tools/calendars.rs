//! Calendars for agents: which ones there are (`list_calendars`), where a
//! new event goes (`create_event`'s `calendar_id`), and who tells an event's
//! guests about a change.
//!
//! Rave itself mails no invitations (as in the web app): Google and Outlook
//! send their own, a CalDAV server that schedules (`calendar-auto-schedule`)
//! sends them, and Rave's own calendar and other CalDAV servers send none.
//! Mail to the guests is a send, so it happens only for a token with
//! `mail.send` and counts against its send limit. Without that scope, Google
//! is asked not to mail anyone (`sendUpdates=none`) and the event is saved
//! with its guests untold; Outlook and scheduling CalDAV servers cannot be
//! told to keep quiet, so there the change is refused.

use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use super::{ToolCtx, ToolError, ToolOutput, untrusted, user_db};
use crate::auth::app_tokens::SCOPE_MAIL_SEND;

/// Where an event lives, as far as its guests go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Home {
    Rave,
    Google,
    CalDav(i64),
    Microsoft,
    /// A subscription: read-only, refused by the calendar routes.
    Subscription,
}

/// The calendar of an existing event (by its id).
pub(super) async fn home_of(ctx: &ToolCtx, id: &str) -> Result<Home, ToolError> {
    if id.starts_with("google:") {
        return Ok(Home::Google);
    }
    let Some((cal, _)) = crate::calendar::store::parse_cal_id(id) else { return Ok(Home::Rave) };
    let kind = user_db(ctx, move |c| crate::calendar::store::calendar_kind(c, cal)).await?;
    Ok(match kind.as_deref() {
        Some("graph") => Home::Microsoft,
        Some("caldav") => Home::CalDav(cal),
        _ => Home::Subscription,
    })
}

/// Where `create_event` puts a new event: the calendar and the fields of
/// the web's create body that choose it.
pub(super) struct Target {
    pub home: Home,
    pub body: Value,
}

const NOT_A_CALENDAR: &str = "Not a calendar the user can add events to: give a calendar_id from list_calendars (one with writable true), \
or leave it out for Rave's own calendar.";

/// The calendar `calendar_id` names (as `list_calendars` gives it), when the
/// user can write to it and it is shown in Rave; Rave's own when not given.
pub(super) async fn target(ctx: &ToolCtx, calendar_id: Option<&str>) -> Result<Target, ToolError> {
    let id = calendar_id.map(str::trim).unwrap_or("rave");
    if id.is_empty() || id == "rave" {
        return Ok(Target { home: Home::Rave, body: json!({}) });
    }
    if let Some(rest) = id.strip_prefix("google:") {
        let (account, cal) = rest.split_once(':').ok_or(NOT_A_CALENDAR)?;
        let account: i64 = account.parse().map_err(|_| ToolError::from(NOT_A_CALENDAR))?;
        let cal = cal.to_string();
        let role = user_db(ctx, {
            let cal = cal.clone();
            move |c| {
                c.query_row(
                    "SELECT access_role FROM google_calendars WHERE account_id = ?1 AND calendar_id = ?2 AND selected = 1",
                    rusqlite::params![account, cal],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| e.to_string())
            }
        })
        .await?;
        return match role.as_deref() {
            Some("owner" | "writer") => Ok(Target { home: Home::Google, body: json!({ "google": { "account_id": account, "calendar_id": cal } }) }),
            _ => Err(NOT_A_CALENDAR.into()),
        };
    }
    let (kind, field, num) = if let Some(n) = id.strip_prefix("caldav:") {
        ("caldav", "caldav", n)
    } else if let Some(n) = id.strip_prefix("microsoft:") {
        ("graph", "graph", n)
    } else {
        return Err(NOT_A_CALENDAR.into());
    };
    let cal: i64 = num.parse().map_err(|_| ToolError::from(NOT_A_CALENDAR))?;
    let ok = user_db(ctx, move |c| {
        c.query_row(
            "SELECT 1 FROM cal_calendars c JOIN cal_sources s ON s.id = c.source_id
             WHERE c.id = ?1 AND s.kind = ?2 AND c.visible = 1 AND c.can_write = 1",
            rusqlite::params![cal, kind],
            |_| Ok(()),
        )
        .optional()
        .map_err(|e| e.to_string())
    })
    .await?
    .is_some();
    if !ok {
        return Err(NOT_A_CALENDAR.into());
    }
    let home = if kind == "graph" { Home::Microsoft } else { Home::CalDav(cal) };
    Ok(Target { home, body: json!({ field: cal }) })
}

/// `list_calendars`: the calendars shown in Rave, with whether events can
/// be added to them and who tells guests.
pub(super) async fn list_calendars(ctx: &ToolCtx) -> Result<ToolOutput, ToolError> {
    let (google, others) = user_db(ctx, |c| {
        let mut st = c
            .prepare(
                "SELECT c.account_id, c.calendar_id, c.summary, c.access_role, a.email FROM google_calendars c
                 JOIN google_accounts a ON a.id = c.account_id
                 WHERE c.selected = 1 ORDER BY a.email, c.is_primary DESC, c.summary",
            )
            .map_err(|e| e.to_string())?;
        let google = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut st = c
            .prepare(
                "SELECT c.id, c.name, s.kind, s.name, c.can_write FROM cal_calendars c JOIN cal_sources s ON s.id = c.source_id
                 WHERE c.visible = 1 ORDER BY s.kind, s.name, c.name",
            )
            .map_err(|e| e.to_string())?;
        let others = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)? != 0)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok((google, others))
    })
    .await?;
    let mut rows = vec![json!({
        "id": "rave", "name": "Rave", "kind": "rave", "account": null, "writable": true, "guests_told_by": "nobody",
    })];
    for (account, cal, name, role, email) in google {
        rows.push(json!({
            "id": format!("google:{account}:{cal}"), "name": name, "kind": "google", "account": email,
            "writable": matches!(role.as_str(), "owner" | "writer"), "guests_told_by": "Google",
        }));
    }
    for (id, name, kind, account, can_write) in others {
        let (prefix, kind, told) = match kind.as_str() {
            "caldav" => ("caldav", "caldav", "the calendar server, if it sends invitations; else nobody"),
            "graph" => ("microsoft", "microsoft", "Outlook"),
            _ => ("subscription", "subscription", "nobody"),
        };
        rows.push(json!({
            "id": format!("{prefix}:{id}"), "name": name, "kind": kind, "account": account,
            "writable": can_write && kind != "subscription", "guests_told_by": told,
        }));
    }
    let count = rows.len();
    let send = crate::auth::app_tokens::has_scope(&ctx.token.scope, SCOPE_MAIL_SEND);
    let summary = format!(
        "{count} calendars. Guests are told about an event only with the scope mail.send (this token {} it).",
        if send { "has" } else { "does not have" }
    );
    Ok(ToolOutput { text: untrusted(&summary, &json!({ "calendars": rows })), count: Some(count as i64), detail: None })
}

/// What happens to an event's guests when an agent changes it.
pub(super) struct Guests {
    /// Ask Google not to mail them.
    pub quiet: bool,
    /// Whether someone (Google, Outlook, the server) mails them; `None`:
    /// the CalDAV server may (Rave could not ask it).
    pub told: Option<bool>,
    /// Said to the agent with the result.
    pub note: &'static str,
}

impl Guests {
    pub fn json(&self) -> Value {
        json!({ "guests_told": self.told, "note": self.note })
    }
}

const NEEDS_SEND: &str = "and that is sending mail to other people: it needs the scope mail.send as well (this token does not have it). \
Leave the guests out, or the user can do this in Rave, or give the token mail.send.";

/// Who tells the guests of a change in `home` (`involved`: the event has or
/// gets guests other than the user), and the send it costs. `None`: no
/// guests, nothing to tell. Refused when the calendar would mail the guests
/// and the token may not send mail.
pub(super) async fn plan(ctx: &ToolCtx, home: Home, involved: bool) -> Result<Option<Guests>, ToolError> {
    if !involved {
        return Ok(None);
    }
    let send = crate::auth::app_tokens::has_scope(&ctx.token.scope, SCOPE_MAIL_SEND);
    let plan = match home {
        // Read-only: the calendar routes refuse the change.
        Home::Subscription => return Ok(None),
        Home::Rave => Guests {
            quiet: false,
            told: Some(false),
            note: "The guests were not told: Rave's own calendar sends no invitations, updates or cancellations. The user can tell \
them, or use a calendar from list_calendars whose guests_told_by is not nobody.",
        },
        Home::Google if send => Guests { quiet: false, told: Some(true), note: "Google mails the guests (invitation, update or cancellation)." },
        Home::Google => Guests {
            quiet: true,
            told: Some(false),
            note: "The guests were not told: this token may not send mail (mail.send), so Google was asked not to mail them. The \
user can send the update from the calendar.",
        },
        Home::Microsoft if send => Guests { quiet: false, told: Some(true), note: "Outlook mails the guests (invitation, update or cancellation)." },
        Home::Microsoft => {
            return Err(format!("Outlook mails invitations, updates and cancellations to the guests itself, {NEEDS_SEND}").into());
        }
        Home::CalDav(cal) => {
            let schedules = match crate::calendar::caldav_accounts::global() {
                Some(svc) => svc.schedules(&ctx.session.user_hash, cal).await.ok(),
                None => None,
            };
            match (schedules, send) {
                (Some(false), _) => Guests {
                    quiet: false,
                    told: Some(false),
                    note: "The guests were not told: this calendar's server does not send invitations, and Rave does not mail \
them. The user can tell them.",
                },
                (Some(true), true) => Guests { quiet: false, told: Some(true), note: "The calendar server mails the guests (invitation, update or cancellation)." },
                (None, true) => Guests {
                    quiet: false,
                    told: None,
                    note: "The calendar server may mail the guests (Rave could not ask it whether it sends invitations); Rave does not.",
                },
                (_, false) => {
                    return Err(format!(
                        "This calendar's server mails invitations, updates and cancellations to the guests itself (or Rave could not \
ask it whether it does), {NEEDS_SEND}"
                    )
                    .into());
                }
            }
        }
    };
    // Mail to the guests is a send of this token's.
    if plan.told != Some(false) {
        ctx.services.mcp.take_send(&ctx.token.id).map_err(ToolError::from)?;
    }
    Ok(Some(plan))
}

/// Most guests an agent puts on an event.
pub(super) const MAX_GUESTS: usize = 50;

/// Guest addresses as given: trimmed, each a plain address, no repeats.
pub(super) fn guest_list(given: &[String]) -> Result<Vec<String>, ToolError> {
    if given.len() > MAX_GUESTS {
        return Err(format!("At most {MAX_GUESTS} attendees").into());
    }
    let mut out: Vec<String> = Vec::new();
    for a in given {
        let a = a.trim().trim_start_matches("mailto:");
        let plain = a.len() <= 254
            && a.split_once('@').is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.'))
            && a.chars().all(|c| !c.is_whitespace() && !c.is_control() && !"<>,;:\"()[]\\".contains(c));
        if !plain {
            return Err(format!("Not an email address: {a}").into());
        }
        if !out.iter().any(|o| o.eq_ignore_ascii_case(a)) {
            out.push(a.to_string());
        }
    }
    Ok(out)
}

/// Whether an event's stored `attendees` (a JSON list of addresses, or of
/// objects with `email`) names anyone but the user. Unreadable counts as
/// guests: their mail goes the careful way.
pub(super) fn others_in(json: &str, mine: &[String]) -> bool {
    let j = json.trim();
    if j.is_empty() {
        return false;
    }
    let Ok(list) = serde_json::from_str::<Option<Vec<Value>>>(j) else { return true };
    list.unwrap_or_default().iter().any(|v| {
        let address = v.as_str().or_else(|| v["email"].as_str()).unwrap_or("");
        let address = address.trim().trim_start_matches("mailto:").to_lowercase();
        address.is_empty() || !mine.contains(&address)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guests_are_plain_addresses() {
        let ok = guest_list(&[" bob@example.com".into(), "mailto:carol@example.org".into(), "BOB@example.com".into()]).unwrap();
        assert_eq!(ok, ["bob@example.com", "carol@example.org"]);
        for bad in ["bob", "@example.com", "bob@localhost", "Bob <bob@example.com>", "a@b.com, c@d.com", "x@example.com\r\nBcc: y@example.com"] {
            assert!(guest_list(&[bad.into()]).is_err(), "{bad}");
        }
        assert!(guest_list(&vec!["a@example.com".to_string(); MAX_GUESTS + 1]).is_err());
    }

    #[test]
    fn only_other_people_are_guests() {
        let mine = vec!["alice@example.com".to_string()];
        assert!(!others_in("", &mine));
        assert!(!others_in("[]", &mine));
        assert!(!others_in("null", &mine));
        assert!(!others_in(r#"["Alice@example.com"]"#, &mine));
        assert!(!others_in(r#"[{"email":"alice@example.com","self":true}]"#, &mine));
        assert!(others_in(r#"["alice@example.com","bob@example.com"]"#, &mine));
        assert!(others_in(r#"[{"email":"bob@example.com"}]"#, &mine));
        assert!(others_in("not json", &mine), "unreadable counts as guests");
        assert!(others_in("[42]", &mine));
    }
}
