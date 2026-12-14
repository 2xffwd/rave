//! One fetch of a remote folder: find what is new, skip what the ledger
//! already has, deliver the rest and remember where we got to.
//!
//! - The first time a folder is seen only its UIDNEXT is noted: mail that is
//!   already there is not fetched (unless the user asked for the last N days,
//!   see below), only what arrives from then on.
//! - Normally the new mail is everything above the last UID fetched.
//! - When UIDVALIDITY changed (the server renumbered the folder) the UIDs mean
//!   nothing any more: every message since the account was added (and at
//!   most two days before the last good fetch) is looked at again, and the
//!   ledger of Message-IDs keeps what was fetched before from coming twice.
//! - "Also fetch existing mail from the last N days" looks at those days
//!   once; messages the mailbox here already has (by Message-ID, in Rave's
//!   cache or else on the server) are recorded as `local` and not delivered.
//!   Mail from the user's own address is only recorded so when its copy here
//!   is in Sent; with a copy in another folder it is skipped unrecorded.
//! - A failed delivery stops the run where it is, so the next run retries
//!   from that message (also a full mailbox, and a recipient the LMTP server
//!   refuses: a setup error). A message the server here refuses for good
//!   (5xx after DATA) is recorded as rejected, and one over
//!   FETCH_MAX_MESSAGE_MB as too large: both stay at the source, are not
//!   tried again and are never cleaned up there.
//! - The ledger row is written as `pending` before a message is delivered
//!   and gets its result after. A crash (or a lost connection) in between
//!   leaves `pending`: the next run first looks for the message here (Rave's
//!   cache, then the server here) and records it as `local` when it arrived,
//!   delivering it again only when it did not. Cleanup at the source never
//!   counts a `pending` row as delivered.

use std::collections::{HashMap, HashSet};

use chrono::{Duration as ChronoDuration, NaiveDate, TimeZone, Utc};

use super::deliver::{Delivered, Role, Target};
use super::matching::{local_copies, own_addresses, same_message};
use super::remote::{message_key, RemoteFolder, RemoteMeta, RemoteSession};
use super::{codes, now, FetchError, FetchService};
use crate::db;
use crate::db::fetch_accounts::{FetchAccount, FolderState, LedgerEntry};

/// Messages handled per run and folder; the rest come in the next run.
pub const MAX_PER_RUN: usize = 500;
const META_CHUNK: usize = 50;

/// What a fetch did.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct Report {
    /// Delivered here.
    pub fetched: u32,
    /// Already fetched before (ledger) or already here.
    pub skipped: u32,
    /// Refused for good by the server here.
    pub rejected: u32,
    /// Over FETCH_MAX_MESSAGE_MB: left at the source.
    pub too_large: u32,
}

impl Report {
    fn add(&mut self, o: &Report) {
        self.fetched += o.fetched;
        self.skipped += o.skipped;
        self.rejected += o.rejected;
        self.too_large += o.too_large;
    }
}

/// The remote folder to fetch for a role: INBOX, or the spam folder
/// (`\Junk`, else one named Spam / Junk / Junk E-mail / Bulk Mail).
pub fn folder_for(folders: &[RemoteFolder], role: Role) -> Option<String> {
    match role {
        Role::Inbox => Some(
            folders
                .iter()
                .find(|f| f.name.eq_ignore_ascii_case("INBOX"))
                .map(|f| f.name.clone())
                .unwrap_or_else(|| "INBOX".into()),
        ),
        Role::Spam => folders
            .iter()
            .filter(|f| !f.has("\\Noselect"))
            .find(|f| f.has("\\Junk"))
            .or_else(|| {
                folders.iter().filter(|f| !f.has("\\Noselect")).find(|f| {
                    let leaf = f.name.rsplit(['/', '.']).next().unwrap_or(&f.name);
                    ["spam", "junk", "junk e-mail", "junk email", "bulk mail", "skräppost"]
                        .contains(&leaf.to_lowercase().as_str())
                })
            })
            .map(|f| f.name.clone()),
    }
}

fn day_of(ts: i64) -> NaiveDate {
    Utc.timestamp_opt(ts, 0).single().unwrap_or_else(Utc::now).date_naive()
}

/// Fetch every folder of an account over one connection.
pub async fn run_account(svc: &FetchService, user_hash: &str, account: &FetchAccount) -> Result<Report, FetchError> {
    let login = svc.login_for(user_hash, account).await?;
    let mut session = svc.connector.connect(&login).await?;
    let result = run_on_session(svc, user_hash, account, session.as_mut()).await;
    session.logout().await;
    result
}

