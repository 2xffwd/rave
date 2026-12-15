use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct NotificationPreferences {
    pub enabled: bool,
    pub sound: bool,
    pub folders: Vec<String>,
    pub updated_at: String,
    /// Chat messages notify (Settings → Chat; `enabled` is mail's). In `user_meta`.
    pub chat_enabled: bool,
    /// Networks whose chats do not notify (`whatsapp`, `signal`, `matrix`
    /// for rooms not bridged). In `user_meta`.
    pub chat_muted_networks: Vec<String>,
    /// Network logins whose chats do not notify (two Slack workspaces, two
    /// WhatsApp numbers): `<network>:<login id>`, lower case. In `user_meta`.
    pub chat_muted_logins: Vec<String>,
    /// Pictures in notifications: the sender's avatar and a chat picture's
    /// thumbnail (`crate::push_images`). On unless turned off. In `user_meta`.
    pub pictures: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct UpdateNotificationPreferences {
    pub enabled: Option<bool>,
    pub sound: Option<bool>,
    pub folders: Option<Vec<String>>,
    #[serde(default)]
    pub chat_enabled: Option<bool>,
    #[serde(default)]
    pub chat_muted_networks: Option<Vec<String>>,
    #[serde(default)]
    pub chat_muted_logins: Option<Vec<String>>,
    #[serde(default)]
    pub pictures: Option<bool>,
}

const META_CHAT_ENABLED: &str = "notify.chat";
const META_CHAT_MUTED_NETWORKS: &str = "notify.chat_muted_networks";
/// Most networks in `chat_muted_networks`, and longest name.
const MAX_MUTED_NETWORKS: usize = 32;
const MAX_NETWORK_LEN: usize = 64;
const META_CHAT_MUTED_LOGINS: &str = "notify.chat_muted_logins";
const META_PICTURES: &str = "notify.pictures";
/// Most logins in `chat_muted_logins`, and longest key.
const MAX_MUTED_LOGINS: usize = 64;
const MAX_LOGIN_LEN: usize = 200;

fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    match conn.query_row("SELECT value FROM user_meta WHERE key = ?1", [key], |r| r.get::<_, String>(0)) {
        Ok(v) => Ok(Some(v)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to get notification preferences: {e}")),
    }
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, ?2)", [key, value])
        .map(|_| ())
        .map_err(|e| format!("Failed to update notification preferences: {e}"))
}

/// The chat settings kept in `user_meta`: on unless turned off, no network muted.
fn chat_prefs(conn: &Connection, prefs: &mut NotificationPreferences) -> Result<(), String> {
    prefs.chat_enabled = meta_get(conn, META_CHAT_ENABLED)?.is_none_or(|v| v != "0");
    prefs.chat_muted_networks = meta_get(conn, META_CHAT_MUTED_NETWORKS)?
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default();
    prefs.chat_muted_logins = meta_get(conn, META_CHAT_MUTED_LOGINS)?
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default();
    prefs.pictures = meta_get(conn, META_PICTURES)?.is_none_or(|v| v != "0");
    Ok(())
}

/// Login keys (`whatsapp:46700000000`): a network id, `:`, the bridge's
/// login id; lower case, de-duplicated, sorted.
fn clean_logins(logins: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for l in logins {
        let l = l.trim().to_lowercase();
        let ok = l.len() <= MAX_LOGIN_LEN
            && l.split_once(':').is_some_and(|(net, id)| {
                !net.is_empty() && !id.is_empty() && net.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            })
            && l.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '+' | '@' | '='));
        if !ok {
            return Err(format!("Invalid account: {l}"));
        }
        if !out.contains(&l) {
            out.push(l);
        }
    }
    if out.len() > MAX_MUTED_LOGINS {
        return Err("Too many accounts".to_string());
    }
    out.sort();
    Ok(out)
}

/// Network ids as the bridges give them: lower case, de-duplicated, sorted.
fn clean_networks(networks: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for n in networks {
        let n = n.trim().to_lowercase();
        if n.is_empty() || n.len() > MAX_NETWORK_LEN || !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
            return Err(format!("Invalid network: {n}"));
        }
        if !out.contains(&n) {
            out.push(n);
        }
    }
    if out.len() > MAX_MUTED_NETWORKS {
        return Err("Too many networks".to_string());
    }
    out.sort();
    Ok(out)
}

impl NotificationPreferences {
    /// Whether a new chat message on `network` (None: a Matrix room not
    /// bridged), in a room of the network logins `logins` (see
    /// [`crate::unread_badge::chat_source_muted`]), may notify. Apart from mail's `enabled` and `folders`.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub fn chat_notifies(&self, network: Option<&str>, logins: &[String]) -> bool {
        self.chat_enabled && !crate::unread_badge::chat_source_muted(network, logins, &self.chat_muted_networks, &self.chat_muted_logins)
    }
}

