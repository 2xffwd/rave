//! Tags. A tag is an IMAP keyword on the server (see `crate::tag_keywords`);
//! a message has the tag when its cached flags contain the keyword. Only the
//! display name and color live here.
//!
//! `message_tags` holds tags only for folders whose server refuses new
//! keywords (no `\*` in PERMANENTFLAGS): there they stay local to Rav.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::messages::CachedMessage;
use crate::tag_keywords;

/// A tag record, mirroring the `tags` table.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub color: String,
    /// The IMAP keyword that stands for this tag on the server.
    pub keyword: String,
    pub message_count: i64,
    /// Messages with the tag that are not read (the sidebar badge).
    pub unread_count: i64,
    /// Listed in the sidebar (Settings → Tags can hide it there).
    pub show_in_sidebar: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Lightweight tag info returned alongside messages.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MessageTag {
    pub id: String,
    pub name: String,
    pub color: String,
    pub keyword: String,
}

/// A tag as a search filter or tag view needs it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagRef {
    /// Empty for a name no tag has (matches only messages with that keyword).
    pub id: String,
    pub keyword: String,
}

/// `user_meta` key set by V052 while `message_tags` has rows from before tags
/// were keywords; the sync worker pushes them to the server once.
pub const TAGS_TO_PUSH_KEY: &str = "tags_to_push";

// ---------------------------------------------------------------------------
// Membership
// ---------------------------------------------------------------------------

/// SQL condition: the row of `messages` has the tag whose lowercase
/// `,keyword,` is parameter `kw_param` (see [`keyword_needle`]) and whose id
/// is parameter `id_param`. Whole flags only: `work` never matches `$label2`
/// or `network`.
pub(crate) fn has_tag_sql(kw_param: usize, id_param: usize) -> String {
    format!(
        "(instr(',' || lower(replace(messages.flags, ' ', ',')) || ',', ?{kw_param}) > 0 \
         OR EXISTS (SELECT 1 FROM message_tags mt WHERE mt.tag_id = ?{id_param} \
         AND mt.message_uid = messages.uid AND mt.message_folder = messages.folder))"
    )
}

/// The parameter [`has_tag_sql`] looks for in the flags.
pub(crate) fn keyword_needle(keyword: &str) -> String {
    format!(",{},", keyword.to_ascii_lowercase())
}

// ---------------------------------------------------------------------------
// Tag records
// ---------------------------------------------------------------------------

/// Create a new tag; returns its keyword (derived from the name, unique).
pub fn create_tag(conn: &Connection, id: &str, name: &str, color: &str) -> Result<String, String> {
    backfill_keywords(conn)?;
    let taken = taken_keywords(conn)?;
    let keyword = tag_keywords::derive_keyword(name, |k| taken.contains(k));
    conn.execute(
        "INSERT INTO tags (id, name, color, keyword) VALUES (?1, ?2, ?3, ?4)",
        params![id, name, color, keyword],
    )
    .map_err(|e| format!("Failed to create tag: {e}"))?;
    Ok(keyword)
}

