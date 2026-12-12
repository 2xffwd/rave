//! `rav-email-server user-reset-mail <login>`: forget Rave's copy of a login's
//! mail and its search index when the mailbox behind the same login changed
//! (a Dovecot that now hands the login on to another server, `MAIL_PROXY_*`).
//! Everything else stays: settings, contacts, calendars, accounts, two-step
//! verification, sessions. The mailbox is read again at the next sign-in.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

/// The copy of the mail server's mail (and what is keyed by its UIDs). Not
/// drafts and the outbox (`draft_staging`, `draft_attachments`, `outbox`:
/// queued mail keeps its attachments; only the drafts' UIDs are forgotten), and
/// not an import from another account (`import_jobs`, `import_folders` go with
/// its ledger, `import_bytes` is that account's daily download budget).
const MAIL_CACHE: &[&str] = &[
    "messages",
    "folders",
    "inline_parts",
    "message_tags",
    "attachment_recheck",
    "search_rebuild",
    "snoozed_messages",
    "invite_messages",
    "invite_answers",
    "tag_jobs",
    "import_quiet",
];

fn empty_tables<'a>(c: &Connection, tables: impl IntoIterator<Item = &'a &'a str>) -> Result<(), String> {
    for table in tables {
        if has_table(c, table)? {
            c.execute(&format!("DELETE FROM {table}"), []).map_err(|e| format!("{table}: {e}"))?;
        }
    }
    Ok(())
}

/// `user-reset-mail`: forget the copy of the mail server's mail in
/// `data_dir/<user_hash>` and its search index, keeping everything else
/// (settings, contacts, calendars, accounts, two-step verification,
/// sessions). For a login whose mailbox behind the same server changed
/// (a Dovecot that now proxies the login to another server): the cache's UIDs would
/// otherwise be taken for the new mailbox's (tags and snoozes on the wrong
/// messages, old mail in search results). Read again at the next sign-in.
/// Returns how many cached messages were dropped.
pub fn reset_mail(data_dir: &str, user_hash: &str) -> Result<i64, String> {
    if !crate::db::pool::valid_user_hash(user_hash) {
        return Err("Not a user".into());
    }
    let dir = Path::new(data_dir).join(user_hash);
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err(format!("{} is not a plain directory", dir.display())),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    }
    crate::auth::user_data::provision_user_data(data_dir, user_hash)?;
    let mut conn = Connection::open(dir.join("db.sqlite")).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(|e| e.to_string())?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| format!("The database is in use (is Rave stopped?): {e}"))?;
    let dropped: i64 = tx.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    empty_tables(&tx, MAIL_CACHE)?;
    // A draft's UID was the old mailbox's: saving it again, or sending it from
    // the outbox, would replace or delete another message by that UID.
    if has_table(&tx, "draft_staging")? {
        tx.execute("UPDATE draft_staging SET imap_uid = NULL", []).map_err(|e| format!("draft_staging: {e}"))?;
    }
    tx.commit().map_err(|e| format!("The database is in use (is Rave stopped?): {e}"))?;
    drop(conn);
    // The search index: an empty one, filled as the new mailbox is read.
    let index = dir.join("tantivy");
    if std::fs::symlink_metadata(&index).is_ok_and(|m| m.file_type().is_dir()) {
        std::fs::remove_dir_all(&index).map_err(|e| format!("Cannot remove the search index: {e}"))?;
    }
    std::fs::create_dir(&index).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir.join("search-rebuild-pending"));
    Ok(dropped)
}

/// `rav-email-server user-reset-mail <login>`.
pub async fn reset_mail_cli(config: &crate::config::AppConfig, args: &[String]) -> i32 {
    let Some(login) = args.first().map(|s| s.trim()).filter(|l| !l.is_empty() && args.len() == 1) else {
        eprintln!("usage: rav-email-server user-reset-mail <login>   (with Rave stopped)");
        return 2;
    };
    let server_db = match crate::db::server::ServerDb::open(&config.data_dir) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("user-reset-mail: {e}");
            return 1;
        }
    };
    let dir = match crate::users::login_case::user_dir(config, &server_db, login).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("user-reset-mail: {login}: {e:?}");
            return 1;
        }
    };
    let hash = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let data_dir = config.data_dir.clone();
    match tokio::task::spawn_blocking(move || reset_mail(&data_dir, &hash)).await.unwrap_or_else(|e| Err(e.to_string())) {
        Ok(n) => {
            println!("Forgot {n} cached message(s) and the search index of {}", dir.display());
            println!("Settings, contacts, calendars, accounts and two-step verification are kept; the mailbox is read again at the next sign-in.");
            0
        }
        Err(e) => {
            eprintln!("user-reset-mail: {e}");
            1
        }
    }
}

fn has_table(c: &Connection, table: &str) -> Result<bool, String> {
    c.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1", [table], |_| Ok(()))
        .optional()
        .map(|r| r.is_some())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "mail_reset_tests.rs"]
mod tests;
