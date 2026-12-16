//! Room summaries for the chat list (`GET /api/chat/rooms`) and its
//! WebSocket updates (`ChatRoomUpdate`): what a room is bridged to, whether
//! it is a group, its last message, and which senders are the user (their own
//! Matrix ID, or the bridge ghost of their own phone when they write there).

mod delivery;

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::latest_events::LatestEventValue;
use matrix_sdk::ruma::api::client::state::get_state_events;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId, UserId};
use matrix_sdk::{Client, Room};
use serde_json::{json, Value};

/// State event types that say which network a bridged room is on.
const BRIDGE_STATE_TYPES: [&str; 2] = ["m.bridge", "uk.half-shot.bridge"];
/// What the bridge can do in a room (mautrix bridgev2), passed on as it is.
const FEATURES_STATE_TYPE: &str = "com.beeper.room_features";
/// Longest `body` / `formatted` passed to the browser, in bytes.
pub const MAX_BODY: usize = 64 * 1024;
/// Back-pagination for a room's last message (see `RoomMeta::last`): events
/// per page, pages, how long in all, how many rooms at once, and how soon a
/// room that showed nothing is tried again.
const LAST_PAGE: u16 = 30;
const LAST_PAGES: usize = 3;
const LAST_PAGINATION_TIMEOUT: Duration = Duration::from_secs(8);
const LAST_PARALLEL: usize = 4;
const LAST_RETRY: Duration = Duration::from_secs(600);
/// How long a global profile (see `RoomMeta::profile`) is kept, and a failed
/// lookup before it is tried again.
const PROFILE_TTL: Duration = Duration::from_secs(3600);
const PROFILE_RETRY: Duration = Duration::from_secs(300);
/// How often the member list for mentions is asked of the homeserver again.
const MEMBERS_REFRESH: Duration = Duration::from_secs(600);
/// Longest `mxc://` URI turned into an avatar URL.
pub const MAX_MXC: usize = 512;
/// Custom emoji shortcodes kept per client.
const MAX_SHORTCODES: usize = 2000;

/// A showable event: its sender and type, what it shows as, and when it was
/// sent (`origin_server_ts`, ms).
type Found = (((String, Value, Value), Shown), u64);
type PaginatedSlot = std::sync::Arc<tokio::sync::Mutex<Option<(Instant, Option<Found>)>>>;

/// A loaded event as [`Found`], or `None` if it shows nothing.
fn found(ev: &matrix_sdk::deserialized_responses::TimelineEvent, trusts: &dyn Fn(&str) -> bool) -> Option<Found> {
    let mut v: Value = ev.raw().deserialize_as().ok()?;
    vet_event(&mut v, trusts);
    let shown = event_shown(&v, ev.kind.is_utd())?;
    let ts = v["origin_server_ts"].as_u64()?;
    Some((((v["sender"].as_str()?.to_string(), v["type"].clone(), v["event_id"].clone()), shown), ts))
}

/// An event without bridge markers unless `trusts` its sender.
fn vet_event(event: &mut Value, trusts: &dyn Fn(&str) -> bool) {
    if !event["sender"].as_str().is_some_and(trusts) {
        super::special::strip_markers(&mut event["content"]);
    }
}

/// A bridge state event: the network and, if the bridge says, the room type
/// (`dm`, `group_dm`, ...) and its bot.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeInfo {
    pub network: String,
    pub room_type: Option<String>,
    pub bot: Option<String>,
    /// The network login the portal belongs to (bridgev2 `channel` →
    /// `fi.mau.receiver`): set for chats of one login (DMs), not for groups
    /// several of the user's logins share.
    pub receiver: Option<String>,
    /// The portal's network chat ID (`channel.id`), e.g. Slack's `T0123-C0456`.
    pub channel: Option<String>,
}

/// What is looked up once per room and run.
#[derive(Debug, Clone, Default)]
struct RoomBridge {
    info: Option<BridgeInfo>,
    features: Option<Value>,
    /// Whether the state was read (the synced state had `m.bridge`, or the
    /// homeserver answered): false after a failed fetch, when no `info`
    /// does not tell that the room is not a portal.
    known: bool,
}

/// The network id Rave uses (the bridges' own ids in the stack, `slack`,
/// `facebook`, ...) for a room's `m.bridge` protocol id: the Go rewrites of
/// some mautrix bridges mark their rooms `slackgo`, `facebookgo` and so on.
pub fn canonical_network(protocol: &str) -> &str {
    match protocol {
        "slackgo" => "slack",
        "facebookgo" => "facebook",
        "instagramgo" => "instagram",
        "discordgo" => "discord",
        "telegramgo" => "telegram",
        "twittergo" => "twitter",
        "linkedingo" => "linkedin",
        // Google Messages names each chat's protocol after its transport.
        "gmessages-sms" | "gmessages-rcs" | "gmessages-mms" => "gmessages",
        other => other,
    }
}

/// Parse a bridge state event (`m.bridge`, content `protocol.id`).
pub fn bridge_info(event_json: &str) -> Option<BridgeInfo> {
    let v: Value = serde_json::from_str(event_json).ok()?;
    let t = v["type"].as_str()?;
    if !BRIDGE_STATE_TYPES.contains(&t) {
        return None;
    }
    let c = &v["content"];
    let network = canonical_network(c["protocol"]["id"].as_str().filter(|s| !s.is_empty())?).to_string();
    let s = |k: &str| c[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    Some(BridgeInfo {
        network,
        room_type: s("com.beeper.room_type.v2").or_else(|| s("com.beeper.room_type")),
        bot: s("bridgebot"),
        receiver: c["channel"]["fi.mau.receiver"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
        channel: c["channel"]["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
    })
}

fn features(event_json: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(event_json).ok()?;
    (v["type"] == FEATURES_STATE_TYPE).then(|| v["content"].clone()).filter(|c| c.is_object())
}

/// Whether a room is a group chat: the bridge's room type when it gives one,
/// else not when the room is marked direct, else when it has a name of its
/// own (a Matrix room with an `m.room.name`; the member count can be unknown
/// before members are loaded) or more than two joined members besides the
/// bridge bots.
pub fn is_group(room_type: Option<&str>, direct: bool, named: bool, joined: u64, bots_joined: u64) -> bool {
    match room_type {
        Some("dm") => return false,
        Some("group_dm") | Some("group") => return true,
        _ => {}
    }
    !direct && (named || joined.saturating_sub(bots_joined) > 2)
}

/// `s` cut to at most `max` bytes on a character boundary.
pub fn cap(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// From a message's content: plain `body`, `msgtype` and the HTML
/// `formatted` body (only for `org.matrix.custom.html`, not sanitized here:
/// the browser does that), both capped.
pub fn content_fields(content: &Value) -> (Option<String>, Option<String>, Option<String>) {
    let body = content["body"].as_str().map(|b| cap(b, MAX_BODY));
    let msgtype = content["msgtype"].as_str().map(str::to_string);
    let formatted = match (content["format"].as_str(), content["formatted_body"].as_str()) {
        (Some("org.matrix.custom.html"), Some(f)) => Some(cap(f, MAX_BODY)),
        _ => None,
    };
    (body, msgtype, formatted)
}

/// Message types that carry a file.
pub const MEDIA_TYPES: [&str; 4] = ["m.image", "m.file", "m.video", "m.audio"];
/// Longest file name passed to the browser, in bytes.
const MAX_FILENAME: usize = 1024;

/// What an event shows as in the chat list and the timeline. `kind`:
/// `message` (text, notice, emote, location: `body`), `media` (`msgtype`
/// m.image/m.file/m.video/m.audio, `filename`, `body` the caption or null;
/// `contact` for a vCard), `sticker`, `poll` (`poll` the question and
/// options when known), `call` (a Matrix call, or a bridge's notice of a call
/// on the network: `call_type` `voice`/`video` when known, `call_missed`),
/// `system` (a bridge's notice of something on the network: `system` the
/// icon, `body` the bridge's text), `waiting` (WhatsApp is still to send the
/// message), `unsupported` (open it in the app), `view_once` or `utd` (an
/// `m.room.encrypted` event that could not be decrypted). See
/// [`super::special`] for the bridge markers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    pub kind: &'static str,
    pub body: Option<String>,
    pub formatted: Option<String>,
    pub msgtype: Option<String>,
    pub filename: Option<String>,
    pub call_type: Option<String>,
    pub call_missed: bool,
    /// A `system` line's icon: `timer`, `history`, `calendar`, `pin`,
    /// `payment`, `security` or `info`.
    pub system: Option<&'static str>,
    /// The message's own sender (a Slack bot or webhook).
    pub profile: Option<super::special::Profile>,
    /// Forwarded (WhatsApp; its "↷ Forwarded" line is taken off the text).
    pub forwarded: bool,
    /// Sent in a chat with disappearing messages.
    pub disappearing: bool,
    /// No "(edited)" for this message's edits.
    pub hide_edited: bool,
    pub poll: Option<Value>,
    pub contact: bool,
}

impl Shown {
    fn kind(kind: &'static str, body: Option<String>) -> Self {
        Self { kind, body, ..Default::default() }
    }

    /// `{kind, body, formatted, msgtype, filename, call_type, call_missed,
    /// system, profile ({id, name} or null), forwarded, disappearing, poll,
    /// contact}`.
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind,
            "body": self.body,
            "formatted": self.formatted,
            "msgtype": self.msgtype,
            "filename": self.filename,
            "call_type": self.call_type,
            "call_missed": self.call_missed,
            "system": self.system,
            "profile": self.profile.as_ref().map(|p| p.to_json()),
            "forwarded": self.forwarded,
            "disappearing": self.disappearing,
            "poll": self.poll,
            "contact": self.contact,
        })
    }
}

/// An `m.room.message` content as shown; `None` without a `msgtype` (a
/// redacted message) and for verification requests.
pub fn message_shown(content: &Value) -> Option<Shown> {
    use super::special;
    let msgtype = content["msgtype"].as_str().filter(|t| !t.is_empty())?;
    if msgtype == "m.key.verification.request" {
        return None;
    }
    let (mut body, _, mut formatted) = content_fields(content);
    let profile = special::profile(content);
    if let Some(name) = profile.as_ref().and_then(|p| p.name.as_deref())
        && content["com.beeper.per_message_profile"]["has_fallback"] == true
    {
        special::strip_profile_fallback(name, &mut body, &mut formatted);
    }
    let forwarded = special::strip_forwarded(&mut body, &mut formatted);
    let mut shown = message_kind(content, msgtype, body, formatted);
    shown.profile = profile;
    shown.forwarded = forwarded;
    shown.disappearing = content["com.beeper.disappearing_timer"]["timer"].as_u64().is_some_and(|t| t > 0);
    shown.hide_edited = content["com.beeper.dont_render_edited"] == true;
    Some(shown)
}