/// Lowercase keywords of all tags.
fn taken_keywords(conn: &Connection) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare("SELECT lower(keyword) FROM tags WHERE keyword IS NOT NULL")
        .map_err(|e| format!("Failed to prepare taken_keywords: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("Failed to query keywords: {e}"))?;
    let mut taken: HashSet<String> = rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read keyword: {e}"))?;
    // A deleted tag's keyword is not reused while it is still being removed
    // from the server: the removal would strip it from the new tag's messages.
    taken.extend(removing_keywords(conn)?);
    Ok(taken)
}

/// Give tags from before V052 their keyword.
fn backfill_keywords(conn: &Connection) -> Result<(), String> {
    let missing: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, name FROM tags WHERE keyword IS NULL ORDER BY created_at, name")
            .map_err(|e| format!("Failed to prepare backfill: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("Failed to query tags: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read tag: {e}"))?
    };
    if missing.is_empty() {
        return Ok(());
    }
    let mut taken = taken_keywords(conn)?;
    for (id, name) in missing {
        let keyword = tag_keywords::derive_keyword(&name, |k| taken.contains(k));
        conn.execute("UPDATE tags SET keyword = ?1 WHERE id = ?2", params![keyword, id])
            .map_err(|e| format!("Failed to set tag keyword: {e}"))?;
        taken.insert(keyword.to_ascii_lowercase());
    }
    Ok(())
}

/// All tags (without counts), by name.
pub fn all_tags(conn: &Connection) -> Result<Vec<MessageTag>, String> {
    backfill_keywords(conn)?;
    let mut stmt = conn
        .prepare("SELECT id, name, color, keyword FROM tags ORDER BY name COLLATE NOCASE ASC")
        .map_err(|e| format!("Failed to prepare all_tags: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(MessageTag { id: row.get(0)?, name: row.get(1)?, color: row.get(2)?, keyword: row.get(3)? })
        })
        .map_err(|e| format!("Failed to query tags: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read tag row: {e}"))
}

/// One tag by id.
pub fn get_tag(conn: &Connection, id: &str) -> Result<Option<MessageTag>, String> {
    Ok(all_tags(conn)?.into_iter().find(|t| t.id == id))
}

/// The tag a search names: by name (case-insensitive) or by keyword. A name
/// no tag has is taken as a keyword, which only messages with exactly that
/// keyword match.
pub fn resolve_tag(conn: &Connection, name: &str) -> Result<TagRef, String> {
    let tags = all_tags(conn)?;
    let found = tags
        .iter()
        .find(|t| t.name.to_lowercase() == name.to_lowercase())
        .or_else(|| tags.iter().find(|t| t.keyword.eq_ignore_ascii_case(name)));
    Ok(match found {
        Some(t) => TagRef { id: t.id.clone(), keyword: t.keyword.clone() },
        None => TagRef { id: String::new(), keyword: name.to_string() },
    })
}

/// The keyword a filter's "tag" action stands for: the tag with id `value`,
/// or `value` itself when it already is a tag's keyword (server-side Sieve
/// rules carry keywords). Errors when it is neither.
pub fn keyword_for_tag_value(conn: &Connection, value: &str) -> Result<String, String> {
    let tags = all_tags(conn)?;
    if let Some(t) = tags.iter().find(|t| t.id == value) {
        return Ok(t.keyword.clone());
    }
    if let Some(t) = tags.iter().find(|t| t.keyword.eq_ignore_ascii_case(value)) {
        return Ok(t.keyword.clone());
    }
    Err(format!("Tag '{value}' not found"))
}

/// Tag ids for keywords (lowercase key). Keywords no tag has yet get a tag
/// first, so a rule tagging with a keyword set elsewhere still shows a tag.
pub fn tag_ids_for_keywords<'a>(
    conn: &Connection,
    keywords: impl IntoIterator<Item = &'a str>,
) -> Result<HashMap<String, String>, String> {
    ensure_tags_for_keywords(conn, keywords)?;
    Ok(all_tags(conn)?.into_iter().map(|t| (t.keyword.to_ascii_lowercase(), t.id)).collect())
}

/// Message counts per tag keyword (lowercase) over the whole cache: the
/// keyword as the server spells it, all messages and unread ones. Reads each
/// distinct flag list once.
fn keyword_counts(conn: &Connection) -> Result<HashMap<String, KeywordCount>, String> {
    let mut stmt = conn
        .prepare("SELECT flags, COUNT(*) FROM messages WHERE flags <> '' GROUP BY flags")
        .map_err(|e| format!("Failed to prepare keyword scan: {e}"))?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
        .map_err(|e| format!("Failed to scan flags: {e}"))?;
    let mut counts: HashMap<String, KeywordCount> = HashMap::new();
    for row in rows {
        let (flags, n) = row.map_err(|e| format!("Failed to read flags: {e}"))?;
        let unread = !tag_keywords::split_flags(&flags).any(|f| f.eq_ignore_ascii_case("\\Seen"));
        let mut seen = HashSet::new();
        for kw in tag_keywords::split_flags(&flags).filter(|f| tag_keywords::is_tag_keyword(f)) {
            let lower = kw.to_ascii_lowercase();
            if seen.insert(lower.clone()) {
                let entry = counts.entry(lower).or_insert_with(|| KeywordCount { keyword: kw.to_string(), ..Default::default() });
                entry.total += n;
                if unread {
                    entry.unread += n;
                }
            }
        }
    }
    Ok(counts)
}

/// One keyword's counts in [`keyword_counts`].
#[derive(Default)]
struct KeywordCount {
    keyword: String,
    total: i64,
    unread: i64,
}

/// Create tags for keywords other clients set that no tag has yet. Returns
/// whether any tag was created.
pub fn ensure_tags_for_keywords<'a>(
    conn: &Connection,
    keywords: impl IntoIterator<Item = &'a str>,
) -> Result<bool, String> {
    let tags = all_tags(conn)?;
    let mut known: HashSet<String> = tags.iter().map(|t| t.keyword.to_ascii_lowercase()).collect();
    // Keywords of deleted tags that are still on some messages don't come back as tags.
    known.extend(removing_keywords(conn)?);
    let mut names: HashSet<String> = tags.iter().map(|t| t.name.to_lowercase()).collect();
    let mut created = false;
    for kw in keywords {
        if !tag_keywords::is_tag_keyword(kw) || !known.insert(kw.to_ascii_lowercase()) {
            continue;
        }
        let base = match tag_keywords::keyword_to_name(kw) {
            n if n.is_empty() => kw.to_string(),
            n => n,
        };
        let mut name = base.clone();
        let mut n = 2;
        while names.contains(&name.to_lowercase()) {
            name = format!("{base} ({n})");
            n += 1;
        }
        names.insert(name.to_lowercase());
        let color = tag_keywords::builtin_color(kw).unwrap_or(tag_keywords::DEFAULT_TAG_COLOR);
        conn.execute(
            "INSERT INTO tags (id, name, color, keyword) VALUES (?1, ?2, ?3, ?4)",
            params![uuid::Uuid::new_v4().to_string(), name, color, kw],
        )
        .map_err(|e| format!("Failed to create tag for keyword: {e}"))?;
        tracing::info!(keyword = %kw, name = %name, "Created tag for a keyword set by another client");
        created = true;
    }
    Ok(created)
}

/// Scan the cached flags for keywords other clients set and create tags for
/// them. Cheap: one pass over the distinct flag lists.
pub fn discover_keyword_tags(conn: &Connection) -> Result<bool, String> {
    let counts = keyword_counts(conn)?;
    ensure_tags_for_keywords(conn, counts.values().map(|c| c.keyword.as_str()))
}

