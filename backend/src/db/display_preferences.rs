use rusqlite::Connection;
use serde::{Deserialize, Deserializer, Serialize};

/// What a swipe on a message row can do (Settings → Display, phones).
pub const SWIPE_ACTIONS: &[&str] = &["none", "archive", "delete", "read", "star", "spam", "snooze"];
pub const DEFAULT_SWIPE_RIGHT: &str = "read";
pub const DEFAULT_SWIPE_LEFT: &str = "archive";
/// What a swipe on an opened message can do (phones).
pub const READER_SWIPE_ACTIONS: &[&str] = &["none", "back", "previous", "next"];
pub const DEFAULT_READER_SWIPE_RIGHT: &str = "back";
pub const DEFAULT_READER_SWIPE_LEFT: &str = "next";
/// Interface languages: "auto" follows the browser (frontend lib/i18n/languages.ts).
pub const LANGUAGES: &[&str] = &["auto", "en", "sv", "da", "de", "es", "fi", "fr", "it", "nb", "nl", "pt", "ru"];
pub const DEFAULT_LANGUAGE: &str = "auto";
/// Keyboard shortcut sets (frontend lib/shortcuts/presets.ts); "off" turns them off.
pub const KEYBOARD_SHORTCUT_SETS: &[&str] = &["gmail", "outlook", "thunderbird", "off"];
pub const DEFAULT_KEYBOARD_SHORTCUTS: &str = "gmail";
/// Quick filter chips above the message list (frontend QuickFilterChips.tsx),
/// in the order they are shown.
pub const QUICK_FILTERS: &[&str] = &["unread", "flagged", "attachments"];

/// Where sender images come from, in the order they are tried (frontend
/// lib/senderImages.ts, backend crate::avatars). Stored in `user_meta`, not
/// in a column of display_preferences, so no migration is needed.
pub const SENDER_IMAGE_SOURCES: &[&str] = &["contacts", "bimi", "gravatar", "favicon"];
pub const DEFAULT_SENDER_IMAGES: &str = "contacts,bimi";
const META_SENDER_IMAGES: &str = "display.sender_images";
const META_LIST_AVATARS_PHONE: &str = "display.list_avatars_phone";
const META_LIST_AVATARS_WIDE: &str = "display.list_avatars_wide";
/// What the reader shows after Delete or Junk (Settings → Reading): the next
/// message ("next") or the message list ("list"). In `user_meta`.
pub const AFTER_DELETE_CHOICES: &[&str] = &["next", "list"];
pub const DEFAULT_AFTER_DELETE: &str = "next";
const META_AFTER_DELETE: &str = "display.after_delete";
/// The reading pane's action buttons (Settings → Appearance): text on Reply,
/// Reply all and Forward only ("auto"), on all of them ("text"), or icons only
/// ("icons"). In `user_meta`.
pub const READING_PANE_BUTTONS_CHOICES: &[&str] = &["auto", "text", "icons"];
pub const DEFAULT_READING_PANE_BUTTONS: &str = "auto";
const META_READING_PANE_BUTTONS: &str = "display.reading_pane_buttons";
/// How chat messages are laid out (Settings → Chat): per network ("auto":
/// bubbles for phone networks, compact for Slack and Matrix), or always
/// "bubbles" or "compact". In `user_meta`.
pub const CHAT_LAYOUT_CHOICES: &[&str] = &["auto", "bubbles", "compact"];
pub const DEFAULT_CHAT_LAYOUT: &str = "auto";
const META_CHAT_LAYOUT: &str = "display.chat_layout";
/// How long chat media stay in the server's cache after they were last
/// opened (Settings → Chat): 30, 90 or 365 days, or "forever" (only the
/// cache's size cap applies). In `user_meta`.
pub const CHAT_MEDIA_RETENTION_CHOICES: &[&str] = &["30", "90", "365", "forever"];
pub const DEFAULT_CHAT_MEDIA_RETENTION: &str = "90";
const META_CHAT_MEDIA_RETENTION: &str = "display.chat_media_retention";
const META_FOLDER_VIEW: &str = "display.folder_view";
const PIN_PREFIX: &str = "display.folder_pin.";
const META_INBOX_BY_ACCOUNT: &str = "display.inbox_by_account";
/// Whether the people in a chat see that the user is typing (Settings →
/// Chat, default on). In `user_meta`.
const META_CHAT_SEND_TYPING: &str = "display.chat_send_typing";
/// The colour of the mailbox's own mail's dot where the inbox mixes accounts
/// (issue #85): a `fetch_accounts::colour` setting, "auto" by default. The
/// connected accounts keep theirs in `display.account_colours` (see
/// `fetch_accounts::colour`). In `user_meta`.
const META_MAILBOX_COLOUR: &str = "display.mailbox_colour";
/// The account colour dots on message rows at all (default on); off hides
/// them and keeps every account's colour. In `user_meta`.
const META_ACCOUNT_DOTS: &str = "display.account_dots";

/// Checks a sender image source list ("" = none) and returns it in canonical order.
fn normalize_sender_images(value: &str) -> Result<String, String> {
    let mut chosen = Vec::new();
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if !SENDER_IMAGE_SOURCES.contains(&part) {
            return Err(format!("Invalid sender_images: {value}"));
        }
        chosen.push(part);
    }
    Ok(SENDER_IMAGE_SOURCES.iter().copied().filter(|f| chosen.contains(f)).collect::<Vec<_>>().join(","))
}

fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    match conn.query_row("SELECT value FROM user_meta WHERE key = ?1", [key], |r| r.get::<_, String>(0)) {
        Ok(v) => Ok(Some(v)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to get display preferences: {e}")),
    }
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, ?2)", [key, value])
        .map(|_| ())
        .map_err(|e| format!("Failed to update display preferences: {e}"))
}