fn message_kind(content: &Value, msgtype: &str, body: Option<String>, formatted: Option<String>) -> Shown {
    use super::special;
    let system = |icon: &'static str, body: Option<String>| Shown { kind: "system", body, system: Some(icon), msgtype: Some(msgtype.to_string()), ..Default::default() };
    let label = |kind: &'static str, body: Option<String>| Shown { kind, body, msgtype: Some(msgtype.to_string()), ..Default::default() };
    // A bridge's notice of something on the network (`com.beeper.action_message`):
    // a call (WhatsApp: answer in the app), else a system line.
    let action = &content["com.beeper.action_message"];
    if let Some(t) = action["type"].as_str() {
        if t == "call" {
            let call_type = action["call_type"].as_str().filter(|t| matches!(*t, "voice" | "video")).map(str::to_string);
            let call_missed = special::call_missed(body.as_deref());
            return Shown { kind: "call", body, call_type, call_missed, ..Default::default() };
        }
        return system(special::action_icon(t), body);
    }
    if content["fi.mau.whatsapp.undecryptable"] == true {
        return label(special::undecryptable_kind(body.as_deref()), body);
    }
    if content.get("fi.mau.unsupported").is_some_and(|u| !u.is_null() && *u != false) || body.as_deref().is_some_and(special::unsupported_text) {
        return label("unsupported", body);
    }
    if content["com.beeper.view_limited"].is_object() || body.as_deref().is_some_and(special::view_once_text) {
        return label("view_once", body);
    }
    if content["fi.mau.signal.payment"].is_object() || content["fi.mau.signal.gift_badge"].is_object() {
        return system("payment", body);
    }
    if let Some(poll) = special::poll(content) {
        let question = poll["question"].as_str().map(str::to_string);
        return Shown { kind: "poll", body: question, poll: Some(poll), msgtype: Some(msgtype.to_string()), ..Default::default() };
    }
    if MEDIA_TYPES.contains(&msgtype) {
        // With a separate `filename`, a different `body` is a caption;
        // without one, `body` is the file name.
        let filename = content["filename"].as_str().filter(|f| !f.is_empty()).map(|f| cap(f, MAX_FILENAME));
        let (filename, caption, formatted) = match filename {
            Some(f) if body.as_deref().is_some_and(|b| !b.is_empty() && b != f) => (Some(f), body, formatted),
            Some(f) => (Some(f), None, None),
            None => (body.filter(|b| !b.is_empty()).map(|b| cap(&b, MAX_FILENAME)), None, None),
        };
        let contact = special::is_contact(content, filename.as_deref());
        return Shown { kind: "media", body: caption, formatted, msgtype: Some(msgtype.to_string()), filename, contact, ..Default::default() };
    }
    Shown { kind: "message", body: Some(body.unwrap_or_default()), formatted, msgtype: Some(msgtype.to_string()), ..Default::default() }
}

/// A timeline event (`{type, content, ...}`) as shown, or `None` for one
/// with nothing to show: reactions, member and other state, redactions,
/// redacted messages, edits (the edited message keeps its place), and an
/// `m.room.encrypted` event unless `utd` says it could not be decrypted.
pub fn event_shown(event: &Value, utd: bool) -> Option<Shown> {
    let content = &event["content"];
    let text = |v: &Value| v.as_str().filter(|b| !b.is_empty()).map(|b| cap(b, MAX_BODY));
    match event["type"].as_str()? {
        "m.room.message" if content["m.relates_to"]["rel_type"] == "m.replace" => None,
        "m.room.message" => message_shown(content),
        "m.sticker" => Some(Shown::kind("sticker", text(&content["body"]))),
        "m.poll.start" | "org.matrix.msc3381.poll.start" => {
            let q = &content["org.matrix.msc3381.poll.start"]["question"];
            let question = text(&q["org.matrix.msc1767.text"]).or_else(|| text(&q["body"])).or_else(|| text(&content["org.matrix.msc1767.text"]));
            Some(Shown { poll: super::special::poll(content), ..Shown::kind("poll", question) })
        }
        "m.call.invite" | "m.rtc.notification" | "org.matrix.msc4075.rtc.notification" | "m.call.notify" | "org.matrix.msc4075.call.notify" => {
            Some(Shown::kind("call", None))
        }
        "m.room.encrypted" if utd => Some(Shown::kind("utd", None)),
        _ => None,
    }
}

/// An edit (`m.replace`) as the message it makes: its `m.new_content`;
/// `None` for any other event.
pub fn edit_shown(event: &Value) -> Option<Shown> {
    let content = &event["content"];
    if event["type"] != "m.room.message" || content["m.relates_to"]["rel_type"] != "m.replace" {
        return None;
    }
    message_shown(&content["m.new_content"])
}

/// Per-client room facts shared by the routes and the sync handlers.
pub struct RoomMeta {
    client: Client,
    /// Internal mode: fetch room state from the homeserver when the synced
    /// state has no bridge event (sliding sync does not ask for it).
    fetch_bridge_state: bool,
    /// The configured bridges' bots.
    bots: Vec<String>,
    bridged: Mutex<HashMap<OwnedRoomId, RoomBridge>>,
    /// The bridge ghosts of the user's own network accounts (ghost → bridge
    /// id): messages they send from the phone come from these, and their
    /// name and picture stand for the user in that bridge's rooms.
    own_ghosts: Mutex<HashMap<String, String>>,
    /// More ghosts that are the user (see [`Self::learn_own`]): ghost →
    /// bridge id. Kept when the own ghosts are looked up again.
    own_aliases: Mutex<HashMap<String, String>>,
    /// The user's network logins by their ghost: ghost → login key
    /// (`whatsapp:46700000000`, see [`super::mute`]).
    own_logins: Mutex<HashMap<String, String>>,
    /// The bridges' management rooms as whoami names them: room → bridge
    /// id (see [`Self::bridge_room`]).
    management: Mutex<HashMap<String, String>>,
    /// Notification levels and snoozes of the rooms.
    pub mute: super::mute::Mute,
    /// Global profiles of senders whose room membership lacks a display name
    /// or avatar (a bridge ghost that joined before the bridge named it):
    /// when asked, and what came back (`None`: the lookup failed).
    profiles: Mutex<HashMap<String, (Instant, Option<Profile>)>>,
    /// The user's contacts, for names that are phone numbers and people
    /// linked to a contact.
    names: Option<std::sync::Arc<super::names::ContactNames>>,
    /// An external account: its homeserver's name (shown with its rooms).
    external: Option<String>,
    /// The configured bridges (internal mode, main account): only their
    /// bots and ghosts (and the user's own double puppet) mark messages and
    /// rooms (see [`Self::trusts_markers`]).
    bridges: Option<std::sync::Arc<super::bridges::BridgeLogins>>,
    /// The public demo: everyone on the internal homeserver is trusted
    /// (the seed's made-up bridged rooms; visitors cannot send raw content).
    trust_internal: bool,
    /// Rooms paged back for their last message: when, and what was found.
    paginated: Mutex<HashMap<OwnedRoomId, PaginatedSlot>>,
    /// How many rooms page back at once.
    paginating: tokio::sync::Semaphore,
    /// When each room's member list was last asked of the homeserver.
    members_asked: Mutex<HashMap<OwnedRoomId, Instant>>,
    /// Custom emoji reactions seen (Slack): `mxc://` key → `:shortcode:`.
    shortcodes: Mutex<HashMap<String, String>>,
}

impl RoomMeta {
    pub fn new(client: Client, fetch_bridge_state: bool, bots: Vec<String>, names: Option<std::sync::Arc<super::names::ContactNames>>) -> Self {
        Self {
            mute: super::mute::Mute::new(client.clone()),
            client,
            fetch_bridge_state,
            bots,
            bridged: Mutex::new(HashMap::new()),
            own_ghosts: Mutex::new(HashMap::new()),
            own_aliases: Mutex::new(HashMap::new()),
            own_logins: Mutex::new(HashMap::new()),
            management: Mutex::new(HashMap::new()),
            profiles: Mutex::new(HashMap::new()),
            names,
            external: None,
            bridges: None,
            trust_internal: false,
            paginated: Mutex::new(HashMap::new()),
            paginating: tokio::sync::Semaphore::new(LAST_PARALLEL),
            members_asked: Mutex::new(HashMap::new()),
            shortcodes: Mutex::new(HashMap::new()),
        }
    }

    /// Remember a custom emoji's shortcode (at most [`MAX_SHORTCODES`]).
    pub fn set_shortcode(&self, mxc: &str, code: &str) {
        let mut map = self.shortcodes.lock().unwrap();
        if map.len() >= MAX_SHORTCODES && !map.contains_key(mxc) {
            map.clear();
        }
        map.insert(mxc.to_string(), cap(code, 100));
    }

    /// A custom emoji's shortcode, if a reaction with it was seen.
    pub fn shortcode(&self, mxc: &str) -> Option<String> {
        self.shortcodes.lock().unwrap().get(mxc).cloned()
    }

    /// The rooms of an external account on `server`: network `matrix` unless
    /// bridged, and the account and server in each summary.
    pub fn external(mut self, server: String) -> Self {
        self.external = Some(server);
        self
    }

    /// The configured bridges whose markers count (see [`Self::trusts_markers`]).
    pub fn bridges(mut self, bridges: std::sync::Arc<super::bridges::BridgeLogins>) -> Self {
        self.bridges = Some(bridges);
        self
    }

    /// Trust every sender's markers on the internal homeserver (the demo).
    pub fn trust_internal(mut self) -> Self {
        self.trust_internal = true;
        self
    }

    /// Whether bridge markers (`com.beeper.*`, `fi.mau.*`: a per-message
    /// name and picture, a call or system line, `m.bridge` and the room's
    /// features) from `sender` count: a configured bridge's bot or ghost, or
    /// the user (their double puppet) on the internal homeserver. Never on an
    /// external account, where anyone in a room could send them.
    pub fn trusts_markers(&self, sender: &str) -> bool {
        let Some(b) = self.bridges.as_ref().filter(|_| self.external.is_none()) else { return false };
        self.trust_internal || b.bridge_of(sender).is_some() || self.client.user_id().is_some_and(|u| u.as_str() == sender)
    }

    /// `content` from `sender` without bridge markers unless they count.
    pub fn vet_content(&self, sender: &str, content: &mut Value) {
        if !self.trusts_markers(sender) {
            super::special::strip_markers(content);
        }
    }

    /// An event (`{sender, content, ...}`) without bridge markers unless
    /// its sender's count.
    pub fn vet_event(&self, event: &mut Value) {
        vet_event(event, &|s| self.trusts_markers(s));
    }

    /// Read the user's contacts and links again at the next name (a link
    /// was made or removed).
    pub async fn forget_names(&self) {
        if let Some(n) = &self.names {
            n.forget().await;
        }
    }

    /// The name of the contact the one other person of a chat with one is
    /// linked to, if they are (search hits keep the name a room had when
    /// indexed).
    pub async fn linked_room_name(&self, room: &Room) -> Option<String> {
        let names = self.names.as_ref()?;
        let who = self.chat_partner(room).await?;
        names.linked(who.as_str()).await
    }

    /// The name of the contact `who` is linked to, if any.
    pub async fn linked_name(&self, who: &str) -> Option<String> {
        self.names.as_ref()?.linked(who).await
    }

    /// The name a message shows for its sender: the contact they are linked
    /// to, else the message's own name (a Slack bot's, `profile`), else
    /// [`Self::sender_name`].
    pub async fn message_sender_name(&self, room: &Room, sender: &str, profile: Option<String>) -> String {
        if let Some(n) = self.linked_name(sender).await {
            return n;
        }
        match profile {
            Some(n) => n,
            None => self.sender_name(room, sender).await,
        }
    }

