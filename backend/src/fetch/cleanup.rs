//! Cleanup at the source: move mail older than N days to the other
//! account's trash, but only mail that is known to have reached this server.
//!
//! - Where: the account's "All Mail" when the server marks one with the
//!   `\All` special use (Gmail), else INBOX and the `\Sent` folder.
//! - What goes: a message older than N days whose copy here is accounted for:
//!   - the ledger says it was delivered here (the row of the same size) AND
//!     either the mailbox here still has it (same Message-ID, sender, Date,
//!     about the same size, in any folder: Rave delivered it itself), or the
//!     user deleted it here on purpose (a deletion record, V071: deleted for
//!     good in Rave, or gone from the Trash here); or
//!   - the ledger does not have it, but the mailbox here has a copy with the
//!     same Message-ID, sender, Date and about the same size (`matching`;
//!     mail the user sent must have its copy in Sent). A Message-ID alone is
//!     not enough: anyone can send a message with a copied one.
//!
//!   The ledger alone is not enough either: a copy that silently vanished
//!   here (a bug, a restored backup, a wiped cache) must not cost the one at
//!   the source.
//! - What stays: everything else, listed in the preview with the reason:
//!   "not on this server" (e.g. mail sent from the other account's web mail);
//!   "not delivered" (in the ledger, but refused here or too large, with the
//!   reason); "missing here" (delivered, but neither here any more nor
//!   deleted on purpose; also mail without a Message-ID, which cannot be
//!   looked up here); "deleted elsewhere" (delivered, then deleted outside the
//!   Trash by another mail program: Rave cannot tell that from a mistake);
//!   "imported" (mail "Import the whole account" looked at is never eligible:
//!   its ledger result `import` is not a delivered one, and the copy-here
//!   branch leaves its Message-IDs out; removing an imported archive at the
//!   source would be a separate, confirmed action).
//! - How: moved to the folder marked `\Trash`, else to the one the user
//!   picked as the trash (`trash_for`; UID MOVE, or COPY + UID EXPUNGE with
//!   UIDPLUS; see `RemoteSession::move_to`). Nothing at the source is ever
//!   expunged outright: an account without a trash folder (none marked, none
//!   picked, or the picked one gone), or a server with neither MOVE nor
//!   UIDPLUS, gets nothing cleaned up, and the preview says why (`blocked`). (Before, such an account had its old
//!   mail deleted and expunged; without UIDPLUS a plain EXPUNGE also removed
//!   any other message marked `\Deleted` in the folder.)
//! - At most `MAX_PER_RUN` messages per run; the rest go next time. A folder
//!   whose UIDVALIDITY changed between the plan and the move is left alone.
//!
//! Gmail: IMAP folders are labels. Deleting a message from INBOX (or any
//! label folder) with `\Deleted` + EXPUNGE only removes that label; the
//! message stays in "[Gmail]/All Mail". Moving it from All Mail to the
//! `\Trash` folder ("[Gmail]/Trash", localised as e.g. "[Gmail]/Papperskorgen")
//! removes every label, and Gmail deletes it for good after 30 days. All
//! Mail holds neither Spam nor Trash, so those are not touched; it does hold
//! sent mail, which is why INBOX + Sent are only used on other servers.

use chrono::Duration as ChronoDuration;
use serde::Serialize;

use super::matching::{local_copies, own_addresses, same_message};
use super::remote::{can_move, message_key, RemoteFolder, RemoteSession};
use super::{codes, now, FetchError, FetchService};
use crate::db;
use crate::db::fetch_accounts::FetchAccount;

/// The most messages moved in one run.
pub const MAX_PER_RUN: usize = 2000;
/// Kept messages listed in a preview.
const MAX_LISTED: usize = 50;
const META_CHUNK: usize = 200;