/// Retrieve the singleton notification preferences row.
/// Returns sensible defaults if the row does not yet exist.
pub fn get_preferences(conn: &Connection) -> Result<NotificationPreferences, String> {
    let result = conn.query_row(
        "SELECT enabled, sound, folders, updated_at FROM notification_preferences WHERE id = 1",
        [],
        |row| {
            let enabled_int: i32 = row.get(0)?;
            let sound_int: i32 = row.get(1)?;
            let folders_json: String = row.get(2)?;
            let updated_at: String = row.get(3)?;
            Ok((enabled_int, sound_int, folders_json, updated_at))
        },
    );

    let mut prefs = match result {
        Ok((enabled_int, sound_int, folders_json, updated_at)) => {
            let folders: Vec<String> = serde_json::from_str(&folders_json)
                .map_err(|e| format!("Failed to parse folders JSON: {e}"))?;
            NotificationPreferences {
                enabled: enabled_int != 0,
                sound: sound_int != 0,
                folders,
                updated_at,
                chat_enabled: true,
                chat_muted_networks: Vec::new(),
                chat_muted_logins: Vec::new(),
                pictures: true,
            }
        }
        Err(rusqlite::Error::QueryReturnedNoRows) => NotificationPreferences {
            enabled: true,
            sound: true,
            folders: vec!["INBOX".to_string()],
            updated_at: String::new(),
            chat_enabled: true,
            chat_muted_networks: Vec::new(),
            chat_muted_logins: Vec::new(),
            pictures: true,
        },
        Err(e) => return Err(format!("Failed to get notification preferences: {e}")),
    };
    chat_prefs(conn, &mut prefs)?;
    Ok(prefs)
}