/// List all tags with their message counts. Also creates tags for keywords
/// set by other clients.
pub fn list_tags(conn: &Connection) -> Result<Vec<Tag>, String> {
    let counts = keyword_counts(conn)?;
    ensure_tags_for_keywords(conn, counts.values().map(|c| c.keyword.as_str()))?;
    // Local tags (folders whose server refuses keywords): unread when the
    // cached message has no \Seen.
    let local: HashMap<String, (i64, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT mt.tag_id, COUNT(*),
                        COALESCE(SUM(m.uid IS NOT NULL
                            AND instr(',' || lower(replace(m.flags, ' ', ',')) || ',', ',\\seen,') = 0), 0)
                 FROM message_tags mt
                 LEFT JOIN messages m ON m.uid = mt.message_uid AND m.folder = mt.message_folder
                 GROUP BY mt.tag_id",
            )
            .map_err(|e| format!("Failed to prepare local counts: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))
            .map_err(|e| format!("Failed to count local tags: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read count: {e}"))?
    };

    let mut stmt = conn
        .prepare(
            "SELECT id, name, color, keyword, created_at, updated_at, show_in_sidebar FROM tags
             ORDER BY name COLLATE NOCASE ASC",
        )
        .map_err(|e| format!("Failed to prepare list_tags: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(Tag {
                id: row.get(0)?,
                name: row.get(1)?,
                color: row.get(2)?,
                keyword: row.get(3)?,
                created_at: row.get(4)?,
                updated_at: row.get(5)?,
                show_in_sidebar: row.get::<_, i64>(6)? != 0,
                message_count: 0,
                unread_count: 0,
            })
        })
        .map_err(|e| format!("Failed to query tags: {e}"))?;
    let mut tags = Vec::new();
    for row in rows {
        let mut tag = row.map_err(|e| format!("Failed to read tag row: {e}"))?;
        let remote = counts.get(&tag.keyword.to_ascii_lowercase());
        let (local_total, local_unread) = local.get(&tag.id).copied().unwrap_or((0, 0));
        tag.message_count = remote.map_or(0, |c| c.total) + local_total;
        tag.unread_count = remote.map_or(0, |c| c.unread) + local_unread;
        tags.push(tag);
    }
    Ok(tags)
}

/// Change a tag's colour.
pub fn set_color(conn: &Connection, id: &str, color: &str) -> Result<bool, String> {
    let updated = conn
        .execute(
            "UPDATE tags SET color = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE id = ?2",
            params![color, id],
        )
        .map_err(|e| format!("Failed to update tag: {e}"))?;
    Ok(updated > 0)
}

/// The tag whose name is `name` (case-insensitive), other than `except`.
pub fn tag_named(conn: &Connection, name: &str, except: Option<&str>) -> Result<Option<MessageTag>, String> {
    Ok(all_tags(conn)?
        .into_iter()
        .find(|t| t.name.to_lowercase() == name.to_lowercase() && Some(t.id.as_str()) != except))
}

/// A tag and the tags below it in its branch (`A/B` is below `A`): (id, name).
fn branch(conn: &Connection, name: &str) -> Result<Vec<(String, String)>, String> {
    let prefix = format!("{}/", name.to_lowercase());
    Ok(all_tags(conn)?
        .into_iter()
        .filter(|t| t.name.to_lowercase() == name.to_lowercase() || t.name.to_lowercase().starts_with(&prefix))
        .map(|t| (t.id, t.name))
        .collect())
}

/// Rename the tag `id` to `new_name`, and with `with_branch` the tags below
/// it too (`Car/Service` follows `Car` → `Auto`, as `Auto/Service`). Only
/// display names change: the keywords on the server stay. Errs with
/// [`RenameError::Exists`] when a tag outside what is renamed has one of the
/// new names. `Ok(None)` when there is no such tag, else the number renamed.
pub fn rename_tag(conn: &Connection, id: &str, new_name: &str, with_branch: bool) -> Result<Option<usize>, RenameError> {
    let Some(tag) = get_tag(conn, id).map_err(RenameError::Db)? else { return Ok(None) };
    let moving: Vec<(String, String)> = if with_branch {
        branch(conn, &tag.name).map_err(RenameError::Db)?
    } else {
        vec![(tag.id.clone(), tag.name.clone())]
    };
    let old_len = tag.name.chars().count();
    let renamed: Vec<(String, String)> = moving
        .iter()
        .map(|(id, name)| (id.clone(), format!("{new_name}{}", name.chars().skip(old_len).collect::<String>())))
        .collect();
    let ids: HashSet<&str> = moving.iter().map(|(id, _)| id.as_str()).collect();
    let others: HashSet<String> = all_tags(conn)
        .map_err(RenameError::Db)?
        .into_iter()
        .filter(|t| !ids.contains(t.id.as_str()))
        .map(|t| t.name.to_lowercase())
        .collect();
    if let Some((_, taken)) = renamed.iter().find(|(_, n)| others.contains(&n.to_lowercase())) {
        return Err(RenameError::Exists(taken.clone()));
    }
    let tx = crate::db::write_tx(conn).map_err(|e| RenameError::Db(format!("Failed to begin: {e}")))?;
    // Through a temporary name first: `A` → `B` while `B`... is in the same
    // branch would hit the UNIQUE index half-way.
    for (id, _) in &renamed {
        tx.execute("UPDATE tags SET name = '~renaming~' || id WHERE id = ?1", params![id])
            .map_err(|e| RenameError::Db(format!("Failed to rename tag: {e}")))?;
    }
    for (id, name) in &renamed {
        tx.execute(
            "UPDATE tags SET name = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE id = ?2",
            params![name, id],
        )
        .map_err(|e| RenameError::Db(format!("Failed to rename tag: {e}")))?;
    }
    tx.commit().map_err(|e| RenameError::Db(format!("Failed to commit rename: {e}")))?;
    Ok(Some(renamed.len()))
}

/// Why [`rename_tag`] failed.
#[derive(Debug, PartialEq)]
pub enum RenameError {
    /// Another tag has this name already.
    Exists(String),
    Db(String),
}

/// Show or hide tags in the sidebar. Returns how many changed.
pub fn set_show_in_sidebar(conn: &Connection, ids: &[String], show: bool) -> Result<usize, String> {
    let mut n = 0;
    for id in ids {
        n += conn
            .execute(
                "UPDATE tags SET show_in_sidebar = ?1 WHERE id = ?2 AND show_in_sidebar <> ?1",
                params![i64::from(show), id],
            )
            .map_err(|e| format!("Failed to update tag: {e}"))?;
    }
    Ok(n)
}