/// A kept message, as listed in the preview.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KeptMessage {
    pub folder: String,
    pub date: String,
    pub from: String,
    pub subject: String,
    /// Why it stays: "not_here", "not_delivered" (with `detail`), "different"
    /// (the ledger's message of that ID is another size), "missing_here"
    /// (delivered, but gone here without being deleted on purpose) or
    /// "deleted_elsewhere" (delivered, then deleted by another mail program)
    /// or "imported" (an import brought it or found it here: never cleaned up).
    pub reason: &'static str,
    pub detail: Option<String>,
}

/// What cleanup would do (or did).
#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct Plan {
    /// Where the messages go (the source's `\Trash` folder).
    pub trash: Option<String>,
    /// Why nothing goes: "no_trash" (no `\Trash` folder at the source and
    /// none picked), "trash_missing" (the picked one is gone) or "no_move"
    /// (neither MOVE nor UIDPLUS); nothing was looked at then.
    pub blocked: Option<&'static str>,
    /// The folders looked at.
    pub folders: Vec<String>,
    /// To move because Rave fetched them and they are still here.
    pub by_ledger: u32,
    /// To move because Rave fetched them and the user deleted them here.
    pub by_deleted: u32,
    /// To move because the mailbox here has them.
    pub by_local: u32,
    /// Older than N days but not known here: left alone.
    pub kept: u32,
    /// Of the kept: in the ledger but never delivered here (refused, too large).
    pub not_delivered: u32,
    /// Of the kept: delivered here, but gone without being deleted on purpose.
    pub missing_here: u32,
    /// Of the kept: brought by "Import the whole account" (never cleaned up).
    pub imported: u32,
    /// Some of the kept ones.
    pub kept_examples: Vec<KeptMessage>,
    /// More than `MAX_PER_RUN` would go; the rest are left for the next run.
    pub capped: bool,
    /// Moved (after a run).
    pub moved: u32,
    /// (folder, its UIDVALIDITY when planned, UIDs to move).
    #[serde(skip)]
    pub selected: Vec<(String, u32, Vec<u32>)>,
    /// Sizes of the messages to move, by (folder, UID).
    #[serde(skip)]
    pub sizes: std::collections::HashMap<(String, u32), u64>,
    /// Deletions here that go at the source on the next run (`mirror`), when
    /// the account has that on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mirror: Option<super::mirror::MirrorPlan>,
}

/// The folders cleanup looks at, and the trash: (sources, trash).
pub fn cleanup_folders(folders: &[RemoteFolder]) -> (Vec<String>, Option<String>) {
    let selectable = || folders.iter().filter(|f| !f.has("\\Noselect"));
    let trash = selectable().find(|f| f.has("\\Trash")).map(|f| f.name.clone());
    if let Some(all) = selectable().find(|f| f.has("\\All")) {
        return (vec![all.name.clone()], trash);
    }
    let mut sources = vec![
        selectable()
            .find(|f| f.name.eq_ignore_ascii_case("INBOX"))
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "INBOX".into()),
    ];
    if let Some(sent) = selectable().find(|f| f.has("\\Sent")) {
        sources.push(sent.name.clone());
    }
    (sources, trash)
}

/// Special uses a folder picked as the trash must not have: mail lives there.
const NOT_TRASH: &[&str] = &["\\Noselect", "\\NonExistent", "\\All", "\\Archive", "\\Drafts", "\\Flagged", "\\Junk", "\\Sent", "\\Important"];

/// Leaf names (lower case) trash folders go by on servers without
/// special-use, offered first when the user picks one.
const LIKELY_TRASH: &[&str] = &[
    "trash", "deleted", "deleted items", "deleted messages", "bin", "trash can", "recycle bin",
    // de, fr, es, it, nl, sv, fi, da/nb, pt
    "papierkorb", "gelöscht", "gelöschte elemente", "gelöschte objekte", "corbeille", "éléments supprimés",
    "papelera", "elementos eliminados", "cestino", "posta eliminata", "elementi eliminati", "prullenbak",
    "verwijderde items", "papperskorgen", "papperskorg", "borttaget", "borttagna objekt", "roskakori",
    "poistetut", "poistetut kohteet", "papirkurv", "slettet", "slettede elementer", "lixeira", "lixo",
    "itens excluídos", "itens eliminados",
];