    /// A person's or room's name, or the user's contact name for it when it
    /// is a phone number (see [`super::names`]). WhatsApp's " (WA)" suffix
    /// goes: ghosts named before the stack dropped it keep it until the
    /// bridge syncs them again.
    pub async fn contact_name(&self, name: String, who: Option<&str>) -> String {
        let name = match name.strip_suffix(" (WA)") {
            Some(n) if !n.trim().is_empty() => n.to_string(),
            _ => name,
        };
        match &self.names {
            Some(n) => n.resolve(name, who).await,
            None => name,
        }
    }

    /// The room's name as the chat list shows it: its `m.room.name`, else
    /// (no alias either, as in a bridge's group DM) the other people's names
    /// (see [`Self::members_name`]), else the SDK's computed name.
    pub async fn room_name(&self, room: &Room) -> Option<String> {
        let named = room.name().is_some_and(|n| !n.trim().is_empty()) || room.canonical_alias().is_some();
        if !named && let Some(n) = self.members_name(room).await {
            return Some(n);
        }
        let name = room.cached_display_name()?.to_string();
        // A phone-number name becomes a contact name only through the one
        // person the room is a chat with (see [`super::names`]): never on
        // the name's say-so alone.
        let who = self.chat_partner(room).await;
        Some(self.contact_name(name, who.as_ref().map(|u| u.as_str())).await)
    }

    /// The one other person (not the user, not a bridge bot) of a direct
    /// chat: its direct target, else its only hero. `None` for groups.
    async fn chat_partner(&self, room: &Room) -> Option<matrix_sdk::ruma::OwnedUserId> {
        let bots = self.bots_of(room).await;
        let skip = |u: &UserId| self.is_own(u.as_str()) || bots.iter().any(|b| b == u.as_str());
        let targets: Vec<_> = room.direct_targets().into_iter().filter_map(|t| t.into_user_id()).filter(|u| !skip(u)).collect();
        let people = if targets.is_empty() {
            room.heroes().await.into_iter().map(|h| h.user_id).filter(|u| !skip(u)).collect()
        } else {
            targets
        };
        match people.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The people the user has a direct chat with (the one other person of
    /// each joined room that has one), with their name as the network gives
    /// it (never a contact's) and the network: what Contacts → Duplicates
    /// suggests links for ([`crate::contacts::chat_suggest`]). Members are
    /// not loaded; a name the store lacks comes from the global profile.
    pub async fn chat_people(&self) -> Vec<crate::contacts::chat_suggest::ChatPerson> {
        let mut out: Vec<crate::contacts::chat_suggest::ChatPerson> = Vec::new();
        let mut seen: HashSet<OwnedUserId> = HashSet::new();
        for room in self.client.joined_rooms() {
            let Some(id) = self.chat_partner(&room).await else { continue };
            if !seen.insert(id.clone()) {
                continue;
            }
            let member = room.get_member_no_sync(&id).await.ok().flatten();
            let mut name = member.as_ref().and_then(|m| m.display_name()).filter(|n| !n.trim().is_empty()).map(str::to_string);
            if name.is_none() {
                name = self.profile_name(&id).await;
            }
            let name = name.unwrap_or_else(|| id.localpart().to_string());
            let name = match name.strip_suffix(" (WA)") {
                Some(n) if !n.trim().is_empty() => n.to_string(),
                _ => name,
            };
            let avatar = member.as_ref().and_then(|m| m.avatar_url()).and_then(|u| self.avatar_url(u.as_str()));
            let network = self.network(&room).await.unwrap_or_else(|| "matrix".to_string());
            out.push(crate::contacts::chat_suggest::ChatPerson { user_id: id.to_string(), name, network, avatar });
        }
        out
    }

    /// A person's name in a room for a room title: `hint` (their membership's
    /// name as the room summary has it), else their membership's, else their
    /// global profile's, else their Matrix ID's local part; as a contact name
    /// when it is a phone number. Never loads the room's members.
    async fn person_name(&self, room: &Room, id: &UserId, hint: Option<&str>) -> String {
        let mut name = hint.filter(|n| !n.trim().is_empty()).map(str::to_string);
        if name.is_none()
            && let Ok(Some(m)) = room.get_member_no_sync(id).await
        {
            name = m.display_name().filter(|n| !n.trim().is_empty()).map(str::to_string);
        }
        if name.is_none() {
            name = self.profile_name(id).await;
        }
        self.contact_name(name.unwrap_or_else(|| id.localpart().to_string()), Some(id.as_str())).await
    }

    /// An unnamed room's title from its other members (not the user, not
    /// bridge bots): up to [`TITLE_NAMES`] names, and `+N` for the rest
    /// (language-neutral; also used in push notifications). `None` without
    /// anyone to name.
    async fn members_name(&self, room: &Room) -> Option<String> {
        let bots = self.bots_of(room).await;
        let skip = |u: &UserId| self.is_own(u.as_str()) || bots.iter().any(|b| b == u.as_str());
        let mut people: Vec<(matrix_sdk::ruma::OwnedUserId, Option<String>)> =
            room.heroes().await.into_iter().filter(|h| !skip(&h.user_id)).map(|h| (h.user_id, h.display_name)).collect();
        if people.is_empty() {
            let mut targets: Vec<_> = room.direct_targets().into_iter().filter_map(|t| t.into_user_id()).filter(|u| !skip(u)).collect();
            targets.sort();
            people = targets.into_iter().map(|u| (u, None)).collect();
        }
        if people.is_empty() {
            return None;
        }
        let mut names = Vec::new();
        for (id, hint) in people.iter().take(TITLE_NAMES) {
            names.push(self.person_name(room, id, hint.as_deref()).await);
        }
        let others_total = room.joined_members_count().saturating_sub(1 + self.bots_joined(room, &bots).await).max(people.len() as u64);
        Some(title_from_names(&names, others_total))
    }

    /// How many of `bots` are joined to the room (as far as the store knows;
    /// a bridged room whose bot it does not know counts one).
    async fn bots_joined(&self, room: &Room, bots: &[String]) -> u64 {
        let (mut joined, mut known) = (0, false);
        for b in bots {
            let Ok(id) = <&UserId>::try_from(b.as_str()) else { continue };
            if let Ok(Some(m)) = room.get_member_no_sync(id).await {
                known = true;
                if *m.membership() == MembershipState::Join {
                    joined += 1;
                }
            }
        }
        if !known && self.bridge(room).await.info.is_some() { 1 } else { joined }
    }

    /// Have the room's next `members()` ask the homeserver for the member
    /// list again, at most once per [`MEMBERS_REFRESH`]: the store can keep a
    /// member as invited after they joined (seen with a ghost invited
    /// together with the user and joining afterwards).
    pub fn refresh_members(&self, room: &Room) {
        let mut asked = self.members_asked.lock().unwrap();
        let due = asked.get(room.room_id()).is_none_or(|t| t.elapsed() >= MEMBERS_REFRESH);
        if due {
            asked.insert(room.room_id().to_owned(), Instant::now());
            room.mark_members_missing();
        }
    }

    pub fn set_own_ghosts(&self, ghosts: HashMap<String, String>) {
        *self.own_ghosts.lock().unwrap() = ghosts;
    }

    pub fn set_own_logins(&self, logins: HashMap<String, String>) {
        *self.own_logins.lock().unwrap() = logins;
    }

    /// The bridges' management rooms from whoami (room id → bridge id).
    pub fn set_management_rooms(&self, rooms: HashMap<String, String>) {
        *self.management.lock().unwrap() = rooms;
    }

    /// The bridge whose management room this is, if it is one: the room
    /// with a configured bridge's bot where its notices ("State update for
    /// …: CONNECTED") and commands go. Not a chat: it stays out of the chat
    /// list, the counts, notifications and search (Settings → Chat shows
    /// the logins' state and opens it). Whoami names it; else it is a room
    /// of the main account on the internal homeserver without `m.bridge`
    /// whose one other member is a configured bridge's bot. Never one with
    /// more than two members (whoami's or not), nor one whose bridge state
    /// could not be read: a portal whose ghost left is not hidden, nor its
    /// search history dropped, on a passing failure.
    pub async fn bridge_room(&self, room: &Room) -> Option<String> {
        let bridges = self.bridges.as_ref().filter(|_| self.external.is_none())?;
        if room.joined_members_count() > 2 {
            return None;
        }
        let named = self.management.lock().unwrap().get(room.room_id().as_str()).cloned();
        if named.is_some() {
            return named;
        }
        if super::boards::is_board(room) {
            return None;
        }
        let targets: Vec<OwnedUserId> = room.direct_targets().into_iter().filter_map(|t| t.into_user_id()).collect();
        let heroes: Vec<OwnedUserId> = room.heroes().await.into_iter().map(|h| h.user_id).collect();
        let mut bot_of = None;
        for cfg in bridges.configs() {
            let Ok(bot) = <&UserId>::try_from(cfg.bot_mxid.as_str()) else { continue };
            let joined = match room.get_member_no_sync(bot).await {
                Ok(Some(m)) => *m.membership() == MembershipState::Join,
                // Members not loaded: the room's summary says who is in it.
                _ => targets.iter().any(|t| t == bot) || heroes.iter().any(|h| h == bot),
            };
            if joined {
                bot_of = Some(cfg.id.clone());
                break;
            }
        }
        let others: Vec<&OwnedUserId> = targets.iter().chain(heroes.iter()).filter(|u| !self.is_own(u.as_str())).collect();
        let only_bot = others.iter().all(|u| bridges.bridge_of(u.as_str()).is_some_and(|b| b.bot_mxid == u.as_str()));
        let bot_of = bot_of.filter(|_| only_bot)?;
        // A portal (it has `m.bridge`) is a chat, even with the bot alone in
        // it; so is a room whose state could not be read (it may be one).
        let state = self.bridge(room).await;
        if !state.known || state.info.is_some() {
            return None;
        }
        Some(bot_of)
    }

    /// The user's network logins a bridged room is in, as login keys
    /// (`whatsapp:46700000000`, lower case): the portal's receiver when the
    /// bridge names one; else the only login on that network; else those
    /// whose own ghost is a member. Empty for rooms not bridged, or when
    /// nothing tells (a group shared by two logins, double puppeted).
    pub async fn logins(&self, room: &Room) -> Vec<String> {
        let Some(info) = self.bridge(room).await.info else { return Vec::new() };
        if let Some(r) = &info.receiver {
            return vec![super::mute::login_key(&info.network, r)];
        }
        let prefix = format!("{}:", info.network);
        let mine: Vec<(String, String)> =
            self.own_logins.lock().unwrap().iter().filter(|(_, k)| k.starts_with(&prefix)).map(|(g, k)| (g.clone(), k.clone())).collect();
        if let [(_, one)] = mine.as_slice() {
            return vec![one.clone()];
        }
        let mut out = Vec::new();
        for (ghost, key) in mine {
            let Ok(id) = UserId::parse(ghost.as_str()) else { continue };
            if let Ok(Some(m)) = room.get_member_no_sync(&id).await
                && *m.membership() == MembershipState::Join
            {
                out.push(key);
            }
        }
        out.sort();
        out
    }

    /// Whether a sender is the user: their Matrix ID or one of their ghosts.
    pub fn is_own(&self, sender: &str) -> bool {
        self.client.user_id().is_some_and(|u| u.as_str() == sender)
            || self.own_ghosts.lock().unwrap().contains_key(sender)
            || self.own_aliases.lock().unwrap().contains_key(sender)
    }

    /// WhatsApp names a user both by phone number and by a LID (`lid-…`),
    /// and whoami gives only the number: the user's messages the bridge
    /// sends without double puppeting (history fetched at login) come from
    /// the LID ghost. A LID ghost of the same bridge with the user's own
    /// ghost's name and picture (the picture's `mxc://` is per WhatsApp
    /// photo) is the user too. Profiles are cached, so this is cheap to
    /// call for every sender.
    pub async fn learn_own(&self, sender: &str) {
        let Some((local, server)) = sender.strip_prefix('@').and_then(|s| s.split_once(':')) else { return };
        let Some((prefix, rest)) = local.split_once('_') else { return };
        if !rest.starts_with("lid-") || self.is_own(sender) {
            return;
        }
        let mine: Vec<(String, String)> = self
            .own_ghosts
            .lock()
            .unwrap()
            .iter()
            .filter(|(g, _)| g.starts_with(&format!("@{prefix}_")) && g.ends_with(&format!(":{server}")))
            .map(|(g, b)| (g.clone(), b.clone()))
            .collect();
        if mine.is_empty() {
            return;
        }
        let Ok(id) = UserId::parse(sender) else { return };
        let Some(theirs) = self.profile(&id).await.filter(|p| p.name.is_some() && p.avatar.is_some()) else { return };
        for (ghost, bridge) in mine {
            let Ok(gid) = UserId::parse(ghost.as_str()) else { continue };
            if self.profile(&gid).await.is_some_and(|p| p.name == theirs.name && p.avatar == theirs.avatar) {
                self.own_aliases.lock().unwrap().insert(sender.to_string(), bridge);
                return;
            }
        }
    }

    /// The user's own ghost on a bridged room's network, whose name and
    /// picture are the user's there (the Matrix account itself has neither
    /// from the networks): the only one for that bridge, or with several
    /// logins (two Slack workspaces) the one in the room. `None` when the
    /// sender is not the user's Matrix account or nothing fits.
    async fn own_ghost_in(&self, room: &Room, sender: &str) -> Option<OwnedUserId> {
        if self.client.user_id().is_none_or(|u| u.as_str() != sender) {
            return None;
        }
        let info = self.bridge(room).await.info?;
        let network = info.network.clone();
        let candidates: Vec<String> = self
            .own_ghosts
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, bridge)| **bridge == network)
            .map(|(g, _)| g.clone())
            .collect();
        let ids: Vec<OwnedUserId> = candidates.iter().filter_map(|g| UserId::parse(g.as_str()).ok()).collect();
        if let [one] = ids.as_slice() {
            return Some(one.clone());
        }
        // Several logins on this network: the one the portal names, else the one of the same
        // workspace (Slack's logins and chats share their team ID: `T0123-U…` and `T0123-C…`).
        // Membership cannot tell when double puppeted (the user's own ghost is never in the room).
        if let Some(pick) = pick_own_ghost(&ids, info.receiver.as_deref(), info.channel.as_deref()) {
            return Some(pick);
        }
        for id in ids {
            if let Ok(Some(_)) = room.get_member_no_sync(&id).await {
                return Some(id);
            }
        }
        None
    }