/// The tag named `name` (case-insensitive), created with `color` when there
/// is none. Returns it and whether it was created.
pub fn ensure_tag_named(conn: &Connection, name: &str, color: &str) -> Result<(MessageTag, bool), String> {
    if let Some(t) = tag_named(conn, name, None)? {
        return Ok((t, false));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let keyword = create_tag(conn, &id, name, color)?;
    Ok((MessageTag { id, name: name.to_string(), color: color.to_string(), keyword }, true))
}

/// Delete a tag record. CASCADE removes its local rows; the caller removes
/// the keyword from the server and the cache first.
pub fn delete_tag(conn: &Connection, id: &str) -> Result<bool, String> {
    let deleted = conn
        .execute("DELETE FROM tags WHERE id = ?1", params![id])
        .map_err(|e| format!("Failed to delete tag: {e}"))?;
    Ok(deleted > 0)
}

// ---------------------------------------------------------------------------
// Deleting a tag everywhere
// ---------------------------------------------------------------------------

/// `user_meta` key prefix marking a deleted tag's keyword that is still being
/// removed from the server; the value is the keyword as stored.
const REMOVING_PREFIX: &str = "tag_removing:";

/// Lowercase keywords of deleted tags still being removed from the server.
fn removing_keywords(conn: &Connection) -> Result<HashSet<String>, String> {
    Ok(pending_tag_removals(conn)?.into_iter().map(|k| k.to_ascii_lowercase()).collect())
}

/// Keywords of deleted tags still to be removed from the server.
pub fn pending_tag_removals(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT value FROM user_meta WHERE key LIKE ?1 ORDER BY key")
        .map_err(|e| format!("Failed to prepare pending removals: {e}"))?;
    let rows = stmt
        .query_map(params![format!("{REMOVING_PREFIX}%")], |row| row.get::<_, String>(0))
        .map_err(|e| format!("Failed to query pending removals: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read pending removal: {e}"))
}

/// Delete a tag at once in Rav: its keyword leaves the cached flags, its
/// local rows and record go, and the keyword is marked for removal from the
/// server (see [`finish_tag_removal`]), so it does not come back as a tag
/// from messages not yet cleaned. Returns the keyword, or None when there is
/// no such tag.
pub fn start_tag_removal(conn: &Connection, id: &str) -> Result<Option<String>, String> {
    let Some(tag) = get_tag(conn, id)? else { return Ok(None) };
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    for (folder, uids) in uids_with_keyword(&tx, &tag.keyword)? {
        set_keyword_in_cache(&tx, &folder, &uids, &tag.keyword, false)?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, ?2)",
        params![format!("{REMOVING_PREFIX}{}", tag.keyword.to_ascii_lowercase()), tag.keyword],
    )
    .map_err(|e| format!("Failed to mark keyword for removal: {e}"))?;
    delete_tag(&tx, id)?;
    tx.commit().map_err(|e| format!("Failed to commit tag delete: {e}"))?;
    Ok(Some(tag.keyword))
}

/// The keyword is gone from every folder on the server.
pub fn finish_tag_removal(conn: &Connection, keyword: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM user_meta WHERE key = ?1",
        params![format!("{REMOVING_PREFIX}{}", keyword.to_ascii_lowercase())],
    )
    .map_err(|e| format!("Failed to clear removal mark: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Tagging messages
// ---------------------------------------------------------------------------

/// Add or remove a keyword in the cached flags of messages (after the server
/// stored it).
pub fn set_keyword_in_cache(
    conn: &Connection,
    folder: &str,
    uids: &[u32],
    keyword: &str,
    add: bool,
) -> Result<(), String> {
    for uid in uids {
        let flags: Option<String> = conn
            .query_row(
                "SELECT flags FROM messages WHERE folder = ?1 AND uid = ?2",
                params![folder, uid],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Failed to read flags: {e}"))?;
        let Some(flags) = flags else { continue };
        let mut list: Vec<&str> = tag_keywords::split_flags(&flags)
            .filter(|f| !f.eq_ignore_ascii_case(keyword))
            .collect();
        if add {
            list.push(keyword);
        }
        let new_flags = list.join(",");
        if new_flags != flags {
            crate::db::messages::update_message_flags(conn, folder, *uid, &new_flags)?;
        }
    }
    Ok(())
}

/// Folders and UIDs of cached messages that carry `keyword`.
pub fn uids_with_keyword(conn: &Connection, keyword: &str) -> Result<Vec<(String, Vec<u32>)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT folder, uid FROM messages
             WHERE instr(',' || lower(replace(flags, ' ', ',')) || ',', ?1) > 0
             ORDER BY folder, uid",
        )
        .map_err(|e| format!("Failed to prepare uids_with_keyword: {e}"))?;
    let rows = stmt
        .query_map(params![keyword_needle(keyword)], |row| Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?)))
        .map_err(|e| format!("Failed to query keyword uids: {e}"))?;
    let mut out: Vec<(String, Vec<u32>)> = Vec::new();
    for row in rows {
        let (folder, uid) = row.map_err(|e| format!("Failed to read uid: {e}"))?;
        match out.last_mut() {
            Some((f, uids)) if *f == folder => uids.push(uid),
            _ => out.push((folder, vec![uid])),
        }
    }
    Ok(out)
}

/// Add a tag to a message locally (folders whose server refuses keywords).
pub fn add_tag_to_message(
    conn: &Connection,
    tag_id: &str,
    uid: u32,
    folder: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO message_tags (tag_id, message_uid, message_folder) VALUES (?1, ?2, ?3)",
        params![tag_id, uid, folder],
    )
    .map_err(|e| format!("Failed to add tag to message: {e}"))?;
    Ok(())
}