/// The trash at the source: the folder it marks `\Trash`, else the one the
/// user picked (`picked`), when it is still listed and may be one. `Err`
/// says why there is none (`mirror::blocked`): "no_trash" (none marked,
/// none picked) or "trash_missing" (the picked one is gone).
pub fn trash_for(folders: &[RemoteFolder], picked: Option<&str>) -> Result<String, &'static str> {
    use db::fetch_accounts::mirror::blocked;
    if let (_, Some(marked)) = cleanup_folders(folders) {
        return Ok(marked);
    }
    let Some(picked) = picked else { return Err(blocked::NO_TRASH) };
    folders
        .iter()
        .find(|f| f.name == picked && may_be_trash(f))
        .map(|f| f.name.clone())
        .ok_or(blocked::TRASH_MISSING)
}

/// Whether a folder may be picked as the trash: selectable, not INBOX, not
/// a folder with another special use.
fn may_be_trash(f: &RemoteFolder) -> bool {
    !f.name.eq_ignore_ascii_case("INBOX") && !NOT_TRASH.iter().any(|a| f.has(a))
}

/// Whether a folder's name says it holds deleted mail (`LIKELY_TRASH`; the
/// leaf after `/` or `.`, in modified UTF-7 as listed, so decoded first).
fn likely_trash(name: &str) -> bool {
    let decoded = crate::imap_utf7::decode(name);
    let leaf = decoded.rsplit(['/', '.']).next().unwrap_or(&decoded).trim().to_lowercase();
    LIKELY_TRASH.contains(&leaf.as_str())
}

/// What Settings offers when the user picks the trash folder.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TrashChoices {
    /// The folder the server marks `\Trash`: it is used, nothing to pick.
    pub marked: Option<String>,
    /// The folder picked (`None`: none).
    pub picked: Option<String>,
    /// Whether the picked one is still at the source.
    pub picked_present: bool,
    /// The folders that may be picked (IMAP names), likely trash folders first.
    pub folders: Vec<TrashChoice>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TrashChoice {
    pub name: String,
    /// Its name says it holds deleted mail.
    pub likely: bool,
}

