//! Other accounts (see `crate::fetch`): the accounts, where fetching stands in
//! each of their folders, and the ledger of fetched messages.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

/// One connected account as stored (the password still encrypted).
#[derive(Debug, Clone)]
pub struct FetchAccount {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub port: u16,
    /// "tls", "starttls" or "plain".
    pub security: String,
    pub username: String,
    /// "password", "google" or "microsoft".
    pub auth: String,
    /// The password or OAuth refresh token, encrypted.
    pub password_enc: Vec<u8>,
    pub fetch_spam: bool,
    pub enabled: bool,
    pub apply_filters: bool,
    pub cleanup_days: Option<u32>,
    pub backfill_days: Option<u32>,
    pub local_login: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_ok_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub last_error_at: Option<i64>,
    pub last_cleanup_at: Option<i64>,
    pub last_cleanup_moved: Option<u32>,
    /// Local folder fetched mail goes into instead of INBOX (APPEND; with
    /// LMTP and filters the Sieve script decides).
    pub deliver_folder: Option<String>,
    /// Mirror deletions here to the source on the next run (see `mirror`).
    pub mirror_deletes: String,
    /// When mirroring was turned on: deletions for good before stay.
    pub mirror_since: Option<i64>,
    /// Why mirroring could not go on at its last run with something to do
    /// (`mirror::blocked`), V123; `None`: nothing in the way.
    pub mirror_blocked: Option<String>,
    /// The folder at the source picked as its trash, for a server that
    /// marks none `\Trash` (V127); `None`: none picked.
    pub trash_folder: Option<String>,
    /// The colour of the account's dot in the inbox (kept in user_meta, see
    /// `colour`): one of `colour::NAMED` or `colour::NONE`; `None`: automatic.
    pub colour: Option<String>,
}

/// The colour of an account's dot on message rows. Kept in `user_meta`, no
/// column: one key, `display.account_colours`, holds a JSON map from account
/// id to its setting ("none" or a name; automatic accounts are left out).
/// The mailbox's own colour is `display.mailbox_colour` (display settings).
/// The names are the calendar's colours (frontend calendarUtils `EVENT_COLORS`).
pub mod colour {
    use std::collections::HashMap;

    use rusqlite::{Connection, OptionalExtension};

    const META_KEY: &str = "display.account_colours";

    /// Picked by the browser: one no other account has.
    pub const AUTO: &str = "auto";
    /// No dot for this account.
    pub const NONE: &str = "none";
    pub const NAMED: &[&str] = &["blue", "green", "purple", "teal", "pink", "yellow", "red", "orange"];

    /// Whether `value` is a setting the API takes ("auto", "none" or a name).
    pub fn valid(value: &str) -> bool {
        value == AUTO || value == NONE || NAMED.contains(&value)
    }

    /// The colours picked, by account id. A broken or unknown value reads
    /// as automatic.
    pub fn all(conn: &Connection) -> Result<HashMap<i64, String>, String> {
        let raw: Option<String> = conn
            .query_row("SELECT value FROM user_meta WHERE key = ?1", [META_KEY], |r| r.get(0))
            .optional()
            .map_err(|e| format!("read account colours: {e}"))?;
        let map: HashMap<String, String> = raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
        Ok(map
            .into_iter()
            .filter_map(|(id, c)| Some((id.parse().ok()?, c)))
            .filter(|(_, c): &(i64, String)| valid(c) && c != AUTO)
            .collect())
    }

    fn save(conn: &Connection, map: &HashMap<i64, String>) -> Result<(), String> {
        let json = serde_json::to_string(&map.iter().map(|(k, v)| (k.to_string(), v)).collect::<HashMap<_, _>>())
            .map_err(|e| format!("write account colours: {e}"))?;
        conn.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, ?2)", [META_KEY, json.as_str()])
            .map(|_| ())
            .map_err(|e| format!("write account colours: {e}"))
    }

    /// Sets an account's colour (a setting checked by the caller; "auto"
    /// removes it from the map).
    pub(super) fn set(conn: &Connection, id: i64, value: &str) -> Result<(), String> {
        let mut map = all(conn)?;
        if value == AUTO {
            map.remove(&id);
        } else {
            map.insert(id, value.to_string());
        }
        save(conn, &map)
    }

    /// Forgets a removed account's colour, so an account that gets its id later starts automatic.
    pub(super) fn forget(conn: &Connection, id: i64) -> Result<(), String> {
        let mut map = all(conn)?;
        if map.remove(&id).is_some() {
            save(conn, &map)?;
        }
        Ok(())
    }
}

/// Levels of "delete at the source too" (`fetch_accounts.mirror_deletes`, V119).
pub mod mirror {
    /// Nothing is mirrored (the default).
    pub const OFF: &str = "off";
    /// Deleted for good here (Delete forever, the Trash emptied).
    pub const DELETED: &str = "deleted";
    /// Also moved to the Trash here.
    pub const TRASH: &str = "trash";

    pub fn valid(level: &str) -> bool {
        [OFF, DELETED, TRASH].contains(&level)
    }

    /// Why nothing is mirrored (`fetch_accounts.mirror_blocked`, V123).
    pub mod blocked {
        /// The other account marks no folder `\Trash`.
        pub const NO_TRASH: &str = "no_trash";
        /// The server offers neither MOVE nor UIDPLUS.
        pub const NO_MOVE: &str = "no_move";
        /// The folder picked as the trash (`trash_folder`) is gone at the source.
        pub const TRASH_MISSING: &str = "trash_missing";
    }
}

/// Settled ledger results (`fetch_ledger.mirror_result`, V123) that neither
/// mirroring nor removing imported mail at the source act on.
pub mod settled {
    /// In the Trash here when mirroring (or its Trash level) was turned on.
    pub const TRASHED_BEFORE: &str = "trashed_before";
    /// Fetched from the account's old server or login.
    pub const STALE: &str = "stale";
}

impl FetchAccount {
    /// Whether its mail is delivered into `folder`: the per-account entries
    /// of a folder. That is its "deliver to folder", else the inbox. With
    /// filters on (LMTP), the Sieve script decides where fetched mail goes
    /// and the folder is where the account's mail is filed: mail no rule
    /// files stays in the inbox, so such an account delivers into both.
    pub fn delivers_into(&self, folder: &str) -> bool {
        let inbox = folder.eq_ignore_ascii_case("INBOX");
        match self.deliver_folder.as_deref().filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("INBOX")) {
            Some(own) => own == folder || (inbox && self.apply_filters),
            None => inbox,
        }
    }
}

/// The settings of an account, as saved from Settings.
#[derive(Debug, Clone)]
pub struct AccountFields {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub auth: String,
    pub fetch_spam: bool,
    pub enabled: bool,
    pub apply_filters: bool,
    pub cleanup_days: Option<u32>,
    pub backfill_days: Option<u32>,
    pub local_login: String,
    pub deliver_folder: Option<String>,
    /// A `mirror` level; `None` keeps the saved one (off for a new account).
    pub mirror_deletes: Option<String>,
}

const COLUMNS: &str = "id, name, host, port, security, username, auth, password_enc, fetch_spam, enabled, apply_filters,
     cleanup_days, backfill_days, local_login, created_at, updated_at, last_ok_at, last_error, last_error_code,
     last_error_at, last_cleanup_at, last_cleanup_moved, deliver_folder, mirror_deletes, mirror_since, mirror_blocked, trash_folder";

