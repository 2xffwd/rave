//! Google calendars: connect Google accounts (OAuth 2.0), list their calendars
//! and keep the events of the selected ones in the user's database.
//!
//! - Each installation uses its own OAuth client (`GOOGLE_CLIENT_ID`,
//!   `GOOGLE_CLIENT_SECRET`, `GOOGLE_REDIRECT_URI`). Several Google accounts
//!   can be connected per user (e.g. a private and a work account).
//! - Refresh tokens are stored AES-256-GCM encrypted with a server key in
//!   `data_dir/google_token.key`; access tokens are renewed when they expire.
//! - Events are synced incrementally with Google's sync tokens, recurring
//!   events expanded to instances (`singleEvents`), from a year back. Rav
//!   asks Google for changes (no push channel), so it needs no public address.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db;
use api_error::Refusal;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const API: &str = "https://www.googleapis.com/calendar/v3";
/// The calendar scope alone, added to a mail sign-in that also turns the
/// calendar on (one Google sign-in for both, see `adopt`).
pub const CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar";
/// Google Tasks (`crate::tasks::google`), asked for incrementally when the
/// user turns Tasks on for an account (`include_granted_scopes`: the new
/// grant holds the calendar too, so existing tokens keep working).
pub const TASKS_SCOPE: &str = "https://www.googleapis.com/auth/tasks";
/// Google Contacts (`crate::contacts::google`), asked for incrementally as
/// Tasks is, when the user turns Contacts on for an account.
pub const CONTACTS_SCOPE: &str = "https://www.googleapis.com/auth/contacts";
/// Google Drive, read only (`crate::files_import::drive`), asked for
/// incrementally when the user imports the account's Drive into Files.
pub const DRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";
/// Scopes asked for on top of the calendar's (an added grant).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Extra {
    pub tasks: bool,
    pub contacts: bool,
    pub drive: bool,
}

impl Extra {
    /// Whether a connect asking for these also asks for the calendar: always,
    /// except a connect for Google Drive alone (Files → Import), which must
    /// not turn the calendar on for an account that did not have it.
    pub fn asks_calendar(self) -> bool {
        !(self.drive && !self.tasks && !self.contacts)
    }
}

/// What a Google grant holds (or what a connect asked for): the parts of
/// Google that Rave uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    pub calendar: bool,
    pub tasks: bool,
    pub contacts: bool,
    pub drive: bool,
}

impl Features {
    /// The features of a space-separated scope list.
    pub fn of_scopes(scopes: &str) -> Self {
        let has = |x: &str| scopes.split_whitespace().any(|s| s == x);
        Features { calendar: has(CALENDAR_SCOPE), tasks: has(TASKS_SCOPE), contacts: has(CONTACTS_SCOPE), drive: has(DRIVE_SCOPE) }
    }

    /// What a connect asks for.
    pub fn asked(extra: Extra) -> Self {
        Features { calendar: extra.asks_calendar(), tasks: extra.tasks, contacts: extra.contacts, drive: extra.drive }
    }

    fn and(self, o: Self) -> Self {
        Features { calendar: self.calendar && o.calendar, tasks: self.tasks && o.tasks, contacts: self.contacts && o.contacts, drive: self.drive && o.drive }
    }

    fn minus(self, o: Self) -> Self {
        Features { calendar: self.calendar && !o.calendar, tasks: self.tasks && !o.tasks, contacts: self.contacts && !o.contacts, drive: self.drive && !o.drive }
    }

    pub fn is_empty(self) -> bool {
        self == Features::default()
    }

    /// As the callback's query names them: `calendar,tasks,contacts,drive`.
    pub fn names(self) -> String {
        [(self.calendar, "calendar"), (self.tasks, "tasks"), (self.contacts, "contacts"), (self.drive, "drive")]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, n)| *n)
            .collect::<Vec<_>>()
            .join(",")
    }

    /// What a connect turned on: what was asked for and granted that the
    /// account did not hold before (`before`: `None` for a new account), or,
    /// when it held it all already (a reconnect), what was asked and granted.
    pub fn connected(asked: Self, granted: Self, before: Option<Self>) -> Self {
        let got = asked.and(granted);
        let new = before.map_or(got, |b| got.minus(b));
        if new.is_empty() { got } else { new }
    }
}

/// Whether a grant holds the calendar (`None`: not known, an account
/// connected before scopes were kept, always for the calendar).
pub fn has_calendar_scope(scopes: Option<&str>) -> bool {
    scopes.is_none_or(|s| s.split_whitespace().any(|x| x == CALENDAR_SCOPE))
}

/// Where the browser goes after Google's consent: one of these, never a URL
/// from the request (no open redirect). Kept in the signed `state`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReturnTo {
    /// Settings → Accounts (the default).
    #[default]
    Settings,
    /// Files → Import, its dialog opened again.
    FilesImport,
}

impl ReturnTo {
    /// An allow-listed name; `None` for anything else.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "settings" => Some(ReturnTo::Settings),
            "files-import" => Some(ReturnTo::FilesImport),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ReturnTo::Settings => "settings",
            ReturnTo::FilesImport => "files-import",
        }
    }
}

/// How a connect was started: in the Android app (`app`, see
/// `crate::routes::oauth_bounce`) and where to return to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flow {
    pub app: bool,
    pub to: ReturnTo,
}

/// A genuine, recent OAuth `state` opened: who it was issued for and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthState {
    pub user_hash: String,
    pub nonce: String,
    pub app: bool,
    pub to: ReturnTo,
    /// What the connect asked Google for.
    pub asked: Features,
}

/// An account connected: its address, what the connect turned on and what
/// the grant holds now (the user can untick scopes on Google's page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connected {
    pub email: String,
    pub features: Features,
    pub granted: Features,
}

/// An OAuth `state` is valid this long (the user logs in at Google meanwhile).
pub const STATE_TTL_SECS: i64 = 15 * 60;
/// Calendars are refreshed at most this often per user (on demand).
const SYNC_INTERVAL_SECS: i64 = 60;
/// How far back the first sync of a calendar reaches.
const HISTORY_DAYS: i64 = 365;

pub struct GoogleCalendar {
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    cipher: Aes256Gcm,
    http: reqwest::Client,
    /// Base of the Calendar API (a local server in tests).
    api: String,
    /// Last sync start per user (unix seconds).
    last_sync: Mutex<HashMap<String, i64>>,
    /// (user, account) whose Google Contacts sync is running
    /// (`contacts::google`: one at a time per account).
    contact_syncs: Mutex<HashSet<(String, i64)>>,
}

static GLOBAL: OnceLock<Arc<GoogleCalendar>> = OnceLock::new();

/// Set up Google calendars when the OAuth client is configured (all three
/// variables, and a redirect URI Google takes: `fetch::oauth::sign_in_setup`).
pub fn init(config: &crate::config::AppConfig) -> Result<(), String> {
    if !crate::fetch::oauth::google_offered(config) {
        return Ok(());
    }
    let (Some(id), Some(secret), Some(redirect)) = (
        config.google_client_id.clone().filter(|s| !s.is_empty()),
        config.google_client_secret.clone().filter(|s| !s.is_empty()),
        config.google_redirect_uri.clone().filter(|s| !s.is_empty()),
    ) else {
        return Ok(());
    };
    let key = crate::link_proxy::load_or_create_key_file(&config.data_dir, "google_token.key")?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Google HTTP client: {e}"))?;
    let _ = GLOBAL.set(Arc::new(GoogleCalendar {
        client_id: id,
        client_secret: secret,
        redirect_uri: redirect,
        cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key)),
        http,
        api: API.to_string(),
        last_sync: Mutex::new(HashMap::new()),
        contact_syncs: Mutex::new(HashSet::new()),
    }));
    Ok(())
}

pub fn global() -> Option<&'static Arc<GoogleCalendar>> {
    GLOBAL.get()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------------------------------------------------------------------------
// Encryption of tokens and OAuth state
// ---------------------------------------------------------------------------