/// Each pin has its own key so independent updates from two devices merge.
/// Only pins of folders the mailbox has are given out: a folder renamed or
/// deleted in another mail client leaves its pin behind, and that pin must
/// not come back on a later folder of the same name. The stale row stays
/// (a folder list missing a folder for a moment never wipes a pin).
fn folder_pins(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn.prepare("SELECT substr(m.key, length(?1) + 1) FROM user_meta m
        WHERE substr(m.key, 1, length(?1)) = ?1
          AND EXISTS (SELECT 1 FROM folders f WHERE f.name = substr(m.key, length(?1) + 1))
        ORDER BY m.key").map_err(|e| e.to_string())?;
    stmt.query_map([PIN_PREFIX], |r| r.get(0)).map_err(|e| e.to_string())?
        .collect::<Result<_, _>>().map_err(|e| e.to_string())
}

pub fn delete_folder_pin(conn: &Connection, name: &str) -> Result<(), String> {
    conn.execute("DELETE FROM user_meta WHERE key = ?1", [format!("{PIN_PREFIX}{name}")])
        .map(|_| ()).map_err(|e| e.to_string())
}

pub fn rename_folder_pins(conn: &Connection, old: &str, new: &str, delimiter: Option<&str>) -> Result<(), String> {
    let old_key = format!("{PIN_PREFIX}{old}");
    let new_key = format!("{PIN_PREFIX}{new}");
    conn.execute("UPDATE OR REPLACE user_meta SET key = ?2 || substr(key, length(?1) + 1)
        WHERE key = ?1 OR substr(key, 1, length(?1 || ?3)) = ?1 || ?3",
        rusqlite::params![old_key, new_key, delimiter.filter(|d| !d.is_empty())])
        .map(|_| ()).map_err(|e| e.to_string())
}

/// The sender image settings kept in `user_meta`, with their defaults.
fn with_meta(conn: &Connection, mut prefs: DisplayPreferences) -> Result<DisplayPreferences, String> {
    prefs.sender_images = meta_get(conn, META_SENDER_IMAGES)?
        .and_then(|v| normalize_sender_images(&v).ok())
        .unwrap_or_else(|| DEFAULT_SENDER_IMAGES.to_string());
    prefs.list_avatars_phone = meta_get(conn, META_LIST_AVATARS_PHONE)?.is_none_or(|v| v != "0");
    prefs.list_avatars_wide = meta_get(conn, META_LIST_AVATARS_WIDE)?.is_some_and(|v| v == "1");
    prefs.after_delete = meta_get(conn, META_AFTER_DELETE)?
        .filter(|v| AFTER_DELETE_CHOICES.contains(&v.as_str()))
        .unwrap_or_else(|| DEFAULT_AFTER_DELETE.to_string());
    prefs.reading_pane_buttons = meta_get(conn, META_READING_PANE_BUTTONS)?
        .filter(|v| READING_PANE_BUTTONS_CHOICES.contains(&v.as_str()))
        .unwrap_or_else(|| DEFAULT_READING_PANE_BUTTONS.to_string());
    prefs.chat_layout = meta_get(conn, META_CHAT_LAYOUT)?
        .filter(|v| CHAT_LAYOUT_CHOICES.contains(&v.as_str()))
        .unwrap_or_else(|| DEFAULT_CHAT_LAYOUT.to_string());
    prefs.chat_media_retention = chat_media_retention(conn)?;
    prefs.folder_view = meta_get(conn, META_FOLDER_VIEW)?.unwrap_or_else(|| "all".into());
    prefs.pinned_folders = folder_pins(conn)?;
    prefs.inbox_by_account = meta_get(conn, META_INBOX_BY_ACCOUNT)?.is_none_or(|v| v != "0");
    prefs.chat_send_typing = chat_send_typing(conn)?;
    prefs.mailbox_colour = meta_get(conn, META_MAILBOX_COLOUR)?
        .filter(|v| crate::db::fetch_accounts::colour::valid(v))
        .unwrap_or_else(|| crate::db::fetch_accounts::colour::AUTO.to_string());
    prefs.account_dots = meta_get(conn, META_ACCOUNT_DOTS)?.is_none_or(|v| v != "0");
    Ok(prefs)
}

/// How long chat media are kept in the cache (see CHAT_MEDIA_RETENTION_CHOICES).
pub fn chat_media_retention(conn: &Connection) -> Result<String, String> {
    Ok(meta_get(conn, META_CHAT_MEDIA_RETENTION)?
        .filter(|v| CHAT_MEDIA_RETENTION_CHOICES.contains(&v.as_str()))
        .unwrap_or_else(|| DEFAULT_CHAT_MEDIA_RETENTION.to_string()))
}

/// Whether the user's typing is shown to the people in a chat (default on).
pub fn chat_send_typing(conn: &Connection) -> Result<bool, String> {
    Ok(meta_get(conn, META_CHAT_SEND_TYPING)?.is_none_or(|v| v != "0"))
}

/// The sender image sources chosen (see SENDER_IMAGE_SOURCES).
pub fn sender_images(conn: &Connection) -> Result<String, String> {
    Ok(meta_get(conn, META_SENDER_IMAGES)?
        .and_then(|v| normalize_sender_images(&v).ok())
        .unwrap_or_else(|| DEFAULT_SENDER_IMAGES.to_string()))
}

/// Checks a quick filter list ("" = none, otherwise a comma list of
/// QUICK_FILTERS) and returns it in canonical order without repeats.
fn normalize_quick_filters(value: &str) -> Result<String, String> {
    let mut chosen = Vec::new();
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if !QUICK_FILTERS.contains(&part) {
            return Err(format!("Invalid quick_filters: {value}"));
        }
        chosen.push(part);
    }
    if !value.trim().is_empty() && chosen.is_empty() {
        return Err(format!("Invalid quick_filters: {value}"));
    }
    Ok(QUICK_FILTERS.iter().copied().filter(|f| chosen.contains(f)).collect::<Vec<_>>().join(","))
}

#[derive(Debug, Clone, Serialize)]
pub struct DisplayPreferences {
    pub density: String,
    pub theme: String,
    /// "auto" or a language code (see LANGUAGES).
    pub language: String,
    pub compose_format: String,
    pub deep_index: bool,
    pub animation_mode: Option<String>,
    pub updated_at: String,
    pub mobile_nav_style: Option<String>,
    pub mobile_nav_tabs: Option<String>,
    pub mobile_compose: Option<String>,
    /// What swiping a message row right / left does on a phone (see SWIPE_ACTIONS).
    pub swipe_right: String,
    pub swipe_left: String,
    /// The same for an opened message (see READER_SWIPE_ACTIONS).
    pub reader_swipe_right: String,
    pub reader_swipe_left: String,
    /// Seconds to wait before actually sending (0 = send immediately).
    pub undo_send_delay: i64,
    /// 'browser' or 'iso' (Swedish style: 2026-12-03 14:00).
    pub date_format: String,
    /// Colour palette: rave, nordic, forest, ocean, rose, graphite, contrast or custom.
    pub palette: String,
    /// Accent of the custom palette (#rrggbb) and its background tone (warm/neutral/cool).
    pub custom_accent: String,
    pub custom_tint: String,
    /// Layout (V057): reading pane right, bottom or off; conversations in the
    /// list on/off; mark read after N seconds (0 = when opened, -1 = never).
    pub reading_pane: String,
    pub conversation_view: bool,
    pub mark_read_delay: i64,
    /// The archive folder's years in the folder tree (V074).
    pub archive_by_year: bool,
    /// Mail designed for a light background in the dark theme, with the
    /// automatic email theme: "dim" (default), "invert" or "show".
    pub light_emails_dark: String,
    /// The keyboard shortcut set (see KEYBOARD_SHORTCUT_SETS, V086).
    pub keyboard_shortcuts: String,
    /// The quick filter chips shown (V089): None = the default (all of
    /// QUICK_FILTERS), "" = none, otherwise a comma list of them.
    pub quick_filters: Option<String>,
    /// Sender image sources, a comma list of SENDER_IMAGE_SOURCES ("" = none).
    pub sender_images: String,
    /// Sender circles in the message list on phones (default on) and in wide
    /// layouts (default off).
    pub list_avatars_phone: bool,
    pub list_avatars_wide: bool,
    /// After Delete or Junk in the reader: "next" opens the next message,
    /// "list" goes back to the message list (see AFTER_DELETE_CHOICES).
    pub after_delete: String,
    /// Text or icons on the reading pane's buttons (see READING_PANE_BUTTONS_CHOICES).
    pub reading_pane_buttons: String,
    /// Chat message layout (see CHAT_LAYOUT_CHOICES).
    pub chat_layout: String,
    /// How long chat media stay cached (see CHAT_MEDIA_RETENTION_CHOICES).
    pub chat_media_retention: String,
    /// The mail sidebar: "all" folders or "unread_pinned" (folders with
    /// unread mail, pinned ones and their parents).
    pub folder_view: String,
    /// Full IMAP paths of the pinned folders, one `user_meta` key each.
    pub pinned_folders: Vec<String>,
    /// The inbox's mail per connected account, as entries under it in the
    /// folder tree (default on).
    pub inbox_by_account: bool,
    /// The people in a chat see that the user is typing (default on).
    pub chat_send_typing: bool,
    /// The colour of the dot on the mailbox's own mail where the inbox mixes
    /// accounts ("auto", "none" or a colour name, see `fetch_accounts::colour`).
    pub mailbox_colour: String,
    /// Account colour dots on message rows (default on).
    pub account_dots: bool,
}