fn row_to_account(row: &rusqlite::Row<'_>) -> rusqlite::Result<FetchAccount> {
    Ok(FetchAccount {
        id: row.get(0)?,
        name: row.get(1)?,
        host: row.get(2)?,
        port: row.get(3)?,
        security: row.get(4)?,
        username: row.get(5)?,
        auth: row.get(6)?,
        password_enc: row.get(7)?,
        fetch_spam: row.get::<_, i64>(8)? != 0,
        enabled: row.get::<_, i64>(9)? != 0,
        apply_filters: row.get::<_, i64>(10)? != 0,
        cleanup_days: row.get(11)?,
        backfill_days: row.get(12)?,
        local_login: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        last_ok_at: row.get(16)?,
        last_error: row.get(17)?,
        last_error_code: row.get(18)?,
        last_error_at: row.get(19)?,
        last_cleanup_at: row.get(20)?,
        last_cleanup_moved: row.get(21)?,
        deliver_folder: row.get(22)?,
        mirror_deletes: row.get(23)?,
        mirror_since: row.get(24)?,
        mirror_blocked: row.get(25)?,
        trash_folder: row.get(26)?,
        // Filled in from user_meta by the callers (`with_colours`).
        colour: None,
    })
}

fn err(what: &str) -> impl Fn(rusqlite::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// The accounts with their dot colours from user_meta (see `colour`).
fn with_colours(conn: &Connection, mut accounts: Vec<FetchAccount>) -> Result<Vec<FetchAccount>, String> {
    if accounts.is_empty() {
        return Ok(accounts);
    }
    let mut colours = colour::all(conn)?;
    for a in &mut accounts {
        a.colour = colours.remove(&a.id);
    }
    Ok(accounts)
}

pub fn list_accounts(conn: &Connection) -> Result<Vec<FetchAccount>, String> {
    let mut stmt = conn
        .prepare(&format!("SELECT {COLUMNS} FROM fetch_accounts ORDER BY id"))
        .map_err(err("list fetch accounts"))?;
    let rows = stmt.query_map([], row_to_account).map_err(err("list fetch accounts"))?;
    with_colours(conn, rows.collect::<Result<Vec<_>, _>>().map_err(err("list fetch accounts"))?)
}

pub fn get_account(conn: &Connection, id: i64) -> Result<Option<FetchAccount>, String> {
    let account = conn
        .query_row(&format!("SELECT {COLUMNS} FROM fetch_accounts WHERE id = ?1"), [id], row_to_account)
        .optional()
        .map_err(err("get fetch account"))?;
    Ok(with_colours(conn, account.into_iter().collect())?.pop())
}

pub fn insert_account(conn: &Connection, f: &AccountFields, password_enc: &[u8], now: i64) -> Result<i64, String> {
    let level = f.mirror_deletes.as_deref().unwrap_or(mirror::OFF);
    let since = (level != mirror::OFF).then_some(now);
    conn.execute(
        "INSERT INTO fetch_accounts (name, host, port, security, username, password_enc, fetch_spam, enabled,
             apply_filters, cleanup_days, backfill_days, local_login, created_at, updated_at, auth, deliver_folder,
             mirror_deletes, mirror_since)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?15, ?16, ?17)",
        params![
            f.name, f.host, f.port, f.security, f.username, password_enc, f.fetch_spam, f.enabled,
            f.apply_filters, f.cleanup_days, f.backfill_days, f.local_login, now, f.auth, f.deliver_folder,
            level, since
        ],
    )
    .map_err(err("insert fetch account"))?;
    Ok(conn.last_insert_rowid())
}

/// Save an account's settings; `password_enc` only when a new password was
/// given. A changed server or login starts the account over (only new mail
/// from now on), since the folder state belongs to the old one; the ledger
/// rows of the old one are settled as `stale`, so neither mirroring nor
/// removing imported mail at the source looks for them on the new one, and
/// the trash folder picked on the old one is forgotten.
/// Turning mirroring on notes the time (deletions for good before it stay at
/// the source) and settles what is in the Trash here then
/// ([`settle_trashed_before`]), as does turning its Trash level on.
/// Returns whether the account exists.
pub fn update_account(
    conn: &Connection,
    id: i64,
    f: &AccountFields,
    password_enc: Option<&[u8]>,
    now: i64,
) -> Result<bool, String> {
    crate::db::write_atomic(conn, |conn| update_account_in(conn, id, f, password_enc, now))
}

fn update_account_in(
    conn: &Connection,
    id: i64,
    f: &AccountFields,
    password_enc: Option<&[u8]>,
    now: i64,
) -> Result<bool, String> {
    let Some(old) = get_account(conn, id)? else { return Ok(false) };
    let level = f.mirror_deletes.clone().unwrap_or_else(|| old.mirror_deletes.clone());
    let since = match (old.mirror_deletes.as_str(), level.as_str()) {
        (_, mirror::OFF) => None,
        (mirror::OFF, _) => Some(now),
        _ => old.mirror_since.or(Some(now)),
    };
    conn.execute(
        "UPDATE fetch_accounts SET name = ?2, host = ?3, port = ?4, security = ?5, username = ?6,
             fetch_spam = ?7, enabled = ?8, apply_filters = ?9, cleanup_days = ?10,
             backfill_days = COALESCE(?11, backfill_days), local_login = ?12, updated_at = ?13,
             password_enc = COALESCE(?14, password_enc), auth = ?15, deliver_folder = ?16,
             mirror_deletes = ?17, mirror_since = ?18
         WHERE id = ?1",
        params![
            id, f.name, f.host, f.port, f.security, f.username, f.fetch_spam, f.enabled, f.apply_filters,
            f.cleanup_days, f.backfill_days, f.local_login, now, password_enc, f.auth, f.deliver_folder,
            level, since
        ],
    )
    .map_err(err("update fetch account"))?;
    let repointed = !old.host.eq_ignore_ascii_case(&f.host) || old.username != f.username;
    if repointed || old.port != f.port {
        conn.execute("DELETE FROM fetch_folders WHERE account_id = ?1", [id])
            .map_err(err("reset fetch folders"))?;
    }
    if repointed {
        settle_stale(conn, id, now)?;
        set_trash_folder(conn, id, None)?;
    }
    if level == mirror::OFF || repointed {
        set_mirror_blocked(conn, id, None)?;
    }
    let was_trash = old.mirror_deletes == mirror::TRASH;
    if (old.mirror_deletes == mirror::OFF && level != mirror::OFF) || (!was_trash && level == mirror::TRASH) {
        settle_trashed_before(conn, id, now)?;
    }
    Ok(true)
}

/// The account's server or login changed: its ledger rows describe messages
/// of the old one. Every row not settled yet is settled as `stale` (also
/// import rows, `gmuid:` keys included, and a queued batch's), so nothing is
/// looked for by Message-ID or UID on the new server; a running batch of
/// removing imported mail at the source stops.
pub fn settle_stale(conn: &Connection, account_id: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE fetch_ledger SET mirrored_at = ?2, mirror_result = ?3, cleanup_queued = NULL
         WHERE account_id = ?1 AND (mirrored_at IS NULL OR mirror_result LIKE 'skipped:%' OR cleanup_queued IS NOT NULL)",
        params![account_id, now, settled::STALE],
    )
    .map_err(err("settle old server"))?;
    conn.execute(
        "UPDATE import_cleanups SET state = 'error', last_error = 'The account was pointed at another server or login', finished_at = ?2,
             updated_at = ?2, wait_until = NULL
         WHERE account_id = ?1 AND state = 'running'",
        params![account_id, now],
    )
    .map(|_| ())
    .map_err(err("settle old server"))
}