    /// The user's name and picture (`mxc://`) on a bridged room's network,
    /// from their own ghost (see [`Self::own_ghost_in`]).
    async fn own_network_profile(&self, room: &Room, sender: &str) -> Option<Profile> {
        let ghost = self.own_ghost_in(room, sender).await?;
        self.profile(&ghost).await
    }

    /// The sender's display name in the room, else their Matrix ID. Members
    /// are loaded lazily: a sender the store does not know yet makes the
    /// room's member list load once.
    pub async fn sender_name(&self, room: &Room, sender: &str) -> String {
        let Ok(id) = <&UserId>::try_from(sender) else { return sender.to_string() };
        // The user in a bridged room: their name on that network.
        if let Some(name) = self.own_network_profile(room, sender).await.and_then(|p| p.name) {
            return name;
        }
        let member = match room.get_member_no_sync(id).await {
            Ok(Some(m)) => Some(m),
            _ => super::timing::homeserver("members", room.get_member(id)).await.ok().flatten(),
        };
        let name = match member.and_then(|m| m.display_name().map(str::to_string)) {
            Some(n) => n,
            None => self.profile_name(id).await.unwrap_or_else(|| sender.to_string()),
        };
        self.contact_name(name, Some(sender)).await
    }

    /// The sender's global display name: a bridge ghost can join a room
    /// before the bridge sets its name, and the homeserver need not copy the
    /// later name into the room.
    async fn profile_name(&self, id: &UserId) -> Option<String> {
        self.profile(id).await.and_then(|p| p.name)
    }