/// One folder to pin or unpin in the "unread_pinned" sidebar.
#[derive(Debug, Deserialize)]
pub struct FolderPin {
    pub name: String,
    pub pinned: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct UpdateDisplayPreferences {
    pub density: Option<String>,
    pub theme: Option<String>,
    pub language: Option<String>,
    pub compose_format: Option<String>,
    pub deep_index: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_animation_mode_field")]
    pub animation_mode: Option<Option<String>>,
    pub mobile_nav_style: Option<String>,
    pub mobile_nav_tabs: Option<String>,
    pub mobile_compose: Option<String>,
    #[serde(default)]
    pub swipe_right: Option<String>,
    #[serde(default)]
    pub swipe_left: Option<String>,
    #[serde(default)]
    pub reader_swipe_right: Option<String>,
    #[serde(default)]
    pub reader_swipe_left: Option<String>,
    #[serde(default)]
    pub date_format: Option<String>,
    pub undo_send_delay: Option<i64>,
    #[serde(default)]
    pub palette: Option<String>,
    #[serde(default)]
    pub custom_accent: Option<String>,
    #[serde(default)]
    pub custom_tint: Option<String>,
    #[serde(default)]
    pub reading_pane: Option<String>,
    #[serde(default)]
    pub conversation_view: Option<bool>,
    #[serde(default)]
    pub mark_read_delay: Option<i64>,
    #[serde(default)]
    pub archive_by_year: Option<bool>,
    pub light_emails_dark: Option<String>,
    #[serde(default)]
    pub keyboard_shortcuts: Option<String>,
    /// Some(None) (JSON null) goes back to the default.
    #[serde(default, deserialize_with = "deserialize_animation_mode_field")]
    pub quick_filters: Option<Option<String>>,
    #[serde(default)]
    pub sender_images: Option<String>,
    #[serde(default)]
    pub list_avatars_phone: Option<bool>,
    #[serde(default)]
    pub list_avatars_wide: Option<bool>,
    #[serde(default)]
    pub after_delete: Option<String>,
    #[serde(default)]
    pub reading_pane_buttons: Option<String>,
    #[serde(default)]
    pub chat_layout: Option<String>,
    #[serde(default)]
    pub chat_media_retention: Option<String>,
    #[serde(default)]
    pub inbox_by_account: Option<bool>,
    #[serde(default)]
    pub folder_view: Option<String>,
    /// Pins or unpins one folder; other pins are left as they are.
    #[serde(default)]
    pub folder_pin: Option<FolderPin>,
    #[serde(default)]
    pub chat_send_typing: Option<bool>,
    #[serde(default)]
    pub mailbox_colour: Option<String>,
    #[serde(default)]
    pub account_dots: Option<bool>,
}

fn deserialize_animation_mode_field<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(Some(value))
}

// The column darken_light_emails (V075) holds the choice as a number: 0 dim
// (the default, also for rows from before the choice had three values),
// 1 invert, 2 show as designed.
fn light_emails_dark_name(code: i64) -> &'static str {
    match code {
        1 => "invert",
        2 => "show",
        _ => "dim",
    }
}

fn light_emails_dark_code(name: &str) -> Option<i64> {
    match name {
        "dim" => Some(0),
        "invert" => Some(1),
        "show" => Some(2),
        _ => None,
    }
}

/// Retrieve the singleton display preferences row.
/// Returns sensible defaults if the row does not yet exist.
pub fn get_preferences(conn: &Connection) -> Result<DisplayPreferences, String> {
    let result = conn.query_row(
        "SELECT density, theme, language, compose_format, deep_index, animation_mode, updated_at,
                mobile_nav_style, mobile_nav_tabs, mobile_compose, undo_send_delay, date_format,
                palette, custom_accent, custom_tint,
                reading_pane, conversation_view, mark_read_delay,
                swipe_right, swipe_left, reader_swipe_right, reader_swipe_left,
                archive_by_year, darken_light_emails, keyboard_shortcuts, quick_filters
         FROM display_preferences WHERE id = 1",
        [],
        |row| {
            let deep_index_int: i32 = row.get(4)?;
            Ok(DisplayPreferences {
                density: row.get(0)?,
                theme: row.get(1)?,
                language: row.get(2)?,
                compose_format: row.get(3)?,
                deep_index: deep_index_int != 0,
                animation_mode: row.get(5)?,
                updated_at: row.get(6)?,
                mobile_nav_style: row.get(7)?,
                mobile_nav_tabs: row.get(8)?,
                mobile_compose: row.get(9)?,
                swipe_right: row.get::<_, Option<String>>("swipe_right")?.unwrap_or_else(|| DEFAULT_SWIPE_RIGHT.to_string()),
                swipe_left: row.get::<_, Option<String>>("swipe_left")?.unwrap_or_else(|| DEFAULT_SWIPE_LEFT.to_string()),
                reader_swipe_right: row
                    .get::<_, Option<String>>("reader_swipe_right")?
                    .unwrap_or_else(|| DEFAULT_READER_SWIPE_RIGHT.to_string()),
                reader_swipe_left: row
                    .get::<_, Option<String>>("reader_swipe_left")?
                    .unwrap_or_else(|| DEFAULT_READER_SWIPE_LEFT.to_string()),
                undo_send_delay: row.get::<_, Option<i64>>(10)?.unwrap_or(5),
                date_format: row.get::<_, Option<String>>(11)?.unwrap_or_else(|| "browser".to_string()),
                palette: row.get::<_, Option<String>>(12)?.unwrap_or_else(|| "rave".to_string()),
                custom_accent: row.get::<_, Option<String>>(13)?.unwrap_or_else(|| "#d9772b".to_string()),
                custom_tint: row.get::<_, Option<String>>(14)?.unwrap_or_else(|| "warm".to_string()),
                reading_pane: row.get::<_, Option<String>>(15)?.unwrap_or_else(|| "right".to_string()),
                conversation_view: row.get::<_, Option<i64>>(16)?.unwrap_or(1) != 0,
                mark_read_delay: row.get::<_, Option<i64>>(17)?.unwrap_or(0),
                archive_by_year: row.get::<_, Option<i64>>("archive_by_year")?.unwrap_or(1) != 0,
                light_emails_dark: light_emails_dark_name(row.get::<_, Option<i64>>("darken_light_emails")?.unwrap_or(0)).to_string(),
                keyboard_shortcuts: row
                    .get::<_, Option<String>>("keyboard_shortcuts")?
                    .filter(|v| KEYBOARD_SHORTCUT_SETS.contains(&v.as_str()))
                    .unwrap_or_else(|| DEFAULT_KEYBOARD_SHORTCUTS.to_string()),
                quick_filters: row
                    .get::<_, Option<String>>("quick_filters")?
                    .and_then(|v| normalize_quick_filters(&v).ok()),
                sender_images: String::new(),
                list_avatars_phone: true,
                list_avatars_wide: false,
                after_delete: String::new(),
                reading_pane_buttons: String::new(),
                chat_layout: String::new(),
                chat_media_retention: String::new(),
                folder_view: "all".into(),
                pinned_folders: Vec::new(),
                inbox_by_account: true,
                chat_send_typing: true,
                mailbox_colour: String::new(),
                account_dots: true,
            })
        },
    );

    let prefs = match result {
        Ok(prefs) => Ok(prefs),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(DisplayPreferences {
            density: "comfortable".to_string(),
            theme: "system".to_string(),
            language: DEFAULT_LANGUAGE.to_string(),
            compose_format: "html".to_string(),
            // Full-text search (bodies and attachments) is what people come for:
            // on for new users; a stored row keeps the user's own choice.
            deep_index: true,
            animation_mode: None,
            updated_at: String::new(),
            mobile_nav_style: None,
            mobile_nav_tabs: None,
            mobile_compose: None,
            swipe_right: DEFAULT_SWIPE_RIGHT.to_string(),
            swipe_left: DEFAULT_SWIPE_LEFT.to_string(),
            reader_swipe_right: DEFAULT_READER_SWIPE_RIGHT.to_string(),
            reader_swipe_left: DEFAULT_READER_SWIPE_LEFT.to_string(),
            undo_send_delay: 5,
            date_format: "browser".to_string(),
            palette: "rave".to_string(),
            custom_accent: "#d9772b".to_string(),
            custom_tint: "warm".to_string(),
            reading_pane: "right".to_string(),
            conversation_view: true,
            mark_read_delay: 0,
            archive_by_year: true,
            light_emails_dark: "dim".to_string(),
            keyboard_shortcuts: DEFAULT_KEYBOARD_SHORTCUTS.to_string(),
            quick_filters: None,
            sender_images: String::new(),
            list_avatars_phone: true,
            list_avatars_wide: false,
            after_delete: String::new(),
            reading_pane_buttons: String::new(),
            chat_layout: String::new(),
            chat_media_retention: String::new(),
            folder_view: "all".into(),
            pinned_folders: Vec::new(),
            inbox_by_account: true,
            chat_send_typing: true,
            mailbox_colour: String::new(),
            account_dots: true,
        }),
        Err(e) => Err(format!("Failed to get display preferences: {e}")),
    }?;
    with_meta(conn, prefs)
}