/// Mirroring (or its Trash level) was turned on: what is in the Trash here
/// now was put there before, when moving to the Trash was not meant to reach
/// the source. Its ledger rows are settled as `trashed_before`, so neither
/// the Trash level nor its later removal from the Trash (an emptied Trash, a
/// deletion record dated after `mirror_since`) mirrors it. Read from Rave's
/// cache; when a Trash folder is not fully cached, every row without a copy
/// cached outside the Trash is settled too (the Trash may hold it).
pub fn settle_trashed_before(conn: &Connection, account_id: i64, now: i64) -> Result<usize, String> {
    let folders = crate::db::folders::get_all_folders(conn)?;
    let trash: Vec<String> = folders.iter().filter(|f| crate::folder_kind::is_trash(&f.name, &f.flags)).map(|f| f.name.clone()).collect();
    if trash.is_empty() {
        return Ok(0);
    }
    let incomplete: HashSet<String> = incompletely_cached_folders(conn)?.into_iter().collect();
    let partial = trash.iter().any(|t| incomplete.contains(t));
    let marks = (0..trash.len()).map(|i| format!("?{}", i + 4)).collect::<Vec<_>>().join(", ");
    let rule = if partial {
        format!("NOT EXISTS (SELECT 1 FROM messages m WHERE m.message_id = l.message_key AND m.folder NOT IN ({marks}))")
    } else {
        format!("EXISTS (SELECT 1 FROM messages m WHERE m.message_id = l.message_key AND m.folder IN ({marks}))")
    };
    let sql = format!(
        "UPDATE fetch_ledger AS l SET mirrored_at = ?2, mirror_result = ?3
         WHERE l.account_id = ?1 AND l.mirrored_at IS NULL AND l.gm_msgid IS NULL AND l.message_key NOT LIKE 'gmuid:%' AND l.message_key NOT LIKE 'imp:%' AND {rule}"
    );
    let mut args: Vec<&dyn rusqlite::ToSql> = vec![&account_id, &now, &settled::TRASHED_BEFORE];
    args.extend(trash.iter().map(|t| t as &dyn rusqlite::ToSql));
    conn.execute(&sql, args.as_slice()).map_err(err("settle trashed before"))
}

/// Note why mirroring cannot go on (`mirror::blocked`), or `None`.
pub fn set_mirror_blocked(conn: &Connection, account_id: i64, why: Option<&str>) -> Result<(), String> {
    conn.execute("UPDATE fetch_accounts SET mirror_blocked = ?2 WHERE id = ?1", params![account_id, why])
        .map(|_| ())
        .map_err(err("mirror status"))
}

/// Sets the colour of an account's dot (a `colour` setting, checked by the
/// caller); returns whether the account exists.
pub fn set_colour(conn: &Connection, account_id: i64, value: &str) -> Result<bool, String> {
    let exists: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM fetch_accounts WHERE id = ?1)", [account_id], |r| r.get(0))
        .map_err(err("set account colour"))?;
    if exists {
        colour::set(conn, account_id, value)?;
    }
    Ok(exists)
}

/// Note the folder at the source picked as its trash, or `None`.
pub fn set_trash_folder(conn: &Connection, account_id: i64, folder: Option<&str>) -> Result<(), String> {
    conn.execute("UPDATE fetch_accounts SET trash_folder = ?2 WHERE id = ?1", params![account_id, folder])
        .map(|_| ())
        .map_err(err("trash folder"))
}

/// Insert an account whose secret is sealed for its id (known only after the
/// insert), in one transaction.
pub fn insert_account_sealed(
    conn: &Connection,
    f: &AccountFields,
    seal: impl Fn(i64) -> Vec<u8>,
    now: i64,
) -> Result<i64, String> {
    let tx = crate::db::write_tx(conn).map_err(err("insert fetch account"))?;
    let id = insert_account(&tx, f, &[], now)?;
    tx.execute("UPDATE fetch_accounts SET password_enc = ?2 WHERE id = ?1", params![id, seal(id)])
        .map_err(err("insert fetch account"))?;
    tx.commit().map_err(err("insert fetch account"))?;
    Ok(id)
}

/// Replace an account's stored secret, only if it is still `old`
/// (compare-and-set: a concurrent change wins). Returns whether it was replaced.
pub fn replace_secret(conn: &Connection, id: i64, old: &[u8], new: &[u8]) -> Result<bool, String> {
    let n = conn
        .execute("UPDATE fetch_accounts SET password_enc = ?3 WHERE id = ?1 AND password_enc = ?2", params![id, old, new])
        .map_err(err("replace secret"))?;
    Ok(n == 1)
}

pub fn delete_account(conn: &Connection, id: i64) -> Result<bool, String> {
    // The ledger and folder state go with it (ON DELETE CASCADE).
    let n = conn.execute("DELETE FROM fetch_accounts WHERE id = ?1", [id]).map_err(err("delete fetch account"))?;
    colour::forget(conn, id)?;
    Ok(n > 0)
}

/// What happens to the rest of a connected account when it is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IdentityChoice {
    /// It stays as an address of the user's own mailbox (default server).
    #[default]
    Keep,
    /// It is removed too (the default identity is always kept).
    Delete,
}

/// Remove a connected account with its fetch state and ledger. Its
/// identities are kept (unlinked) or removed, and identities that sent
/// through it go back to the default server. A linked Google calendar
/// connection is unlinked here (the caller disconnects it first when asked).
/// Local mail is never touched.
pub fn delete_account_with(conn: &Connection, id: i64, identities: IdentityChoice) -> Result<bool, String> {
    let tx = crate::db::write_tx(conn).map_err(err("delete fetch account"))?;
    tx.execute("DELETE FROM identity_smtp WHERE mode = 'account' AND account_id = ?1", [id])
        .map_err(err("delete fetch account"))?;
    if identities == IdentityChoice::Delete {
        tx.execute("DELETE FROM identities WHERE account_id = ?1 AND is_default = 0", [id])
            .map_err(err("delete fetch account"))?;
    }
    tx.execute("UPDATE identities SET account_id = NULL WHERE account_id = ?1", [id])
        .map_err(err("delete fetch account"))?;
    tx.execute("UPDATE google_accounts SET fetch_account_id = NULL WHERE fetch_account_id = ?1", [id])
        .map_err(err("delete fetch account"))?;
    let deleted = delete_account(&tx, id)?;
    tx.commit().map_err(err("delete fetch account"))?;
    Ok(deleted)
}

/// Link Google calendar connections to the connected account with the same
/// address (a Google sign-in preferred), where not linked yet.
pub fn link_calendars(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "UPDATE google_accounts SET fetch_account_id = (
             SELECT f.id FROM fetch_accounts f WHERE lower(f.username) = lower(google_accounts.email)
             ORDER BY (f.auth = 'google') DESC, f.id LIMIT 1)
         WHERE fetch_account_id IS NULL
           AND EXISTS (SELECT 1 FROM fetch_accounts f WHERE lower(f.username) = lower(google_accounts.email))",
        [],
    )
    .map(|_| ())
    .map_err(err("link calendars"))
}

/// Whether the user has an account to fetch from.
pub fn has_enabled(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM fetch_accounts WHERE enabled = 1)", [], |r| r.get::<_, bool>(0))
        .unwrap_or(false)
}

pub fn set_ok(conn: &Connection, id: i64, at: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE fetch_accounts SET last_ok_at = ?2, last_error = NULL, last_error_code = NULL, last_error_at = NULL
         WHERE id = ?1",
        params![id, at],
    )
    .map(|_| ())
    .map_err(err("fetch status"))
}

pub fn set_error(conn: &Connection, id: i64, code: &str, message: &str, at: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE fetch_accounts SET last_error = ?2, last_error_code = ?3, last_error_at = ?4 WHERE id = ?1",
        params![id, message, code, at],
    )
    .map(|_| ())
    .map_err(err("fetch status"))
}

pub fn clear_backfill(conn: &Connection, id: i64) -> Result<(), String> {
    conn.execute("UPDATE fetch_accounts SET backfill_days = NULL WHERE id = ?1", [id])
        .map(|_| ())
        .map_err(err("clear backfill"))
}