    /// The sender's global profile, asked at most once per [`PROFILE_TTL`]
    /// (a failed lookup, or a profile without a name or picture, again after
    /// [`PROFILE_RETRY`]).
    async fn profile(&self, id: &UserId) -> Option<Profile> {
        if let Some((at, known)) = self.profiles.lock().unwrap().get(id.as_str()) {
            // A profile without a name or picture may get them soon (a ghost
            // the bridge has not filled in yet): asked again sooner.
            let complete = known.as_ref().is_some_and(|p| p.name.is_some() && p.avatar.is_some());
            let ttl = if complete { PROFILE_TTL } else { PROFILE_RETRY };
            if at.elapsed() < ttl {
                return known.clone();
            }
        }
        let profile = match super::timing::homeserver("profile", self.client.account().fetch_user_profile_of(id)).await {
            Ok(p) => {
                let field = |k: &str| p.get(k).and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.is_empty());
                Some(Profile { name: field("displayname"), avatar: field("avatar_url") })
            }
            Err(e) => {
                tracing::debug!(error = %e, "Matrix: profile lookup");
                None
            }
        };
        self.profiles.lock().unwrap().insert(id.as_str().to_string(), (Instant::now(), profile.clone()));
        profile
    }

    /// The account this client is, as the web app names it.
    pub fn account(&self) -> &'static str {
        if self.external.is_some() { "external" } else { "main" }
    }

    /// The Rave URL (under `/api`) of an avatar `mxc://` URI of this
    /// account, or `None` for one that is not a valid `mxc://` URI. The web
    /// app adds `&size=`.
    pub fn avatar_url(&self, mxc: &str) -> Option<String> {
        avatar_path(self.account(), mxc)
    }

    /// A member's avatar `mxc://` URI: their room membership's, else (a
    /// ghost that joined before the bridge set its picture) their global
    /// profile's. Members are loaded lazily as in [`Self::sender_name`].
    async fn member_avatar_mxc(&self, room: &Room, id: &UserId) -> Option<String> {
        let member = match room.get_member_no_sync(id).await {
            Ok(Some(m)) => Some(m),
            _ => super::timing::homeserver("members", room.get_member(id)).await.ok().flatten(),
        };
        match member.as_ref().and_then(|m| m.avatar_url()) {
            Some(u) => Some(u.to_string()),
            None => self.profile(id).await.and_then(|p| p.avatar),
        }
    }

    /// The user's global profile: `(display name, avatar mxc://)`, or
    /// `None` when it could not be fetched. Remembered as [`Self::profile`].
    pub async fn global_profile(&self, id: &UserId) -> Option<(Option<String>, Option<String>)> {
        self.profile(id).await.map(|p| (p.name, p.avatar))
    }

    /// The sender's avatar `mxc://` URI (their picture in the room, else in
    /// their profile), or `None` when they have none.
    pub async fn sender_avatar_mxc(&self, room: &Room, sender: &str) -> Option<String> {
        let id = <&UserId>::try_from(sender).ok()?;
        self.member_avatar_mxc(room, id).await.filter(|m| valid_mxc(m))
    }

    /// The sender's avatar as a Rave URL (see [`Self::avatar_url`]), or
    /// `None` when they have none.
    pub async fn sender_avatar(&self, room: &Room, sender: &str) -> Option<String> {
        let id = <&UserId>::try_from(sender).ok()?;
        // The user in a bridged room: their picture on that network.
        if let Some(avatar) = self.own_network_profile(room, sender).await.and_then(|p| p.avatar) {
            return self.avatar_url(&avatar);
        }
        self.avatar_url(&self.member_avatar_mxc(room, id).await?)
    }

    /// A room's avatar as a Rave URL: its own (`m.room.avatar`), else for a
    /// chat with one person (not a group) that person's: the direct target,
    /// else the first room hero that is neither the user nor a bridge bot.
    pub async fn room_avatar(&self, room: &Room, group: bool) -> Option<String> {
        if let Some(u) = room.avatar_url() {
            return self.avatar_url(u.as_str());
        }
        if group {
            return None;
        }
        let bots = self.bots_of(room).await;
        let skip = |u: &UserId| self.is_own(u.as_str()) || bots.iter().any(|b| b == u.as_str());
        let mut targets: Vec<_> = room.direct_targets().into_iter().filter_map(|t| t.into_user_id()).filter(|u| !skip(u)).collect();
        targets.sort();
        let heroes = room.heroes().await;
        if let Some(id) = targets.first() {
            if let Some(h) = heroes.iter().find(|h| &h.user_id == id)
                && let Some(u) = &h.avatar_url
            {
                return self.avatar_url(u.as_str());
            }
            return self.avatar_url(&self.member_avatar_mxc(room, id).await?);
        }
        let hero = heroes.into_iter().find(|h| !skip(&h.user_id))?;
        match hero.avatar_url {
            Some(u) => self.avatar_url(u.as_str()),
            None => self.avatar_url(&self.member_avatar_mxc(room, &hero.user_id).await?),
        }
    }

    /// The room's bridge state, from the synced state, else (internal mode)
    /// from the homeserver; remembered for the run.
    async fn bridge(&self, room: &Room) -> RoomBridge {
        if let Some(b) = self.bridged.lock().unwrap().get(room.room_id()) {
            return b.clone();
        }
        let mut found = RoomBridge::default();
        let types = BRIDGE_STATE_TYPES.iter().chain(std::iter::once(&FEATURES_STATE_TYPE));
        for t in types {
            for raw in room.get_state_events(StateEventType::from(*t)).await.unwrap_or_default() {
                let json = match &raw {
                    RawAnySyncOrStrippedState::Sync(r) => r.json().get(),
                    RawAnySyncOrStrippedState::Stripped(r) => r.json().get(),
                };
                if !self.state_trusted(json) {
                    continue;
                }
                found.info = found.info.or_else(|| bridge_info(json));
                found.features = found.features.or_else(|| features(json));
            }
        }
        let mut known = found.info.is_some() || !self.fetch_bridge_state;
        if found.info.is_none() && self.fetch_bridge_state {
            match super::timing::homeserver("state", self.client.send(get_state_events::v3::Request::new(room.room_id().to_owned()))).await {
                Ok(resp) => {
                    for r in resp.room_state.iter().map(|r| r.json().get()).filter(|j| self.state_trusted(j)) {
                        found.info = found.info.or_else(|| bridge_info(r));
                        found.features = found.features.or_else(|| features(r));
                    }
                    known = true;
                }
                Err(e) => tracing::debug!(error = %e, "Matrix: room state for the network"),
            }
        }
        found.known = known;
        if known {
            self.bridged.lock().unwrap().insert(room.room_id().to_owned(), found.clone());
        }
        found
    }

    /// Whether a bridge state event (`m.bridge`, room features) counts: set
    /// by a configured bridge (see [`Self::trusts_markers`]), so that a room
    /// admin cannot relabel a room or turn its actions off.
    fn state_trusted(&self, event_json: &str) -> bool {
        serde_json::from_str::<Value>(event_json).ok().and_then(|v| v["sender"].as_str().map(|s| self.trusts_markers(s))).unwrap_or(false)
    }

    /// The bridge's `com.beeper.room_features` content for a room, or `None`.
    pub async fn features(&self, room: &Room) -> Option<Value> {
        self.bridge(room).await.features
    }

    /// The bridge's room type (`dm`, `group_dm`, ...), if it gives one.
    pub async fn room_type(&self, room: &Room) -> Option<String> {
        self.bridge(room).await.info.and_then(|i| i.room_type)
    }

    /// The network a room is bridged to (`whatsapp`, ...); `matrix` for a
    /// plain room of an external account, else `None`.
    pub async fn network(&self, room: &Room) -> Option<String> {
        let bridged = self.bridge(room).await.info.map(|i| i.network);
        bridged.or_else(|| self.external.as_ref().map(|_| "matrix".to_string()))
    }

    /// The last event the chat list can show (see [`event_shown`]) and when
    /// it was sent: the SDK's latest event when it is one, else the newest
    /// such event in the room's loaded events (the SDK's choice can be the
    /// user's own join), else one found by a short back-pagination. The time
    /// is the event's `origin_server_ts` (for bridged history the time on the
    /// network), never that of state events after it; `None` for a room with
    /// no message, which goes to the end of the list without a time.
    async fn last(&self, user: &str, room: &Room, history: Option<&super::history::Visibility>) -> Option<(Value, u64)> {
        let latest = match room.latest_event() {
            LatestEventValue::Remote(ev) => {
                let mut v: Value = ev.raw().deserialize_as().unwrap_or_default();
                self.vet_event(&mut v);
                let shown = if history.is_none() {
                    event_shown(&v, ev.kind.is_utd()).or_else(|| edit_shown(&v))
                } else {
                    super::history::visible(history, v["event_id"].as_str())
                        .then(|| event_shown(&v, ev.kind.is_utd())).flatten()
                };
                let ts = v["origin_server_ts"].as_u64();
                let relation = &v["content"]["m.relates_to"];
                let id = if relation["rel_type"] == "m.replace" { &relation["event_id"] } else { &v["event_id"] };
                v["sender"].as_str().map(|s| (s.to_string(), v["type"].clone(), id.clone())).zip(shown).zip(ts)
            }
            LatestEventValue::LocalIsSending(l) | LatestEventValue::LocalCannotBeSent(l) | LatestEventValue::LocalHasBeenSent { value: l, .. } if history.is_none() => {
                let (raw, t) = l.content.raw();
                let content: Value = raw.deserialize_as().unwrap_or_default();
                let v = json!({ "type": t, "content": content });
                let shown = event_shown(&v, false).or_else(|| edit_shown(&v));
                self.client.user_id().map(|u| (u.to_string(), json!(t), Value::Null)).zip(shown).zip(Some(u64::from(l.timestamp.0)))
            }
            _ => None,
        };
        let (((sender, etype, event_id), shown), ts) = match latest {
            Some(l) => l,
            None => match self.last_loaded(user, room, history).await {
                Some(l) => l,
                None => match history {
                    None => self.last_paginated(room).await?,
                    Some(history) => {
                        let id = <&matrix_sdk::ruma::EventId>::try_from(history.latest.as_deref()?).ok()?;
                        let event = super::timing::homeserver("event", tokio::time::timeout(LAST_PAGINATION_TIMEOUT, room.load_or_fetch_event(id, None))).await.ok()?.ok()?;
                        found(&event, &|sender| self.trusts_markers(sender))?
                    }
                },
            },
        };
        // A bridge's notice that says what it is only in its text (see
        // `special::bridged_notice`); a bot's own name (Slack).
        let shown = if self.bridge(room).await.info.is_some() { super::special::bridged_notice(shown) } else { shown };
        let mut v = shown.to_json();
        let name = match shown.profile.and_then(|p| p.name) {
            Some(n) => n,
            None => self.sender_name(room, &sender).await,
        };
        v["sender_name"] = json!(name);
        self.learn_own(&sender).await;
        v["own"] = json!(self.is_own(&sender));
        v["type"] = etype;
        v["event_id"] = event_id;
        v["sender"] = json!(sender);
        Some((v, ts))
    }

    /// The newest showable event among the room's events in memory.
    async fn last_loaded(&self, user: &str, room: &Room, history: Option<&super::history::Visibility>) -> Option<Found> {
        let (cache, _handles) = self.client.event_cache()?.room(room.room_id()).await.ok()?;
        // Newest first: the first edit seen for a message takes precedence.
        let mut edits = HashMap::new();
        let (original, edit) = cache.rfind_map_event_in_memory_by(|ev| {
            let mut v: Value = ev.raw().deserialize_as().ok()?;
            self.vet_event(&mut v);
            let id = v["event_id"].as_str()?;
            if let (Some(target), Some(shown)) = (v["content"]["m.relates_to"]["event_id"].as_str(), edit_shown(&v)) {
                if super::history::visible(history, Some(target)) {
                    edits.entry(target.to_string()).or_insert_with(|| (id.to_string(), shown));
                }
                return None;
            }
            if !super::history::visible(history, Some(id)) { return None }
            let head = found(ev, &|sender| self.trusts_markers(sender))?;
            Some((head, edits.remove(id)))
        }).await.ok().flatten()?;
        if let Some((id, shown)) = edit
            && (history.is_none() || super::history::known(user, room, &id).await.unwrap_or(false))
        {
            return Some(((original.0.0, shown), original.1));
        }
        Some(original)
    }

    /// A room whose loaded events show nothing (the room list syncs only its
    /// last event, often a bridge's state change after the history it
    /// copied): page back a little, at most [`LAST_PAGES`] pages of
    /// [`LAST_PAGE`] events, a few rooms at a time. What it finds is kept
    /// (the event cache may drop loaded events again); a room where nothing
    /// was found is tried again after [`LAST_RETRY`]. A second caller for the
    /// same room waits for the first, so no summary goes out without it.
    async fn last_paginated(&self, room: &Room) -> Option<Found> {
        let slot = self.paginated.lock().unwrap().entry(room.room_id().to_owned()).or_default().clone();
        let mut slot = slot.lock().await;
        match &*slot {
            Some((_, Some(f))) => return Some(f.clone()),
            Some((t, None)) if t.elapsed() < LAST_RETRY => return None,
            _ => {}
        }
        let f = self.paginate_for_last(room).await;
        *slot = Some((Instant::now(), f.clone()));
        f
    }

    async fn paginate_for_last(&self, room: &Room) -> Option<Found> {
        let _permit = super::timing::phase("pagination_queue", self.paginating.acquire()).await.ok()?;
        let (cache, _handles) = self.client.event_cache()?.room(room.room_id()).await.ok()?;
        let pagination = cache.pagination();
        let pages = async {
            for _ in 0..LAST_PAGES {
                let outcome = match super::timing::homeserver("messages", pagination.run_backwards_once(LAST_PAGE)).await {
                    Ok(o) => o,
                    Err(e) => {
                        tracing::debug!(error = %e, "Matrix: back-pagination for the last message");
                        return None;
                    }
                };
                // Newest first.
                if let Some(f) = outcome.events.iter().find_map(|e| found(e, &|s| self.trusts_markers(s))) {
                    return Some(f);
                }
                if outcome.reached_start {
                    return None;
                }
            }
            None
        };
        tokio::time::timeout(LAST_PAGINATION_TIMEOUT, pages).await.ok().flatten()
    }

    /// The bot of the bridge a room is bridged by, when its `m.bridge`
    /// state names one.
    pub async fn bridge_bot(&self, room: &Room) -> Option<String> {
        self.bridge(room).await.info.and_then(|i| i.bot)
    }

    /// The bridge bots that may be in a room: the configured ones and the
    /// room's own bridge's.
    pub async fn bots_of(&self, room: &Room) -> Vec<String> {
        let mut bots = self.bots.clone();
        if let Some(b) = self.bridge(room).await.info.and_then(|i| i.bot)
            && !bots.contains(&b)
        {
            bots.push(b);
        }
        bots
    }

    /// Metadata still available from a previously disconnected bridge portal.
    pub async fn left_bridge_history(&self, room: &Room) -> Option<Value> {
        if super::boards::is_board(room) || self.bridge_room(room).await.is_some() {
            return None;
        }
        let info = self.bridge(room).await.info?;
        Some(json!({
            "id": room.room_id().as_str(),
            "name": self.room_name(room).await,
            "network": info.network,
            "history_receiver": info.receiver,
            "is_group": info.room_type.as_deref() != Some("dm"),
        }))
    }

    /// Apply the same history boundary to individual live updates as to GET /rooms.
    pub async fn visible_summary(&self, user: &str, room: &Room) -> Option<Value> {
        let identity = self.client.user_id()?.to_string();
        let histories = match super::history::rooms(user, &self.client, Some(room.room_id().to_string())).await {
            Ok(histories) => histories,
            Err(error) => {
                tracing::warn!(%error, "Chat: could not read room visibility");
                return None;
            }
        };
        let summary = self.summary(user, room, histories.get(room.room_id().as_str())).await;
        match crate::routes::chat_history::observe(user, identity, self.account(), vec![summary]).await {
            Ok(mut summaries) => summaries.pop(),
            Err(error) => {
                tracing::warn!(%error, "Chat: could not record room metadata");
                None
            }
        }
    }

    /// Whether a room is a group conversation, as the chat list says
    /// (`is_group`).
    pub async fn room_is_group(&self, room: &Room) -> bool {
        let bridge = self.bridge(room).await;
        let direct = room.is_direct().await.unwrap_or(false);
        self.group_of(room, &bridge, direct).await
    }

    async fn group_of(&self, room: &Room, bridge: &RoomBridge, direct: bool) -> bool {
        let mut bots: Vec<&str> = self.bots.iter().map(String::as_str).collect();
        if let Some(b) = bridge.info.as_ref().and_then(|i| i.bot.as_deref())
            && !bots.contains(&b)
        {
            bots.push(b);
        }
        let mut bots_joined = 0;
        let mut bot_known = false;
        for b in bots {
            let Ok(id) = <&UserId>::try_from(b) else { continue };
            if let Ok(Some(m)) = room.get_member_no_sync(id).await {
                bot_known = true;
                if *m.membership() == MembershipState::Join {
                    bots_joined += 1;
                }
            }
        }
        // Members are loaded lazily: a bridged room whose bot is not known
        // here has it joined all the same.
        if !bot_known && bridge.info.is_some() {
            bots_joined = 1;
        }
        let room_type = bridge.info.as_ref().and_then(|i| i.room_type.as_deref());
        is_group(room_type, direct, room.name().is_some_and(|n| !n.is_empty()), room.joined_members_count(), bots_joined)
    }

    /// The room as `/api/chat/rooms` and `ChatRoomUpdate` give it.
    pub async fn summary(&self, user: &str, room: &Room, history: Option<&super::history::Visibility>) -> Value {
        let bridge = self.bridge(room).await;
        let direct = room.is_direct().await.unwrap_or(false);
        let group = self.group_of(room, &bridge, direct).await;
        let (last, ts) = self.last(user, room, history).await.unzip();
        let (notify, notify_custom) = self.mute.level(room).await;
        json!({
            "id": room.room_id().as_str(),
            "name": self.room_name(room).await,
            "encrypted": room.latest_encryption_state().await.map(|s| s.is_encrypted()).unwrap_or(false),
            "direct": direct,
            "is_group": group,
            // The one other person of a chat with one (their Matrix ID), for
            // its menu's Link to contact; null in groups.
            "partner": if group { None } else { self.chat_partner(room).await.map(|u| u.to_string()) },
            // The bridged network (`whatsapp`, `signal`, ...); `matrix` for an
            // external account's own rooms, null for the internal account's.
            "network": bridge.info.as_ref().map(|i| i.network.as_str()).or(self.external.as_ref().map(|_| "matrix")),
            "account": if self.external.is_some() { "external" } else { "main" },
            "homeserver": self.external,
            "unread": room.num_unread_messages(),
            "notifications": room.num_unread_notifications(),
            // The notification level (`all`, `mentions`, `off`; Matrix push
            // rules, `off` while snoozed), whether it is the user's own for
            // the room, and until when it is snoozed (ms, else null). `muted`
            // (`off`) for older web apps. Low priority, `off` and muted
            // networks or logins are left out of the Chat icon's count
            // (`crate::unread_badge::chat_room_badge`).
            "notify": notify.as_str(),
            "notify_custom": notify_custom,
            "snoozed_until": self.mute.snoozed_until(room.room_id()),
            "muted": notify == super::mute::Level::Off,
            // When it was muted in Rave (ms), while it is: the list keeps it
            // there instead of moving it up with new messages.
            "muted_since": if notify == super::mute::Level::Off { super::mute::muted_since(room).await } else { None },
            "logins": self.logins(room).await,
            "history_receiver": bridge.info.as_ref().and_then(|i| i.receiver.as_deref()),
            "low_priority": room.is_low_priority(),
            // Marked unread by the user (here or in another client).
            "marked_unread": room.is_marked_unread(),
            // When the last message was sent (see `last`); null without one.
            "ts": ts,
            "last": last,
            // A Rave URL (under /api) of the room's or the other person's
            // picture, or null.
            "avatar": self.room_avatar(room, group).await,
            "features": bridge.features,
            // A bridge's management room (its bridge id), else null: kept
            // apart from the chats (`bridge_rooms` in `/rooms`).
            "bridge_room": self.bridge_room(room).await,
        })
    }
}