/// Update the singleton notification preferences row.
/// Only provided fields are changed. Returns the updated preferences.
pub fn update_preferences(
    conn: &Connection,
    data: &UpdateNotificationPreferences,
) -> Result<NotificationPreferences, String> {
    // Chat settings live in user_meta; checked before anything is written.
    let muted = data.chat_muted_networks.as_deref().map(clean_networks).transpose()?;
    let muted_logins = data.chat_muted_logins.as_deref().map(clean_logins).transpose()?;
    if let Some(on) = data.chat_enabled {
        meta_set(conn, META_CHAT_ENABLED, if on { "1" } else { "0" })?;
    }
    if let Some(on) = data.pictures {
        meta_set(conn, META_PICTURES, if on { "1" } else { "0" })?;
    }
    if let Some(muted) = muted {
        let json = serde_json::to_string(&muted).map_err(|e| e.to_string())?;
        meta_set(conn, META_CHAT_MUTED_NETWORKS, &json)?;
    }
    if let Some(logins) = muted_logins {
        let json = serde_json::to_string(&logins).map_err(|e| e.to_string())?;
        meta_set(conn, META_CHAT_MUTED_LOGINS, &json)?;
    }

    // Ensure the row exists.
    conn.execute(
        "INSERT OR IGNORE INTO notification_preferences (id, sound) VALUES (1, 1)",
        [],
    )
    .map_err(|e| format!("Failed to ensure preferences row: {e}"))?;

    let mut sets = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let mut idx = 1;

    if let Some(enabled) = data.enabled {
        sets.push(format!("enabled = ?{idx}"));
        values.push(Box::new(enabled as i32));
        idx += 1;
    }
    if let Some(sound) = data.sound {
        sets.push(format!("sound = ?{idx}"));
        values.push(Box::new(sound as i32));
        idx += 1;
    }
    if let Some(ref folders) = data.folders {
        let folders_json =
            serde_json::to_string(folders).map_err(|e| format!("Failed to serialize folders: {e}"))?;
        sets.push(format!("folders = ?{idx}"));
        values.push(Box::new(folders_json));
        idx += 1;
    }

    if sets.is_empty() {
        return get_preferences(conn);
    }

    sets.push("updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')".to_string());
    let set_clause = sets.join(", ");
    let sql = format!("UPDATE notification_preferences SET {set_clause} WHERE id = ?{idx}");
    values.push(Box::new(1_i32));

    let params_refs: Vec<&dyn rusqlite::types::ToSql> =
        values.iter().map(|v| v.as_ref()).collect();

    conn.execute(&sql, params_refs.as_slice())
        .map_err(|e| format!("Failed to update notification preferences: {e}"))?;

    get_preferences(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    #[test]
    fn test_get_default_preferences() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();

        assert!(prefs.enabled);
        assert!(prefs.sound, "notifications are audible unless the user turns sound off");
        assert_eq!(prefs.folders, vec!["INBOX".to_string()]);
    }

    #[test]
    fn pictures_default_on_and_can_be_turned_off() {
        let conn = open_test_db();
        assert!(get_preferences(&conn).unwrap().pictures);
        let p = update_preferences(&conn, &UpdateNotificationPreferences { pictures: Some(false), ..Default::default() }).unwrap();
        assert!(!p.pictures);
        let p = update_preferences(&conn, &UpdateNotificationPreferences { sound: Some(false), ..Default::default() }).unwrap();
        assert!(!p.pictures, "kept when other settings change");
        assert!(update_preferences(&conn, &UpdateNotificationPreferences { pictures: Some(true), ..Default::default() }).unwrap().pictures);
    }

    #[test]
    fn chat_settings_default_on_and_are_kept_in_user_meta() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert!(prefs.chat_enabled);
        assert!(prefs.chat_muted_networks.is_empty());
        assert!(prefs.chat_notifies(Some("whatsapp"), &[]) && prefs.chat_notifies(None, &[]));

        let set = |d: UpdateNotificationPreferences| update_preferences(&conn, &d);
        let p = set(UpdateNotificationPreferences { chat_muted_networks: Some(vec!["Signal".into(), "matrix".into(), "signal".into()]), ..Default::default() }).unwrap();
        assert_eq!(p.chat_muted_networks, vec!["matrix".to_string(), "signal".to_string()]);
        assert!(p.chat_notifies(Some("whatsapp"), &[]));
        assert!(!p.chat_notifies(Some("signal"), &[]));
        assert!(!p.chat_notifies(None, &[]), "rooms not bridged count as matrix");

        let p = set(UpdateNotificationPreferences { chat_enabled: Some(false), ..Default::default() }).unwrap();
        assert!(!p.chat_enabled && !p.chat_notifies(Some("whatsapp"), &[]));
        assert_eq!(get_preferences(&conn).unwrap().chat_muted_networks.len(), 2, "kept");

        // Mail notifications are apart.
        let p = set(UpdateNotificationPreferences { chat_enabled: Some(true), enabled: Some(false), ..Default::default() }).unwrap();
        assert!(!p.enabled && p.chat_notifies(Some("whatsapp"), &[]));

        assert!(set(UpdateNotificationPreferences { chat_muted_networks: Some(vec!["a b".into()]), chat_enabled: Some(false), ..Default::default() }).is_err());
        assert!(get_preferences(&conn).unwrap().chat_enabled, "a rejected update changes nothing");
    }

    #[test]
    fn chat_logins_mute_rooms_only_of_those_logins() {
        let conn = open_test_db();
        let set = |d: UpdateNotificationPreferences| update_preferences(&conn, &d);
        let p = set(UpdateNotificationPreferences {
            chat_muted_logins: Some(vec!["slack:T1-U1".into(), "whatsapp:46700000001".into(), "slack:t1-u1".into()]),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(p.chat_muted_logins, vec!["slack:t1-u1".to_string(), "whatsapp:46700000001".to_string()]);
        let logins = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!p.chat_notifies(Some("slack"), &logins(&["slack:t1-u1"])));
        assert!(p.chat_notifies(Some("slack"), &logins(&["slack:t2-u2"])), "the other workspace");
        assert!(p.chat_notifies(Some("slack"), &logins(&["slack:t1-u1", "slack:t2-u2"])), "a room in both: one still notifies");
        assert!(p.chat_notifies(Some("slack"), &[]), "a room whose login is not known");
        assert_eq!(get_preferences(&conn).unwrap().chat_muted_logins.len(), 2, "kept");
        for bad in ["whatsapp", ":1", "what sapp:1", "whatsapp:", "whatsapp:a b"] {
            assert!(set(UpdateNotificationPreferences { chat_muted_logins: Some(vec![bad.into()]), ..Default::default() }).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_update_enabled() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateNotificationPreferences {
                enabled: Some(false),
                sound: None,
                folders: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert!(!prefs.enabled);
        assert!(prefs.sound, "a new row keeps sound on");
        assert_eq!(prefs.folders, vec!["INBOX".to_string()]);
    }

    #[test]
    fn test_update_folders() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateNotificationPreferences {
                enabled: None,
                sound: None,
                folders: Some(vec!["INBOX".to_string(), "Sent".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();

        assert!(prefs.enabled);
        assert_eq!(
            prefs.folders,
            vec!["INBOX".to_string(), "Sent".to_string()]
        );
    }

    #[test]
    fn test_update_all_fields() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateNotificationPreferences {
                enabled: Some(false),
                sound: Some(true),
                folders: Some(vec!["Drafts".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();

        assert!(!prefs.enabled);
        assert!(prefs.sound);
        assert_eq!(prefs.folders, vec!["Drafts".to_string()]);
    }
}