/// Update the singleton display preferences row.
/// Only provided fields are changed. Returns the updated preferences.
pub fn update_preferences(
    conn: &Connection,
    data: &UpdateDisplayPreferences,
) -> Result<DisplayPreferences, String> {
    if let Some(view) = &data.folder_view
        && !matches!(view.as_str(), "all" | "unread_pinned")
    {
        return Err("Invalid folder_view: unknown view".into());
    }
    if let Some(pin) = &data.folder_pin
        && (pin.name.is_empty() || pin.name.chars().any(char::is_control))
    {
        return Err("Invalid folder_pin: invalid folder name".into());
    }
    // Ensure the row exists.
    conn.execute(
        // The reader swipe defaults are set here: their column defaults (V059) were swapped by V060.
        // So is the language: its column default is still 'en' (V013), now "auto" (V062).
        "INSERT OR IGNORE INTO display_preferences (id, reader_swipe_right, reader_swipe_left, language, deep_index) VALUES (1, ?1, ?2, ?3, 1)",
        rusqlite::params![DEFAULT_READER_SWIPE_RIGHT, DEFAULT_READER_SWIPE_LEFT, DEFAULT_LANGUAGE],
    )
    .map_err(|e| format!("Failed to ensure preferences row: {e}"))?;

    let mut sets = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let mut idx = 1;

    if let Some(ref density) = data.density {
        if density != "compact" && density != "comfortable" {
            return Err(format!("Invalid density: {density}"));
        }
        sets.push(format!("density = ?{idx}"));
        values.push(Box::new(density.clone()));
        idx += 1;
    }
    if let Some(ref theme) = data.theme {
        if theme != "light" && theme != "dark" && theme != "system" {
            return Err(format!("Invalid theme: {theme}"));
        }
        sets.push(format!("theme = ?{idx}"));
        values.push(Box::new(theme.clone()));
        idx += 1;
    }
    if let Some(ref language) = data.language {
        if !LANGUAGES.contains(&language.as_str()) {
            return Err(format!("Invalid language: {language}"));
        }
        sets.push(format!("language = ?{idx}"));
        values.push(Box::new(language.clone()));
        idx += 1;
    }
    if let Some(ref compose_format) = data.compose_format {
        if compose_format != "html" && compose_format != "text" {
            return Err(format!("Invalid compose_format: {compose_format}"));
        }
        sets.push(format!("compose_format = ?{idx}"));
        values.push(Box::new(compose_format.clone()));
        idx += 1;
    }
    if let Some(deep_index) = data.deep_index {
        sets.push(format!("deep_index = ?{idx}"));
        values.push(Box::new(deep_index as i32));
        idx += 1;
    }
    if let Some(ref animation_mode) = data.animation_mode {
        if let Some(value) = animation_mode
            && value != "rich"
            && value != "medium"
            && value != "subtle"
            && value != "off"
        {
            return Err(format!("Invalid animation_mode: {value}"));
        }
        sets.push(format!("animation_mode = ?{idx}"));
        values.push(Box::new(animation_mode.clone()));
        idx += 1;
    }
    if let Some(ref v) = data.mobile_nav_style {
        if v != "tabs" && v != "drawer" {
            return Err(format!("Invalid mobile_nav_style: {v}"));
        }
        sets.push(format!("mobile_nav_style = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    if let Some(ref v) = data.mobile_nav_tabs {
        sets.push(format!("mobile_nav_tabs = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    if let Some(ref v) = data.mobile_compose {
        if v != "fab" && v != "tab" {
            return Err(format!("Invalid mobile_compose: {v}"));
        }
        sets.push(format!("mobile_compose = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    for (column, value, allowed) in [
        ("swipe_right", &data.swipe_right, SWIPE_ACTIONS),
        ("swipe_left", &data.swipe_left, SWIPE_ACTIONS),
        ("reader_swipe_right", &data.reader_swipe_right, READER_SWIPE_ACTIONS),
        ("reader_swipe_left", &data.reader_swipe_left, READER_SWIPE_ACTIONS),
    ] {
        if let Some(v) = value {
            if !allowed.contains(&v.as_str()) {
                return Err(format!("Invalid {column}: {v}"));
            }
            sets.push(format!("{column} = ?{idx}"));
            values.push(Box::new(v.clone()));
            idx += 1;
        }
    }
    if let Some(ref v) = data.date_format {
        if v != "browser" && v != "iso" {
            return Err(format!("Invalid date_format: {v}"));
        }
        sets.push(format!("date_format = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    if let Some(ref v) = data.palette {
        if !matches!(v.as_str(), "rave" | "nordic" | "forest" | "ocean" | "rose" | "graphite" | "contrast" | "custom") {
            return Err(format!("Invalid palette: {v}"));
        }
        sets.push(format!("palette = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    if let Some(ref v) = data.custom_accent {
        let ok = v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit());
        if !ok {
            return Err(format!("Invalid custom_accent: {v}"));
        }
        sets.push(format!("custom_accent = ?{idx}"));
        values.push(Box::new(v.to_ascii_lowercase()));
        idx += 1;
    }
    if let Some(ref v) = data.custom_tint {
        if !matches!(v.as_str(), "warm" | "neutral" | "cool") {
            return Err(format!("Invalid custom_tint: {v}"));
        }
        sets.push(format!("custom_tint = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    if let Some(ref v) = data.reading_pane {
        if !matches!(v.as_str(), "right" | "bottom" | "off") {
            return Err(format!("Invalid reading_pane: {v}"));
        }
        sets.push(format!("reading_pane = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    if let Some(v) = data.conversation_view {
        sets.push(format!("conversation_view = ?{idx}"));
        values.push(Box::new(v as i32));
        idx += 1;
    }
    if let Some(v) = data.archive_by_year {
        sets.push(format!("archive_by_year = ?{idx}"));
        values.push(Box::new(v as i32));
        idx += 1;
    }
    if let Some(v) = &data.light_emails_dark {
        let code = light_emails_dark_code(v).ok_or_else(|| format!("Invalid light_emails_dark: {v}"))?;
        sets.push(format!("darken_light_emails = ?{idx}"));
        values.push(Box::new(code));
        idx += 1;
    }
    if let Some(v) = &data.keyboard_shortcuts {
        if !KEYBOARD_SHORTCUT_SETS.contains(&v.as_str()) {
            return Err(format!("Invalid keyboard_shortcuts: {v}"));
        }
        sets.push(format!("keyboard_shortcuts = ?{idx}"));
        values.push(Box::new(v.clone()));
        idx += 1;
    }
    if let Some(v) = &data.quick_filters {
        let stored = v.as_deref().map(normalize_quick_filters).transpose()?;
        sets.push(format!("quick_filters = ?{idx}"));
        values.push(Box::new(stored));
        idx += 1;
    }
    if let Some(v) = data.mark_read_delay {
        if !(-1..=60).contains(&v) {
            return Err(format!("Invalid mark_read_delay: {v} (must be -1-60)"));
        }
        sets.push(format!("mark_read_delay = ?{idx}"));
        values.push(Box::new(v));
        idx += 1;
    }
    if let Some(delay) = data.undo_send_delay {
        if !(0..=60).contains(&delay) {
            return Err(format!("Invalid undo_send_delay: {delay} (must be 0-60)"));
        }
        sets.push(format!("undo_send_delay = ?{idx}"));
        values.push(Box::new(delay));
        idx += 1;
    }

    // Kept in user_meta (checked before anything is written).
    let sender_images = data.sender_images.as_deref().map(normalize_sender_images).transpose()?;
    if let Some(v) = data.after_delete.as_deref() {
        if !AFTER_DELETE_CHOICES.contains(&v) {
            return Err(format!("Invalid after_delete: {v}"));
        }
        meta_set(conn, META_AFTER_DELETE, v)?;
    }
    if let Some(v) = data.reading_pane_buttons.as_deref() {
        if !READING_PANE_BUTTONS_CHOICES.contains(&v) {
            return Err(format!("Invalid reading_pane_buttons: {v}"));
        }
        meta_set(conn, META_READING_PANE_BUTTONS, v)?;
    }
    if let Some(v) = data.chat_layout.as_deref() {
        if !CHAT_LAYOUT_CHOICES.contains(&v) {
            return Err(format!("Invalid chat_layout: {v}"));
        }
        meta_set(conn, META_CHAT_LAYOUT, v)?;
    }
    if let Some(v) = data.mailbox_colour.as_deref() {
        if !crate::db::fetch_accounts::colour::valid(v) {
            return Err(format!("Invalid mailbox_colour: {v}"));
        }
        meta_set(conn, META_MAILBOX_COLOUR, v)?;
    }
    if let Some(v) = data.chat_media_retention.as_deref() {
        if !CHAT_MEDIA_RETENTION_CHOICES.contains(&v) {
            return Err(format!("Invalid chat_media_retention: {v}"));
        }
        meta_set(conn, META_CHAT_MEDIA_RETENTION, v)?;
    }
    if let Some(v) = &sender_images {
        meta_set(conn, META_SENDER_IMAGES, v)?;
    }
    for (key, value) in [
        (META_LIST_AVATARS_PHONE, data.list_avatars_phone),
        (META_LIST_AVATARS_WIDE, data.list_avatars_wide),
        (META_INBOX_BY_ACCOUNT, data.inbox_by_account),
        (META_CHAT_SEND_TYPING, data.chat_send_typing),
        (META_ACCOUNT_DOTS, data.account_dots),
    ] {
        if let Some(on) = value {
            meta_set(conn, key, if on { "1" } else { "0" })?;
        }
    }

    if let Some(view) = &data.folder_view {
        meta_set(conn, META_FOLDER_VIEW, view)?;
    }
    if let Some(pin) = &data.folder_pin {
        if pin.pinned {
            // A device with an old folder list may still show a deleted or renamed path.
            let saved = conn.execute("INSERT OR REPLACE INTO user_meta (key, value)
                SELECT ?1 || name, '1' FROM folders WHERE name = ?2",
                rusqlite::params![PIN_PREFIX, pin.name]).map_err(|e| format!("Failed to pin folder: {e}"))?;
            if saved == 0 {
                return Err("Invalid folder_pin: folder no longer exists".into());
            }
        } else {
            delete_folder_pin(conn, &pin.name)?;
        }
    }

    if sets.is_empty() {
        return get_preferences(conn);
    }

    sets.push("updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')".to_string());
    let set_clause = sets.join(", ");
    let sql = format!("UPDATE display_preferences SET {set_clause} WHERE id = ?{idx}");
    values.push(Box::new(1_i32));

    let params_refs: Vec<&dyn rusqlite::types::ToSql> = values.iter().map(|v| v.as_ref()).collect();

    conn.execute(&sql, params_refs.as_slice())
        .map_err(|e| format!("Failed to update display preferences: {e}"))?;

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

        assert_eq!(prefs.density, "comfortable");
        assert_eq!(prefs.theme, "system");
        assert_eq!(prefs.language, "auto");
        assert_eq!(prefs.compose_format, "html");
    }

    #[test]
    fn test_update_density() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: Some("compact".to_string()),
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(prefs.density, "compact");
        assert_eq!(prefs.theme, "system");
        assert_eq!(prefs.language, "auto");
    }

    #[test]
    fn test_update_theme() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: Some("dark".to_string()),
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(prefs.density, "comfortable");
        assert_eq!(prefs.theme, "dark");
    }

    #[test]
    fn test_update_all_fields() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: Some("compact".to_string()),
                theme: Some("light".to_string()),
                language: Some("sv".to_string()),
                compose_format: None,
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(prefs.density, "compact");
        assert_eq!(prefs.theme, "light");
        assert_eq!(prefs.language, "sv");
    }

    #[test]
    fn test_language_values() {
        let conn = open_test_db();
        for language in ["sv", "en", "de", "nb", "pt", "auto"] {
            let prefs = update_preferences(
                &conn,
                &UpdateDisplayPreferences { language: Some(language.to_string()), ..Default::default() },
            )
            .unwrap();
            assert_eq!(prefs.language, language);
        }
        for bad in ["", "xx", "no", "EN", "sv-SE", "pt-BR", "auto "] {
            let err = update_preferences(
                &conn,
                &UpdateDisplayPreferences { language: Some(bad.to_string()), ..Default::default() },
            )
            .unwrap_err();
            assert!(err.starts_with("Invalid language"), "{bad}: {err}");
        }
    }

    #[test]
    fn test_v062_moves_the_old_default_to_auto() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        // A database from before V062: a row on the old default and the column default 'en'.
        conn.execute_batch(include_str!("../../migrations/V013__display_preferences.sql")).unwrap();
        conn.execute("INSERT INTO display_preferences (id) VALUES (1)", []).unwrap();
        let before: String = conn.query_row("SELECT language FROM display_preferences", [], |r| r.get(0)).unwrap();
        assert_eq!(before, "en");
        conn.execute_batch(include_str!("../../migrations/V062__language_auto.sql")).unwrap();
        let after: String = conn.query_row("SELECT language FROM display_preferences", [], |r| r.get(0)).unwrap();
        assert_eq!(after, "auto");
    }

    #[test]
    fn test_new_row_gets_auto_language() {
        let conn = open_test_db();
        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences { theme: Some("dark".to_string()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(prefs.language, "auto");
    }

    #[test]
    fn test_invalid_density_rejected() {
        let conn = open_test_db();

        let result = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: Some("invalid".to_string()),
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        );

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid density"));
    }

    #[test]
    fn test_invalid_theme_rejected() {
        let conn = open_test_db();

        let result = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: Some("rainbow".to_string()),
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        );

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid theme"));
    }

    #[test]
    fn test_update_compose_format() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: Some("text".to_string()),
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(prefs.compose_format, "text");
        assert_eq!(prefs.density, "comfortable");
    }

    #[test]
    fn test_invalid_compose_format_rejected() {
        let conn = open_test_db();

        let result = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: Some("markdown".to_string()),
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        );

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid compose_format"));
    }

    #[test]
    fn test_empty_update_returns_defaults() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(prefs.density, "comfortable");
        assert_eq!(prefs.theme, "system");
    }

    #[test]
    fn test_read_defaults_animation_mode_none() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();

        assert_eq!(prefs.animation_mode, None);
    }

    #[test]
    fn test_update_animation_mode_valid() {
        let conn = open_test_db();

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: Some(Some("medium".to_string())),
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(prefs.animation_mode.as_deref(), Some("medium"));
    }

    #[test]
    fn test_update_animation_mode_invalid() {
        let conn = open_test_db();

        let result = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: Some(Some("ultra".to_string())),
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        );

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid animation_mode"));
    }

    #[test]
    fn test_update_animation_mode_null_clears_value() {
        let conn = open_test_db();

        let set_prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: Some(Some("medium".to_string())),
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(set_prefs.animation_mode.as_deref(), Some("medium"));

        let cleared_prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: Some(None),
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(cleared_prefs.animation_mode, None);
    }

    #[test]
    fn test_update_animation_mode_omitted_keeps_existing_value() {
        let conn = open_test_db();

        let set_prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: None,
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: Some(Some("subtle".to_string())),
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(set_prefs.animation_mode.as_deref(), Some("subtle"));

        let updated_prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences {
                density: Some("compact".to_string()),
                theme: None,
                language: None,
                compose_format: None,
                deep_index: None,
                animation_mode: None,
                mobile_nav_style: None,
                mobile_nav_tabs: None,
                mobile_compose: None,
                swipe_right: None,
                swipe_left: None,
                reader_swipe_right: None,
                reader_swipe_left: None,
                date_format: None,
                undo_send_delay: None,
                palette: None,
                custom_accent: None,
                custom_tint: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(updated_prefs.density, "compact");
        assert_eq!(updated_prefs.animation_mode.as_deref(), Some("subtle"));
    }

    #[test]
    fn folder_view_and_individual_pins_follow_folder_changes() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!(prefs.folder_view, "all");
        assert!(prefs.pinned_folders.is_empty());
        let pin = |name: &str, pinned| update_preferences(&conn, &UpdateDisplayPreferences {
            folder_pin: Some(FolderPin { name: name.into(), pinned }), ..Default::default()
        }).unwrap();
        update_preferences(&conn, &UpdateDisplayPreferences {
            folder_view: Some("unread_pinned".into()), ..Default::default()
        }).unwrap();
        for name in ["Work", "Work.Customers", "Workshop", "Receipts"] {
            crate::db::folders::insert_folder_if_new(&conn, name, Some("."), "").unwrap();
        }
        for name in ["Work", "Work.Customers", "Workshop", "Work.Customers"] {
            pin(name, true);
        }
        conn.execute("INSERT INTO messages (uid, folder, date) VALUES (1, 'Work.Customers', '')", []).unwrap();
        conn.execute("INSERT INTO tags (id, name) VALUES ('a','Work')", []).unwrap();
        conn.execute("INSERT INTO message_tags (tag_id, message_uid, message_folder) VALUES ('a',1,'Work.Customers')", []).unwrap();
        crate::db::folders::rename_folder_in_cache(&conn, "Work", "Clients").unwrap();
        let tagged: String = conn.query_row("SELECT message_folder FROM message_tags WHERE tag_id='a'", [], |r| r.get(0)).unwrap();
        assert_eq!(tagged, "Clients.Customers");
        assert!(update_preferences(&conn, &UpdateDisplayPreferences {
            folder_pin: Some(FolderPin { name: "Work".into(), pinned: true }), ..Default::default()
        }).is_err());
        // A second device adds a pin after the rename, using only the changed path.
        let prefs = pin("Receipts", true);
        assert_eq!(prefs.pinned_folders, ["Clients", "Clients.Customers", "Receipts", "Workshop"]);
        assert_eq!(prefs.folder_view, "unread_pinned");
        crate::db::folders::delete_folder_and_messages(&conn, "Clients").unwrap();
        assert_eq!(pin("Workshop", false).pinned_folders, ["Clients.Customers", "Receipts"]);
        assert!(update_preferences(&conn, &UpdateDisplayPreferences {
            folder_view: Some("invalid".into()), ..Default::default()
        }).is_err());
    }

    #[test]
    fn pins_of_folders_gone_elsewhere_are_not_given_out() {
        let conn = open_test_db();
        for name in ["Projects", "Old"] {
            crate::db::folders::insert_folder_if_new(&conn, name, Some("."), "").unwrap();
        }
        for name in ["Projects", "Old"] {
            update_preferences(&conn, &UpdateDisplayPreferences {
                folder_pin: Some(FolderPin { name: name.into(), pinned: true }), ..Default::default()
            }).unwrap();
        }
        // Renamed in another mail client: the sync drops "Old" from the cache, the pin row stays.
        conn.execute("DELETE FROM folders WHERE name = 'Old'", []).unwrap();
        assert_eq!(get_preferences(&conn).unwrap().pinned_folders, ["Projects"]);
        // The row is kept on purpose (a cache rebuilt from scratch must not lose pins),
        // so the folder showing up again brings its pin back.
        crate::db::folders::insert_folder_if_new(&conn, "Old", Some("."), "").unwrap();
        assert_eq!(get_preferences(&conn).unwrap().pinned_folders, ["Old", "Projects"]);
    }

    fn blank() -> UpdateDisplayPreferences {
        UpdateDisplayPreferences::default()
    }

    #[test]
    fn test_undo_send_delay_default_is_5() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!(prefs.undo_send_delay, 5);
    }

    #[test]
    fn test_undo_send_delay_round_trip() {
        let conn = open_test_db();
        for delay in [0_i64, 5, 10, 30, 60] {
            let prefs = update_preferences(&conn, &UpdateDisplayPreferences { undo_send_delay: Some(delay), ..blank() }).unwrap();
            assert_eq!(prefs.undo_send_delay, delay, "failed for delay={delay}");
        }
    }

    #[test]
    fn test_undo_send_delay_invalid_rejected() {
        let conn = open_test_db();
        assert!(update_preferences(&conn, &UpdateDisplayPreferences { undo_send_delay: Some(-1), ..blank() }).is_err());
        assert!(update_preferences(&conn, &UpdateDisplayPreferences { undo_send_delay: Some(61), ..blank() }).is_err());
    }

    #[test]
    fn test_undo_send_delay_none_keeps_existing() {
        let conn = open_test_db();
        update_preferences(&conn, &UpdateDisplayPreferences { undo_send_delay: Some(10), ..blank() }).unwrap();
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { density: Some("compact".to_string()), ..blank() }).unwrap();
        assert_eq!(prefs.undo_send_delay, 10);
    }

    #[test]
    fn test_layout_defaults() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!(prefs.reading_pane, "right");
        assert!(prefs.conversation_view);
        assert_eq!(prefs.mark_read_delay, 0);
        // Also once the row exists (the column defaults of V057).
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { density: Some("compact".to_string()), ..blank() }).unwrap();
        assert_eq!(prefs.reading_pane, "right");
        assert!(prefs.conversation_view);
        assert_eq!(prefs.mark_read_delay, 0);
    }

    #[test]
    fn test_reading_pane_round_trip_and_validation() {
        let conn = open_test_db();
        for pane in ["bottom", "off", "right"] {
            let prefs = update_preferences(&conn, &UpdateDisplayPreferences { reading_pane: Some(pane.to_string()), ..blank() }).unwrap();
            assert_eq!(prefs.reading_pane, pane);
        }
        let err = update_preferences(&conn, &UpdateDisplayPreferences { reading_pane: Some("left".to_string()), ..blank() }).unwrap_err();
        assert!(err.starts_with("Invalid reading_pane"), "{err}");
        assert_eq!(get_preferences(&conn).unwrap().reading_pane, "right");
    }

    #[test]
    fn test_conversation_view_round_trip() {
        let conn = open_test_db();
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { conversation_view: Some(false), ..blank() }).unwrap();
        assert!(!prefs.conversation_view);
        // Other updates leave it alone.
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".to_string()), ..blank() }).unwrap();
        assert!(!prefs.conversation_view);
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { conversation_view: Some(true), ..blank() }).unwrap();
        assert!(prefs.conversation_view);
    }

    #[test]
    fn test_archive_by_year_default_and_round_trip() {
        let conn = open_test_db();
        assert!(get_preferences(&conn).unwrap().archive_by_year);
        // The column default (V074) once the row exists.
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { density: Some("compact".to_string()), ..blank() }).unwrap();
        assert!(prefs.archive_by_year);
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { archive_by_year: Some(false), ..blank() }).unwrap();
        assert!(!prefs.archive_by_year);
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".to_string()), ..blank() }).unwrap();
        assert!(!prefs.archive_by_year, "other updates leave it alone");
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { archive_by_year: Some(true), ..blank() }).unwrap();
        assert!(prefs.archive_by_year);
    }

    #[test]
    fn test_mark_read_delay_round_trip_and_validation() {
        let conn = open_test_db();
        for delay in [-1_i64, 0, 2, 5, 10, 60] {
            let prefs = update_preferences(&conn, &UpdateDisplayPreferences { mark_read_delay: Some(delay), ..blank() }).unwrap();
            assert_eq!(prefs.mark_read_delay, delay);
        }
        for bad in [-2_i64, 61] {
            let err = update_preferences(&conn, &UpdateDisplayPreferences { mark_read_delay: Some(bad), ..blank() }).unwrap_err();
            assert!(err.starts_with("Invalid mark_read_delay"), "{err}");
        }
        assert_eq!(get_preferences(&conn).unwrap().mark_read_delay, 60);
    }

    #[test]
    fn swipe_actions_default_and_round_trip() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!((prefs.swipe_right.as_str(), prefs.swipe_left.as_str()), ("read", "archive"));

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences { swipe_right: Some("snooze".into()), swipe_left: Some("none".into()), ..blank() },
        )
        .unwrap();
        assert_eq!((prefs.swipe_right.as_str(), prefs.swipe_left.as_str()), ("snooze", "none"));

        // Other fields leave them alone.
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { density: Some("compact".into()), ..blank() }).unwrap();
        assert_eq!((prefs.swipe_right.as_str(), prefs.swipe_left.as_str()), ("snooze", "none"));
    }

    #[test]
    fn swipe_actions_reject_unknown_values() {
        let conn = open_test_db();
        let err = update_preferences(&conn, &UpdateDisplayPreferences { swipe_left: Some("explode".into()), ..blank() }).unwrap_err();
        assert!(err.starts_with("Invalid swipe_left:"), "{err}");
        let err = update_preferences(&conn, &UpdateDisplayPreferences { swipe_right: Some("".into()), ..blank() }).unwrap_err();
        assert!(err.starts_with("Invalid swipe_right:"), "{err}");
        // A rejected update changes nothing.
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!((prefs.swipe_right.as_str(), prefs.swipe_left.as_str()), ("read", "archive"));
    }

    #[test]
    fn reader_swipe_actions_default_round_trip_and_validation() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!((prefs.reader_swipe_right.as_str(), prefs.reader_swipe_left.as_str()), ("back", "next"));

        let prefs = update_preferences(
            &conn,
            &UpdateDisplayPreferences { reader_swipe_right: Some("previous".into()), reader_swipe_left: Some("none".into()), ..blank() },
        )
        .unwrap();
        assert_eq!((prefs.reader_swipe_right.as_str(), prefs.reader_swipe_left.as_str()), ("previous", "none"));
        // The list's swipe settings are separate.
        assert_eq!((prefs.swipe_right.as_str(), prefs.swipe_left.as_str()), ("read", "archive"));

        // A list action is not a reader action, and the other way round.
        let err = update_preferences(&conn, &UpdateDisplayPreferences { reader_swipe_left: Some("archive".into()), ..blank() }).unwrap_err();
        assert!(err.starts_with("Invalid reader_swipe_left:"), "{err}");
        let err = update_preferences(&conn, &UpdateDisplayPreferences { swipe_left: Some("next".into()), ..blank() }).unwrap_err();
        assert!(err.starts_with("Invalid swipe_left:"), "{err}");
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!(prefs.reader_swipe_left, "none");
    }

    #[test]
    fn full_text_indexing_is_on_for_new_users_and_a_choice_is_kept() {
        let conn = crate::db::pool::open_test_db();
        assert!(get_preferences(&conn).unwrap().deep_index, "no row yet: on");
        // The first saved preference (any) creates the row with indexing on.
        update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert!(get_preferences(&conn).unwrap().deep_index);
        // Turned off by the user: stays off.
        update_preferences(&conn, &UpdateDisplayPreferences { deep_index: Some(false), ..Default::default() }).unwrap();
        assert!(!get_preferences(&conn).unwrap().deep_index);
    }


    #[test]
    fn light_emails_dark_defaults_to_dim_and_round_trips() {
        let conn = crate::db::pool::open_test_db();
        assert_eq!(get_preferences(&conn).unwrap().light_emails_dark, "dim");
        for v in ["invert", "show", "dim"] {
            let prefs = update_preferences(&conn, &UpdateDisplayPreferences { light_emails_dark: Some(v.into()), ..Default::default() }).unwrap();
            assert_eq!(prefs.light_emails_dark, v);
        }
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { light_emails_dark: Some("invert".into()), ..Default::default() }).unwrap();
        let prefs2 = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!((prefs.light_emails_dark.as_str(), prefs2.light_emails_dark.as_str()), ("invert", "invert"), "other updates leave it alone");
        assert!(update_preferences(&conn, &UpdateDisplayPreferences { light_emails_dark: Some("bright".into()), ..Default::default() }).is_err());
    }

    #[test]
    fn keyboard_shortcuts_default_to_gmail_and_round_trip() {
        let conn = crate::db::pool::open_test_db();
        assert_eq!(get_preferences(&conn).unwrap().keyboard_shortcuts, "gmail");
        for v in ["outlook", "thunderbird", "off", "gmail"] {
            let prefs = update_preferences(&conn, &UpdateDisplayPreferences { keyboard_shortcuts: Some(v.into()), ..Default::default() }).unwrap();
            assert_eq!(prefs.keyboard_shortcuts, v);
        }
        update_preferences(&conn, &UpdateDisplayPreferences { keyboard_shortcuts: Some("outlook".into()), ..Default::default() }).unwrap();
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.keyboard_shortcuts, "outlook", "other updates leave it alone");
        for bad in ["vim", "", "Gmail"] {
            assert!(update_preferences(&conn, &UpdateDisplayPreferences { keyboard_shortcuts: Some(bad.into()), ..Default::default() }).is_err(), "{bad}");
        }
        assert_eq!(get_preferences(&conn).unwrap().keyboard_shortcuts, "outlook", "a rejected value changes nothing");
    }

    #[test]
    fn quick_filters_default_to_all_and_round_trip() {
        let conn = crate::db::pool::open_test_db();
        let set = |v: Option<&str>| {
            update_preferences(&conn, &UpdateDisplayPreferences { quick_filters: Some(v.map(String::from)), ..Default::default() })
        };
        assert_eq!(get_preferences(&conn).unwrap().quick_filters, None, "no row yet: the default");
        assert_eq!(set(Some("")).unwrap().quick_filters.as_deref(), Some(""), "none");
        assert_eq!(set(Some("unread")).unwrap().quick_filters.as_deref(), Some("unread"));
        assert_eq!(
            set(Some("attachments, unread,attachments")).unwrap().quick_filters.as_deref(),
            Some("unread,attachments"),
            "canonical order, no repeats"
        );
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.quick_filters.as_deref(), Some("unread,attachments"), "other updates leave it alone");
        for bad in ["starred", "unread,bogus", ",", "Unread"] {
            assert!(set(Some(bad)).is_err(), "{bad}");
        }
        assert_eq!(get_preferences(&conn).unwrap().quick_filters.as_deref(), Some("unread,attachments"), "a rejected value changes nothing");
        assert_eq!(set(None).unwrap().quick_filters, None, "null goes back to the default");
    }

    #[test]
    fn inbox_by_account_defaults_on_and_round_trips() {
        let conn = crate::db::pool::open_test_db();
        assert!(get_preferences(&conn).unwrap().inbox_by_account, "on by default, as before");
        let set = |u: UpdateDisplayPreferences| update_preferences(&conn, &u).unwrap();
        assert!(!set(UpdateDisplayPreferences { inbox_by_account: Some(false), ..Default::default() }).inbox_by_account);
        assert!(!set(UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).inbox_by_account, "other updates leave it alone");
        assert!(set(UpdateDisplayPreferences { inbox_by_account: Some(true), ..Default::default() }).inbox_by_account);
    }

    #[test]
    fn sender_images_and_list_circles_are_kept_in_user_meta() {
        let conn = crate::db::pool::open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!(prefs.sender_images, "contacts,bimi", "contact photos and BIMI by default");
        assert!(prefs.list_avatars_phone, "circles on phones, as before");
        assert!(!prefs.list_avatars_wide, "none in wide layouts, as before");

        let set = |u: UpdateDisplayPreferences| update_preferences(&conn, &u);
        let prefs = set(UpdateDisplayPreferences {
            sender_images: Some("favicon, contacts,gravatar".into()),
            list_avatars_phone: Some(false),
            list_avatars_wide: Some(true),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(prefs.sender_images, "contacts,gravatar,favicon", "canonical order");
        assert!(!prefs.list_avatars_phone && prefs.list_avatars_wide);
        assert_eq!(sender_images(&conn).unwrap(), "contacts,gravatar,favicon");

        let prefs = set(UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.sender_images, "contacts,gravatar,favicon", "other updates leave it alone");
        assert!(set(UpdateDisplayPreferences { sender_images: Some("contacts,clearbit".into()), ..Default::default() }).is_err());
        assert_eq!(get_preferences(&conn).unwrap().sender_images, "contacts,gravatar,favicon", "a rejected value changes nothing");
        assert_eq!(set(UpdateDisplayPreferences { sender_images: Some(String::new()), ..Default::default() }).unwrap().sender_images, "", "none");
    }

    #[test]
    fn after_delete_defaults_to_next_and_is_kept_in_user_meta() {
        let conn = crate::db::pool::open_test_db();
        assert_eq!(get_preferences(&conn).unwrap().after_delete, "next", "opens the next message, as before");
        let set = |v: &str| update_preferences(&conn, &UpdateDisplayPreferences { after_delete: Some(v.into()), ..Default::default() });
        assert_eq!(set("list").unwrap().after_delete, "list");
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.after_delete, "list", "other updates leave it alone");
        assert!(set("previous").is_err());
        assert_eq!(get_preferences(&conn).unwrap().after_delete, "list", "a rejected value changes nothing");
        assert_eq!(set("next").unwrap().after_delete, "next");
    }

    #[test]
    fn account_colours_default_to_automatic_dots_and_round_trip() {
        let conn = open_test_db();
        let prefs = get_preferences(&conn).unwrap();
        assert_eq!((prefs.mailbox_colour.as_str(), prefs.account_dots), ("auto", true), "automatic colour, dots on");
        let set = |u: UpdateDisplayPreferences| update_preferences(&conn, &u);
        let prefs = set(UpdateDisplayPreferences { mailbox_colour: Some("green".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.mailbox_colour, "green");
        let prefs = set(UpdateDisplayPreferences { account_dots: Some(false), ..Default::default() }).unwrap();
        assert_eq!((prefs.mailbox_colour.as_str(), prefs.account_dots), ("green", false), "dots off keeps the colour");
        assert!(set(UpdateDisplayPreferences { mailbox_colour: Some("#00ff00".into()), ..Default::default() }).is_err());
        assert_eq!(get_preferences(&conn).unwrap().mailbox_colour, "green", "a rejected value changes nothing");
        let prefs = set(UpdateDisplayPreferences { mailbox_colour: Some("none".into()), account_dots: Some(true), ..Default::default() }).unwrap();
        assert_eq!((prefs.mailbox_colour.as_str(), prefs.account_dots), ("none", true));
    }

    #[test]
    fn chat_layout_defaults_to_auto_and_is_kept_in_user_meta() {
        let conn = crate::db::pool::open_test_db();
        assert_eq!(get_preferences(&conn).unwrap().chat_layout, "auto", "per network");
        let set = |v: &str| update_preferences(&conn, &UpdateDisplayPreferences { chat_layout: Some(v.into()), ..Default::default() });
        assert_eq!(set("compact").unwrap().chat_layout, "compact");
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.chat_layout, "compact", "other updates leave it alone");
        assert!(set("cards").is_err());
        assert_eq!(get_preferences(&conn).unwrap().chat_layout, "compact", "a rejected value changes nothing");
        assert_eq!(set("bubbles").unwrap().chat_layout, "bubbles");
        assert_eq!(set("auto").unwrap().chat_layout, "auto");
    }

    #[test]
    fn chat_send_typing_defaults_to_on_and_is_kept_in_user_meta() {
        let conn = crate::db::pool::open_test_db();
        assert!(get_preferences(&conn).unwrap().chat_send_typing, "on by default");
        assert!(chat_send_typing(&conn).unwrap());
        let set = |on: bool| update_preferences(&conn, &UpdateDisplayPreferences { chat_send_typing: Some(on), ..Default::default() });
        assert!(!set(false).unwrap().chat_send_typing);
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert!(!prefs.chat_send_typing, "other updates leave it alone");
        assert!(!chat_send_typing(&conn).unwrap());
        assert!(set(true).unwrap().chat_send_typing);
    }

    #[test]
    fn chat_media_retention_defaults_to_90_days_and_is_kept_in_user_meta() {
        let conn = crate::db::pool::open_test_db();
        assert_eq!(get_preferences(&conn).unwrap().chat_media_retention, "90");
        let set = |v: &str| update_preferences(&conn, &UpdateDisplayPreferences { chat_media_retention: Some(v.into()), ..Default::default() });
        assert_eq!(set("forever").unwrap().chat_media_retention, "forever");
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.chat_media_retention, "forever", "other updates leave it alone");
        assert!(set("7").is_err());
        assert_eq!(chat_media_retention(&conn).unwrap(), "forever", "a rejected value changes nothing");
        assert_eq!(set("30").unwrap().chat_media_retention, "30");
    }

    #[test]
    fn reading_pane_buttons_defaults_to_auto_and_is_kept_in_user_meta() {
        let conn = crate::db::pool::open_test_db();
        assert_eq!(get_preferences(&conn).unwrap().reading_pane_buttons, "auto");
        let set = |v: &str| update_preferences(&conn, &UpdateDisplayPreferences { reading_pane_buttons: Some(v.into()), ..Default::default() });
        assert_eq!(set("icons").unwrap().reading_pane_buttons, "icons");
        let prefs = update_preferences(&conn, &UpdateDisplayPreferences { theme: Some("dark".into()), ..Default::default() }).unwrap();
        assert_eq!(prefs.reading_pane_buttons, "icons", "other updates leave it alone");
        assert!(set("labels").is_err());
        assert_eq!(get_preferences(&conn).unwrap().reading_pane_buttons, "icons", "a rejected value changes nothing");
        assert_eq!(set("text").unwrap().reading_pane_buttons, "text");
        assert_eq!(set("auto").unwrap().reading_pane_buttons, "auto");
    }
}