impl GoogleCalendar {
    fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        let mut out = nonce.to_vec();
        out.extend(self.cipher.encrypt(Nonce::from_slice(&nonce), plain).expect("AES-GCM encrypt"));
        out
    }

    fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < 12 {
            return None;
        }
        let (nonce, ct) = sealed.split_at(12);
        self.cipher.decrypt(Nonce::from_slice(nonce), ct).ok()
    }

    /// Google's login page for connecting an account to this user. `nonce` is
    /// also set as a cookie in the browser that asked, and the callback checks
    /// both, so a connect link sent to someone else cannot attach their Google
    /// account to the sender's Rav account. `challenge` is the PKCE (S256)
    /// challenge of the verifier kept in the same cookie (see
    /// [`cookie_value`]): an intercepted code cannot be exchanged without it.
    ///
    /// `flow.app`: started in the Android app, so a callback without the
    /// cookie is bounced to the app (see `crate::routes::oauth_bounce`);
    /// `flow.to`: where the browser returns to afterwards. Both, and what is
    /// asked for, travel in the sealed `state`.
    #[cfg(test)]
    pub fn auth_url(&self, user_hash: &str, nonce: &str, challenge: &str, login_hint: Option<&str>, app: bool) -> String {
        self.auth_url_with(user_hash, nonce, challenge, login_hint, Flow { app, to: ReturnTo::Settings }, Extra::default())
    }

    /// [`Self::auth_url`], also asking for Google Tasks when `tasks`,
    /// Google Contacts when `contacts` and Google Drive (read only) when
    /// `drive`. Drive alone does not ask for the calendar ([`Extra::asks_calendar`]).
    pub fn auth_url_with(&self, user_hash: &str, nonce: &str, challenge: &str, login_hint: Option<&str>, flow: Flow, extra: Extra) -> String {
        let asked = Features::asked(extra);
        let mut scope = "openid email".to_string();
        let mut flags = Vec::new();
        if flow.app {
            flags.push("app".to_string());
        }
        if flow.to != ReturnTo::Settings {
            flags.push(format!("to:{}", flow.to.as_str()));
        }
        for (on, s, name) in [
            (asked.calendar, CALENDAR_SCOPE, "calendar"),
            (asked.tasks, TASKS_SCOPE, "tasks"),
            (asked.contacts, CONTACTS_SCOPE, "contacts"),
            (asked.drive, DRIVE_SCOPE, "drive"),
        ] {
            if on {
                scope = format!("{scope} {s}");
                flags.push(format!("ask:{name}"));
            }
        }
        let state = B64.encode(self.seal(format!("{user_hash}|{}|{nonce}|{}", now() + STATE_TTL_SECS, flags.join(",")).as_bytes()));
        let mut q = vec![
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", scope.as_str()),
            ("access_type", "offline"),
            // Always ask, so Google hands out a refresh token again on reconnect.
            ("prompt", "consent select_account"),
            ("include_granted_scopes", "true"),
            ("state", state.as_str()),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
        ];
        // Turning the calendar on for a connected account: that Google account.
        if let Some(hint) = login_hint.filter(|h| h.contains('@')) {
            q.push(("login_hint", hint));
        }
        let query: Vec<String> = q.iter().map(|(k, v)| format!("{k}={}", urlencoding(v))).collect();
        format!("{AUTH_URL}?{}", query.join("&"))
    }

    /// The opened state and the PKCE verifier, if the state is genuine,
    /// recent and was issued to this browser (the cookie,
    /// `<nonce>.<verifier>`, carries its nonce).
    pub fn verify_state(&self, state: &str, cookie: Option<&str>) -> Option<(OAuthState, String)> {
        let st = self.open_state(state)?;
        let (cookie_nonce, verifier) = cookie?.split_once('.')?;
        let same_browser = !cookie_nonce.is_empty() && cookie_nonce == st.nonce && !verifier.is_empty();
        same_browser.then(|| (st, verifier.to_string()))
    }

    /// A genuine, recent state (whichever browser brings it). Its flags
    /// (`app`, `to:<target>`, `ask:<feature>`) come after the nonce; a state
    /// without `ask:` flags (issued before they were kept) asked for the
    /// calendar. A target not on the list is refused (the state is sealed,
    /// so only a newer server's state could carry one).
    pub fn open_state(&self, state: &str) -> Option<OAuthState> {
        let plain = String::from_utf8(self.open(&B64.decode(state).ok()?)?).ok()?;
        let mut parts = plain.splitn(4, '|');
        let (user_hash, exp, nonce) = (parts.next()?, parts.next()?, parts.next()?);
        let (mut app, mut to, mut asked, mut any_ask) = (false, ReturnTo::Settings, Features::default(), false);
        for flag in parts.next().unwrap_or("").split(',').filter(|f| !f.is_empty()) {
            match flag.split_once(':') {
                None if flag == "app" => app = true,
                Some(("to", t)) => to = ReturnTo::parse(t)?,
                Some(("ask", f)) => {
                    any_ask = true;
                    match f {
                        "calendar" => asked.calendar = true,
                        "tasks" => asked.tasks = true,
                        "contacts" => asked.contacts = true,
                        "drive" => asked.drive = true,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if !any_ask {
            asked.calendar = true;
        }
        (exp.parse::<i64>().ok()? >= now()).then(|| OAuthState { user_hash: user_hash.to_string(), nonce: nonce.to_string(), app, to, asked })
    }

    /// Where Google sends the browser back to.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// The HTTP client (also for Google Tasks).
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// A service against a local server (tests of other modules).
    #[cfg(test)]
    pub(crate) fn for_tests(api: &str) -> GoogleCalendar {
        GoogleCalendar {
            client_id: "id".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://rave.example/cb".into(),
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&[7u8; 32])),
            http: reqwest::Client::new(),
            api: api.to_string(),
            last_sync: Mutex::new(HashMap::new()),
            contact_syncs: Mutex::new(HashSet::new()),
        }
    }
}

fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Google API types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    id_token: Option<String>,
    /// The scopes the grant holds (space-separated).
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CalendarListEntry {
    id: String,
    summary: Option<String>,
    summary_override: Option<String>,
    background_color: Option<String>,
    access_role: Option<String>,
    primary: Option<bool>,
    selected: Option<bool>,
    deleted: Option<bool>,
    default_reminders: Option<Vec<Reminder>>,
}

#[derive(Deserialize)]
struct Reminder {
    method: Option<String>,
    minutes: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reminders {
    use_default: Option<bool>,
    overrides: Option<Vec<Reminder>>,
}

/// Minutes before start of the reminders shown on screen ("popup"; e-mail
/// reminders are Google's to send).
fn popup_minutes(list: &[Reminder]) -> Vec<i64> {
    list.iter()
        .filter(|r| r.method.as_deref().is_none_or(|m| m == "popup"))
        .filter_map(|r| r.minutes)
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CalendarList {
    items: Option<Vec<CalendarListEntry>>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventTime {
    date: Option<String>,
    date_time: Option<String>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Person {
    email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_status: Option<String>,
    #[serde(default, rename = "self", skip_serializing_if = "Option::is_none")]
    is_self: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    organizer: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    optional: Option<bool>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct EntryPoint {
    entry_point_type: Option<String>,
    uri: Option<String>,
    label: Option<String>,
    pin: Option<String>,
    access_code: Option<String>,
    passcode: Option<String>,
    meeting_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConferenceSolution {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConferenceData {
    entry_points: Option<Vec<EntryPoint>>,
    conference_solution: Option<ConferenceSolution>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct EventAttachment {
    file_url: Option<String>,
    title: Option<String>,
    mime_type: Option<String>,
    icon_link: Option<String>,
}

/// What the event detail shows about a meeting's conference.
#[derive(Serialize, Deserialize, Clone)]
pub struct Conference {
    pub name: Option<String>,
    pub entry_points: Vec<ConferenceEntry>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct ConferenceEntry {
    /// video, phone, sip or more
    pub kind: String,
    pub uri: String,
    pub label: Option<String>,
    /// PIN or access code to give when calling in.
    pub pin: Option<String>,
}

impl ConferenceData {
    fn simplify(&self) -> Conference {
        Conference {
            name: self.conference_solution.as_ref().and_then(|s| s.name.clone()),
            entry_points: self
                .entry_points
                .iter()
                .flatten()
                .filter_map(|e| {
                    Some(ConferenceEntry {
                        kind: e.entry_point_type.clone().unwrap_or_else(|| "more".into()),
                        uri: super::safe_link(e.uri.as_deref()?, true)?,
                        label: e.label.clone().or(e.meeting_code.clone()),
                        pin: e.pin.clone().or(e.access_code.clone()).or(e.passcode.clone()),
                    })
                })
                .collect(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    id: String,
    status: Option<String>,
    #[serde(rename = "iCalUID")]
    ical_uid: Option<String>,
    summary: Option<String>,
    description: Option<String>,
    location: Option<String>,
    start: Option<EventTime>,
    end: Option<EventTime>,
    html_link: Option<String>,
    hangout_link: Option<String>,
    organizer: Option<Person>,
    attendees: Option<Vec<Person>>,
    conference_data: Option<ConferenceData>,
    attachments: Option<Vec<EventAttachment>>,
    reminders: Option<Reminders>,
    /// The series of an instance.
    recurring_event_id: Option<String>,
    original_start_time: Option<EventTime>,
    guests_can_modify: Option<bool>,
}

impl Event {
    /// Someone else organizes it and guests may not change it.
    fn guest_copy(&self) -> bool {
        self.organizer.as_ref().is_some_and(|o| o.is_self != Some(true)) && self.guests_can_modify != Some(true)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventList {
    items: Option<Vec<Event>>,
    next_page_token: Option<String>,
    next_sync_token: Option<String>,
}

/// An event time as stored: UTC RFC 3339 for timed events, the date for all-day ones.
fn stored_time(t: &EventTime) -> Option<(String, bool)> {
    if let Some(dt) = &t.date_time {
        let parsed = chrono::DateTime::parse_from_rfc3339(dt).ok()?;
        return Some((parsed.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string(), false));
    }
    t.date.clone().map(|d| (d, true))
}

/// The email in a Google ID token (a JWT straight from Google's token endpoint over TLS).
fn id_token_email(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let json: serde_json::Value = serde_json::from_slice(&B64.decode(payload.trim_end_matches('=')).ok()?).ok()?;
    json.get("email")?.as_str().map(str::to_string)
}

// ---------------------------------------------------------------------------
// Accounts, tokens and sync
// ---------------------------------------------------------------------------

/// What stays in Rave of an account that is disconnected: its Google task
/// lists, its Google contacts (both by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keep {
    pub tasks: bool,
    pub contacts: bool,
}

impl Default for Keep {
    fn default() -> Self {
        Keep { tasks: true, contacts: true }
    }
}

/// The tokens of a Google sign-in made for mail (see `GoogleCalendar::adopt`).
pub struct SignInTokens {
    pub refresh: String,
    pub access: String,
    pub expires_in: i64,
}

/// A connected account as the settings page shows it.
#[derive(Serialize)]
pub struct AccountView {
    pub id: i64,
    pub email: String,
    /// The connected account (Settings → Accounts) this calendar connection belongs to.
    pub fetch_account_id: Option<i64>,
    pub calendars: Vec<CalendarView>,
    /// The grant holds Google Tasks.
    pub tasks_scope: bool,
    /// Its task lists (`crate::tasks::google`).
    pub tasks: crate::tasks::google::GoogleTasksView,
    /// The grant holds Google Contacts.
    pub contacts_scope: bool,
    /// Its contacts (`crate::contacts::google`).
    pub contacts: crate::contacts::google::GoogleContactsView,
    /// The grant holds Google Drive (read only), for importing it into Files.
    pub drive_scope: bool,
    /// The grant holds the calendar (false: connected for Drive alone, its
    /// calendar off).
    pub calendar_scope: bool,
}

#[derive(Serialize)]
pub struct CalendarView {
    pub calendar_id: String,
    pub summary: String,
    pub color: Option<String>,
    pub access_role: String,
    pub primary: bool,
    pub selected: bool,
}

pub fn list_accounts(conn: &Connection) -> Result<Vec<AccountView>, String> {
    let mut accounts: Vec<AccountView> = conn
        .prepare("SELECT id, email, fetch_account_id, scopes FROM google_accounts ORDER BY id")
        .and_then(|mut st| {
            st.query_map([], |r| {
                Ok(AccountView {
                    id: r.get(0)?,
                    email: r.get(1)?,
                    fetch_account_id: r.get(2)?,
                    calendars: Vec::new(),
                    tasks_scope: crate::tasks::google::has_tasks_scope(r.get::<_, Option<String>>(3)?.as_deref()),
                    tasks: Default::default(),
                    contacts_scope: crate::contacts::google::has_contacts_scope(r.get::<_, Option<String>>(3)?.as_deref()),
                    contacts: Default::default(),
                    drive_scope: crate::files_import::drive::has_drive_scope(r.get::<_, Option<String>>(3)?.as_deref()),
                    calendar_scope: has_calendar_scope(r.get::<_, Option<String>>(3)?.as_deref()),
                })
            })?
            .collect()
        })
        .map_err(|e| e.to_string())?;
    for a in &mut accounts {
        a.tasks = crate::tasks::google::view(conn, a.id)?;
        a.contacts = crate::contacts::google::view(conn, a.id)?;
        a.calendars = conn
            .prepare(
                "SELECT calendar_id, summary, color, access_role, is_primary, selected FROM google_calendars
                 WHERE account_id = ?1 ORDER BY is_primary DESC, summary",
            )
            .and_then(|mut st| {
                st.query_map([a.id], |r| {
                    Ok(CalendarView {
                        calendar_id: r.get(0)?,
                        summary: r.get(1)?,
                        color: r.get(2)?,
                        access_role: r.get(3)?,
                        primary: r.get::<_, i64>(4)? != 0,
                        selected: r.get::<_, i64>(5)? != 0,
                    })
                })?
                .collect()
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(accounts)
}

pub fn set_selected(conn: &Connection, account_id: i64, calendar_id: &str, selected: bool) -> Result<(), String> {
    crate::db::write_atomic(conn, |conn| set_selected_in(conn, account_id, calendar_id, selected))
}

fn set_selected_in(conn: &Connection, account_id: i64, calendar_id: &str, selected: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE google_calendars SET selected = ?3, sync_token = CASE WHEN ?3 = 0 THEN NULL ELSE sync_token END
         WHERE account_id = ?1 AND calendar_id = ?2",
        params![account_id, calendar_id, selected as i64],
    )
    .map_err(|e| e.to_string())?;
    if !selected {
        conn.execute("DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2", params![account_id, calendar_id])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

impl GoogleCalendar {
    /// Finish connecting: trade the login code (with the PKCE verifier) for
    /// tokens and store the account. `asked`: what the connect asked for, to
    /// say what it turned on. Only the grant's scopes are stored: the
    /// account's calendar selection, Tasks and Contacts switches are kept as
    /// they were (a new account starts with Tasks and Contacts off, and its
    /// calendar synced only when the grant holds it, see [`has_calendar_scope`]).
    pub async fn connect(&self, pool: &db::pool::DbPoolManager, user_hash: &str, code: &str, verifier: &str, asked: Features) -> Result<Connected, String> {
        let tokens: TokenResponse = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("code", code),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
                ("redirect_uri", &self.redirect_uri),
                ("grant_type", "authorization_code"),
                ("code_verifier", verifier),
            ])
            .send()
            .await
            .map_err(|e| format!("Google token request: {e}"))?
            .error_for_status()
            .map_err(|e| format!("Google refused the login: {e}"))?
            .json()
            .await
            .map_err(|e| format!("Google token response: {e}"))?;
        let email = tokens.id_token.as_deref().and_then(id_token_email).ok_or("Google sent no account address")?;
        let refresh = tokens
            .refresh_token
            .clone()
            .ok_or("Google sent no refresh token; remove Rav's access in the Google account and connect again")?;
        let sealed = self.seal(refresh.as_bytes());
        let expires = now() + tokens.expires_in - 60;
        let email2 = email.clone();
        let (before, after) = db::pool::with_user_db(pool, user_hash, move |conn| {
            crate::db::write_atomic(conn, |conn| {
                // What the account held before (`None`: a new account; NULL
                // scopes: connected before they were kept, for the calendar).
                let before: Option<Option<String>> = conn
                    .query_row("SELECT scopes FROM google_accounts WHERE email = ?1", [&email2], |r| r.get(0))
                    .optional()
                    .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO google_accounts (email, refresh_token_enc, access_token, access_expires, scopes) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(email) DO UPDATE SET refresh_token_enc = ?2, access_token = ?3, access_expires = ?4,
                         scopes = COALESCE(?5, scopes)",
                    params![email2, sealed, tokens.access_token, expires, tokens.scope],
                )
                .map_err(|e| e.to_string())?;
                let after: Option<String> =
                    conn.query_row("SELECT scopes FROM google_accounts WHERE email = ?1", [&email2], |r| r.get(0)).map_err(|e| e.to_string())?;
                db::fetch_accounts::link_calendars(conn)?;
                Ok((before, after))
            })
        })
        .await?;
        let held = |s: &Option<String>| s.as_deref().map_or(Features { calendar: true, ..Default::default() }, Features::of_scopes);
        // Google sent no scope list: what was asked for (on top of what it held).
        let granted = match &after {
            Some(s) => Features::of_scopes(s),
            None => Features { calendar: true, ..asked },
        };
        let features = Features::connected(asked, granted, before.as_ref().map(held));
        Ok(Connected { email, features, granted })
    }

    /// Keep the calendar connection of a Google sign-in made for mail that
    /// also asked for the calendar scope (Settings → Accounts, one sign-in for
    /// both): the same refresh token, sealed with this module's key, linked to
    /// the connected account.
    pub async fn adopt(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        email: &str,
        tokens: &SignInTokens,
        fetch_account_id: i64,
    ) -> Result<(), String> {
        let sealed = self.seal(tokens.refresh.as_bytes());
        let expires = now() + tokens.expires_in - 60;
        let (email, access) = (email.to_string(), tokens.access.clone());
        db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.execute(
                "INSERT INTO google_accounts (email, refresh_token_enc, access_token, access_expires, fetch_account_id)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(email) DO UPDATE SET refresh_token_enc = ?2, access_token = ?3, access_expires = ?4,
                     fetch_account_id = ?5,
                     -- An account connected for Drive alone: this grant adds the calendar.
                     scopes = CASE WHEN scopes IS NULL OR instr(' ' || scopes || ' ', ' ' || ?6 || ' ') > 0 THEN scopes
                                   ELSE scopes || ' ' || ?6 END",
                params![email, sealed, access, expires, fetch_account_id, CALENDAR_SCOPE],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
        })
        .await
    }

    /// Forget an account (and ask Google to drop Rave's access), its task
    /// lists and contacts kept in Rave as its own (`keep`) or forgotten in
    /// Rave (they stay at Google).
    pub async fn disconnect_keeping(&self, pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64, removing: i64, keep: Keep) -> Result<(), String> {
        db::pool::with_user_db(pool, user_hash, move |conn| {
            crate::tasks::google::release(conn, account_id, keep.tasks)?;
            crate::contacts::google::release(conn, account_id, keep.contacts)
        })
        .await?;
        self.disconnect_for_removal(pool, user_hash, account_id, removing).await
    }

    /// Disconnect while the connected account `removing` (0: none) is being
    /// removed too: its mail sign-in then no longer holds the grant.
    pub async fn disconnect_for_removal(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        account_id: i64,
        removing: i64,
    ) -> Result<(), String> {
        let sealed: Option<Vec<u8>> = db::pool::with_user_db(pool, user_hash, move |conn| {
            let sealed: Option<Vec<u8>> = conn
                .query_row("SELECT refresh_token_enc FROM google_accounts WHERE id = ?1", [account_id], |r| r.get(0))
                .optional()
                .map_err(|e| e.to_string())?;
            // Revoking a token ends the whole grant at Google, also the mail
            // access of a connected account signed in with the same Google
            // account: then only Rave's calendar copy is forgotten.
            let mail_uses_grant: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM fetch_accounts f JOIN google_accounts g ON lower(f.username) = lower(g.email)
                     WHERE g.id = ?1 AND f.auth = 'google' AND f.id <> ?2)",
                    params![account_id, removing],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            let sealed = sealed.filter(|_| !mail_uses_grant);
            // Task lists and contacts not released before (a plain
            // disconnect): kept in Rave.
            crate::tasks::google::release(conn, account_id, true)?;
            crate::contacts::google::release(conn, account_id, true)?;
            conn.execute("DELETE FROM google_events WHERE account_id = ?1", [account_id]).map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM google_calendars WHERE account_id = ?1", [account_id]).map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM google_accounts WHERE id = ?1", [account_id]).map_err(|e| e.to_string())?;
            Ok(sealed)
        })
        .await?;
        if let Some(token) = sealed.and_then(|s| self.open(&s)).and_then(|t| String::from_utf8(t).ok()) {
            let _ = self.http.post("https://oauth2.googleapis.com/revoke").form(&[("token", token)]).send().await;
        }
        Ok(())
    }

    /// A valid access token for an account, renewed if it has expired.
    pub(crate) async fn access_token(&self, pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64) -> Result<String, String> {
        let (sealed, access, expires): (Vec<u8>, Option<String>, i64) = db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.query_row(
                "SELECT refresh_token_enc, access_token, access_expires FROM google_accounts WHERE id = ?1",
                [account_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| e.to_string())
        })
        .await?;
        if let Some(a) = access.filter(|_| expires > now()) {
            return Ok(a);
        }
        let refresh = self.open(&sealed).and_then(|t| String::from_utf8(t).ok()).ok_or("Stored Google token unreadable")?;
        let tokens: TokenResponse = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("refresh_token", refresh.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|e| format!("Google token refresh: {e}"))?
            .error_for_status()
            .map_err(|e| format!("Google token refresh refused (reconnect the account): {e}"))?
            .json()
            .await
            .map_err(|e| format!("Google token refresh response: {e}"))?;
        let token = tokens.access_token.clone();
        let expires = now() + tokens.expires_in - 60;
        db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.execute(
                "UPDATE google_accounts SET access_token = ?2, access_expires = ?3, scopes = COALESCE(?4, scopes) WHERE id = ?1",
                params![account_id, tokens.access_token, expires, tokens.scope],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await?;
        Ok(token)
    }

    /// Mark an account's Google Contacts sync as running; `false` when one
    /// already is (the caller does not start another).
    pub(crate) fn claim_contact_sync(&self, user_hash: &str, account: i64) -> bool {
        self.contact_syncs.lock().unwrap_or_else(|e| e.into_inner()).insert((user_hash.to_string(), account))
    }

    /// The account's Google Contacts sync is over.
    pub(crate) fn release_contact_sync(&self, user_hash: &str, account: i64) {
        self.contact_syncs.lock().unwrap_or_else(|e| e.into_inner()).remove(&(user_hash.to_string(), account));
    }

    /// Sync in the background unless that was done within the last minute.
    pub fn sync_soon(self: &Arc<Self>, pool: Arc<db::pool::DbPoolManager>, user_hash: &str) {
        {
            let mut last = self.last_sync.lock().unwrap_or_else(|e| e.into_inner());
            let t = now();
            if last.get(user_hash).is_some_and(|&s| t - s < SYNC_INTERVAL_SECS) {
                return;
            }
            last.insert(user_hash.to_string(), t);
        }
        let this = Arc::clone(self);
        let user_hash = user_hash.to_string();
        tokio::spawn(async move {
            if let Err(e) = this.sync_user(&pool, &user_hash).await {
                tracing::warn!(error = %e, "Google calendar sync failed");
            }
        });
    }

    /// Refresh every connected account's calendar list and selected calendars' events.
    pub async fn sync_user(&self, pool: &db::pool::DbPoolManager, user_hash: &str) -> Result<(), String> {
        let accounts: Vec<i64> = db::pool::with_user_db(pool, user_hash, |conn| {
            conn.prepare("SELECT id FROM google_accounts")
                .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
                .map_err(|e| e.to_string())
        })
        .await?;
        for account_id in accounts {
            if let Err(e) = self.sync_account(pool, user_hash, account_id).await {
                tracing::warn!(account_id, error = %e, "Google account sync failed");
            }
            if let Err(e) = crate::tasks::google::GoogleTasks::new(self).sync_account(pool, user_hash, account_id).await {
                tracing::warn!(account_id, error = %e, "Google Tasks sync failed");
            }
            if let Err(e) = crate::contacts::google::GoogleContacts::new(self).sync_account(pool, user_hash, account_id).await {
                tracing::warn!(account_id, error = %e, "Google Contacts sync failed");
            }
        }
        Ok(())
    }

    async fn sync_account(&self, pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64) -> Result<(), String> {
        // Connected for Drive alone (Files → Import): no calendar to sync.
        let scopes: Option<String> = db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.query_row("SELECT scopes FROM google_accounts WHERE id = ?1", [account_id], |r| r.get(0)).map_err(|e| e.to_string())
        })
        .await?;
        if !has_calendar_scope(scopes.as_deref()) {
            return Ok(());
        }
        let token = self.access_token(pool, user_hash, account_id).await?;

        // The calendar list (new calendars are shown if they are shown in Google).
        let mut entries = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let mut req = self.http.get(format!("{}/users/me/calendarList", self.api)).bearer_auth(&token).query(&[("maxResults", "250")]);
            if let Some(p) = &page {
                req = req.query(&[("pageToken", p)]);
            }
            let resp = req.send().await.map_err(|e| e.without_url().to_string())?;
            if !resp.status().is_success() {
                return Err(sync_refusal(resp, "Google calendar list").await);
            }
            let list: CalendarList = resp.json().await.map_err(|e| e.to_string())?;
            entries.extend(list.items.unwrap_or_default());
            page = list.next_page_token;
            if page.is_none() {
                break;
            }
        }
        let selected: Vec<(String, Option<String>)> = db::pool::with_user_db(pool, user_hash, move |conn| {
            let ids: Vec<String> = entries.iter().filter(|c| c.deleted != Some(true)).map(|c| c.id.clone()).collect();
            for c in entries.iter().filter(|c| c.deleted != Some(true)) {
                let summary = c.summary_override.clone().or(c.summary.clone()).unwrap_or_else(|| c.id.clone());
                conn.execute(
                    "INSERT INTO google_calendars (account_id, calendar_id, summary, color, access_role, is_primary, selected, default_reminders)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(account_id, calendar_id) DO UPDATE SET summary = ?3, color = ?4, access_role = ?5, is_primary = ?6, default_reminders = ?8",
                    params![
                        account_id,
                        c.id,
                        summary,
                        c.background_color,
                        c.access_role.clone().unwrap_or_else(|| "reader".into()),
                        c.primary.unwrap_or(false) as i64,
                        (c.primary.unwrap_or(false) || c.selected.unwrap_or(false)) as i64,
                        serde_json::to_string(&popup_minutes(c.default_reminders.as_deref().unwrap_or(&[]))).ok()
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
            // Calendars gone from the account.
            let existing: Vec<String> = conn
                .prepare("SELECT calendar_id FROM google_calendars WHERE account_id = ?1")
                .and_then(|mut st| st.query_map([account_id], |r| r.get(0))?.collect())
                .map_err(|e| e.to_string())?;
            for gone in existing.iter().filter(|id| !ids.contains(id)) {
                conn.execute("DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2", params![account_id, gone])
                    .map_err(|e| e.to_string())?;
                conn.execute("DELETE FROM google_calendars WHERE account_id = ?1 AND calendar_id = ?2", params![account_id, gone])
                    .map_err(|e| e.to_string())?;
            }
            conn.prepare("SELECT calendar_id, sync_token FROM google_calendars WHERE account_id = ?1 AND selected = 1")
                .and_then(|mut st| st.query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
                .map_err(|e| e.to_string())
        })
        .await?;

        for (calendar_id, sync_token) in selected {
            if let Err(e) = self.sync_calendar(pool, user_hash, account_id, &token, &calendar_id, sync_token).await {
                tracing::warn!(calendar = %calendar_id, error = %e, "Google calendar sync failed");
            }
        }
        Ok(())
    }

    async fn sync_calendar(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        account_id: i64,
        token: &str,
        calendar_id: &str,
        sync_token: Option<String>,
    ) -> Result<(), String> {
        let full = sync_token.is_none();
        let mut events: Vec<Event> = Vec::new();
        let mut page: Option<String> = None;
        let next_sync = loop {
            let url = format!("{}/calendars/{}/events", self.api, urlencoding(calendar_id));
            let mut req = self.http.get(&url).bearer_auth(token).query(&[("singleEvents", "true"), ("maxResults", "2500")]);
            match &sync_token {
                Some(t) => req = req.query(&[("syncToken", t.as_str())]),
                None => {
                    let from = (chrono::Utc::now() - chrono::Duration::days(HISTORY_DAYS)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
                    req = req.query(&[("timeMin", from.as_str())]);
                }
            }
            if let Some(p) = &page {
                req = req.query(&[("pageToken", p)]);
            }
            let resp = req.send().await.map_err(|e| e.to_string())?;
            if resp.status() == reqwest::StatusCode::GONE {
                // The sync token expired: start over with a full sync next time.
                let cal = calendar_id.to_string();
                db::pool::with_user_db(pool, user_hash, move |conn| {
                    conn.execute(
                        "UPDATE google_calendars SET sync_token = NULL WHERE account_id = ?1 AND calendar_id = ?2",
                        params![account_id, cal],
                    )
                    .map_err(|e| e.to_string())?;
                    Ok(())
                })
                .await?;
                return Ok(());
            }
            if !resp.status().is_success() {
                return Err(sync_refusal(resp, "Google events").await);
            }
            let list: EventList = resp.json().await.map_err(|e| e.to_string())?;
            events.extend(list.items.unwrap_or_default());
            page = list.next_page_token;
            if page.is_none() {
                break list.next_sync_token;
            }
        };

        let touched: Vec<String> = {
            let mut v: Vec<String> = events.iter().filter_map(|e| e.recurring_event_id.clone()).collect();
            v.sort();
            v.dedup();
            v
        };
        let cal = calendar_id.to_string();
        db::pool::with_user_db(pool, user_hash, move |conn| {
            let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
            if full {
                tx.execute("DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2", params![account_id, cal])
                    .map_err(|e| e.to_string())?;
            }
            for e in &events {
                if e.status.as_deref() == Some("cancelled") {
                    tx.execute(
                        "DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2 AND event_id = ?3",
                        params![account_id, cal, e.id],
                    )
                    .map_err(|e| e.to_string())?;
                    continue;
                }
                store_event(&tx, account_id, &cal, e)?;
            }
            tx.execute(
                "UPDATE google_calendars SET sync_token = ?3, synced_at = ?4 WHERE account_id = ?1 AND calendar_id = ?2",
                params![account_id, cal, next_sync, now()],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())
        })
        .await?;
        // The rules of the series seen (for the event view and the form).
        if let Err(e) = self.refresh_series(pool, user_hash, account_id, token, calendar_id, touched).await {
            tracing::warn!(calendar = %calendar_id, error = %e, "Google series rules not fetched");
        }
        Ok(())
    }
}

/// An event as Rav's form gives it (local times without a zone, attendees as
/// addresses), to create or replace a Google event with.
pub struct EventInput {
    pub title: String,
    pub description: String,
    pub location: String,
    /// `YYYY-MM-DDTHH:MM:SS` (local, see `time_zone`), or with `Z`/offset.
    pub start_time: String,
    pub end_time: String,
    pub all_day: bool,
    pub attendees: Vec<String>,
    /// IANA zone of local times, e.g. Europe/Stockholm (the browser's).
    pub time_zone: Option<String>,
    /// The repeat rule (checked, `FREQ=...`), an UNTIL possibly date-only;
    /// `Some("")` when editing: no longer repeats. None: does not repeat (new
    /// events) or unchanged.
    pub recurrence: Option<String>,
    /// Guests are not told (`sendUpdates=none`): an agent's change without
    /// the right to send mail (`mail.send`).
    pub quiet: bool,
}

impl EventInput {
    fn repeats(&self) -> bool {
        self.recurrence.as_deref().is_some_and(|r| !r.trim().is_empty())
    }

    /// Google's `recurrence` lines for the rule: a date-only UNTIL becomes the
    /// end of that day in the event's zone, in UTC, as Google wants it for
    /// timed events.
    fn recurrence_lines(&self) -> Option<Vec<String>> {
        let rule = self.recurrence.as_deref().filter(|r| !r.trim().is_empty())?;
        let form = if self.all_day { db::calendar::TimeForm::Date } else { db::calendar::TimeForm::Utc };
        Some(vec![format!("RRULE:{}", db::calendar_series::localize_until(rule, form, self.time_zone.as_deref()))])
    }
}

/// A Google start/end: a date for all-day events (the end is the day after
/// the last day), a date-time with its zone otherwise.
#[cfg(test)]
fn google_time(value: &str, all_day: bool, is_end: bool, tz: Option<&str>) -> serde_json::Value {
    google_time_in(value, all_day, is_end, tz, false)
}

/// [`google_time`]; `zoned`: always with a `timeZone` (recurring events
/// need one, or their occurrences drift at daylight saving changes).
fn google_time_in(value: &str, all_day: bool, is_end: bool, tz: Option<&str>, zoned: bool) -> serde_json::Value {
    if all_day {
        let date = value.get(0..10).unwrap_or(value);
        let date = if is_end {
            chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.succ_opt())
                .map_or(date.to_string(), |d| d.format("%Y-%m-%d").to_string())
        } else {
            date.to_string()
        };
        return serde_json::json!({ "date": date });
    }
    let has_zone = value.ends_with('Z') || value.get(19..).is_some_and(|rest| rest.contains('+') || rest.contains('-'));
    let mut dt = value.to_string();
    if dt.len() == 16 {
        dt.push_str(":00");
    }
    if has_zone && zoned {
        serde_json::json!({ "dateTime": dt, "timeZone": tz.unwrap_or("UTC") })
    } else if has_zone {
        serde_json::json!({ "dateTime": dt })
    } else {
        serde_json::json!({ "dateTime": dt, "timeZone": tz.unwrap_or("UTC") })
    }
}

fn event_body(input: &EventInput) -> serde_json::Value {
    let tz = input.time_zone.as_deref();
    let zoned = input.repeats();
    let mut body = serde_json::json!({
        "summary": input.title,
        "description": input.description,
        "location": input.location,
        "start": google_time_in(&input.start_time, input.all_day, false, tz, zoned),
        "end": google_time_in(&input.end_time, input.all_day, true, tz, zoned),
        "attendees": input.attendees.iter().map(|a| serde_json::json!({ "email": a })).collect::<Vec<_>>(),
    });
    if let Some(lines) = input.recurrence_lines() {
        body["recurrence"] = serde_json::json!(lines);
    }
    body
}

/// Guests get Google's invitation (and later updates) only when there are any.
fn send_updates(input: &EventInput) -> &'static str {
    if input.quiet || input.attendees.is_empty() { "none" } else { "all" }
}

fn writable(role: &str) -> bool {
    role == "owner" || role == "writer"
}

impl GoogleCalendar {
    async fn calendar_role(pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64, calendar_id: &str) -> Result<String, String> {
        let cal = calendar_id.to_string();
        db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.query_row(
                "SELECT access_role FROM google_calendars WHERE account_id = ?1 AND calendar_id = ?2",
                params![account_id, cal],
                |r| r.get(0),
            )
            .map_err(|_| "Unknown calendar".to_string())
        })
        .await
    }

    async fn event_calendar(pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64, event_id: &str) -> Result<String, String> {
        let ev = event_id.to_string();
        db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.query_row(
                "SELECT calendar_id FROM google_events WHERE account_id = ?1 AND event_id = ?2",
                params![account_id, ev],
                |r| r.get(0),
            )
            .map_err(|_| "Unknown event".to_string())
        })
        .await
    }

    async fn store(&self, pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64, calendar_id: &str, ev: Event) -> Result<String, String> {
        let cal = calendar_id.to_string();
        let id = format!("google:{account_id}:{}", ev.id);
        db::pool::with_user_db(pool, user_hash, move |conn| store_event(conn, account_id, &cal, &ev)).await?;
        Ok(id)
    }
}

#[derive(Serialize)]
pub struct Guest {
    pub email: String,
    pub name: Option<String>,
    /// accepted, tentative, declined or needsAction
    pub response: String,
    pub is_self: bool,
    pub organizer: bool,
    pub optional: bool,
}

#[derive(Serialize)]
pub struct AttachmentLink {
    pub url: String,
    pub title: String,
    pub mime_type: Option<String>,
    pub icon: Option<String>,
}

/// What the event detail shows beyond the event itself.
#[derive(Serialize)]
pub struct EventDetails {
    pub html_link: Option<String>,
    pub conference: Option<Conference>,
    pub guests: Vec<Guest>,
    pub attachments: Vec<AttachmentLink>,
    /// Your answer, when you are a guest (not the organizer).
    pub my_response: Option<String>,
    pub ical_uid: Option<String>,
    pub summary: String,
}

/// html_link, conference, guests, attachments, ical_uid, summary
type DetailsRow = (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, String);

pub fn event_details(conn: &Connection, id: &str) -> Result<Option<EventDetails>, String> {
    let Some((account_id, event_id)) = parse_id(id) else { return Ok(None) };
    let row: Option<DetailsRow> = conn
        .query_row(
            "SELECT html_link, conference, guests, attachments, ical_uid, summary FROM google_events
             WHERE account_id = ?1 AND event_id = ?2",
            params![account_id, event_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((html_link, conference, guests, attachments, ical_uid, summary)) = row else { return Ok(None) };
    let people: Vec<Person> = guests.as_deref().and_then(|g| serde_json::from_str(g).ok()).unwrap_or_default();
    let guests: Vec<Guest> = people
        .iter()
        .filter_map(|p| {
            Some(Guest {
                email: p.email.clone()?,
                name: p.display_name.clone(),
                response: p.response_status.clone().unwrap_or_else(|| "needsAction".into()),
                is_self: p.is_self == Some(true),
                organizer: p.organizer == Some(true),
                optional: p.optional == Some(true),
            })
        })
        .collect();
    let my_response = guests.iter().find(|g| g.is_self && !g.organizer).map(|g| g.response.clone());
    let attachments: Vec<EventAttachment> = attachments.as_deref().and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
    // Links are checked again on the way out: rows stored before the check.
    let conference = conference.as_deref().and_then(|c| serde_json::from_str::<Conference>(c).ok()).map(|mut c| {
        c.entry_points.retain_mut(|e| super::safe_link(&e.uri, true).map(|u| e.uri = u).is_some());
        c
    });
    Ok(Some(EventDetails {
        html_link: html_link.as_deref().and_then(|u| super::safe_link(u, false)),
        conference,
        guests,
        attachments: attachments
            .into_iter()
            .filter_map(|a| {
                Some(AttachmentLink {
                    url: super::safe_link(a.file_url.as_deref()?, false)?,
                    title: a.title.unwrap_or_else(|| "Attachment".into()),
                    mime_type: a.mime_type,
                    icon: a.icon_link,
                })
            })
            .collect(),
        my_response,
        ical_uid,
        summary,
    }))
}

impl GoogleCalendar {
    /// Answer an invitation as the calendar's own attendee (accepted,
    /// tentative or declined). Google tells the organizer.
    pub async fn respond(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        account_id: i64,
        event_id: &str,
        response: &str,
    ) -> Result<(), String> {
        if !matches!(response, "accepted" | "tentative" | "declined") {
            return Err("Unknown response".to_string());
        }
        let calendar_id = Self::event_calendar(pool, user_hash, account_id, event_id).await?;
        let token = self.access_token(pool, user_hash, account_id).await?;
        let url = format!("{}/calendars/{}/events/{}", self.api, urlencoding(&calendar_id), urlencoding(event_id));
        // The current guest list: a patch replaces it, so send it whole with
        // only your own answer changed.
        let current: serde_json::Value = self
            .http
            .get(&url)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let mut attendees = current.get("attendees").and_then(|a| a.as_array()).cloned().unwrap_or_default();
        let mut found = false;
        for a in &mut attendees {
            if a.get("self").and_then(|v| v.as_bool()) == Some(true) {
                a["responseStatus"] = serde_json::Value::String(response.to_string());
                found = true;
            }
        }
        if !found {
            return Err("You are not a guest of this event".to_string());
        }
        let resp = self
            .http
            .patch(&url)
            .bearer_auth(&token)
            .query(&[("sendUpdates", "all")])
            .json(&serde_json::json!({ "attendees": attendees }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let ev: Event = google_json(resp, "the answer").await?;
        self.store(pool, user_hash, account_id, &calendar_id, ev).await.map(|_| ())
    }
}

/// Split a Rav id of a Google event (`google:<account>:<event>`).
pub fn parse_id(id: &str) -> Option<(i64, String)> {
    let (account, event) = id.strip_prefix("google:")?.split_once(':')?;
    Some((account.parse().ok()?, event.to_string()))
}

/// The JSON body of a successful Google response, or Google's own error
/// message ("The specified time range is empty.") when it refused.
async fn google_json<T: serde::de::DeserializeOwned>(resp: reqwest::Response, what: &str) -> Result<T, String> {
    if resp.status().is_success() {
        return resp.json().await.map_err(|e| e.to_string());
    }
    Err(google_error(resp, what).await)
}

/// Shown when Google refuses a change because someone else organizes the
/// event (the route answers 403 with `CALENDAR_NOT_ORGANIZER`).
pub const NOT_ORGANIZER: &str = "Only the organizer can change this event";

/// Google's reason for a refusal, in words; [`NOT_ORGANIZER`] when you may
/// not change the event.
async fn google_error(resp: reqwest::Response, what: &str) -> String {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let json = serde_json::from_str::<serde_json::Value>(&text).ok();
    let reason = json.as_ref().and_then(|v| v.pointer("/error/errors/0/reason")).and_then(|r| r.as_str()).unwrap_or("");
    if status == reqwest::StatusCode::FORBIDDEN && matches!(reason, "forbiddenForNonOrganizer" | "forbidden" | "requiredAccessLevel") {
        return NOT_ORGANIZER.to_string();
    }
    let e = api_error::parse(&text);
    e.log(status.as_u16(), what);
    if let Refusal::ApiDisabled { url } = e.refusal(api_error::CALENDAR_SERVICE) {
        return api_error::disabled_message("Google Calendar API", &url);
    }
    let message = json
        .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| status.to_string());
    format!("Google refused {what}: {message}")
}

/// A refused sync call in words, with Google's status and reason logged:
/// the Calendar API not enabled in the Cloud project (and the console page
/// that enables it), a missing scope, or Google's HTTP status.
async fn sync_refusal(resp: reqwest::Response, what: &str) -> String {
    let http = resp.status().as_u16();
    let e = api_error::parse(&resp.text().await.unwrap_or_default());
    e.log(http, what);
    match e.refusal(api_error::CALENDAR_SERVICE) {
        Refusal::ApiDisabled { url } => api_error::disabled_message("Google Calendar API", &url),
        Refusal::NeedsScope => format!("{what}: the grant lacks the calendar scope (reconnect the account)"),
        Refusal::Other => format!("{what}: Google answered {http}"),
    }
}

/// Store (or replace) one Google event in the local copy.
fn store_event(conn: &Connection, account_id: i64, cal: &str, e: &Event) -> Result<(), String> {
    let (Some((start, all_day)), Some((end, _))) =
        (e.start.as_ref().and_then(stored_time), e.end.as_ref().and_then(stored_time))
    else {
        return Ok(());
    };
    let attendees: Vec<String> = e.attendees.iter().flatten().filter_map(|p| p.email.clone()).collect();
    conn.execute(
        "INSERT OR REPLACE INTO google_events
         (account_id, calendar_id, event_id, ical_uid, summary, description, location, start_time, end_time,
          all_day, status, organizer, attendees, html_link, meeting_url, conference, guests, attachments, reminders,
          recurring_event_id, original_start, guest_copy)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
        params![
            account_id,
            cal,
            e.id,
            e.ical_uid,
            e.summary.clone().unwrap_or_default(),
            e.description.clone().unwrap_or_default(),
            e.location.clone().unwrap_or_default(),
            start,
            end,
            all_day as i64,
            e.status.clone().unwrap_or_else(|| "confirmed".into()),
            e.organizer.as_ref().and_then(|o| o.email.clone()).unwrap_or_default(),
            serde_json::to_string(&attendees).unwrap_or_else(|_| "[]".into()),
            e.html_link.as_deref().and_then(|u| super::safe_link(u, false)),
            e.hangout_link.as_deref().and_then(|u| super::safe_link(u, false)),
            e.conference_data.as_ref().and_then(|c| serde_json::to_string(&c.simplify()).ok()),
            e.attendees.as_ref().and_then(|a| serde_json::to_string(a).ok()),
            e.attachments.as_ref().and_then(|a| serde_json::to_string(a).ok()),
            // NULL: the calendar's default reminders apply.
            match &e.reminders {
                Some(r) if r.use_default != Some(true) => serde_json::to_string(&popup_minutes(r.overrides.as_deref().unwrap_or(&[]))).ok(),
                _ => None,
            },
            e.recurring_event_id,
            e.original_start_time.as_ref().and_then(stored_time).map(|(t, _)| t),
            e.guest_copy() as i64,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub mod api_error;
mod recurring;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_times_become_google_times() {
        let tz = Some("Europe/Stockholm");
        assert_eq!(
            google_time("2026-12-03T09:30:00", false, false, tz),
            serde_json::json!({ "dateTime": "2026-12-03T09:30:00", "timeZone": "Europe/Stockholm" })
        );
        assert_eq!(google_time("2026-12-03T08:30:00Z", false, true, tz), serde_json::json!({ "dateTime": "2026-12-03T08:30:00Z" }));
        // Rav's all-day end is the last day; Google's is the day after.
        assert_eq!(google_time("2026-12-24T23:59:59", true, true, tz), serde_json::json!({ "date": "2026-12-25" }));
        assert_eq!(google_time("2026-12-24T00:00:00", true, false, tz), serde_json::json!({ "date": "2026-12-24" }));
        assert_eq!(parse_id("google:2:abc_123"), Some((2, "abc_123".to_string())));
    }

    #[test]
    fn event_times_are_stored_in_utc_or_as_dates() {
        let t = EventTime { date: None, date_time: Some("2026-12-03T09:30:00+01:00".into()) };
        assert_eq!(stored_time(&t), Some(("2026-12-03T08:30:00Z".to_string(), false)));
        let d = EventTime { date: Some("2026-12-24".into()), date_time: None };
        assert_eq!(stored_time(&d), Some(("2026-12-24".to_string(), true)));
    }

    #[test]
    fn reads_the_email_from_an_id_token() {
        let payload = B64.encode(br#"{"email":"henrik@example.se","sub":"1"}"#);
        assert_eq!(id_token_email(&format!("x.{payload}.y")).as_deref(), Some("henrik@example.se"));
    }

    #[test]
    fn oauth_state_round_trips_and_expires() {
        let g = GoogleCalendar {
            client_id: "id".into(),
            client_secret: "s".into(),
            redirect_uri: "https://m.example/cb".into(),
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&[7u8; 32])),
            http: reqwest::Client::new(),
            api: API.to_string(),
            last_sync: Mutex::new(HashMap::new()),
            contact_syncs: Mutex::new(HashSet::new()),
        };
        let state_of = |url: &str| url.split("state=").nth(1).unwrap().split('&').next().unwrap().to_string();
        let cal = Features { calendar: true, ..Default::default() };
        let st = |app: bool| OAuthState { user_hash: "userhash1".into(), nonce: "n0nce".into(), app, to: ReturnTo::Settings, asked: cal };
        let ok = |app: bool, verifier: &str| Some((st(app), verifier.to_string()));
        let url = g.auth_url("userhash1", "n0nce", "the-challenge", None, false);
        assert!(url.contains("&code_challenge=the-challenge&code_challenge_method=S256"), "{url}");
        let state = &state_of(&url);
        assert_eq!(g.verify_state(state, Some("n0nce.the-verifier")), ok(false, "the-verifier"));
        // Another browser (no or another nonce cookie) cannot use the link,
        // and a cookie without a verifier is not enough.
        assert_eq!(g.verify_state(state, None), None);
        assert_eq!(g.verify_state(state, Some("other.the-verifier")), None);
        assert_eq!(g.verify_state(state, Some("n0nce")), None);
        assert_eq!(g.verify_state(state, Some("n0nce.")), None);
        let old = B64.encode(g.seal(b"userhash1|1|n0nce"));
        assert_eq!(g.verify_state(&old, Some("n0nce.v")), None);
        assert_eq!(g.verify_state("garbage", Some("n0nce.v")), None);
        // Started in the app: the same checks, and the state says so.
        assert_eq!(g.open_state(state), Some(st(false)));
        let url = g.auth_url("userhash1", "n0nce", "c", None, true);
        let state = &state_of(&url);
        assert_eq!(g.open_state(state), Some(st(true)));
        assert_eq!(g.verify_state(state, Some("n0nce.v")), ok(true, "v"));
        assert_eq!(g.verify_state(state, None), None);
        // A state issued before the flags were kept (`|app` or nothing) still opens.
        let exp = now() + 60;
        let legacy = B64.encode(g.seal(format!("userhash1|{exp}|n0nce|app").as_bytes()));
        assert_eq!(g.open_state(&legacy), Some(st(true)));
        let legacy = B64.encode(g.seal(format!("userhash1|{exp}|n0nce").as_bytes()));
        assert_eq!(g.open_state(&legacy), Some(st(false)));
    }

    #[test]
    fn the_return_target_and_what_was_asked_travel_in_the_sealed_state() {
        let g = GoogleCalendar::for_tests(API);
        let state_of = |url: &str| url.split("state=").nth(1).unwrap().split('&').next().unwrap().to_string();
        let scope_of = |url: &str| url.split("scope=").nth(1).unwrap().split('&').next().unwrap().replace("%20", " ").replace("%3A", ":").replace("%2F", "/");
        // Files → Import, Drive alone: no calendar asked for, back to Files.
        let drive = Extra { drive: true, ..Default::default() };
        let url = g.auth_url_with("u", "n", "c", Some("a@example.com"), Flow { app: true, to: ReturnTo::FilesImport }, drive);
        assert_eq!(scope_of(&url), format!("openid email {DRIVE_SCOPE}"));
        let st = g.open_state(&state_of(&url)).unwrap();
        assert_eq!((st.app, st.to), (true, ReturnTo::FilesImport));
        assert_eq!(st.asked, Features { drive: true, ..Default::default() });
        assert_eq!(g.verify_state(&state_of(&url), Some("n.v")).unwrap().0, st);
        // Settings, Tasks turned on: the calendar's scope as before.
        let url = g.auth_url_with("u", "n", "c", None, Flow::default(), Extra { tasks: true, ..Default::default() });
        assert_eq!(scope_of(&url), format!("openid email {CALENDAR_SCOPE} {TASKS_SCOPE}"));
        let st = g.open_state(&state_of(&url)).unwrap();
        assert_eq!((st.app, st.to), (false, ReturnTo::Settings));
        assert_eq!(st.asked, Features { calendar: true, tasks: true, ..Default::default() });
        // A target not on the list is refused, even sealed.
        let exp = now() + 60;
        for bad in ["to:https://evil.example", "to:", "app,to:files"] {
            let forged = B64.encode(g.seal(format!("u|{exp}|n|{bad}").as_bytes()));
            assert_eq!(g.open_state(&forged), None, "{bad}");
        }
        // Not sealed by this server: nothing opens.
        let plain = B64.encode(format!("u|{exp}|n|to:files-import").as_bytes());
        assert_eq!(g.open_state(&plain), None);
    }

    #[test]
    fn a_connect_says_what_it_turned_on() {
        let f = |c: bool, t: bool, k: bool, d: bool| Features { calendar: c, tasks: t, contacts: k, drive: d };
        // Drive added to an account with the calendar: Drive.
        assert_eq!(Features::connected(f(false, false, false, true), f(true, false, false, true), Some(f(true, false, false, false))), f(false, false, false, true));
        // A new account from Settings: the calendar.
        assert_eq!(Features::connected(f(true, false, false, false), f(true, false, false, false), None), f(true, false, false, false));
        // Contacts unticked on Google's page: only what was granted.
        assert_eq!(Features::connected(f(true, false, true, false), f(true, false, false, false), None), f(true, false, false, false));
        // A reconnect of what it held: that.
        assert_eq!(Features::connected(f(true, false, false, true), f(true, false, false, true), Some(f(true, false, false, true))), f(true, false, false, true));
        assert_eq!(f(true, true, false, true).names(), "calendar,tasks,drive");
        assert_eq!(Features::of_scopes(&format!("openid email {DRIVE_SCOPE} {CONTACTS_SCOPE}")), f(false, false, true, true));
        assert!(has_calendar_scope(None));
        assert!(!has_calendar_scope(Some(&format!("openid email {DRIVE_SCOPE}"))));
        assert!(has_calendar_scope(Some(CALENDAR_SCOPE)));
    }

    #[tokio::test]
    async fn a_calendar_api_not_enabled_in_the_cloud_project_says_so_with_its_console_link() {
        const USER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let body = api_error::DISABLED_ANSWER.replace("tasks.googleapis.com", "calendar-json.googleapis.com").replace("Google Tasks API", "Google Calendar API");
        let app = axum::Router::new().route(
            "/users/me/calendarList",
            axum::routing::get(move || {
                let body = body.clone();
                async move { (axum::http::StatusCode::FORBIDDEN, body) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_string_lossy().to_string();
        crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
        let pool = db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10);
        db::pool::with_user_db(&pool, USER, |c| {
            c.execute("INSERT INTO google_accounts (id, email, refresh_token_enc, access_token, access_expires) VALUES (1, 'me@example.com', x'00', 'token', 9999999999)", [])
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        let g = GoogleCalendar::for_tests(&format!("http://{addr}"));
        let e = g.sync_account(&pool, USER, 1).await.unwrap_err();
        assert_eq!(
            e,
            "Google Calendar API is not enabled in the Google Cloud project; enable it at https://console.developers.google.com/apis/api/calendar-json.googleapis.com/overview?project=123456789012"
        );
    }

    #[tokio::test]
    async fn an_account_connected_for_drive_alone_syncs_no_calendar_until_the_calendar_is_added() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        const USER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let hits = Arc::new(AtomicUsize::new(0));
        let h = Arc::clone(&hits);
        let app = axum::Router::new().route(
            "/users/me/calendarList",
            axum::routing::get(move || {
                h.fetch_add(1, Ordering::SeqCst);
                async move { axum::Json(serde_json::json!({ "items": [] })) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_string_lossy().to_string();
        crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
        let pool = db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10);
        let scopes = format!("openid email {DRIVE_SCOPE}");
        db::pool::with_user_db(&pool, USER, move |c| {
            c.execute(
                "INSERT INTO google_accounts (id, email, refresh_token_enc, access_token, access_expires, scopes) VALUES (1, 'me@example.com', x'00', 'token', 9999999999, ?1)",
                [scopes],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        let g = GoogleCalendar::for_tests(&format!("http://{addr}"));
        g.sync_account(&pool, USER, 1).await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 0, "no calendar asked for");
        let views = db::pool::with_user_db(&pool, USER, list_accounts).await.unwrap();
        assert!(!views[0].calendar_scope && views[0].drive_scope);
        assert!(!views[0].tasks.enabled && !views[0].contacts.enabled, "Tasks and Contacts stay off");
        // The mail sign-in turns the calendar on for it (`adopt`): synced now.
        let tokens = SignInTokens { refresh: "r".into(), access: "token".into(), expires_in: 3600 };
        db::pool::with_user_db(&pool, USER, |c| {
            c.execute("INSERT INTO fetch_accounts (id, name, host, username, password_enc, created_at, updated_at) VALUES (7, 'Gmail', 'imap.gmail.com', 'me@example.com', x'00', 1, 1)", [])
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        g.adopt(&pool, USER, "me@example.com", &tokens, 7).await.unwrap();
        let views = db::pool::with_user_db(&pool, USER, list_accounts).await.unwrap();
        assert!(views[0].calendar_scope && views[0].drive_scope);
        g.sync_account(&pool, USER, 1).await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }
}