/// The folders that may be picked as the trash: likely ones first (each
/// group by name), INBOX and folders of another special use left out.
pub fn trash_choices(folders: &[RemoteFolder], picked: Option<&str>) -> TrashChoices {
    let (_, marked) = cleanup_folders(folders);
    let mut list: Vec<TrashChoice> =
        folders.iter().filter(|f| may_be_trash(f)).map(|f| TrashChoice { name: f.name.clone(), likely: likely_trash(&f.name) }).collect();
    list.sort_by(|a, b| b.likely.cmp(&a.likely).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    let picked_present = picked.is_some_and(|p| list.iter().any(|f| f.name == p));
    TrashChoices { marked, picked: picked.map(str::to_string), picked_present, folders: list }
}

/// Work out what cleanup would move. The folders end up unselected.
pub async fn plan(
    svc: &FetchService,
    user_hash: &str,
    account: &FetchAccount,
    days: u32,
    session: &mut dyn RemoteSession,
) -> Result<Plan, FetchError> {
    let folders = session.list_folders().await?;
    let (sources, _) = cleanup_folders(&folders);
    let trash = match trash_for(&folders, account.trash_folder.as_deref()) {
        Ok(t) => Some(t),
        Err(why) => return Ok(Plan { folders: sources, blocked: Some(why), ..Plan::default() }),
    };
    if !can_move(session).await? {
        return Ok(Plan { folders: sources, blocked: Some(db::fetch_accounts::mirror::blocked::NO_MOVE), ..Plan::default() });
    }
    let before = chrono::Utc::now().date_naive() - ChronoDuration::days(days as i64);
    let creds = svc.local_login(user_hash);
    let mut own = own_addresses(svc, user_hash, account).await;
    // All Mail (Gmail) mixes sent and received mail: the addresses the user
    // sends as at the source (aliases too) come from its Sent folder.
    if let Some(sent) = folders.iter().find(|f| f.has("\\Sent") && !f.has("\\Noselect"))
        && sources.iter().any(|s| folders.iter().any(|f| &f.name == s && f.has("\\All")))
    {
        own.extend(super::matching::sent_senders(session, &sent.name).await?);
    }
    let mut p = Plan { trash, folders: sources.clone(), ..Plan::default() };
    let mut searches = 0usize;
    let mut total = 0usize;
    'folders: for folder in &sources {
        if p.trash.as_deref() == Some(folder.as_str()) {
            continue;
        }
        let selected = session.select(folder).await?;
        // Mail in the source's Sent folder was sent: its copy here must be in Sent.
        let in_sent = folders.iter().any(|f| &f.name == folder && f.has("\\Sent"));
        let uids = session.uids_before(before).await?;
        let mut chosen = Vec::new();
        for chunk in uids.chunks(META_CHUNK) {
            let metas = session.fetch_meta(chunk).await?;
            let keys: Vec<String> = metas.iter().map(message_key).collect();
            let id = account.id;
            let ledger = {
                let keys = keys.clone();
                db::pool::with_user_db(&svc.db, user_hash, move |c| db::fetch_accounts::ledger_rows(c, id, &keys))
                    .await
                    .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?
            };
            // Delivered mail the user deleted here on purpose needs no look-up;
            // every other message with a Message-ID is looked for here.
            let delivered: Vec<String> = metas
                .iter()
                .zip(&keys)
                .filter(|(m, k)| m.message_id.is_some() && ledger.get(*k).is_some_and(|(r, _)| db::fetch_accounts::is_delivered(r)))
                .map(|(_, k)| k.clone())
                .collect();
            let tombs = db::pool::with_user_db(&svc.db, user_hash, move |c| db::fetch_accounts::tombstones(c, &delivered))
                .await
                .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
            // Mail an import brought (or found here) is never trashed by a copy here.
            let imported = {
                let ids: Vec<String> = metas.iter().zip(&keys).filter(|(m, _)| m.message_id.is_some()).map(|(_, k)| k.clone()).collect();
                db::pool::with_user_db(&svc.db, user_hash, move |c| db::fetch_import::imported_ids(c, &ids))
                    .await
                    .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?
            };
            let no_one = std::collections::HashSet::new();
            // A deletion record of this very message (sender, date, size).
            let deleted = |m: &super::remote::RemoteMeta, k: &String, deliberate: bool| {
                tombs.get(k).is_some_and(|t| {
                    t.iter().any(|(c, d)| *d == deliberate && same_message(m, std::slice::from_ref(c), &no_one, false))
                })
            };
            let ask: Vec<String> = metas
                .iter()
                .zip(&keys)
                .filter(|(m, k)| m.message_id.is_some() && !deleted(m, k, true))
                .filter(|(_, k)| ledger.get(*k).is_none_or(|(r, _)| db::fetch_accounts::is_delivered(r)))
                .filter(|(_, k)| ledger.contains_key(*k) || !imported.contains(*k))
                .map(|(_, k)| k.clone())
                .collect();
            let copies = local_copies(svc, user_hash, creds.as_ref(), &ask, &mut searches).await?;
            for (m, k) in metas.iter().zip(&keys) {
                let keep = match ledger.get(k) {
                    Some((result, _)) if !db::fetch_accounts::is_delivered(result) => {
                        p.not_delivered += 1;
                        Some(("not_delivered", Some(result.clone())))
                    }
                    Some((_, size)) if *size != 0 && *size != m.size => Some(("different", None)),
                    // Rave delivered it itself: its copy may be in any folder
                    // here, also when it is from the user's own address.
                    Some(_) if copies.get(k).is_some_and(|c| same_message(m, c, &no_one, false)) => {
                        p.by_ledger += 1;
                        None
                    }
                    Some(_) if deleted(m, k, true) => {
                        p.by_deleted += 1;
                        None
                    }
                    Some(_) if deleted(m, k, false) => {
                        p.missing_here += 1;
                        Some(("deleted_elsewhere", None))
                    }
                    Some(_) => {
                        p.missing_here += 1;
                        Some(("missing_here", None))
                    }
                    None if imported.contains(k) => {
                        p.imported += 1;
                        Some(("imported", None))
                    }
                    None if copies.get(k).is_some_and(|c| same_message(m, c, &own, in_sent)) => {
                        p.by_local += 1;
                        None
                    }
                    None => Some(("not_here", None)),
                };
                match keep {
                    Some((reason, detail)) => {
                        p.kept += 1;
                        if p.kept_examples.len() < MAX_LISTED {
                            p.kept_examples.push(KeptMessage {
                                folder: folder.clone(),
                                date: m.date.clone(),
                                from: m.from.clone(),
                                subject: m.subject.clone(),
                                reason,
                                detail,
                            });
                        }
                    }
                    None => {
                        p.sizes.insert((folder.clone(), m.uid), u64::from(m.size));
                        chosen.push(m.uid);
                        total += 1;
                        if total >= MAX_PER_RUN {
                            p.capped = true;
                            p.selected.push((folder.clone(), selected.uid_validity, chosen));
                            break 'folders;
                        }
                    }
                }
            }
        }
        p.selected.push((folder.clone(), selected.uid_validity, chosen));
    }
    Ok(p)
}

