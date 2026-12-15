//! The unread count on the app badge, as the web app counts it for the tab,
//! favicon and app icon (`frontend/src/lib/unreadBadge.ts`): every subscribed
//! folder except spam and trash, by special-use attribute or, for servers
//! without one, by name, and except drafts and sent (by special-use attribute). Both are tested against the same cases
//! (`frontend/src/lib/__tests__/unreadBadge.cases.json`).

use crate::db::folders::CachedFolder;

const SKIP_ATTRIBUTES: [&str; 4] = ["\\junk", "\\trash", "\\drafts", "\\sent"];
const SKIP_NAMES: [&str; 3] = ["spam", "junk", "trash"];

/// Whether the folder's unread mail counts (and "mark all as read" marks it).
pub fn counts(f: &CachedFolder) -> bool {
    if !f.is_subscribed {
        return false;
    }
    // `flags` is the attributes list the folder API splits on ','.
    if f.flags.split(',').any(|a| SKIP_ATTRIBUTES.contains(&a.trim().to_lowercase().as_str())) {
        return false;
    }
    let delimiter = f.delimiter.as_deref().unwrap_or("/");
    let name = f.name.to_lowercase();
    let leaf = if delimiter.is_empty() { name.as_str() } else { name.rsplit(delimiter).next().unwrap_or("") };
    !SKIP_NAMES.contains(&name.as_str()) && !SKIP_NAMES.contains(&leaf)
}

/// Whether a chat room's network or network logins have their
/// notifications off (Settings → Chat): its network (`None` is a Matrix room
/// not bridged, `matrix`) is in `muted_networks`, or it is in at least one of
/// the user's network logins (`whatsapp:46700000000`) and all of them are in
/// `muted_logins` (a group both WhatsApp numbers are in still notifies when
/// only one is muted).
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub fn chat_source_muted(network: Option<&str>, logins: &[String], muted_networks: &[String], muted_logins: &[String]) -> bool {
    let network = network.unwrap_or("matrix").to_lowercase();
    muted_networks.contains(&network) || (!logins.is_empty() && logins.iter().all(|l| muted_logins.contains(&l.to_lowercase())))
}

/// How many of a chat room's unread messages count on the Chat icon and the
/// app badge (as `frontend/src/lib/chatBadge.ts`; both tested against
/// `chatBadge.cases.json`). `notify` is the room's notification level
/// (`all`, `mentions`, `off`; a snoozed room is `off`): none for `off`, low
/// priority rooms and rooms whose network or login is muted
/// ([`chat_source_muted`]); for `mentions` only what notifies (mentions and
/// keywords: the push rules' count); else what the row shows.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub struct ChatBadgeRoom<'a> {
    pub notify: &'a str,
    pub low_priority: bool,
    pub network: Option<&'a str>,
    pub logins: &'a [String],
    pub unread: u64,
    pub notifications: u64,
}

#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub fn chat_room_badge(r: &ChatBadgeRoom<'_>, muted_networks: &[String], muted_logins: &[String]) -> u64 {
    if r.low_priority || chat_source_muted(r.network, r.logins, muted_networks, muted_logins) {
        return 0;
    }
    match r.notify {
        "off" => 0,
        "mentions" => r.notifications,
        _ => chat_room_unread(r.unread, r.notifications),
    }
}

/// A chat room's unread count as its row shows it.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub fn chat_room_unread(unread: u64, notifications: u64) -> u64 {
    unread.max(notifications)
}

pub fn total_unread(folders: &[CachedFolder]) -> u32 {
    folders.iter().filter(|f| counts(f)).map(|f| f.unread_count).sum()
}

/// The user's unread mail from their cache (fresh per-folder counts first);
/// the badge adds chat to it ([`unread`]).
pub async fn count(pool: &crate::db::pool::DbPoolManager, user_hash: &str) -> Result<u32, String> {
    crate::db::pool::with_user_db(pool, user_hash, |conn| {
        crate::db::folders::refresh_unread_counts(conn)?;
        Ok(total_unread(&crate::db::folders::get_all_folders(conn)?))
    })
    .await
}

/// The app badge's count, as the web app shows it on the app icon: unread
/// mail ([`count`]) and unread chat messages ([`chat_count`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unread {
    pub mail: u32,
    pub chat: u32,
}

impl Unread {
    /// The one number on the badge.
    pub fn total(self) -> u32 {
        self.mail.saturating_add(self.chat)
    }
}

/// Unread mail and chat for the badge: what push payloads carry as `unread`
/// and `/api/badge` answers. Without the `matrix` feature or without chat,
/// mail only.
pub async fn unread(pool: &crate::db::pool::DbPoolManager, user_hash: &str) -> Result<Unread, String> {
    let mail = count(pool, user_hash).await?;
    #[cfg(feature = "matrix")]
    let chat = chat_count(pool, user_hash).await;
    #[cfg(not(feature = "matrix"))]
    let chat = 0;
    Ok(Unread { mail, chat })
}

/// [`unread`], and the ids of the chat rooms that count in it (None without
/// chat): a badge push lists them so the app can remove the notifications of
/// rooms read elsewhere.
pub async fn unread_with_rooms(pool: &crate::db::pool::DbPoolManager, user_hash: &str) -> Result<(Unread, Option<Vec<String>>), String> {
    let mail = count(pool, user_hash).await?;
    #[cfg(feature = "matrix")]
    let (chat, rooms) = chat_rooms(pool, user_hash).await;
    #[cfg(not(feature = "matrix"))]
    let (chat, rooms) = (0, None);
    Ok((Unread { mail, chat }, rooms))
}