/// Names in a title made from a room's members.
const TITLE_NAMES: usize = 3;

/// `Anna, Bo, Carl` for up to [`TITLE_NAMES`] of `total` people, `+N` for
/// the rest (`Anna, Bo, Carl +2`).
pub fn title_from_names(names: &[String], total: u64) -> String {
    let shown = &names[..names.len().min(TITLE_NAMES)];
    let rest = total.saturating_sub(shown.len() as u64);
    let list = shown.join(", ");
    if rest > 0 { format!("{list} +{rest}") } else { list }
}

/// A user's global profile: display name and avatar `mxc://` URI.
#[derive(Debug, Clone, Default)]
struct Profile {
    name: Option<String>,
    avatar: Option<String>,
}

/// `/chat/avatar?account=…&mxc=…` (a path under `/api`) for a valid
/// `mxc://` URI of at most [`MAX_MXC`] bytes, else `None`.
pub fn avatar_path(account: &str, mxc: &str) -> Option<String> {
    if !valid_mxc(mxc) {
        return None;
    }
    let enc: String = url::form_urlencoded::byte_serialize(mxc.as_bytes()).collect();
    Some(format!("/chat/avatar?account={account}&mxc={enc}"))
}

/// Whether `s` is a syntactically valid `mxc://server/media-id` URI of at
/// most [`MAX_MXC`] bytes (the media ID only `A-Z a-z 0-9 _ -`).
pub fn valid_mxc(s: &str) -> bool {
    if s.len() > MAX_MXC {
        return false;
    }
    let Some((server, id)) = s.strip_prefix("mxc://").and_then(|r| r.split_once('/')) else { return false };
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && <&matrix_sdk::ruma::ServerName>::try_from(server).is_ok()
}

/// At most one emission per key and `gap`: keys marked meanwhile wait until
/// their gap has passed (trailing edge, so the last change is never lost).
pub struct Throttle<K> {
    gap: Duration,
    dirty: HashSet<K>,
    last: HashMap<K, Instant>,
}

impl<K: Hash + Eq + Clone> Throttle<K> {
    pub fn new(gap: Duration) -> Self {
        Self { gap, dirty: HashSet::new(), last: HashMap::new() }
    }

    pub fn mark(&mut self, key: K) {
        self.dirty.insert(key);
    }

    /// The keys to emit now; they count as emitted at `now`.
    pub fn due(&mut self, now: Instant) -> Vec<K> {
        let ready: Vec<K> = self
            .dirty
            .iter()
            .filter(|k| self.last.get(*k).is_none_or(|t| now.saturating_duration_since(*t) >= self.gap))
            .cloned()
            .collect();
        for k in &ready {
            self.dirty.remove(k);
            self.last.insert(k.clone(), now);
        }
        ready
    }
}