/// Plan and carry out a cleanup, recording the result.
pub async fn run(
    svc: &FetchService,
    user_hash: &str,
    account: &FetchAccount,
    days: u32,
    session: &mut dyn RemoteSession,
) -> Result<Plan, FetchError> {
    let mut p = plan(svc, user_hash, account, days, session).await?;
    let trash = p.trash.clone().unwrap_or_default();
    for (folder, uid_validity, uids) in &p.selected {
        if uids.is_empty() {
            continue;
        }
        // The UIDs are only valid while UIDVALIDITY is unchanged.
        if session.select(folder).await?.uid_validity != *uid_validity {
            tracing::warn!(account = account.id, folder = %folder, "Other accounts: folder renumbered during cleanup, left for the next run");
            continue;
        }
        for chunk in uids.chunks(500) {
            session.move_to(chunk, &trash).await?;
            p.moved += chunk.len() as u32;
            let bytes = chunk.iter().filter_map(|u| p.sizes.get(&(folder.clone(), *u))).sum();
            svc.db.stats().messages(user_hash, crate::internal_stats::Key::SourceRemoved, crate::internal_stats::Key::SourceRemovedBytes, chunk.len() as u64, bytes);
        }
    }
    tracing::info!(
        account = account.id,
        moved = p.moved,
        still_here = p.by_ledger + p.by_local,
        deleted_here = p.by_deleted,
        kept = p.kept,
        missing_here = p.missing_here,
        capped = p.capped,
        blocked = ?p.blocked,
        "Other accounts: cleaned up at the source"
    );
    let (id, at, moved) = (account.id, now(), p.moved);
    let _ = db::pool::with_user_db(&svc.db, user_hash, move |c| db::fetch_accounts::set_cleanup_result(c, id, at, moved)).await;
    Ok(p)
}

impl FetchService {
    /// Preview (`execute` false) or run a cleanup of one account now; with
    /// `days` `None` only the mirrored deletions (`mirror`), which a preview
    /// shows (and a run carries out) whenever the account has them on.
    pub async fn cleanup_now(&self, user_hash: &str, id: i64, days: Option<u32>, execute: bool) -> Result<Plan, FetchError> {
        let lock = self.account_lock(user_hash, id);
        let _one = lock.lock().await;
        let account = self.load_fetchable(user_hash, id).await?;
        let login = self.login_for(user_hash, &account).await?;
        let mut session = self.connector.connect(&login).await?;
        let mirror_on = account.mirror_deletes != db::fetch_accounts::mirror::OFF;
        let result = async {
            if !execute {
                let p = match days {
                    Some(days) => plan(self, user_hash, &account, days, session.as_mut()).await?,
                    None => Plan::default(),
                };
                let mirrored = if mirror_on { Some(super::mirror::plan(self, user_hash, &account, session.as_mut()).await?) } else { None };
                return Ok(Plan { mirror: mirrored, ..p });
            }
            let p = match days {
                Some(days) => run(self, user_hash, &account, days, session.as_mut()).await?,
                None => Plan::default(),
            };
            // A failed mirror does not undo the cleanup just done; the next
            // fetch run tries it again.
            let mirrored = if !mirror_on {
                None
            } else {
                match super::mirror::run(self, user_hash, &account, session.as_mut()).await {
                    Ok(m) => Some(m),
                    Err(e) if days.is_none() => return Err(e),
                    Err(e) => {
                        tracing::warn!(account = id, error = %e, "Other accounts: mirroring deletions after cleanup failed");
                        None
                    }
                }
            };
            Ok(Plan { mirror: mirrored, ..p })
        }
        .await;
        session.logout().await;
        result
    }