pub fn set_cleanup_result(conn: &Connection, id: i64, at: i64, moved: u32) -> Result<(), String> {
    conn.execute(
        "UPDATE fetch_accounts SET last_cleanup_at = ?2, last_cleanup_moved = ?3 WHERE id = ?1",
        params![id, at, moved],
    )
    .map(|_| ())
    .map_err(err("cleanup status"))
}

// ---------------------------------------------------------------------------
// Folder state
// ---------------------------------------------------------------------------

/// Where fetching stands in one remote folder.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderState {
    pub remote_name: String,
    pub uid_validity: u32,
    pub last_uid: u32,
}

pub fn get_folder_state(conn: &Connection, account_id: i64, role: &str) -> Result<Option<FolderState>, String> {
    conn.query_row(
        "SELECT remote_name, uid_validity, last_uid FROM fetch_folders WHERE account_id = ?1 AND role = ?2",
        params![account_id, role],
        |r| Ok(FolderState { remote_name: r.get(0)?, uid_validity: r.get(1)?, last_uid: r.get(2)? }),
    )
    .optional()
    .map_err(err("get fetch folder"))
}

pub fn set_folder_state(conn: &Connection, account_id: i64, role: &str, state: &FolderState) -> Result<(), String> {
    conn.execute(
        "INSERT INTO fetch_folders (account_id, role, remote_name, uid_validity, last_uid) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(account_id, role) DO UPDATE SET remote_name = ?3, uid_validity = ?4, last_uid = ?5",
        params![account_id, role, state.remote_name, state.uid_validity, state.last_uid],
    )
    .map(|_| ())
    .map_err(err("set fetch folder"))
}

// ---------------------------------------------------------------------------
// Ledger
// ---------------------------------------------------------------------------

/// One row of the ledger.
#[derive(Debug, Clone)]
pub struct LedgerEntry {
    pub account_id: i64,
    pub remote_folder: String,
    pub remote_uid: u32,
    pub uid_validity: u32,
    pub message_key: String,
    pub size: u32,
    pub fetched_at: i64,
    pub result: String,
}

/// Record a message; false when its key was already recorded for the account.
/// A key is a hash or a Message-ID safe to search for (see `safe_message_id`).
pub fn ledger_insert(conn: &Connection, e: &LedgerEntry) -> Result<bool, String> {
    if !e.message_key.starts_with("hash:") && !crate::imap::parse::safe_message_id(&e.message_key) {
        return Err("ledger: Message-ID with unsafe characters".into());
    }
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO fetch_ledger
                 (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![e.account_id, e.remote_folder, e.remote_uid, e.uid_validity, e.message_key, e.size, e.fetched_at, e.result],
        )
        .map_err(err("ledger insert"))?;
    Ok(n > 0)
}

/// The ledger result of a message whose delivery has begun but is not
/// confirmed yet (written before delivering, see `fetch::cycle`).
pub const PENDING: &str = "pending";

/// Note that a message is about to be delivered (result `pending`), before
/// delivering it. A crash before [`ledger_record`] leaves this row: the next
/// run then checks whether the message did arrive here instead of
/// delivering it blindly again, and cleanup never counts it as delivered.
///
/// Returns the delivery's trust token (V134): `fresh` for a new row, else the
/// one a `pending` row from an earlier try already holds, so every copy that
/// may have arrived carries the token the ledger keeps (see
/// `crate::sender_trust`).
pub fn ledger_begin(conn: &Connection, e: &LedgerEntry, fresh: &str) -> Result<String, String> {
    ledger_insert(conn, &LedgerEntry { result: PENDING.into(), ..e.clone() })?;
    conn.execute(
        "UPDATE fetch_ledger SET trust_token = ?3 WHERE account_id = ?1 AND message_key = ?2 AND trust_token IS NULL",
        params![e.account_id, e.message_key, fresh],
    )
    .map_err(err("ledger token"))?;
    conn.query_row(
        "SELECT trust_token FROM fetch_ledger WHERE account_id = ?1 AND message_key = ?2",
        params![e.account_id, e.message_key],
        |r| r.get::<_, Option<String>>(0),
    )
    .map_err(err("ledger token"))
    .map(|t| t.unwrap_or_else(|| fresh.to_string()))
}

/// A new trust token for a delivery: 128 random bits, hex.
pub fn new_trust_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Record a message's result: a new row, or the result of a `pending` one.
/// A settled row is left as it is (false).
pub fn ledger_record(conn: &Connection, e: &LedgerEntry) -> Result<bool, String> {
    if !e.message_key.starts_with("hash:") && !crate::imap::parse::safe_message_id(&e.message_key) {
        return Err("ledger: Message-ID with unsafe characters".into());
    }
    let n = conn
        .execute(
            "INSERT INTO fetch_ledger
                 (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (account_id, message_key) DO UPDATE SET
                 remote_folder = excluded.remote_folder, remote_uid = excluded.remote_uid,
                 uid_validity = excluded.uid_validity, size = excluded.size,
                 fetched_at = excluded.fetched_at, result = excluded.result
             WHERE fetch_ledger.result = 'pending'",
            params![e.account_id, e.remote_folder, e.remote_uid, e.uid_validity, e.message_key, e.size, e.fetched_at, e.result],
        )
        .map_err(err("ledger record"))?;
    Ok(n > 0)
}

/// Drop the `pending` row of a message that was certainly not delivered.
pub fn ledger_forget_pending(conn: &Connection, account_id: i64, key: &str) -> Result<(), String> {
    conn.execute("DELETE FROM fetch_ledger WHERE account_id = ?1 AND message_key = ?2 AND result = 'pending'", params![account_id, key])
        .map(|_| ())
        .map_err(err("ledger"))
}

/// Which of `keys` have a `pending` ledger row (delivery begun, not confirmed).
pub fn ledger_pending(conn: &Connection, account_id: i64, keys: &[String]) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT 1 FROM fetch_ledger WHERE account_id = ?1 AND message_key = ?2 AND result = 'pending'")
        .map_err(err("ledger lookup"))?;
    let mut out = HashSet::new();
    for k in keys {
        if stmt.exists(params![account_id, k]).map_err(err("ledger lookup"))? {
            out.insert(k.clone());
        }
    }
    Ok(out)
}

/// Which of `keys` the ledger has settled for the account (not `pending`),
/// also by the Message-ID of a message the account's import brought or found
/// here (so the ongoing fetch does not deliver it again).
pub fn ledger_known(conn: &Connection, account_id: i64, keys: &[String]) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT 1 FROM fetch_ledger WHERE account_id = ?1 AND result != 'pending'
                 AND (message_key = ?2 OR (message_id = ?2 AND result IN ('import', 'local')))",
        )
        .map_err(err("ledger lookup"))?;
    let mut out = HashSet::new();
    for k in keys {
        if stmt.exists(params![account_id, k]).map_err(err("ledger lookup"))? {
            out.insert(k.clone());
        }
    }
    Ok(out)
}

/// Ledger results that mean the message is in the mailbox here: delivered
/// over LMTP or APPEND, or found already here. Anything else ("rejected: …",
/// "skipped: …") stayed at the source and must stay there.
pub const DELIVERED: [&str; 3] = ["lmtp", "append", "local"];

pub fn is_delivered(result: &str) -> bool {
    DELIVERED.contains(&result)
}

/// The ledger's rows for these keys of the account: key → (result, size).
pub fn ledger_rows(conn: &Connection, account_id: i64, keys: &[String]) -> Result<HashMap<String, (String, u32)>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT result, size FROM fetch_ledger WHERE account_id = ?1 AND message_key = ?2")
        .map_err(err("ledger lookup"))?;
    let mut out = HashMap::new();
    for k in keys {
        if let Some(row) = stmt
            .query_row(params![account_id, k], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))
            .optional()
            .map_err(err("ledger lookup"))?
        {
            out.insert(k.clone(), row);
        }
    }
    Ok(out)
}