/// Unread chat messages as the Chat icon counts them, without networks and
/// logins whose notifications are off (0 without chat).
#[cfg(feature = "matrix")]
async fn chat_count(pool: &crate::db::pool::DbPoolManager, user_hash: &str) -> u32 {
    chat_rooms(pool, user_hash).await.0
}

/// [`chat_count`], and the rooms counted (None without chat).
#[cfg(feature = "matrix")]
async fn chat_rooms(pool: &crate::db::pool::DbPoolManager, user_hash: &str) -> (u32, Option<Vec<String>>) {
    #[cfg(test)]
    if let Some(n) = chat_stub::get(pool, user_hash) {
        return (n, None);
    }
    let Some(manager) = crate::matrix::global() else { return (0, None) };
    let (networks, logins) = crate::db::pool::with_user_db(pool, user_hash, crate::db::notification_preferences::get_preferences)
        .await
        .map(|p| (p.chat_muted_networks, p.chat_muted_logins))
        .unwrap_or_default();
    let (n, rooms) = manager.badge_rooms(user_hash, &networks, &logins).await;
    (u32::try_from(n).unwrap_or(u32::MAX), Some(rooms))
}

/// Tests' stand-in for the chat manager: a user's chat count as set here,
/// per test environment (its data directory), since tests share user hashes.
#[cfg(all(test, feature = "matrix"))]
pub(crate) mod chat_stub {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use crate::db::pool::DbPoolManager;

    type Counts = HashMap<(String, String), u32>;
    static COUNTS: Mutex<Option<Counts>> = Mutex::new(None);

    pub fn set(pool: &DbPoolManager, user_hash: &str, n: u32) {
        let key = (pool.data_dir().to_string(), user_hash.to_string());
        COUNTS.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, n);
    }

    pub(super) fn get(pool: &DbPoolManager, user_hash: &str) -> Option<u32> {
        let key = (pool.data_dir().to_string(), user_hash.to_string());
        COUNTS.lock().unwrap().as_ref().and_then(|m| m.get(&key).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Cases {
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        why: String,
        folders: Vec<Folder>,
        unread: u32,
    }

    #[derive(Deserialize)]
    struct Folder {
        name: String,
        delimiter: Option<String>,
        attributes: Vec<String>,
        is_subscribed: bool,
        unread_count: u32,
    }

    #[derive(Deserialize)]
    struct ChatCases {
        cases: Vec<ChatCase>,
    }

    #[derive(Deserialize)]
    struct ChatCase {
        why: String,
        muted_networks: Vec<String>,
        #[serde(default)]
        muted_logins: Vec<String>,
        rooms: Vec<ChatRoom>,
        unread: u64,
    }

    #[derive(Deserialize)]
    struct ChatRoom {
        network: Option<String>,
        /// Older room lists: `muted` only.
        #[serde(default)]
        muted: bool,
        #[serde(default)]
        notify: Option<String>,
        #[serde(default)]
        logins: Vec<String>,
        #[serde(default)]
        low_priority: bool,
        unread: u64,
        notifications: u64,
    }

    #[test]
    fn badge_total_adds_mail_and_chat() {
        assert_eq!(Unread { mail: 4, chat: 0 }.total(), 4, "mail only without chat");
        assert_eq!(Unread { mail: 4, chat: 3 }.total(), 7);
        assert_eq!(Unread { mail: u32::MAX, chat: 1 }.total(), u32::MAX, "saturates");
    }

    #[test]
    fn chat_count_agrees_with_the_web_app() {
        let cases: ChatCases =
            serde_json::from_str(include_str!("../../frontend/src/lib/__tests__/chatBadge.cases.json")).unwrap();
        assert!(!cases.cases.is_empty());
        for case in cases.cases {
            let n: u64 = case
                .rooms
                .iter()
                .map(|r| {
                    let notify = r.notify.as_deref().unwrap_or(if r.muted { "off" } else { "all" });
                    let room = ChatBadgeRoom {
                        notify,
                        low_priority: r.low_priority,
                        network: r.network.as_deref(),
                        logins: &r.logins,
                        unread: r.unread,
                        notifications: r.notifications,
                    };
                    chat_room_badge(&room, &case.muted_networks, &case.muted_logins)
                })
                .sum();
            assert_eq!(n, case.unread, "{}", case.why);
        }
    }

    #[test]
    fn agrees_with_the_web_app() {
        let cases: Cases =
            serde_json::from_str(include_str!("../../frontend/src/lib/__tests__/unreadBadge.cases.json")).unwrap();
        assert!(!cases.cases.is_empty());
        for case in cases.cases {
            let folders: Vec<CachedFolder> = case
                .folders
                .into_iter()
                .map(|f| CachedFolder {
                    name: f.name,
                    delimiter: f.delimiter,
                    parent: None,
                    flags: f.attributes.join(","),
                    is_subscribed: f.is_subscribed,
                    total_count: 100,
                    unread_count: f.unread_count,
                    uid_validity: 1,
                    highest_modseq: 0,
                })
                .collect();
            assert_eq!(total_unread(&folders), case.unread, "{}", case.why);
        }
    }
}