/// Remove a local tag from a message.
pub fn remove_tag_from_message(
    conn: &Connection,
    tag_id: &str,
    uid: u32,
    folder: &str,
) -> Result<bool, String> {
    let deleted = conn
        .execute(
            "DELETE FROM message_tags WHERE tag_id = ?1 AND message_uid = ?2 AND message_folder = ?3",
            params![tag_id, uid, folder],
        )
        .map_err(|e| format!("Failed to remove tag from message: {e}"))?;
    Ok(deleted > 0)
}

/// Local tags of one tag in one folder, to push to the server as a keyword.
#[derive(Debug, PartialEq)]
pub struct PendingPush {
    pub tag_id: String,
    pub keyword: String,
    pub folder: String,
    pub uids: Vec<u32>,
}

/// Local rows waiting to be pushed to the server as keywords (left from
/// before V051), grouped by tag and folder. Empty when there is nothing to
/// push.
pub fn pending_keyword_pushes(conn: &Connection) -> Result<Vec<PendingPush>, String> {
    let pending: Option<String> = conn
        .query_row("SELECT value FROM user_meta WHERE key = ?1", params![TAGS_TO_PUSH_KEY], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Failed to read user_meta: {e}"))?;
    if pending.is_none() {
        return Ok(Vec::new());
    }
    backfill_keywords(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT mt.tag_id, t.keyword, mt.message_folder, mt.message_uid
             FROM message_tags mt JOIN tags t ON t.id = mt.tag_id
             ORDER BY mt.tag_id, mt.message_folder, mt.message_uid",
        )
        .map_err(|e| format!("Failed to prepare pending pushes: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, u32>(3)?))
        })
        .map_err(|e| format!("Failed to query pending pushes: {e}"))?;
    let mut out: Vec<PendingPush> = Vec::new();
    for row in rows {
        let (tag_id, keyword, folder, uid) = row.map_err(|e| format!("Failed to read row: {e}"))?;
        match out.last_mut() {
            Some(p) if p.tag_id == tag_id && p.folder == folder => p.uids.push(uid),
            _ => out.push(PendingPush { tag_id, keyword, folder, uids: vec![uid] }),
        }
    }
    Ok(out)
}

/// The one-time push is done (rows the server refused stay local).
pub fn finish_keyword_pushes(conn: &Connection) -> Result<(), String> {
    conn.execute("DELETE FROM user_meta WHERE key = ?1", params![TAGS_TO_PUSH_KEY])
        .map_err(|e| format!("Failed to update user_meta: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Reading tags of messages
// ---------------------------------------------------------------------------

/// Tags of a batch of messages given as (uid, folder, cached flags), keyed
/// by (uid, folder). Keywords no tag has yet get a tag.
pub fn get_tags_for_messages(
    conn: &Connection,
    messages: &[(u32, &str, &str)],
) -> Result<HashMap<(u32, String), Vec<MessageTag>>, String> {
    if messages.is_empty() {
        return Ok(HashMap::new());
    }
    let mut tags = all_tags(conn)?;
    let mut by_keyword: HashMap<String, MessageTag> =
        tags.iter().map(|t| (t.keyword.to_ascii_lowercase(), t.clone())).collect();
    let unknown: Vec<&str> = messages
        .iter()
        .flat_map(|(_, _, flags)| tag_keywords::split_flags(flags))
        .filter(|f| tag_keywords::is_tag_keyword(f) && !by_keyword.contains_key(&f.to_ascii_lowercase()))
        .collect();
    if !unknown.is_empty() && ensure_tags_for_keywords(conn, unknown)? {
        tags = all_tags(conn)?;
        by_keyword = tags.iter().map(|t| (t.keyword.to_ascii_lowercase(), t.clone())).collect();
    }

    let mut map: HashMap<(u32, String), Vec<MessageTag>> = HashMap::new();
    for (uid, folder, flags) in messages {
        let found: Vec<MessageTag> = tag_keywords::split_flags(flags)
            .filter_map(|f| by_keyword.get(&f.to_ascii_lowercase()).cloned())
            .collect();
        if !found.is_empty() {
            map.entry((*uid, folder.to_string())).or_default().extend(found);
        }
    }

    // Local tags (folders whose server refuses keywords).
    let any_local: bool = conn
        .query_row("SELECT EXISTS (SELECT 1 FROM message_tags)", [], |row| row.get(0))
        .map_err(|e| format!("Failed to check local tags: {e}"))?;
    if any_local {
        let by_id: HashMap<&str, &MessageTag> = tags.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut stmt = conn
            .prepare("SELECT tag_id FROM message_tags WHERE message_uid = ?1 AND message_folder = ?2")
            .map_err(|e| format!("Failed to prepare local tags: {e}"))?;
        for (uid, folder, _) in messages {
            let ids = stmt
                .query_map(params![uid, folder], |row| row.get::<_, String>(0))
                .map_err(|e| format!("Failed to query local tags: {e}"))?;
            for id in ids {
                let id = id.map_err(|e| format!("Failed to read local tag: {e}"))?;
                if let Some(t) = by_id.get(id.as_str()) {
                    map.entry((*uid, folder.to_string())).or_default().push((*t).clone());
                }
            }
        }
    }

    for list in map.values_mut() {
        list.sort_by_key(|t| t.name.to_lowercase());
        list.dedup_by(|a, b| a.id == b.id);
    }
    Ok(map)
}

/// Tags of one message.
pub fn get_message_tags(conn: &Connection, uid: u32, folder: &str) -> Result<Vec<MessageTag>, String> {
    let flags: Option<String> = conn
        .query_row(
            "SELECT flags FROM messages WHERE folder = ?1 AND uid = ?2",
            params![folder, uid],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Failed to read flags: {e}"))?;
    let flags = flags.unwrap_or_default();
    Ok(get_tags_for_messages(conn, &[(uid, folder, &flags)])?
        .remove(&(uid, folder.to_string()))
        .unwrap_or_default())
}

/// Messages with a tag (paginated), newest first.
pub fn get_messages_by_tag(
    conn: &Connection,
    tag: &TagRef,
    page: u32,
    per_page: u32,
) -> Result<Vec<CachedMessage>, String> {
    let offset = page * per_page;
    let sql = format!(
        "SELECT uid, folder, message_id, in_reply_to, references_header,
                subject, from_address, from_name, to_addresses, cc_addresses,
                date, flags, has_attachments, size, snippet, reaction, date_epoch, {}
         FROM messages
         WHERE {}
         ORDER BY date_epoch DESC
         LIMIT ?3 OFFSET ?4",
        crate::fetch::source::SHOWN_SOURCE_SQL,
        has_tag_sql(1, 2)
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare get_messages_by_tag: {e}"))?;

    let rows = stmt
        .query_map(params![keyword_needle(&tag.keyword), tag.id, per_page, offset], |row| {
            let has_attachments_int: i32 = row.get(12)?;
            Ok(CachedMessage {
                uid: row.get(0)?,
                folder: row.get(1)?,
                message_id: row.get(2)?,
                in_reply_to: row.get(3)?,
                references_header: row.get(4)?,
                subject: row.get(5)?,
                from_address: row.get(6)?,
                from_name: row.get(7)?,
                to_addresses: row.get(8)?,
                cc_addresses: row.get(9)?,
                date: row.get(10)?,
                flags: row.get(11)?,
                has_attachments: has_attachments_int != 0,
                size: row.get(13)?,
                snippet: row.get(14)?,
                reaction: row.get(15)?,
                date_epoch: row.get(16)?,
                fetched_from: row.get::<_, Option<String>>(17)?.filter(|s| !s.is_empty()),
            })
        })
        .map_err(|e| format!("Failed to query messages by tag: {e}"))?;

    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.map_err(|e| format!("Failed to read message row: {e}"))?);
    }
    Ok(messages)
}

/// Count messages with a tag.
pub fn count_messages_by_tag(conn: &Connection, tag: &TagRef) -> Result<u32, String> {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM messages WHERE {}", has_tag_sql(1, 2)),
        params![keyword_needle(&tag.keyword), tag.id],
        |row| row.get(0),
    )
    .map_err(|e| format!("Failed to count messages by tag: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    fn insert_message(conn: &Connection, folder: &str, uid: u32, flags: &str) {
        conn.execute("INSERT OR IGNORE INTO folders (name) VALUES (?1)", params![folder]).unwrap();
        conn.execute(
            "INSERT INTO messages (uid, folder, subject, from_address, from_name, to_addresses, date, flags, size, has_attachments, snippet, date_epoch)
             VALUES (?1, ?2, 'Test', 'test@ex.com', 'Test', '[]', '2024-01-01', ?3, 100, 0, '', ?1)",
            params![uid, folder, flags],
        )
        .unwrap();
    }

    fn tag_ref(conn: &Connection, id: &str) -> TagRef {
        let t = get_tag(conn, id).unwrap().unwrap();
        TagRef { id: t.id, keyword: t.keyword }
    }

    #[test]
    fn a_deleted_tag_stays_gone_while_its_keyword_is_removed() {
        let conn = open_test_db();
        let kw = create_tag(&conn, "t1", "Kvitton", "#fff").unwrap();
        insert_message(&conn, "INBOX", 1, &format!("\\Seen,{kw}"));
        assert_eq!(start_tag_removal(&conn, "t1").unwrap().as_deref(), Some(kw.as_str()));
        assert_eq!(start_tag_removal(&conn, "t1").unwrap(), None);
        let flags: String = conn.query_row("SELECT flags FROM messages WHERE uid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(flags, "\\Seen");
        assert_eq!(pending_tag_removals(&conn).unwrap(), std::slice::from_ref(&kw));

        // Messages the cache hadn't cleaned yet (a sync racing the removal) don't recreate it,
        // and a new tag of the same name gets another keyword.
        insert_message(&conn, "Archive", 7, &kw);
        assert!(!discover_keyword_tags(&conn).unwrap());
        assert!(list_tags(&conn).unwrap().is_empty());
        assert_ne!(create_tag(&conn, "t2", "Kvitton", "#fff").unwrap(), kw);

        finish_tag_removal(&conn, &kw).unwrap();
        assert!(pending_tag_removals(&conn).unwrap().is_empty());
    }

    #[test]
    fn filter_tag_values_map_between_ids_and_keywords() {
        let conn = open_test_db();
        let kw = create_tag(&conn, "t1", "Kvitton", "#fff").unwrap();
        assert_eq!(keyword_for_tag_value(&conn, "t1").unwrap(), kw);
        assert_eq!(keyword_for_tag_value(&conn, &kw.to_uppercase()).unwrap(), kw);
        assert!(keyword_for_tag_value(&conn, "nope").is_err());
        let ids = tag_ids_for_keywords(&conn, ["kvitton", "$label2"]).unwrap();
        assert_eq!(ids.get("kvitton").map(String::as_str), Some("t1"));
        assert!(ids.contains_key("$label2"), "a tag is created for an unknown keyword");
    }

    #[test]
    fn create_derives_unique_keywords() {
        let conn = open_test_db();
        assert_eq!(create_tag(&conn, "t1", "Urgent", "#ef4444").unwrap(), "urgent");
        assert_eq!(create_tag(&conn, "t2", "Work", "#3b82f6").unwrap(), "$label2");
        assert_eq!(create_tag(&conn, "t3", "Möte", "#000").unwrap(), "m&apy-te");
        assert_eq!(create_tag(&conn, "t4", "urgent!", "#000").unwrap(), "urgent!");
        // Different name, same keyword: suffixed.
        assert_eq!(create_tag(&conn, "t5", "URGENT", "#000").unwrap(), "urgentA");
    }

    #[test]
    fn rename_keeps_keyword() {
        let conn = open_test_db();
        create_tag(&conn, "t1", "Urgent", "#ef4444").unwrap();
        assert_eq!(rename_tag(&conn, "t1", "Very urgent", false), Ok(Some(1)));
        assert!(set_color(&conn, "t1", "#dc2626").unwrap());
        let t = get_tag(&conn, "t1").unwrap().unwrap();
        assert_eq!((t.name.as_str(), t.keyword.as_str(), t.color.as_str()), ("Very urgent", "urgent", "#dc2626"));
        assert_eq!(rename_tag(&conn, "nope", "X", false), Ok(None));
    }

    #[test]
    fn renaming_a_parent_can_take_its_branch() {
        let conn = open_test_db();
        for (id, name) in [("a", "Car"), ("b", "Car/Service"), ("c", "Car/Service/2020"), ("d", "Cargo"), ("e", "House")] {
            create_tag(&conn, id, name, "#fff").unwrap();
        }
        let names = |conn: &Connection| all_tags(conn).unwrap().into_iter().map(|t| t.name).collect::<Vec<_>>();
        assert_eq!(rename_tag(&conn, "a", "Auto", true), Ok(Some(3)));
        assert_eq!(names(&conn), ["Auto", "Auto/Service", "Auto/Service/2020", "Cargo", "House"]);
        // Alone: the children stay where they are.
        assert_eq!(rename_tag(&conn, "a", "Vehicle", false), Ok(Some(1)));
        assert_eq!(names(&conn), ["Auto/Service", "Auto/Service/2020", "Cargo", "House", "Vehicle"]);
        // A name taken outside the branch is refused, nothing changes.
        assert_eq!(rename_tag(&conn, "b", "house", true), Err(RenameError::Exists("house".into())));
        assert_eq!(rename_tag(&conn, "b", "Cargo/Service", true), Ok(Some(2)));
        assert_eq!(rename_tag(&conn, "e", "Cargo/Service/2020", false), Err(RenameError::Exists("Cargo/Service/2020".into())));
        // Keywords never change.
        assert_eq!(get_tag(&conn, "c").unwrap().unwrap().keyword, "car_service_2020");
    }

    #[test]
    fn sidebar_visibility_is_kept_per_tag() {
        let conn = open_test_db();
        create_tag(&conn, "t1", "Work", "#fff").unwrap();
        create_tag(&conn, "t2", "Old", "#fff").unwrap();
        assert!(list_tags(&conn).unwrap().iter().all(|t| t.show_in_sidebar));
        assert_eq!(set_show_in_sidebar(&conn, &["t2".into(), "gone".into()], false).unwrap(), 1);
        assert_eq!(set_show_in_sidebar(&conn, &["t2".into()], false).unwrap(), 0);
        let shown: Vec<(String, bool)> = list_tags(&conn).unwrap().into_iter().map(|t| (t.name, t.show_in_sidebar)).collect();
        assert_eq!(shown, [("Old".to_string(), false), ("Work".to_string(), true)]);
        let (tag, made) = ensure_tag_named(&conn, "work", "#000").unwrap();
        assert_eq!((tag.id.as_str(), made), ("t1", false));
        let (_, made) = ensure_tag_named(&conn, "Receipts", "#000").unwrap();
        assert!(made);
    }

    #[test]
    fn old_tags_get_keywords() {
        let conn = open_test_db();
        conn.execute("INSERT INTO tags (id, name, color) VALUES ('a', 'To Do', '#000'), ('b', 'Kunder', '#111')", []).unwrap();
        let tags = all_tags(&conn).unwrap();
        let kw: Vec<&str> = tags.iter().map(|t| t.keyword.as_str()).collect();
        assert_eq!(kw, ["kunder", "$label4"]);
    }

    #[test]
    fn membership_comes_from_flags() {
        let conn = open_test_db();
        create_tag(&conn, "t1", "Work", "#000").unwrap(); // $label2
        create_tag(&conn, "t2", "work stuff", "#000").unwrap(); // work_stuff
        insert_message(&conn, "INBOX", 1, "\\Seen,$label2");
        insert_message(&conn, "INBOX", 2, "\\Seen,network,$label22");
        insert_message(&conn, "INBOX", 3, "$LABEL2");
        insert_message(&conn, "Sent", 4, "work_stuff");

        let refs = [(1, "INBOX", "\\Seen,$label2"), (2, "INBOX", "\\Seen,network,$label22"), (4, "Sent", "work_stuff")];
        let map = get_tags_for_messages(&conn, &refs).unwrap();
        assert_eq!(map[&(1, "INBOX".to_string())].iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["t1"]);
        assert_eq!(map[&(4, "Sent".to_string())][0].id, "t2");

        let work = tag_ref(&conn, "t1");
        let uids: Vec<u32> = get_messages_by_tag(&conn, &work, 0, 50).unwrap().iter().map(|m| m.uid).collect();
        assert_eq!(uids, [3, 1]);
        assert_eq!(count_messages_by_tag(&conn, &work).unwrap(), 2);
        // `network` and `$label22` became tags of their own on message 2.
        let names: Vec<String> = map[&(2, "INBOX".to_string())].iter().map(|t| t.name.clone()).collect();
        assert_eq!(names, ["$label22", "network"]);
    }

    #[test]
    fn foreign_keywords_create_tags_and_system_ones_do_not() {
        let conn = open_test_db();
        insert_message(&conn, "INBOX", 1, "\\Seen,$label4,$Forwarded,NonJunk");
        insert_message(&conn, "INBOX", 2, "$MDNSent,kund_a,m&apy-te");
        insert_message(&conn, "INBOX", 3, "Kund_A,$Junk,$label4");
        let tags = list_tags(&conn).unwrap();
        let got: Vec<(&str, &str, i64)> =
            tags.iter().map(|t| (t.name.as_str(), t.keyword.as_str(), t.message_count)).collect();
        assert_eq!(got, [("kund a", "kund_a", 2), ("möte", "m&apy-te", 1), ("To Do", "$label4", 2)]);
        assert_eq!(tags[2].color, "#3b82f6");
        // Message 1 is read: it counts for To Do only in the total.
        let unread: Vec<i64> = tags.iter().map(|t| t.unread_count).collect();
        assert_eq!(unread, [2, 1, 1]);
        // Nothing new the second time.
        assert!(!discover_keyword_tags(&conn).unwrap());
    }

    #[test]
    fn foreign_keyword_with_a_taken_name() {
        let conn = open_test_db();
        create_tag(&conn, "t1", "kund a", "#000").unwrap();
        // The tag above is kund_a; KUND_A is the same keyword (no new tag), kund-a is not.
        insert_message(&conn, "INBOX", 1, "KUND_A,kund-a");
        assert!(discover_keyword_tags(&conn).unwrap());
        let names: Vec<String> = all_tags(&conn).unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["kund a", "kund-a"]);
        insert_message(&conn, "INBOX", 2, "kund a");
        // Space-separated flags are two flags, never a keyword with a space.
        assert!(discover_keyword_tags(&conn).unwrap());
    }

    #[test]
    fn keyword_in_cache_add_remove() {
        let conn = open_test_db();
        insert_message(&conn, "INBOX", 1, "\\Seen,Work");
        set_keyword_in_cache(&conn, "INBOX", &[1, 99], "$label2", true).unwrap();
        set_keyword_in_cache(&conn, "INBOX", &[1], "$label2", true).unwrap();
        let flags = |conn: &Connection| -> String {
            conn.query_row("SELECT flags FROM messages WHERE uid = 1", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(flags(&conn), "\\Seen,Work,$label2");
        set_keyword_in_cache(&conn, "INBOX", &[1], "work", false).unwrap();
        assert_eq!(flags(&conn), "\\Seen,$label2");
        assert_eq!(uids_with_keyword(&conn, "$LABEL2").unwrap(), [("INBOX".to_string(), vec![1])]);
    }

    #[test]
    fn local_tags_count_and_list() {
        let conn = open_test_db();
        create_tag(&conn, "t1", "Urgent", "#ef4444").unwrap();
        insert_message(&conn, "INBOX", 1, "");
        insert_message(&conn, "Sent", 2, "urgent");
        add_tag_to_message(&conn, "t1", 1, "INBOX").unwrap();
        add_tag_to_message(&conn, "t1", 1, "INBOX").unwrap();
        assert_eq!(list_tags(&conn).unwrap()[0].message_count, 2);
        assert_eq!(list_tags(&conn).unwrap()[0].unread_count, 2);
        // Read stops counting as unread; unread again counts again.
        conn.execute("UPDATE messages SET flags = '\\Seen' WHERE uid = 1", []).unwrap();
        assert_eq!((list_tags(&conn).unwrap()[0].message_count, list_tags(&conn).unwrap()[0].unread_count), (2, 1));
        conn.execute("UPDATE messages SET flags = 'urgent,\\Seen' WHERE uid = 2", []).unwrap();
        assert_eq!(list_tags(&conn).unwrap()[0].unread_count, 0);
        conn.execute("UPDATE messages SET flags = '' WHERE uid = 1", []).unwrap();
        assert_eq!(list_tags(&conn).unwrap()[0].unread_count, 1);
        assert_eq!(get_message_tags(&conn, 1, "INBOX").unwrap()[0].id, "t1");
        let urgent = tag_ref(&conn, "t1");
        assert_eq!(get_messages_by_tag(&conn, &urgent, 0, 10).unwrap().len(), 2);
        assert!(remove_tag_from_message(&conn, "t1", 1, "INBOX").unwrap());
        assert!(get_message_tags(&conn, 1, "INBOX").unwrap().is_empty());
        // Deleting the tag cascades to local rows.
        add_tag_to_message(&conn, "t1", 1, "INBOX").unwrap();
        assert!(delete_tag(&conn, "t1").unwrap());
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM message_tags", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn pending_pushes_group_by_tag_and_folder() {
        let conn = open_test_db();
        create_tag(&conn, "t1", "Urgent", "#000").unwrap();
        insert_message(&conn, "INBOX", 1, "");
        insert_message(&conn, "INBOX", 2, "");
        insert_message(&conn, "Sent", 3, "");
        for (uid, folder) in [(1, "INBOX"), (2, "INBOX"), (3, "Sent")] {
            add_tag_to_message(&conn, "t1", uid, folder).unwrap();
        }
        // Nothing to push without the V052 marker.
        assert!(pending_keyword_pushes(&conn).unwrap().is_empty());
        conn.execute("INSERT INTO user_meta (key, value) VALUES (?1, '1')", params![TAGS_TO_PUSH_KEY]).unwrap();
        let p = pending_keyword_pushes(&conn).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(
            p[0],
            PendingPush { tag_id: "t1".into(), keyword: "urgent".into(), folder: "INBOX".into(), uids: vec![1, 2] }
        );
        finish_keyword_pushes(&conn).unwrap();
        assert!(pending_keyword_pushes(&conn).unwrap().is_empty());
    }

    #[test]
    fn resolve_by_name_or_keyword() {
        let conn = open_test_db();
        create_tag(&conn, "t1", "To Do", "#000").unwrap();
        assert_eq!(resolve_tag(&conn, "to do").unwrap(), TagRef { id: "t1".into(), keyword: "$label4".into() });
        assert_eq!(resolve_tag(&conn, "$LABEL4").unwrap().id, "t1");
        assert_eq!(resolve_tag(&conn, "nope").unwrap(), TagRef { id: String::new(), keyword: "nope".into() });
    }
}