/// Messages of the account that were not delivered here (refused by the
/// server here, or too large), and the most recent reason. The import's own
/// (see `fetch_import`) are in its summary instead.
pub fn not_delivered(conn: &Connection, account_id: i64) -> (u32, Option<String>) {
    let count = conn
        .query_row(
            "SELECT COUNT(*) FROM fetch_ledger WHERE account_id = ?1 AND result NOT IN ('lmtp', 'append', 'local', 'pending')
                 AND gm_msgid IS NULL AND message_key NOT LIKE 'gmuid:%' AND message_key NOT LIKE 'imp:%'",
            [account_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let last = conn
        .query_row(
            "SELECT result FROM fetch_ledger WHERE account_id = ?1 AND result NOT IN ('lmtp', 'append', 'local', 'pending')
                 AND gm_msgid IS NULL AND message_key NOT LIKE 'gmuid:%' AND message_key NOT LIKE 'imp:%'
             ORDER BY fetched_at DESC, id DESC LIMIT 1",
            [account_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    (count, last)
}

/// Messages fetched for the account since `since` (Unix seconds), not
/// counting ones that were already here.
pub fn fetched_since(conn: &Connection, account_id: i64, since: i64) -> u32 {
    conn.query_row(
        "SELECT COUNT(*) FROM fetch_ledger WHERE account_id = ?1 AND fetched_at >= ?2 AND result IN ('lmtp', 'append')",
        params![account_id, since],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// A fetched message that moved into or out of Junk here.
#[derive(Debug, Clone, PartialEq)]
pub struct SpamChange {
    pub ledger_id: i64,
    pub account_id: i64,
    pub remote_folder: String,
    pub message_id: String,
    /// Moved into Junk (true) or out of it (false).
    pub to_spam: bool,
}

/// Fetched messages (of the last `days`) whose place here changed between
/// Junk and the other folders since last looked at. A message seen for the
/// first time only sets where it is (mail the server's own filter put in
/// Junk is not reported); one with copies in and out of Junk, or only in
/// Trash, is left as it is.
pub fn spam_changes(conn: &Connection, since: i64) -> Result<Vec<SpamChange>, String> {
    let junk = local_junk_folder(conn);
    let trash: HashSet<String> = crate::db::folders::get_all_folders(conn)
        .unwrap_or_default()
        .into_iter()
        .filter(|f| {
            f.flags.split(',').any(|fl| fl.trim().eq_ignore_ascii_case("\\Trash"))
                || ["trash", "deleted items", "deleted messages"].contains(&f.name.to_lowercase().as_str())
        })
        .map(|f| f.name)
        .collect();
    let mut stmt = conn
        .prepare(
            "SELECT l.id, l.account_id, l.remote_folder, l.message_key, l.local_state, group_concat(m.folder, char(31))
             FROM fetch_ledger l JOIN messages m ON m.message_id = l.message_key
             WHERE l.fetched_at >= ?1 AND l.message_key NOT LIKE 'hash:%'
             GROUP BY l.id",
        )
        .map_err(err("spam changes"))?;
    let rows: Vec<(i64, i64, String, String, Option<String>, String)> = stmt
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .map_err(err("spam changes"))?
        .collect::<Result<_, _>>()
        .map_err(err("spam changes"))?;
    let mut out = Vec::new();
    for (id, account_id, remote_folder, message_id, state, folders) in rows {
        let folders: Vec<&str> = folders.split('\u{1f}').collect();
        let in_junk = folders.iter().any(|f| *f == junk);
        let elsewhere = folders.iter().any(|f| *f != junk && !trash.contains(*f));
        let now_state = match (in_junk, elsewhere) {
            (true, false) => "spam",
            (false, true) => "ham",
            _ => continue,
        };
        match state.as_deref() {
            None => set_local_state(conn, id, now_state)?,
            Some(s) if s != now_state => {
                out.push(SpamChange { ledger_id: id, account_id, remote_folder, message_id, to_spam: now_state == "spam" })
            }
            _ => {}
        }
    }
    Ok(out)
}

pub fn set_local_state(conn: &Connection, ledger_id: i64, state: &str) -> Result<(), String> {
    conn.execute("UPDATE fetch_ledger SET local_state = ?2 WHERE id = ?1", params![ledger_id, state])
        .map(|_| ())
        .map_err(err("set local state"))
}

/// A reported message is now in `folder` at the source (UID 0: unknown).
pub fn set_remote_place(conn: &Connection, ledger_id: i64, folder: &str, uid: u32, uid_validity: u32, state: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE fetch_ledger SET remote_folder = ?2, remote_uid = ?3, uid_validity = ?4, local_state = ?5 WHERE id = ?1",
        params![ledger_id, folder, uid, uid_validity, state],
    )
    .map(|_| ())
    .map_err(err("set remote place"))
}

/// A copy of a message in the mailbox here, as far as matching needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalCopy {
    pub folder: String,
    /// The sender's address, lower case.
    pub from: String,
    /// The time it is listed at here (Unix seconds): its Date header, or the
    /// arrival time when the Date lies more than a day after that
    /// (`crate::db::messages::effective_date_epoch`).
    pub date_epoch: i64,
    pub size: u32,
    /// In the Sent folder.
    pub sent: bool,
}

/// Whether a folder is the Sent folder (`\Sent`, else named Sent).
pub fn is_sent_folder(name: &str, flags: &str) -> bool {
    flags.split(',').any(|f| f.trim().eq_ignore_ascii_case("\\Sent"))
        || ["sent", "sent items", "sent messages", "skickat"].contains(&name.to_lowercase().as_str())
}

/// The copies Rave's cache has of these Message-IDs (any folder).
pub fn local_copies(conn: &Connection, message_ids: &[String]) -> Result<HashMap<String, Vec<LocalCopy>>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT m.folder, m.from_address, m.date_epoch, m.size, COALESCE(f.flags, '')
             FROM messages m LEFT JOIN folders f ON f.name = m.folder
             WHERE m.message_id = ?1",
        )
        .map_err(err("message-id lookup"))?;
    let mut out: HashMap<String, Vec<LocalCopy>> = HashMap::new();
    for id in message_ids {
        let rows = stmt
            .query_map([id], |r| {
                let folder: String = r.get(0)?;
                let flags: String = r.get(4)?;
                Ok(LocalCopy {
                    sent: is_sent_folder(&folder, &flags),
                    folder,
                    from: r.get::<_, String>(1)?.to_lowercase(),
                    date_epoch: r.get(2)?,
                    size: r.get(3)?,
                })
            })
            .map_err(err("message-id lookup"))?;
        for row in rows {
            out.entry(id.clone()).or_default().push(row.map_err(err("message-id lookup"))?);
        }
    }
    Ok(out)
}

/// Cached folders whose cache does not hold every message the server has
/// (still loading, or never opened): Message-IDs not found in the cache are
/// looked up on the server in these.
pub fn incompletely_cached_folders(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT f.name FROM folders f
             WHERE f.total_count > (SELECT COUNT(*) FROM messages m WHERE m.folder = f.name)
             ORDER BY f.name",
        )
        .map_err(err("cache coverage"))?;
    let rows = stmt.query_map([], |r| r.get(0)).map_err(err("cache coverage"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(err("cache coverage"))
}

// ---------------------------------------------------------------------------
// Deletion records (tombstones, V071)
// ---------------------------------------------------------------------------

/// Who deleted a fetched message here (see V071).
pub mod origin {
    /// Deleted for good in Rave: deliberate.
    pub const USER: &str = "user";
    /// Vanished from the Trash folder here: deliberate.
    pub const TRASH: &str = "trash";
    /// Vanished from another folder (another mail program): not deliberate
    /// as far as cleanup knows.
    pub const SERVER: &str = "server";

    pub fn deliberate(origin: &str) -> bool {
        origin == USER || origin == TRASH
    }
}

/// Record the deletion of these cached messages of `folder` (`None`: all of
/// the folder's), for the ones the fetch ledger has (fetched, or imported).
/// Call before the rows go.
pub fn record_deleted(conn: &Connection, folder: &str, uids: Option<&[u32]>, origin: &str, now: i64) -> Result<usize, String> {
    let insert = "INSERT INTO fetch_tombstones (message_key, folder, from_address, date_epoch, size, origin, deleted_at)
         SELECT m.message_id, m.folder, lower(m.from_address), m.date_epoch, m.size, ?2, ?3 FROM messages m
         WHERE m.folder = ?1 AND m.message_id IS NOT NULL
           AND EXISTS (SELECT 1 FROM fetch_ledger l WHERE l.message_key = m.message_id OR l.message_id = m.message_id)";
    match uids {
        None => conn.execute(insert, params![folder, origin, now]).map_err(err("record deletions")),
        Some(uids) => {
            let mut stmt = conn.prepare_cached(&format!("{insert} AND m.uid = ?4")).map_err(err("record deletions"))?;
            let mut n = 0;
            for uid in uids {
                n += stmt.execute(params![folder, origin, now, uid]).map_err(err("record deletions"))?;
            }
            Ok(n)
        }
    }
}

/// Messages that vanished from `folder` on the server (seen by the sync):
/// deliberate when the folder is the Trash, not otherwise.
pub fn record_vanished(conn: &Connection, folder: &str, uids: &[u32], now: i64) -> Result<usize, String> {
    let flags: String = conn
        .query_row("SELECT flags FROM folders WHERE name = ?1", [folder], |r| r.get(0))
        .optional()
        .map_err(err("folder flags"))?
        .unwrap_or_default();
    let origin = if crate::folder_kind::is_trash(folder, &flags) { origin::TRASH } else { origin::SERVER };
    record_deleted(conn, folder, Some(uids), origin, now)
}

/// The deletion records of these Message-IDs (as [`LocalCopy`], with `folder`
/// where it was), and whether each was deliberate.
pub fn tombstones(conn: &Connection, message_ids: &[String]) -> Result<HashMap<String, Vec<(LocalCopy, bool)>>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT folder, from_address, date_epoch, size, origin FROM fetch_tombstones WHERE message_key = ?1")
        .map_err(err("deletion records"))?;
    let mut out: HashMap<String, Vec<(LocalCopy, bool)>> = HashMap::new();
    for id in message_ids {
        let rows = stmt
            .query_map([id], |r| {
                let origin: String = r.get(4)?;
                Ok((
                    LocalCopy { folder: r.get(0)?, from: r.get(1)?, date_epoch: r.get(2)?, size: r.get(3)?, sent: false },
                    origin::deliberate(&origin),
                ))
            })
            .map_err(err("deletion records"))?;
        for row in rows {
            out.entry(id.clone()).or_default().push(row.map_err(err("deletion records"))?);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Mirrored deletions (V119, see `crate::fetch::mirror`)
// ---------------------------------------------------------------------------

/// Why a fetched message is to go at the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorReason {
    /// Deleted for good here (a deliberate deletion record since `mirror_since`).
    Deleted,
    /// In the Trash here, and nowhere else.
    Trash,
}

/// A fetched message whose deletion here is to be mirrored.
#[derive(Debug, Clone)]
pub struct MirrorCandidate {
    pub ledger_id: i64,
    /// Its Message-ID (rows without one are never candidates).
    pub message_key: String,
    /// Where it was fetched from (or last moved to by a spam report).
    pub remote_folder: String,
    /// Its UID there when fetched, and that folder's UIDVALIDITY then: when
    /// the folder still has them, that very message is the one to move.
    pub remote_uid: u32,
    pub uid_validity: u32,
    /// RFC822.SIZE when fetched (0: unknown).
    pub size: u32,
    pub reason: MirrorReason,
    /// What the message here was: the deletion records, or the copies in the
    /// Trash. The message at the source must be the same (sender, Date, size).
    pub proof: Vec<LocalCopy>,
}

/// Ledger rows of mail the ongoing fetch delivered here: not `pending`, not
/// refused, never an import's row (`gm_msgid` / `gmuid:` / `imp:` keys), and with a
/// Message-ID to look the message up by at the source.
const MIRRORABLE: &str = "l.account_id = ?1 AND l.mirrored_at IS NULL AND l.result IN ('lmtp', 'append', 'local')
     AND l.gm_msgid IS NULL AND l.message_key NOT LIKE 'gmuid:%' AND l.message_key NOT LIKE 'imp:%' AND l.message_key NOT LIKE 'hash:%'";

/// (ledger id, message key, remote folder, size, remote UID, UIDVALIDITY).
type CandidateRow = (i64, String, String, u32, u32, u32);

fn candidate_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CandidateRow> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
}

/// The account's fetched messages whose deletion here is still to be mirrored
/// (at most `limit`, oldest fetched first): deleted for good here since
/// `since` with no copy left in Rave's cache, and with `trash`, those whose
/// every copy here is in the Trash.
pub fn mirror_candidates(conn: &Connection, account_id: i64, since: i64, trash: bool, limit: usize) -> Result<Vec<MirrorCandidate>, String> {
    let mut out: Vec<MirrorCandidate> = Vec::new();
    let mut stmt = conn
        .prepare(&format!(
            "SELECT DISTINCT l.id, l.message_key, l.remote_folder, l.size, l.remote_uid, l.uid_validity FROM fetch_tombstones t
             JOIN fetch_ledger l ON l.message_key = t.message_key
             WHERE {MIRRORABLE} AND t.origin IN ('{}', '{}') AND t.deleted_at >= ?2
               AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.message_id = l.message_key)
             ORDER BY l.id LIMIT ?3",
            origin::USER,
            origin::TRASH
        ))
        .map_err(err("mirror candidates"))?;
    let rows: Vec<CandidateRow> = stmt
        .query_map(params![account_id, since, limit as i64], candidate_row)
        .map_err(err("mirror candidates"))?
        .collect::<Result<_, _>>()
        .map_err(err("mirror candidates"))?;
    let mut proof = conn
        .prepare_cached(
            "SELECT folder, from_address, date_epoch, size FROM fetch_tombstones
             WHERE message_key = ?1 AND origin IN ('user', 'trash') AND deleted_at >= ?2",
        )
        .map_err(err("mirror candidates"))?;
    for (ledger_id, message_key, remote_folder, size, remote_uid, uid_validity) in rows {
        let copies = proof
            .query_map(params![message_key, since], |r| {
                Ok(LocalCopy { folder: r.get(0)?, from: r.get(1)?, date_epoch: r.get(2)?, size: r.get(3)?, sent: false })
            })
            .map_err(err("mirror candidates"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(err("mirror candidates"))?;
        out.push(MirrorCandidate { ledger_id, message_key, remote_folder, remote_uid, uid_validity, size, reason: MirrorReason::Deleted, proof: copies });
    }
    if !trash || out.len() >= limit {
        return Ok(out);
    }
    let trash_folders: Vec<String> = crate::db::folders::get_all_folders(conn)?
        .into_iter()
        .filter(|f| crate::folder_kind::is_trash(&f.name, &f.flags))
        .map(|f| f.name)
        .collect();
    if trash_folders.is_empty() {
        return Ok(out);
    }
    let marks = vec!["?"; trash_folders.len()].join(", ");
    let mut stmt = conn
        .prepare(&format!(
            "SELECT DISTINCT l.id, l.message_key, l.remote_folder, l.size, l.remote_uid, l.uid_validity FROM messages t
             JOIN fetch_ledger l ON l.message_key = t.message_id
             WHERE {MIRRORABLE} AND t.folder IN ({marks})
               AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.message_id = l.message_key AND m.folder NOT IN ({marks}))
             ORDER BY l.id"
        ))
        .map_err(err("mirror candidates"))?;
    let mut args: Vec<&dyn rusqlite::ToSql> = vec![&account_id];
    args.extend(trash_folders.iter().map(|f| f as &dyn rusqlite::ToSql));
    args.extend(trash_folders.iter().map(|f| f as &dyn rusqlite::ToSql));
    let rows: Vec<CandidateRow> = stmt
        .query_map(args.as_slice(), candidate_row)
        .map_err(err("mirror candidates"))?
        .collect::<Result<_, _>>()
        .map_err(err("mirror candidates"))?;
    let keys: Vec<String> = rows.iter().map(|r| r.1.clone()).collect();
    let copies = local_copies(conn, &keys)?;
    for (ledger_id, message_key, remote_folder, size, remote_uid, uid_validity) in rows {
        if out.len() >= limit {
            break;
        }
        if out.iter().any(|c| c.ledger_id == ledger_id) {
            continue;
        }
        let proof = copies.get(&message_key).cloned().unwrap_or_default();
        out.push(MirrorCandidate { ledger_id, message_key, remote_folder, remote_uid, uid_validity, size, reason: MirrorReason::Trash, proof });
    }
    Ok(out)
}

/// Note how mirroring a deletion went ('moved', 'gone' or 'different'): the
/// row is not looked at again.
pub fn set_mirrored(conn: &Connection, ledger_id: i64, result: &str, at: i64) -> Result<(), String> {
    conn.execute("UPDATE fetch_ledger SET mirrored_at = ?2, mirror_result = ?3 WHERE id = ?1", params![ledger_id, at, result])
        .map(|_| ())
        .map_err(err("mirrored"))
}

/// The local folder that takes spam: the one marked `\Junk`, else a folder
/// named Junk or Spam, else "Junk".
pub fn local_junk_folder(conn: &Connection) -> String {
    let folders = crate::db::folders::get_all_folders(conn).unwrap_or_default();
    folders
        .iter()
        .find(|f| f.flags.split(',').any(|fl| fl.trim().eq_ignore_ascii_case("\\Junk")))
        .or_else(|| folders.iter().find(|f| f.name.eq_ignore_ascii_case("Junk")))
        .or_else(|| folders.iter().find(|f| f.name.eq_ignore_ascii_case("Spam")))
        .map(|f| f.name.clone())
        .unwrap_or_else(|| "Junk".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    fn fields() -> AccountFields {
        AccountFields {
            name: "Gmail".into(),
            host: "imap.gmail.com".into(),
            port: 993,
            security: "tls".into(),
            username: "me@gmail.com".into(),
            auth: "password".into(),
            fetch_spam: true,
            enabled: true,
            apply_filters: true,
            cleanup_days: Some(7),
            backfill_days: None,
            local_login: "me@example.com".into(),
            deliver_folder: None,
            mirror_deletes: None,
        }
    }

    #[test]
    fn an_account_changed_while_another_connection_writes() {
        // Read, then written (and its folder state reset) as one write that
        // waits for the other connection's.
        let p = crate::db::write_tx_tests::pair();
        let id = insert_account(&p.a, &fields(), b"sealed", 10).unwrap();
        set_folder_state(&p.a, id, "inbox", &FolderState { remote_name: "INBOX".into(), uid_validity: 1, last_uid: 9 }).unwrap();
        let mut f = fields();
        f.username = "other@gmail.com".into();
        let (r, b) = crate::db::write_tx_tests::while_writing(&p.a, p.b, move |b| update_account(b, id, &f, None, 20));
        assert!(r.unwrap());
        assert_eq!(get_account(&b, id).unwrap().unwrap().username, "other@gmail.com");
        assert!(get_folder_state(&b, id, "inbox").unwrap().is_none());
    }

    #[test]
    fn an_account_colour_is_automatic_until_one_is_picked() {
        let conn = open_test_db();
        let id = insert_account(&conn, &fields(), b"sealed", 10).unwrap();
        assert_eq!(get_account(&conn, id).unwrap().unwrap().colour, None, "automatic");
        assert!(set_colour(&conn, id, "teal").unwrap());
        assert_eq!(get_account(&conn, id).unwrap().unwrap().colour.as_deref(), Some("teal"));
        // Saving the other settings leaves the colour alone.
        update_account(&conn, id, &AccountFields { name: "Work".into(), ..fields() }, None, 20).unwrap();
        assert_eq!(get_account(&conn, id).unwrap().unwrap().colour.as_deref(), Some("teal"));
        assert!(set_colour(&conn, id, "none").unwrap());
        assert_eq!(get_account(&conn, id).unwrap().unwrap().colour.as_deref(), Some("none"), "no dot");
        assert!(set_colour(&conn, id, "auto").unwrap());
        assert_eq!(get_account(&conn, id).unwrap().unwrap().colour, None);
        assert!(!set_colour(&conn, id + 100, "red").unwrap(), "no such account");
        assert!(!colour::all(&conn).unwrap().contains_key(&(id + 100)));
        // A value this version does not know, or a broken map, reads as automatic.
        conn.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES ('display.account_colours', ?1)", [format!(r#"{{"{id}":"mauve"}}"#)]).unwrap();
        assert_eq!(get_account(&conn, id).unwrap().unwrap().colour, None);
        conn.execute("UPDATE user_meta SET value = 'not json' WHERE key = 'display.account_colours'", []).unwrap();
        assert_eq!(list_accounts(&conn).unwrap()[0].colour, None);
        // Removing the account forgets its colour; one that gets its id later starts automatic.
        let other = insert_account(&conn, &AccountFields { username: "two@example.com".into(), ..fields() }, b"s", 10).unwrap();
        assert!(set_colour(&conn, id, "green").unwrap() && set_colour(&conn, other, "pink").unwrap());
        assert!(delete_account(&conn, id).unwrap());
        assert_eq!(colour::all(&conn).unwrap(), std::collections::HashMap::from([(other, "pink".to_string())]));
        assert_eq!(list_accounts(&conn).unwrap()[0].colour.as_deref(), Some("pink"));
        assert!(colour::valid("orange") && colour::valid("auto") && colour::valid("none"));
        assert!(!colour::valid("") && !colour::valid("#ff0000") && !colour::valid("Blue"));
    }

    fn entry(account_id: i64, key: &str) -> LedgerEntry {
        LedgerEntry {
            account_id,
            remote_folder: "INBOX".into(),
            remote_uid: 5,
            uid_validity: 1,
            message_key: key.into(),
            size: 100,
            fetched_at: 1000,
            result: "append".into(),
        }
    }

    #[test]
    fn removing_an_account_keeps_or_removes_its_identity_and_unlinks_the_calendar() {
        let conn = open_test_db();
        let id = insert_account(&conn, &fields(), b"sealed", 10).unwrap();
        let other = insert_account(&conn, &AccountFields { username: "two@example.com".into(), ..fields() }, b"s", 10).unwrap();
        let own = crate::db::identities::ensure_account_identity(&conn, id, "me@gmail.com", "Me").unwrap();
        // An unlinked identity with the address is taken over, not doubled.
        let alias = crate::db::identities::create_identity(
            &conn,
            &crate::db::identities::CreateIdentity { display_name: String::new(), email: "two@example.com".into(), signature_html: String::new(), is_default: false },
        )
        .unwrap()
        .id;
        assert_eq!(crate::db::identities::ensure_account_identity(&conn, other, "TWO@example.com", "").unwrap(), alias);
        assert_eq!(crate::db::identities::account_identity_routes(&conn, id).unwrap().iter().map(|r| r.0).collect::<Vec<_>>(), vec![own]);
        conn.execute(
            "INSERT INTO identity_smtp (identity_id, mode, account_id, host, port, security, updated_at) VALUES (?1, 'account', ?2, 'smtp.gmail.com', 465, 'tls', 0)",
            params![own, id],
        )
        .unwrap();
        conn.execute("INSERT INTO google_accounts (email, refresh_token_enc) VALUES ('me@gmail.com', x'00')", []).unwrap();
        link_calendars(&conn).unwrap();
        let linked: Option<i64> = conn.query_row("SELECT fetch_account_id FROM google_accounts", [], |r| r.get(0)).unwrap();
        assert_eq!(linked, Some(id));
        // Mail already fetched stays here.
        conn.execute(
            "INSERT INTO messages (folder, uid, subject, from_address, from_name, to_addresses, date, flags, size, has_attachments, snippet, message_id)
             VALUES ('INBOX', 1, 'Fetched', 'x@y', '', '[]', '', '', 1, 0, '', '<m@x>')",
            [],
        )
        .ok();
        let before: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();

        assert!(delete_account_with(&conn, id, IdentityChoice::Keep).unwrap());
        let (account, smtp): (Option<i64>, i64) = conn
            .query_row(
                "SELECT account_id, (SELECT COUNT(*) FROM identity_smtp WHERE identity_id = ?1) FROM identities WHERE id = ?1",
                [own],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((account, smtp), (None, 0), "kept as a mailbox address, back on the default server");
        let linked: Option<i64> = conn.query_row("SELECT fetch_account_id FROM google_accounts", [], |r| r.get(0)).unwrap();
        assert_eq!(linked, None, "the calendar stays on its own");

        assert!(delete_account_with(&conn, other, IdentityChoice::Delete).unwrap());
        assert!(crate::db::identities::get_identity(&conn, alias).unwrap().is_none());
        assert!(crate::db::identities::get_identity(&conn, own).unwrap().is_some());
        let after: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(before, after);
        assert!(!delete_account_with(&conn, other, IdentityChoice::Keep).unwrap());
    }

    #[test]
    fn account_crud_and_cascade() {
        let conn = open_test_db();
        assert!(!has_enabled(&conn));
        let id = insert_account(&conn, &fields(), b"sealed", 10).unwrap();
        assert!(has_enabled(&conn));
        let a = get_account(&conn, id).unwrap().unwrap();
        assert_eq!((a.name.as_str(), a.port, a.cleanup_days, a.password_enc.as_slice()), ("Gmail", 993, Some(7), &b"sealed"[..]));

        set_folder_state(&conn, id, "inbox", &FolderState { remote_name: "INBOX".into(), uid_validity: 1, last_uid: 9 }).unwrap();
        // Saving without a new password keeps the old one; same server keeps the folder state.
        let mut f = fields();
        f.name = "Private".into();
        assert!(update_account(&conn, id, &f, None, 20).unwrap());
        let a = get_account(&conn, id).unwrap().unwrap();
        assert_eq!((a.name.as_str(), a.password_enc.as_slice()), ("Private", &b"sealed"[..]));
        assert!(get_folder_state(&conn, id, "inbox").unwrap().is_some());
        // Another login starts over.
        f.username = "other@gmail.com".into();
        update_account(&conn, id, &f, Some(b"new"), 30).unwrap();
        assert!(get_folder_state(&conn, id, "inbox").unwrap().is_none());
        assert_eq!(get_account(&conn, id).unwrap().unwrap().password_enc, b"new");

        assert!(ledger_insert(&conn, &entry(id, "<a@x>")).unwrap());
        assert!(delete_account(&conn, id).unwrap());
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM fetch_ledger", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert!(!update_account(&conn, id, &f, None, 40).unwrap());
    }

    /// Delete at the source too: off unless asked for, kept when a save does
    /// not say, and its start noted when turned on (kept between levels).
    #[test]
    fn mirroring_deletions_is_off_by_default_and_notes_when_it_was_turned_on() {
        let conn = open_test_db();
        let id = insert_account(&conn, &fields(), b"sealed", 10).unwrap();
        let a = get_account(&conn, id).unwrap().unwrap();
        assert_eq!((a.mirror_deletes.as_str(), a.mirror_since), (mirror::OFF, None));
        let level = |l: Option<&str>| AccountFields { mirror_deletes: l.map(str::to_string), ..fields() };
        update_account(&conn, id, &level(Some(mirror::DELETED)), None, 20).unwrap();
        let a = get_account(&conn, id).unwrap().unwrap();
        assert_eq!((a.mirror_deletes.as_str(), a.mirror_since), (mirror::DELETED, Some(20)));
        // A save from an older client (no level) keeps it; another level keeps the start.
        update_account(&conn, id, &level(None), None, 30).unwrap();
        update_account(&conn, id, &level(Some(mirror::TRASH)), None, 40).unwrap();
        let a = get_account(&conn, id).unwrap().unwrap();
        assert_eq!((a.mirror_deletes.as_str(), a.mirror_since), (mirror::TRASH, Some(20)));
        update_account(&conn, id, &level(Some(mirror::OFF)), None, 50).unwrap();
        update_account(&conn, id, &level(Some(mirror::DELETED)), None, 60).unwrap();
        assert_eq!(get_account(&conn, id).unwrap().unwrap().mirror_since, Some(60), "off and on again starts over");
        let other = insert_account(&conn, &level(Some(mirror::DELETED)), b"sealed", 70).unwrap();
        assert_eq!(get_account(&conn, other).unwrap().unwrap().mirror_since, Some(70));
    }

    /// A rotated secret replaces only the one it was renewed from.
    #[test]
    fn secrets_are_replaced_compare_and_set() {
        let conn = open_test_db();
        let id = insert_account(&conn, &fields(), b"one", 1).unwrap();
        assert!(replace_secret(&conn, id, b"one", b"two").unwrap());
        assert!(!replace_secret(&conn, id, b"one", b"three").unwrap(), "changed meanwhile");
        assert_eq!(get_account(&conn, id).unwrap().unwrap().password_enc, b"two");
    }

    #[test]
    fn unsafe_message_ids_are_not_recorded() {
        let conn = open_test_db();
        let a = insert_account(&conn, &fields(), b"x", 1).unwrap();
        assert!(ledger_insert(&conn, &entry(a, "<a@x>\r\nA1 DELETE INBOX")).is_err());
        assert!(ledger_insert(&conn, &entry(a, "<a b@x>")).is_err());
        assert!(ledger_insert(&conn, &entry(a, "hash:00ff")).unwrap());
    }

    #[test]
    fn ledger_dedups_per_account() {
        let conn = open_test_db();
        let a = insert_account(&conn, &fields(), b"x", 1).unwrap();
        let b = insert_account(&conn, &fields(), b"x", 1).unwrap();
        assert!(ledger_insert(&conn, &entry(a, "<m@x>")).unwrap());
        assert!(!ledger_insert(&conn, &entry(a, "<m@x>")).unwrap());
        // Another account may have fetched the same message.
        assert!(ledger_insert(&conn, &entry(b, "<m@x>")).unwrap());
        let known = ledger_known(&conn, a, &["<m@x>".into(), "<n@x>".into()]).unwrap();
        assert_eq!(known, HashSet::from(["<m@x>".to_string()]));
        assert_eq!(fetched_since(&conn, a, 0), 1);
        assert_eq!(fetched_since(&conn, a, 2000), 0);
        let mut local = entry(a, "<l@x>");
        local.result = "local".into();
        ledger_insert(&conn, &local).unwrap();
        assert_eq!(fetched_since(&conn, a, 0), 1, "mail that was already here is not counted");
    }
}