    /// The folders at the source that may be picked as the account's trash
    /// (a LIST at the source), and what is marked or picked now.
    pub async fn trash_choices(&self, user_hash: &str, id: i64) -> Result<TrashChoices, FetchError> {
        let lock = self.account_lock(user_hash, id);
        let _one = lock.lock().await;
        let account = self.load_fetchable(user_hash, id).await?;
        let login = self.login_for(user_hash, &account).await?;
        let mut session = self.connector.connect(&login).await?;
        let folders = session.list_folders().await;
        session.logout().await;
        Ok(trash_choices(&folders?, account.trash_folder.as_deref()))
    }

    /// Pick the folder at the source mail is moved to as its trash, for a
    /// server that marks none `\Trash`; `None` forgets the pick (no
    /// connection then). The folder must be listed there now and may be one
    /// (`trash_choices`). A note on the account that there was no trash goes:
    /// the next run checks the folder again.
    pub async fn pick_trash(&self, user_hash: &str, id: i64, folder: Option<String>) -> Result<Option<String>, FetchError> {
        use db::fetch_accounts::mirror::blocked;
        let lock = self.account_lock(user_hash, id);
        let _one = lock.lock().await;
        let account = self.load_fetchable(user_hash, id).await?;
        let db_err = |e: String| FetchError::new(codes::PROTOCOL, &e);
        let Some(folder) = folder else {
            // Without a pick, a server that marks none has no trash again.
            let missing = account.mirror_blocked.as_deref() == Some(blocked::TRASH_MISSING);
            db::pool::with_user_db(&self.db, user_hash, move |c| {
                db::fetch_accounts::set_trash_folder(c, id, None)?;
                if missing {
                    db::fetch_accounts::set_mirror_blocked(c, id, Some(blocked::NO_TRASH))?;
                }
                Ok(())
            })
            .await
            .map_err(db_err)?;
            return Ok(None);
        };
        let login = self.login_for(user_hash, &account).await?;
        let mut session = self.connector.connect(&login).await?;
        let folders = session.list_folders().await;
        session.logout().await;
        let choices = trash_choices(&folders?, None);
        if let Some(marked) = choices.marked {
            return Err(FetchError::new(codes::TRASH_NOT_PICKABLE, "The account's server marks its own trash folder; that one is used").with_detail(marked));
        }
        if !choices.folders.iter().any(|f| f.name == folder) {
            return Err(FetchError::new(codes::TRASH_NOT_PICKABLE, "That folder cannot be the account's trash").with_detail(folder));
        }
        let unblock = matches!(account.mirror_blocked.as_deref(), Some(blocked::NO_TRASH | blocked::TRASH_MISSING));
        let picked = folder.clone();
        db::pool::with_user_db(&self.db, user_hash, move |c| {
            db::fetch_accounts::set_trash_folder(c, id, Some(&picked))?;
            if unblock {
                db::fetch_accounts::set_mirror_blocked(c, id, None)?;
            }
            Ok(())
        })
        .await
        .map_err(db_err)?;
        tracing::info!(account = id, "Other accounts: trash folder at the source picked");
        Ok(Some(folder))
    }
}