pub async fn run_on_session(
    svc: &FetchService,
    user_hash: &str,
    account: &FetchAccount,
    session: &mut dyn RemoteSession,
) -> Result<Report, FetchError> {
    let folders = session.list_folders().await?;
    let mut report = Report::default();
    let mut roles = vec![Role::Inbox];
    if account.fetch_spam {
        roles.push(Role::Spam);
    }
    for role in roles {
        let Some(name) = folder_for(&folders, role) else {
            tracing::debug!(account = account.id, "Other accounts: no spam folder at the source");
            continue;
        };
        report.add(&fetch_folder(svc, user_hash, account, session, role, &name).await?);
    }
    svc.mirror_after_fetch(user_hash, account, session).await;
    if account.backfill_days.is_some() {
        let id = account.id;
        db::pool::with_user_db(&svc.db, user_hash, move |c| db::fetch_accounts::clear_backfill(c, id))
            .await
            .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
    }
    Ok(report)
}

/// Fetch one remote folder (`session` may have another selected).
pub async fn fetch_folder(
    svc: &FetchService,
    user_hash: &str,
    account: &FetchAccount,
    session: &mut dyn RemoteSession,
    role: Role,
    remote_name: &str,
) -> Result<Report, FetchError> {
    let dbm = &svc.db;
    let id = account.id;
    let selected = session
        .select(remote_name)
        .await
        .map_err(|e| if e.code == codes::PROTOCOL { FetchError::new(codes::FOLDER_MISSING, "A folder is missing at the source").with_detail(remote_name) } else { e })?;
    let state = {
        let role = role.as_str();
        db::pool::with_user_db(dbm, user_hash, move |c| db::fetch_accounts::get_folder_state(c, id, role))
            .await
            .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?
    };

    let backfill: Vec<u32> = match account.backfill_days {
        Some(days) if days > 0 => session.uids_since(day_of(now()) - ChronoDuration::days(days as i64)).await?,
        _ => Vec::new(),
    };
    let backfill_set: HashSet<u32> = backfill.iter().copied().collect();

    let (mut last_uid, mut candidates) = match &state {
        // First time: only what comes from now on.
        None => {
            let last = if selected.uid_next > 0 {
                selected.uid_next - 1
            } else {
                session.uids_after(0).await?.last().copied().unwrap_or(0)
            };
            (last, Vec::new())
        }
        Some(s) if s.uid_validity != selected.uid_validity => {
            tracing::info!(account = id, folder = remote_name, "Other accounts: UIDVALIDITY changed, matching by Message-ID");
            let from = account.created_at.max(account.last_ok_at.unwrap_or(0) - 2 * 86400);
            let uids = session.uids_since(day_of(from)).await?;
            // Saved before anything is delivered: never below these, so an
            // interrupted run does not start over from the folder's first message.
            let start = uids.first().map(|u| u - 1).unwrap_or(selected.uid_next.saturating_sub(1));
            (start, uids)
        }
        Some(s) => (s.last_uid, session.uids_after(s.last_uid).await?),
    };
    // Mail from before the account was added only comes with backfill.
    let not_before = if state.as_ref().is_some_and(|s| s.uid_validity != selected.uid_validity) { account.created_at } else { 0 };
    candidates.extend(backfill.iter().copied());
    candidates.sort_unstable();
    candidates.dedup();
    let capped = candidates.len() > MAX_PER_RUN;
    candidates.truncate(MAX_PER_RUN);

    let save_state = |last: u32| {
        let st = FolderState { remote_name: remote_name.to_string(), uid_validity: selected.uid_validity, last_uid: last };
        let role = role.as_str();
        async move {
            db::pool::with_user_db(dbm, user_hash, move |c| db::fetch_accounts::set_folder_state(c, id, role, &st))
                .await
                .map_err(|e| FetchError::new(codes::PROTOCOL, &e))
        }
    };
    save_state(last_uid).await?;

    let local_creds = svc.local_login(user_hash);
    let target = Target {
        user_hash,
        account_name: &account.name,
        apply_filters: account.apply_filters,
        local_login: &account.local_login,
        local_creds: local_creds.as_ref(),
        deliver_folder: account.deliver_folder.as_deref().filter(|f| !f.is_empty()),
    };
    let mut report = Report::default();
    let mut local_searches = 0usize;
    let mut own: Option<HashSet<String>> = None;
    for chunk in candidates.chunks(META_CHUNK) {
        let metas = session.fetch_meta(chunk).await?;
        let keys: Vec<String> = metas.iter().map(message_key).collect();
        let (known, pending) = {
            let keys = keys.clone();
            db::pool::with_user_db(dbm, user_hash, move |c| {
                Ok((db::fetch_accounts::ledger_known(c, id, &keys)?, db::fetch_accounts::ledger_pending(c, id, &keys)?))
            })
            .await
            .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?
        };
        // Delivery begun but not confirmed (a crash in between): did it arrive?
        let unconfirmed: Vec<String> = metas
            .iter()
            .zip(&keys)
            .filter(|(m, k)| pending.contains(*k) && m.message_id.is_some())
            .map(|(_, k)| k.clone())
            .collect();
        let arrived = arrived_here(svc, user_hash, local_creds.as_ref(), &target, role, &unconfirmed, &mut local_searches).await?;
        // Backfilled mail the mailbox here already has is not delivered again
        // (the same Message-ID, sender, date and size; see `matching`).
        let backfill_ids: Vec<String> = metas
            .iter()
            .zip(&keys)
            .filter(|(m, k)| backfill_set.contains(&m.uid) && !known.contains(*k) && m.message_id.is_some())
            .map(|(_, k)| k.clone())
            .collect();
        let copies = local_copies(svc, user_hash, local_creds.as_ref(), &backfill_ids, &mut local_searches).await?;
        if own.is_none() && !copies.is_empty() {
            own = Some(own_addresses(svc, user_hash, account).await);
        }
        let here = |meta: &RemoteMeta, key: &String| {
            copies.get(key).is_some_and(|c| same_message(meta, c, own.as_ref().unwrap_or(&HashSet::new()), false))
        };
        // Mail from the user's own address with its copy here outside Sent
        // (notices a system sends as the user, filed by a rule): the same
        // message, so not delivered twice, but not recorded as delivered
        // either, since cleanup at the source trusts the ledger and such a
        // copy could be forged. Cleanup checks it again itself (and keeps it).
        let here_unrecorded = |meta: &RemoteMeta, key: &String| {
            backfill_set.contains(&meta.uid) && copies.get(key).is_some_and(|c| same_message(meta, c, &HashSet::new(), false))
        };

        for (meta, key) in metas.iter().zip(&keys) {
            let mut permit: Option<tokio::sync::OwnedSemaphorePermit> = None;
            let too_old = not_before > 0 && meta.internal_date.is_some_and(|d| d.timestamp() < not_before) && !backfill_set.contains(&meta.uid);
            // Skipped without a ledger row: fetched before, too old, or (see
            // here_unrecorded) the user's own mail with its copy outside Sent.
            let result = if known.contains(key) || too_old || (!here(meta, key) && here_unrecorded(meta, key)) {
                report.skipped += 1;
                None
            } else if here(meta, key) || arrived.get(key).is_some_and(|c| same_message(meta, c, &HashSet::new(), false)) {
                report.skipped += 1;
                Some("local".to_string())
            } else if meta.size > svc.max_message_bytes {
                report.too_large += 1;
                Some(too_large(meta.size))
            } else if let Some(raw) = {
                // Held until the message is delivered (it is in memory until then).
                permit = Some(svc.downloads.clone().acquire_owned().await.map_err(|_| FetchError::new(codes::PROTOCOL, "shutting down"))?);
                session.fetch_raw(meta.uid, svc.max_message_bytes).await?
            } {
                // Counted against the account's daily download budget (`import`).
                let (n, at) = (raw.len() as u64, now());
                let _ = db::pool::with_user_db(dbm, user_hash, move |c| db::fetch_import::log_bytes(c, id, at, n)).await;
                // Durably noted before delivering (see the module docs).
                // With the delivery's trust token (see `deliver`).
                let entry = ledger_entry(id, remote_name, meta, selected.uid_validity, key, db::fetch_accounts::PENDING);
                let fresh = db::fetch_accounts::new_trust_token();
                let token = db::pool::with_user_db(dbm, user_hash, move |c| db::fetch_accounts::ledger_begin(c, &entry, &fresh))
                    .await
                    .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
                match svc.deliver(&target, role, meta, raw, Some(&token)).await {
                    Ok(d) => {
                        if matches!(d, Delivered::Rejected(_)) {
                            tracing::warn!(account = id, uid = meta.uid, result = %d.ledger_result(), "Other accounts: message refused here");
                            report.rejected += 1;
                        } else {
                            report.fetched += 1;
                            dbm.stats().messages(user_hash, crate::internal_stats::Key::MailFetched, crate::internal_stats::Key::MailFetchedBytes, 1, n);
                        }
                        Some(d.ledger_result())
                    }
                    Err(e) => {
                        // Certainly not delivered (refused before the message
                        // was sent): no trace. Otherwise it may have arrived;
                        // `pending` makes the next run look first.
                        if [codes::RECIPIENT_REFUSED, codes::NEEDS_LOGIN, crate::error::codes::QUOTA_EXCEEDED].contains(&e.code) {
                            let k = key.clone();
                            let _ = db::pool::with_user_db(dbm, user_hash, move |c| db::fetch_accounts::ledger_forget_pending(c, id, &k)).await;
                        }
                        // Retry from this message next time.
                        save_state(last_uid).await?;
                        return Err(e);
                    }
                }
            } else {
                // RFC822.SIZE understated the message.
                report.too_large += 1;
                Some(too_large(svc.max_message_bytes.saturating_add(1)))
            };
            drop(permit);
            if let Some(result) = result {
                record(svc, user_hash, ledger_entry(id, remote_name, meta, selected.uid_validity, key, &result)).await?;
            }
            last_uid = last_uid.max(meta.uid);
        }
        // UIDs that vanished in the meantime are passed too.
        if let Some(&max) = chunk.iter().max() {
            last_uid = last_uid.max(max);
        }
        save_state(last_uid).await?;
    }
    if capped {
        tracing::info!(account = id, folder = remote_name, "Other accounts: more to fetch, continuing next run");
    }
    Ok(report)
}