/// Of the user's own ghosts on a network (`@slack_t0123-u0456:server`), the one for a portal:
/// whose login is the portal's receiver, else whose login shares the chat's workspace part
/// (the text before the first `-` of both IDs), when exactly one does.
pub(crate) fn pick_own_ghost(ids: &[OwnedUserId], receiver: Option<&str>, channel: Option<&str>) -> Option<OwnedUserId> {
    let login_of = |id: &OwnedUserId| -> String {
        let local = id.localpart();
        local.split_once('_').map(|(_, rest)| rest).unwrap_or(local).to_lowercase()
    };
    if let Some(r) = receiver.map(str::to_lowercase)
        && let Some(id) = ids.iter().find(|id| login_of(id) == r)
    {
        return Some(id.clone());
    }
    let team = channel?.split_once('-')?.0.to_lowercase();
    if team.is_empty() {
        return None;
    }
    let same: Vec<&OwnedUserId> = ids.iter().filter(|id| login_of(id).split_once('-').is_some_and(|(t, _)| t == team)).collect();
    match same.as_slice() {
        [one] => Some((*one).clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn own_ghost_follows_the_portal_receiver_or_its_slack_team() {
        let ids: Vec<OwnedUserId> = ["@slack_t0aaa-u0001:hs.example", "@slack_t0bbb-u0002:hs.example"]
            .iter()
            .map(|s| UserId::parse(*s).unwrap())
            .collect();
        assert_eq!(super::pick_own_ghost(&ids, None, Some("T0BBB-C0999")).unwrap().as_str(), "@slack_t0bbb-u0002:hs.example");
        assert_eq!(super::pick_own_ghost(&ids, Some("T0AAA-U0001"), None).unwrap().as_str(), "@slack_t0aaa-u0001:hs.example");
        assert!(super::pick_own_ghost(&ids, None, Some("T0CCC-C0999")).is_none(), "no login in that workspace");
        assert!(super::pick_own_ghost(&ids, None, Some("46700000002@s.whatsapp.net")).is_none(), "no workspace part");
    }

    use super::*;

    #[test]
    fn titles_from_members() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(title_from_names(&n(&["Anna"]), 1), "Anna");
        assert_eq!(title_from_names(&n(&["Anna", "Bo"]), 2), "Anna, Bo");
        assert_eq!(title_from_names(&n(&["Anna", "Bo", "Carl"]), 3), "Anna, Bo, Carl");
        assert_eq!(title_from_names(&n(&["Anna", "Bo", "Carl"]), 6), "Anna, Bo, Carl +3");
        assert_eq!(title_from_names(&n(&["Anna", "Bo", "Carl", "Dan"]), 4), "Anna, Bo, Carl +1");
        // Fewer counted than named: no negative rest.
        assert_eq!(title_from_names(&n(&["Anna", "Bo"]), 1), "Anna, Bo");
    }

    #[test]
    fn avatar_paths_only_for_valid_mxc() {
        assert_eq!(avatar_path("main", "mxc://example.com/AbC_d-1").as_deref(), Some("/chat/avatar?account=main&mxc=mxc%3A%2F%2Fexample.com%2FAbC_d-1"));
        assert!(avatar_path("external", "mxc://chat.example.com:8448/x").unwrap().starts_with("/chat/avatar?account=external&mxc="));
        for bad in ["", "mxc://", "mxc://example.com", "mxc://example.com/", "mxc://example.com/a/b", "mxc://example.com/a?b", "mxc://exa mple.com/a",
            "https://example.com/a", "mxc://example.com/a&account=external", "mxc:///a"] {
            assert!(!valid_mxc(bad), "{bad}");
        }
        assert!(!valid_mxc(&format!("mxc://example.com/{}", "a".repeat(MAX_MXC))));
        assert!(valid_mxc("mxc://[::1]:8448/abc"));
    }

    #[test]
    fn bridge_state_events() {
        let ev = r#"{"type":"m.bridge","state_key":"net.example://whatsapp/1","content":{"bridgebot":"@whatsappbot:chat.example.com","protocol":{"id":"whatsapp","displayname":"WhatsApp"},"com.beeper.room_type":"dm"}}"#;
        assert_eq!(
            bridge_info(ev),
            Some(BridgeInfo { network: "whatsapp".into(), room_type: Some("dm".into()), bot: Some("@whatsappbot:chat.example.com".into()), receiver: None, channel: None })
        );
        let v2 = r#"{"type":"m.bridge","content":{"protocol":{"id":"signal"},"com.beeper.room_type":"dm","com.beeper.room_type.v2":"group_dm"}}"#;
        assert_eq!(bridge_info(v2).unwrap().room_type.as_deref(), Some("group_dm"));
        let old = r#"{"type":"uk.half-shot.bridge","content":{"protocol":{"id":"signal"}}}"#;
        assert_eq!(bridge_info(old).map(|i| i.network).as_deref(), Some("signal"));
        let slack = r#"{"type":"m.bridge","content":{"protocol":{"id":"slackgo","displayname":"Slack"}}}"#;
        assert_eq!(bridge_info(slack).map(|i| i.network).as_deref(), Some("slack"));
        // Google Messages: one network, whatever the chat's transport.
        for id in ["gmessages", "gmessages-sms", "gmessages-rcs"] {
            let gm = format!(r#"{{"type":"m.bridge","content":{{"protocol":{{"id":"{id}"}}}}}}"#);
            assert_eq!(bridge_info(&gm).map(|i| i.network).as_deref(), Some("gmessages"));
        }
        // bridgev2: the login a portal belongs to.
        let dm = r#"{"type":"m.bridge","content":{"protocol":{"id":"whatsapp"},"channel":{"id":"46700000002@s.whatsapp.net","fi.mau.receiver":"46700000001"}}}"#;
        assert_eq!(bridge_info(dm).unwrap().receiver.as_deref(), Some("46700000001"));
        assert_eq!(bridge_info(r#"{"type":"m.room.name","content":{"protocol":{"id":"x"}}}"#), None);
        assert_eq!(bridge_info(r#"{"type":"m.bridge","content":{}}"#), None);
        assert_eq!(bridge_info("nope"), None);
        let f = r#"{"type":"com.beeper.room_features","content":{"reply":2,"edit":2}}"#;
        assert_eq!(features(f), Some(json!({"reply": 2, "edit": 2})));
        assert_eq!(features(r#"{"type":"m.bridge","content":{"reply":2}}"#), None);
    }

    #[test]
    fn group_or_not() {
        // The bridge's room type wins.
        assert!(!is_group(Some("dm"), false, false, 5, 1));
        assert!(is_group(Some("group_dm"), true, false, 2, 0));
        // A room marked direct is not a group, even with the user's own
        // ghost and the bot joined.
        assert!(!is_group(None, true, false, 4, 1));
        // Otherwise: more than two members besides the bots.
        assert!(!is_group(None, false, false, 3, 1));
        assert!(is_group(None, false, false, 4, 1));
        assert!(is_group(None, false, false, 3, 0));
        assert!(!is_group(Some("default"), false, false, 2, 0));
        assert!(!is_group(None, false, false, 0, 1));
        // A named Matrix room is a group even before its members are counted.
        assert!(is_group(None, false, true, 0, 0));
        assert!(!is_group(None, true, true, 2, 0));
        assert!(!is_group(Some("dm"), false, true, 2, 1));
    }

    #[test]
    fn bodies_are_capped_and_html_only_when_html() {
        let c = json!({"msgtype": "m.text", "body": "hi *you*", "format": "org.matrix.custom.html", "formatted_body": "hi <em>you</em>"});
        assert_eq!(content_fields(&c), (Some("hi *you*".into()), Some("m.text".into()), Some("hi <em>you</em>".into())));
        let other = json!({"msgtype": "m.text", "body": "x", "format": "text/x-other", "formatted_body": "<b>x</b>"});
        assert_eq!(content_fields(&other).2, None);
        let long = "å".repeat(MAX_BODY);
        let (b, _, _) = content_fields(&json!({"body": long}));
        let b = b.unwrap();
        assert!(b.len() <= MAX_BODY && b.len() > MAX_BODY - 2);
        assert!(b.chars().all(|c| c == 'å'));
    }

    #[test]
    fn an_edit_shows_as_its_new_text() {
        let edit = json!({"type": "m.room.message", "content": {"msgtype": "m.text", "body": "* hi", "m.new_content": {"msgtype": "m.text", "body": "hi", "format": "org.matrix.custom.html", "formatted_body": "<b>hi</b>"}, "m.relates_to": {"rel_type": "m.replace", "event_id": "$e"}}});
        let shown = edit_shown(&edit).unwrap();
        assert_eq!((shown.kind, shown.body.as_deref(), shown.formatted.as_deref()), ("message", Some("hi"), Some("<b>hi</b>")));
        assert_eq!(edit_shown(&json!({"type": "m.room.message", "content": {"msgtype": "m.text", "body": "hi"}})), None);
        assert_eq!(edit_shown(&json!({"type": "m.reaction", "content": {"m.relates_to": {"rel_type": "m.annotation"}}})), None);
    }

    #[test]
    fn what_events_show_as() {
        let ev = |t: &str, c: Value| json!({"type": t, "sender": "@bob:chat.example.com", "content": c});
        let text = event_shown(&ev("m.room.message", json!({"msgtype": "m.text", "body": "hi"})), false).unwrap();
        assert_eq!((text.kind, text.body.as_deref()), ("message", Some("hi")));
        // Media: the file name, and a caption only when it differs from it.
        let photo = event_shown(&ev("m.room.message", json!({"msgtype": "m.image", "body": "IMG_1.jpg", "url": "mxc://x/y"})), false).unwrap();
        assert_eq!(photo, Shown { kind: "media", body: None, formatted: None, msgtype: Some("m.image".into()), filename: Some("IMG_1.jpg".into()), ..Default::default() });
        // A bridge's notice of a call on the network (WhatsApp), voice or video.
        let call = event_shown(&ev("m.room.message", json!({"msgtype": "m.text", "body": "Incoming video call. Use the WhatsApp app to answer.", "com.beeper.action_message": {"type": "call", "call_type": "video"}})), false).unwrap();
        assert_eq!((call.kind, call.call_type.as_deref()), ("call", Some("video")));
        let plain = event_shown(&ev("m.room.message", json!({"msgtype": "m.text", "body": "x", "com.beeper.action_message": {"type": "call"}})), false).unwrap();
        assert_eq!((plain.kind, plain.call_type), ("call", None));
        let captioned = event_shown(&ev("m.room.message", json!({"msgtype": "m.file", "body": "the report", "filename": "report.pdf"})), false).unwrap();
        assert_eq!((captioned.body.as_deref(), captioned.filename.as_deref()), (Some("the report"), Some("report.pdf")));
        let same = message_shown(&json!({"msgtype": "m.video", "body": "v.mp4", "filename": "v.mp4"})).unwrap();
        assert_eq!((same.body, same.filename.as_deref()), (None, Some("v.mp4")));
        let sticker = event_shown(&ev("m.sticker", json!({"body": "thumbs up", "url": "mxc://x/z"})), false).unwrap();
        assert_eq!((sticker.kind, sticker.body.as_deref()), ("sticker", Some("thumbs up")));
        assert_eq!(event_shown(&ev("m.call.invite", json!({})), false).unwrap().kind, "call");
        let poll = json!({"org.matrix.msc3381.poll.start": {"question": {"org.matrix.msc1767.text": "Lunch?"}}});
        assert_eq!(event_shown(&ev("org.matrix.msc3381.poll.start", poll), false).unwrap().body.as_deref(), Some("Lunch?"));
        // Only an encrypted event that failed counts as unreadable.
        assert_eq!(event_shown(&ev("m.room.encrypted", json!({"algorithm": "m.megolm.v1.aes-sha2"})), true).unwrap().kind, "utd");
        assert_eq!(event_shown(&ev("m.room.encrypted", json!({})), false), None);
        // Nothing to show: reactions, state, redactions, redacted messages, edits.
        let edit = json!({"msgtype": "m.text", "body": "* hi", "m.new_content": {"msgtype": "m.text", "body": "hi"}, "m.relates_to": {"rel_type": "m.replace", "event_id": "$e"}});
        for (t, c) in [
            ("m.reaction", json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$e", "key": "+1"}})),
            ("m.room.member", json!({"membership": "join"})),
            ("m.room.redaction", json!({"redacts": "$e"})),
            ("m.room.message", json!({})),
            ("m.room.message", edit),
            ("m.room.message", json!({"msgtype": "m.key.verification.request", "body": "x"})),
            ("m.receipt", json!({})),
        ] {
            assert_eq!(event_shown(&ev(t, c), false), None, "{t}");
        }
        assert_eq!(event_shown(&json!({"content": {"body": "x"}}), false), None);
    }

    #[test]
    fn bridge_markers_show_as() {
        let shown = |c: Value| message_shown(&c).unwrap();
        // A Slack bot's own profile: its name and picture, without the fallback.
        let bot = shown(json!({"msgtype": "m.text", "body": "CI: build passed", "format": "org.matrix.custom.html", "formatted_body": "<strong data-mx-profile-fallback>CI: </strong>build <b>passed</b>",
            "com.beeper.per_message_profile": {"id": "B1", "displayname": "CI", "avatar_url": "mxc://example.com/ci", "has_fallback": true}}));
        assert_eq!((bot.kind, bot.body.as_deref(), bot.formatted.as_deref()), ("message", Some("build passed"), Some("build <b>passed</b>")));
        assert_eq!(bot.to_json()["profile"], json!({"id": "B1", "name": "CI"}));
        // Without has_fallback the text is left as it is.
        let plain = shown(json!({"msgtype": "m.text", "body": "CI: x", "com.beeper.per_message_profile": {"id": "B1", "displayname": "CI"}}));
        assert_eq!(plain.body.as_deref(), Some("CI: x"));
        assert!(shown(json!({"msgtype": "m.text", "body": "x", "com.beeper.dont_render_edited": true})).hide_edited);
        // WhatsApp still waiting for the message; a view-once one; unsupported.
        let waiting = shown(json!({"msgtype": "m.notice", "body": "Decrypting message from WhatsApp failed, waiting for sender to re-send... (learn more)", "fi.mau.whatsapp.undecryptable": true}));
        assert_eq!((waiting.kind, waiting.body.is_some()), ("waiting", true), "the text stays for copy and search");
        assert_eq!(shown(json!({"msgtype": "m.notice", "body": "Unknown message type, please view it on the WhatsApp app"})).kind, "unsupported");
        assert_eq!(shown(json!({"msgtype": "m.text", "body": "x", "fi.mau.unsupported": true})).kind, "unsupported");
        assert_eq!(shown(json!({"msgtype": "m.notice", "body": "You received a view once message. For added privacy, you can only open it on the WhatsApp app."})).kind, "view_once");
        assert_eq!(shown(json!({"msgtype": "m.image", "body": "a.jpg", "com.beeper.view_limited": {"type": "count", "count": 1}})).kind, "view_once");
        // Calls: missed by the text, a system line for other actions.
        let missed = shown(json!({"msgtype": "m.notice", "body": "Missed voice call", "com.beeper.action_message": {"type": "call", "call_type": "voice"}}));
        assert_eq!((missed.kind, missed.call_missed), ("call", true));
        for (t, icon) in [("disappearing_timer", "timer"), ("message_history_notice", "history"), ("call_scheduled", "calendar"), ("telegram_supergroup_upgrade", "info")] {
            let s = shown(json!({"msgtype": "m.notice", "body": "b", "com.beeper.action_message": {"type": t}}));
            assert_eq!((s.kind, s.system, s.body.as_deref()), ("system", Some(icon), Some("b")), "{t}");
        }
        assert_eq!(shown(json!({"msgtype": "m.notice", "body": "Payments are not yet supported", "fi.mau.signal.payment": {}})).system, Some("payment"));
        // A disappearing chat's message, a forwarded one.
        assert!(shown(json!({"msgtype": "m.text", "body": "x", "com.beeper.disappearing_timer": {"type": "after_read", "timer": 86400000}})).disappearing);
        let fwd = shown(json!({"msgtype": "m.text", "body": "↷ Forwarded\n\nhi"}));
        assert_eq!((fwd.forwarded, fwd.body.as_deref()), (true, Some("hi")));
        // A poll sent as a message (bridges without extensible-event polls).
        let poll = shown(json!({"msgtype": "m.text", "body": "Lunch?\n\n1. Pizza\n\n(This message is a poll. Please open WhatsApp to vote.)", "fi.mau.whatsapp.poll": {},
            "org.matrix.msc3381.poll.start": {"question": {"org.matrix.msc1767.text": "Lunch?"}, "answers": [{"id": "x", "org.matrix.msc1767.text": "Pizza"}]}}));
        assert_eq!((poll.kind, poll.body.as_deref(), poll.poll.as_ref().map(|p| p["options"][0]["text"].clone())), ("poll", Some("Lunch?"), Some(json!("Pizza"))));
        // A contact card.
        let vcf = shown(json!({"msgtype": "m.file", "body": "Anna.vcf", "filename": "Anna.vcf", "info": {"mimetype": "text/vcard"}, "url": "mxc://example.com/v"}));
        assert_eq!((vcf.kind, vcf.contact), ("media", true));
        // What only the text says, in a bridged room.
        let ended = crate::matrix::special::bridged_notice(shown(json!({"msgtype": "m.notice", "body": "Call ended"})));
        assert_eq!(ended.kind, "call");
        let pin = crate::matrix::special::bridged_notice(shown(json!({"msgtype": "m.notice", "body": "Pinned a message"})));
        assert_eq!((pin.kind, pin.system), ("system", Some("pin")));
        let text = crate::matrix::special::bridged_notice(shown(json!({"msgtype": "m.text", "body": "Call ended"})));
        assert_eq!(text.kind, "message");
    }

    #[test]
    fn last_message_time_is_its_own() {
        use matrix_sdk::deserialized_responses::TimelineEvent;
        use matrix_sdk::ruma::serde::Raw;
        let ev = |v: Value| TimelineEvent::from_plaintext(Raw::from_json(serde_json::value::to_raw_value(&v).unwrap()));
        // History a bridge copied keeps the time it was sent on the network.
        let old = ev(json!({"type": "m.room.message", "event_id": "$m", "sender": "@whatsapp_1:chat.example.com", "origin_server_ts": 1_600_000_000_000u64, "content": {"msgtype": "m.text", "body": "hi"}}));
        let (((sender, etype, event_id), shown), ts) = found(&old, &|_| true).unwrap();
        assert_eq!(event_id, "$m");
        assert_eq!((sender.as_str(), etype, shown.body.as_deref(), ts), ("@whatsapp_1:chat.example.com", json!("m.room.message"), Some("hi"), 1_600_000_000_000));
        // Joins, bridge setup and other state give no time.
        let join = ev(json!({"type": "m.room.member", "event_id": "$j", "state_key": "@anna:chat.example.com", "sender": "@anna:chat.example.com", "origin_server_ts": 1_700_000_000_000u64, "content": {"membership": "join"}}));
        assert!(found(&join, &|_| true).is_none());
        let bridge = ev(json!({"type": "m.bridge", "event_id": "$b", "state_key": "x", "sender": "@whatsappbot:chat.example.com", "origin_server_ts": 1_700_000_000_000u64, "content": {"protocol": {"id": "whatsapp"}}}));
        assert!(found(&bridge, &|_| true).is_none());
        // Without a time the event is not used for the list.
        let no_ts = ev(json!({"type": "m.room.message", "event_id": "$n", "sender": "@bob:chat.example.com", "content": {"msgtype": "m.text", "body": "x"}}));
        assert!(found(&no_ts, &|_| true).is_none());
        // A bridge's call notice is a call; the same from anyone else (an
        // external account's room) is the plain message it says.
        let call = |sender: &str| ev(json!({"type": "m.room.message", "event_id": "$c", "sender": sender, "origin_server_ts": 1_700_000_000_000u64,
            "content": {"msgtype": "m.notice", "body": "Call", "com.beeper.action_message": {"type": "call"}, "com.beeper.per_message_profile": {"id": "p", "displayname": "Bank"}}}));
        let bridge_only = |s: &str| s.starts_with("@whatsapp_");
        let (((_, _, _), shown), _) = found(&call("@whatsapp_1:chat.example.com"), &bridge_only).unwrap();
        assert_eq!((shown.kind, shown.profile.is_some()), ("call", true));
        let (((_, _, _), shown), _) = found(&call("@mallory:other.example"), &bridge_only).unwrap();
        assert_eq!((shown.kind, shown.profile.is_some()), ("message", false));
    }

    #[test]
    fn throttle_one_per_gap_and_never_drops_the_last() {
        let gap = Duration::from_secs(1);
        let mut t = Throttle::new(gap);
        let t0 = Instant::now();
        t.mark("a");
        t.mark("b");
        let mut first = t.due(t0);
        first.sort();
        assert_eq!(first, vec!["a", "b"]);
        assert!(t.due(t0).is_empty());
        // Marked again within the gap: held, then sent once.
        t.mark("a");
        t.mark("a");
        assert!(t.due(t0 + Duration::from_millis(500)).is_empty());
        assert_eq!(t.due(t0 + gap), vec!["a"]);
        assert!(t.due(t0 + gap * 3).is_empty());
        // After a quiet spell a change goes out at once.
        t.mark("b");
        assert_eq!(t.due(t0 + gap * 3), vec!["b"]);
    }
}

/// Which rooms are a bridge's management room ([`RoomMeta::bridge_room`]),
/// against rooms a mock homeserver's sync brings.
#[cfg(test)]
mod management_room_tests {
    use super::*;
    use matrix_sdk::ruma::RoomId;
    use axum::routing::get;
    use axum::{Json, Router};

    const BOT: &str = "@whatsappbot:chat.example.com";
    const ME: &str = super::super::bridges::tests::ALICE;

    fn member(user: &str, n: u32) -> Value {
        json!({"type": "m.room.member", "state_key": user, "sender": user, "event_id": format!("$m{n}-{}", user.len()),
            "origin_server_ts": 1, "content": {"membership": "join"}})
    }

    fn joined(members: &[&str], extra: Vec<Value>) -> Value {
        let mut state: Vec<Value> = members.iter().enumerate().map(|(i, m)| member(m, i as u32)).collect();
        state.extend(extra);
        let heroes: Vec<&str> = members.iter().copied().filter(|m| *m != ME).collect();
        json!({
            "state": {"events": state},
            "timeline": {"events": [], "limited": false},
            "summary": {"m.heroes": heroes, "m.joined_member_count": members.len(), "m.invited_member_count": 0},
            "unread_notifications": {},
        })
    }

    async fn homeserver(sync: Value) -> String {
        let app = Router::new()
            .route("/_matrix/client/versions", get(|| async { Json(json!({"versions": ["v1.11"]})) }))
            .route("/_matrix/client/v3/sync", get(move || {
                let sync = sync.clone();
                async move { Json(sync) }
            }))
            // A room's state: none set, but a room named `flaky` fails.
            .route("/_matrix/client/v3/rooms/{room}/state", get(|axum::extract::Path(room): axum::extract::Path<String>| async move {
                // (Not a 5xx, which the SDK retries for a minute.)
                if room.contains("flaky") {
                    Err((axum::http::StatusCode::FORBIDDEN, Json(json!({"errcode": "M_FORBIDDEN", "error": "unavailable"}))))
                } else {
                    Ok(Json(json!([])))
                }
            }))
            .fallback(|| async { Json(json!({"one_time_key_counts": {}})) });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn the_bots_own_room_is_one_and_chats_are_not() {
        let bridge = json!({"type": "m.bridge", "state_key": "x", "sender": BOT, "event_id": "$b", "origin_server_ts": 1,
            "content": {"bridgebot": BOT, "protocol": {"id": "whatsapp"}}});
        let named = json!({"type": "m.room.name", "state_key": "", "sender": ME, "event_id": "$n", "origin_server_ts": 1, "content": {"name": "Bot test"}});
        let sync = json!({"next_batch": "s1", "rooms": {"join": {
            "!mgmt:chat.example.com": joined(&[ME, BOT], vec![]),
            "!portal:chat.example.com": joined(&[ME, BOT, "@whatsapp_46700000002:chat.example.com"], vec![bridge.clone()]),
            "!botportal:chat.example.com": joined(&[ME, BOT], vec![bridge]),
            "!person:chat.example.com": joined(&[ME, "@bob:chat.example.com"], vec![]),
            "!withbob:chat.example.com": joined(&[ME, BOT, "@bob:chat.example.com"], vec![named]),
            "!named:chat.example.com": joined(&[ME, "@carol:chat.example.com"], vec![]),
            "!namedgroup:chat.example.com": joined(&[ME, BOT, "@carol:chat.example.com"], vec![]),
            "!flaky:chat.example.com": joined(&[ME, BOT], vec![]),
        }}});
        let url = homeserver(sync).await;
        let client = Client::builder().homeserver_url(&url).build().await.unwrap();
        let session = matrix_sdk::authentication::matrix::MatrixSession {
            meta: matrix_sdk::SessionMeta { user_id: UserId::parse(ME).unwrap(), device_id: "DEV1".into() },
            tokens: matrix_sdk::SessionTokens { access_token: "tok".into(), refresh_token: None },
        };
        client.restore_session(session).await.unwrap();
        client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();

        let configs = super::super::bridges::parse_bridges(&super::super::bridges::tests::bridges_json("http://127.0.0.1:9")).unwrap();
        let (bridges, _rx) = super::super::bridges::BridgeLogins::new(configs).unwrap();
        let meta = RoomMeta::new(client.clone(), false, vec![BOT.to_string()], None).bridges(bridges.clone());
        let check = |id: &'static str| {
            let (client, meta) = (client.clone(), &meta);
            async move {
                let room = client.get_room(<&RoomId>::try_from(id).unwrap()).expect(id);
                meta.bridge_room(&room).await
            }
        };
        assert_eq!(check("!mgmt:chat.example.com").await.as_deref(), Some("whatsapp"));
        assert_eq!(check("!portal:chat.example.com").await, None, "a portal");
        assert_eq!(check("!botportal:chat.example.com").await, None, "a portal with only the bot left");
        assert_eq!(check("!person:chat.example.com").await, None, "a chat with a person");
        assert_eq!(check("!withbob:chat.example.com").await, None, "the bot and a person");
        // Whoami names a room: that one is, whatever its members.
        meta.set_management_rooms(HashMap::from([("!named:chat.example.com".to_string(), "whatsapp".to_string())]));
        assert_eq!(check("!named:chat.example.com").await.as_deref(), Some("whatsapp"));
        // But not one with more than the bot in it besides the user.
        meta.set_management_rooms(HashMap::from([("!namedgroup:chat.example.com".to_string(), "whatsapp".to_string())]));
        assert_eq!(check("!namedgroup:chat.example.com").await, None, "a named room with three members");
        // Bridge state fetched from the homeserver: none there, a management
        // room; the fetch failing, not one (it may be a portal whose ghost left).
        let fetching = RoomMeta::new(client.clone(), true, vec![BOT.to_string()], None).bridges(bridges.clone());
        let room = |id: &str| client.get_room(<&RoomId>::try_from(id).unwrap()).unwrap();
        assert_eq!(fetching.bridge_room(&room("!mgmt:chat.example.com")).await.as_deref(), Some("whatsapp"));
        assert_eq!(fetching.bridge_room(&room("!flaky:chat.example.com")).await, None, "state not read");
        assert_eq!(meta.bridge_room(&room("!flaky:chat.example.com")).await.as_deref(), Some("whatsapp"), "not fetched: synced state counts");
        // An external account has no bridges of Rave's.
        let ext = RoomMeta::new(client.clone(), false, Vec::new(), None).bridges(bridges).external("other.example".into());
        let room = client.get_room(<&RoomId>::try_from("!mgmt:chat.example.com").unwrap()).unwrap();
        assert_eq!(ext.bridge_room(&room).await, None);
    }
}