fn ledger_entry(account_id: i64, remote_folder: &str, meta: &RemoteMeta, uid_validity: u32, key: &str, result: &str) -> LedgerEntry {
    LedgerEntry {
        account_id,
        remote_folder: remote_folder.to_string(),
        remote_uid: meta.uid,
        uid_validity,
        message_key: key.to_string(),
        size: meta.size,
        fetched_at: now(),
        result: result.to_string(),
    }
}

/// Copies here of messages whose delivery was begun but not confirmed: from
/// Rave's cache and the folders it has not fully loaded (`local_copies`),
/// else searched for on the server in the folders delivery puts mail in.
async fn arrived_here(
    svc: &FetchService,
    user_hash: &str,
    creds: Option<&crate::imap::client::ImapCredentials>,
    target: &Target<'_>,
    role: Role,
    keys: &[String],
    searches: &mut usize,
) -> Result<HashMap<String, Vec<db::fetch_accounts::LocalCopy>>, FetchError> {
    let mut found = local_copies(svc, user_hash, creds, keys, searches).await?;
    let Some(creds) = creds else { return Ok(found) };
    let junk = db::pool::with_user_db(&svc.db, user_hash, |c| Ok(db::fetch_accounts::local_junk_folder(c))).await.unwrap_or_else(|_| "Junk".into());
    let folders: Vec<String> = match role {
        Role::Spam => vec![junk],
        Role::Inbox => ["INBOX".to_string()].into_iter().chain(target.deliver_folder.map(String::from)).chain([junk]).collect(),
    };
    let missing: Vec<&String> = keys.iter().filter(|k| !found.contains_key(*k)).collect();
    for key in missing {
        for folder in &folders {
            let uids = svc.local_imap.find_uids_by_message_id(creds, folder, key).await.unwrap_or_default();
            if uids.is_empty() {
                continue;
            }
            let headers = svc.local_imap.fetch_headers_basic(creds, folder, &super::remote::uid_set(&uids)).await.unwrap_or_default();
            let copies: Vec<_> = headers
                .into_iter()
                .filter(|h| h.message_id.as_deref() == Some(key.as_str()))
                .map(|h| db::fetch_accounts::LocalCopy {
                    folder: folder.clone(),
                    from: h.from.first().map(|a| a.address.to_lowercase()).unwrap_or_default(),
                    date_epoch: h.date_epoch,
                    size: h.size,
                    sent: false,
                })
                .collect();
            if !copies.is_empty() {
                found.insert(key.clone(), copies);
                break;
            }
        }
    }
    Ok(found)
}

async fn record(svc: &FetchService, user_hash: &str, entry: LedgerEntry) -> Result<(), FetchError> {
    db::pool::with_user_db(&svc.db, user_hash, move |c| db::fetch_accounts::ledger_record(c, &entry))
        .await
        .map(|_| ())
        .map_err(|e| FetchError::new(codes::PROTOCOL, &e))
}

/// The ledger result of a message over the size limit.
fn too_large(size: u32) -> String {
    format!("skipped: too large ({:.1} MB)", size as f64 / (1024.0 * 1024.0))
}
