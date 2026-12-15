use std::collections::HashSet;
use std::sync::Arc;

use dashmap::DashMap;
use tokio::task::JoinHandle;

use crate::auth::session::ServerEndpoint;
use crate::config::AppConfig;
use crate::imap::client::{ImapClient, ImapCredentials};
use crate::mail_transport::MailTransport;
use crate::realtime::events::{EventBus, MailEvent};
use crate::smtp::client::{SmtpClient, SendableMessage};
use crate::{db, imap};

/// Manages long-lived IMAP IDLE connections, one per (user, folder) pair.
///
/// Each WebSocket subscribes to IDLE for INBOX of every account it serves.
/// Sockets of the same user (several tabs, phone + desktop) share one IDLE
/// task, which is only stopped when the last of them disconnects.
pub struct IdleManager {
    /// Active IDLE tasks keyed by `(user_hash, folder_name)`.
    tasks: DashMap<(String, String), IdleTask>,
}

struct IdleTask {
    handle: JoinHandle<()>,
    /// Number of WebSockets currently subscribed to this task.
    subscribers: usize,
}

impl IdleManager {
    pub fn new() -> Self {
        Self {
            tasks: DashMap::new(),
        }
    }

    /// Subscribe to IDLE for a specific user + folder, sharing the task if
    /// one is already running. Every call must be paired with `stop_idle`.
    pub async fn start_idle(
        &self,
        user_hash: String,
        folder: String,
        creds: ImapCredentials,
        transport: Arc<MailTransport>,
        sync_worker_manager: Arc<crate::realtime::worker::SyncWorkerManager>,
    ) {
        let key = (user_hash.clone(), folder.clone());
        let closed = {
            let (sync, user) = (sync_worker_manager.clone(), user_hash.clone());
            move || sync.user_closed(&user)
        };
        self.subscribe(key, closed, move || {
            tokio::spawn(async move {
                idle_loop(
                    &user_hash, &folder, &creds,
                    &transport, sync_worker_manager,
                ).await;
            })
        });
    }

    pub(crate) fn subscribe(&self, key: (String, String), closed: impl FnOnce() -> bool, spawn: impl FnOnce() -> JoinHandle<()>) {
        use dashmap::mapref::entry::Entry;

        let entry = self.tasks.entry(key);
        // Checked under the entry's lock, so `stop_user` sees what is added.
        if closed() {
            return;
        }
        match entry {
            Entry::Occupied(mut entry) => {
                let task = entry.get_mut();
                // idle_loop only returns if the session ended on its own;
                // restart it rather than keep a dead task alive.
                if task.handle.is_finished() {
                    task.handle = spawn();
                }
                task.subscribers += 1;
            }
            Entry::Vacant(entry) => {
                entry.insert(IdleTask {
                    handle: spawn(),
                    subscribers: 1,
                });
            }
        }
    }

    /// Restart a user's running IDLE tasks with new credentials (after a
    /// password change), so a reconnect doesn't log in with the old password.
    /// Subscriber counts are kept: the sockets using these tasks stay open.
    pub async fn restart_with_credentials(
        &self,
        user_hash: &str,
        creds: ImapCredentials,
        transport: Arc<MailTransport>,
        sync_worker_manager: Arc<crate::realtime::worker::SyncWorkerManager>,
    ) {
        self.respawn_user_tasks(user_hash, |folder| {
            let user_hash = user_hash.to_string();
            let folder = folder.to_string();
            let creds = creds.clone();
            let transport = transport.clone();
            let sync_worker_manager = sync_worker_manager.clone();
            tokio::spawn(async move {
                idle_loop(
                    &user_hash, &folder, &creds,
                    &transport, sync_worker_manager,
                ).await;
            })
        });
    }

    fn respawn_user_tasks(&self, user_hash: &str, mut spawn: impl FnMut(&str) -> JoinHandle<()>) {
        for mut entry in self.tasks.iter_mut() {
            if entry.key().0 != user_hash {
                continue;
            }
            let folder = entry.key().1.clone();
            entry.handle.abort();
            entry.handle = spawn(&folder);
        }
    }

    /// Stop all of a user's IDLE tasks whoever subscribed (see
    /// `crate::users::shutdown`). Returns them, to wait for them.
    pub fn stop_user(&self, user_hash: &str) -> Vec<JoinHandle<()>> {
        let keys: Vec<(String, String)> = self.tasks.iter().filter(|e| e.key().0 == user_hash).map(|e| e.key().clone()).collect();
        keys.into_iter()
            .filter_map(|k| self.tasks.remove(&k))
            .map(|(_, task)| {
                task.handle.abort();
                task.handle
            })
            .collect()
    }

    /// Whether an IDLE task is held for the user.
    #[cfg(test)]
    pub fn has_user(&self, user_hash: &str) -> bool {
        self.tasks.iter().any(|e| e.key().0 == user_hash)
    }

    /// Release one subscription for a specific user + folder. The IDLE task
    /// is stopped when its last subscriber is gone.
    pub async fn stop_idle(&self, user_hash: &str, folder: &str) {
        use dashmap::mapref::entry::Entry;

        let key = (user_hash.to_string(), folder.to_string());
        if let Entry::Occupied(mut entry) = self.tasks.entry(key) {
            if entry.get().subscribers > 1 {
                entry.get_mut().subscribers -= 1;
            } else {
                entry.remove().handle.abort();
            }
        }
    }
}

impl Default for IdleManager {
    fn default() -> Self {
        Self::new()
    }
}

/// `run_idle_session` error for a rejected login.
/// What a user's IDLE connection is doing, for Settings → Account → Status.
#[derive(Debug, Clone, PartialEq)]
pub enum IdleState {
    Connecting,
    /// Connected and idling since (Unix seconds).
    Connected { since: i64 },
    /// The last attempt failed; retried after a back-off.
    Failed { at: i64, error: String },
}

static IDLE_STATE: std::sync::LazyLock<DashMap<(String, String), IdleState>> = std::sync::LazyLock::new(DashMap::new);

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn set_state(user_hash: &str, folder: &str, state: IdleState) {
    IDLE_STATE.insert((user_hash.to_string(), folder.to_string()), state);
}

/// The state of the user's IDLE connection (INBOX), or None when none runs.
pub fn idle_state(user_hash: &str) -> Option<IdleState> {
    IDLE_STATE.get(&(user_hash.to_string(), "INBOX".to_string())).map(|s| s.clone())
}

/// Clears the state when the IDLE task ends or is aborted.
struct StateGuard(String, String);

impl Drop for StateGuard {
    fn drop(&mut self) {
        IDLE_STATE.remove(&(std::mem::take(&mut self.0), std::mem::take(&mut self.1)));
    }
}

const AUTH_FAILED: &str = "IDLE login rejected";
/// Wait after a rejected login before trying the same password again.
const AUTH_RETRY: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// The inner IDLE loop with auto-reconnect and exponential backoff.
///
/// This opens a dedicated IMAP connection, SELECTs the folder, and enters
/// IDLE mode. When the server notifies of changes, it wakes the user's
/// sync worker and re-enters IDLE. If the connection drops, it
/// reconnects with exponential backoff.
async fn idle_loop(
    user_hash: &str,
    folder: &str,
    creds: &ImapCredentials,
    transport: &Arc<MailTransport>,
    sync_worker_manager: Arc<crate::realtime::worker::SyncWorkerManager>,
) {
    let mut backoff = std::time::Duration::from_secs(1);
    let max_backoff = std::time::Duration::from_secs(60);
    set_state(user_hash, folder, IdleState::Connecting);
    let _clear_state = StateGuard(user_hash.to_string(), folder.to_string());

    loop {
        match run_idle_session(
            user_hash, folder, creds, transport,
            sync_worker_manager.clone(),
        ).await {
            Ok(()) => {
                // Session ended normally (shouldn't happen in practice).
                tracing::info!(user_hash = %user_hash, folder = %folder, "IDLE session ended normally");
                break;
            }
            Err(e) if e == AUTH_FAILED => {
                set_state(user_hash, folder, IdleState::Failed { at: unix_now(), error: "The mail server rejected the login".to_string() });
                // The password no longer works (changed elsewhere). Retrying
                // every minute would get the server's address banned by auth
                // penalties or fail2ban: drop a background login that uses it,
                // and try again only rarely while a client may still fix it.
                tracing::warn!(user_hash = %user_hash, folder = %folder, "IDLE login rejected; retrying in 15 minutes");
                if let Some(watch) = crate::realtime::background::global() {
                    watch.login_rejected(user_hash, &creds.password).await;
                }
                tokio::time::sleep(AUTH_RETRY).await;
            }
            Err(e) => {
                set_state(user_hash, folder, IdleState::Failed { at: unix_now(), error: e.clone() });
                tracing::warn!(
                    user_hash = %user_hash,
                    folder = %folder,
                    error = %e,
                    backoff_secs = backoff.as_secs(),
                    "IDLE connection failed, will retry"
                );
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(max_backoff);
            }
        }
    }
}

/// Run a single IDLE session. Returns Err on connection/protocol errors.
///
/// The async-imap IDLE API follows an ownership pattern:
/// `Session` → `.idle()` consumes session → `Handle` → `.init()` sends IDLE
/// → `.wait()` listens → `.done()` sends DONE and returns `Session`.
async fn run_idle_session(
    user_hash: &str,
    folder: &str,
    creds: &ImapCredentials,
    transport: &Arc<MailTransport>,
    sync_worker_manager: Arc<crate::realtime::worker::SyncWorkerManager>,
) -> Result<(), String> {
    use imap::client::connect;

    let mut session = connect(creds, transport.imap_connect_host_for(&creds.host), &transport.imap_connector)
        .await
        .map_err(|e| match e {
            crate::imap::error::ImapError::AuthenticationFailed => AUTH_FAILED.to_string(),
            e => format!("IDLE connect failed: {e}"),
        })?;

    session
        .select_condstore(folder)
        .await
        .map_err(|e| format!("IDLE SELECT failed: {e}"))?;

    // IMAP NOTIFY (RFC 5465): also hear about new and removed mail in every
    // other folder on this one connection. The server then sends `* STATUS`
    // for those folders while we IDLE, which wakes the sync worker below just
    // like news in the selected folder, so mail that server-side filters put
    // straight into another folder shows up at once instead of within the
    // 30-second sync interval. Servers without NOTIFY keep that interval.
    let notify = match session.capabilities().await {
        Ok(caps) if caps.has_str("NOTIFY") => session
            .run_command_and_check_ok(
                "NOTIFY SET (selected (MessageNew MessageExpunge)) (personal (MessageNew MessageExpunge))",
            )
            .await
            .map_err(|e| tracing::warn!(error = %e, "NOTIFY SET failed; other folders are polled"))
            .is_ok(),
        _ => false,
    };

    tracing::info!(user_hash = %user_hash, folder = %folder, notify, "IDLE session started");
    set_state(user_hash, folder, IdleState::Connected { since: unix_now() });

    // Re-enter IDLE every 25 minutes (RFC recommends max 29 min).
    let idle_timeout = std::time::Duration::from_secs(25 * 60);

    loop {
        // `.idle()` consumes the session, wrapping it in a Handle.
        let mut idle_handle = session.idle();

        // Initialize the IDLE command with the server.
        idle_handle
            .init()
            .await
            .map_err(|e| format!("IDLE init failed: {e}"))?;

        // Start listening for server notifications.
        // IMPORTANT: `interrupt` must be kept alive — dropping it triggers
        // ManualInterrupt and ends the wait immediately.
        let (idle_wait, interrupt) = idle_handle.wait();

        // Wait for the server to send an unsolicited response, or timeout.
        let result = tokio::time::timeout(idle_timeout, idle_wait).await;

        // Drop the interrupt handle now that we're done waiting.
        drop(interrupt);

        // Send DONE to end IDLE and get the session back.
        session = idle_handle
            .done()
            .await
            .map_err(|e| format!("IDLE done failed: {e}"))?;

        match result {
            Ok(Ok(idle_response)) => {
                use async_imap::extensions::idle::IdleResponse;
                match idle_response {
                    IdleResponse::NewData(_) => {
                        tracing::info!(
                            user_hash = %user_hash,
                            folder = %folder,
                            "IDLE: new data from server"
                        );

                        // Don't reconcile here - just wake the user's sync
                        // worker, which owns the CONDSTORE/full-scan fetch,
                        // cache writes, and vacation/filter trigger. Keeps
                        // there being exactly one place that writes the
                        // cache instead of a second, IDLE-local copy of the
                        // same logic.
                        let bell = sync_worker_manager.ensure_worker(user_hash.to_string(), creds.clone());
                        crate::realtime::worker::ring_urgent(user_hash, &bell);
                    }
                    IdleResponse::Timeout => {
                        tracing::debug!(
                            user_hash = %user_hash,
                            folder = %folder,
                            "IDLE: server-side timeout, re-entering"
                        );
                    }
                    IdleResponse::ManualInterrupt => {
                        tracing::debug!(
                            user_hash = %user_hash,
                            folder = %folder,
                            "IDLE: manual interrupt, re-entering"
                        );
                    }
                }
            }
            Ok(Err(e)) => {
                // IDLE protocol error.
                return Err(format!("IDLE error: {e}"));
            }
            Err(_) => {
                // Our timeout — re-enter IDLE to keep the connection alive.
                tracing::debug!(
                    user_hash = %user_hash,
                    folder = %folder,
                    "IDLE keepalive timeout, re-entering"
                );
            }
        }
    }
}

/// Owned copy of `db::filters::MessageContext`'s fields, used to carry a
/// message's filter-matching context into a `with_user_db` closure (which
/// must be `'static`, so it can't hold borrows into `new_messages`).
struct OwnedMessageContext {
    from_address: String,
    from_name: String,
    to_addresses: String,
    cc_addresses: String,
    subject: String,
    body_snippet: String,
    size: u32,
    has_attachments: bool,
    is_reply: bool,
}

/// App-wide services and this user's IMAP credentials, needed to process
/// newly-arrived messages (vacation responder + filter rules) in the
/// background after a sync cycle notices new mail.
pub(crate) struct MessageProcessingCtx<'a> {
    pub user_hash: &'a str,
    pub config: &'a AppConfig,
    pub creds: &'a ImapCredentials,
    pub smtp_client: &'a Arc<dyn SmtpClient>,
    pub imap_client: &'a Arc<dyn ImapClient>,
    pub transport: &'a MailTransport,
    pub event_bus: &'a EventBus,
    pub db_pool_manager: &'a db::pool::DbPoolManager,
}

/// Apply vacation responder and filter rules to messages with uid > max_uid_before in INBOX.
/// Runs as a background task - any error is logged and silently dropped.
pub(crate) async fn process_new_messages(ctx: MessageProcessingCtx<'_>, max_uid_before: u32) {
    let MessageProcessingCtx { user_hash, config, creds, smtp_client, imap_client, transport, event_bus, db_pool_manager } = ctx;
    struct InitialData {
        new_messages: Vec<db::messages::CachedMessage>,
        vacation: db::vacation::VacationResponder,
        rules: Vec<db::filters::FilterRule>,
    }

    let owner = user_hash.to_string();
    let initial = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        // Fetch new messages from the DB cache.
        let mut new_messages = db::messages::get_messages_after_uid(conn, "INBOX", max_uid_before)?;
        // Mail back from snooze is not new: no filter rules, vacation reply or notification.
        new_messages.retain(|m| !crate::snooze::was_returned(&owner, m.message_id.as_deref()));
        // Nor is mail brought by "Import the whole account" (crate::fetch::import).
        new_messages.retain(|m| !db::fetch_import::is_quiet(conn, "INBOX", m.uid, m.message_id.as_deref()));
        // Nor mail of a muted conversation (the sync archives it; this is
        // for what could not be moved): no rules, vacation reply,
        // notification or webhook (crate::mute).
        if db::mute::has_any(conn) {
            new_messages.retain(|m| !db::mute::is_muted(conn, m.message_id.as_deref(), m.in_reply_to.as_deref(), m.references_header.as_deref(), None));
        }
        if new_messages.is_empty() {
            return Ok(InitialData { new_messages, vacation: db::vacation::VacationResponder {
                enabled: false,
                subject: String::new(),
                body: String::new(),
                start_date: None,
                end_date: None,
                reply_interval_hours: 24,
            }, rules: Vec::new() });
        }

        let vacation = db::vacation::get_vacation(conn).unwrap_or_else(|_| db::vacation::VacationResponder {
            enabled: false,
            subject: String::new(),
            body: String::new(),
            start_date: None,
            end_date: None,
            reply_interval_hours: 24,
        });

        let rules = db::filters::list_filters(conn).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "filters: failed to list rules");
            Vec::new()
        });

        Ok(InitialData { new_messages, vacation, rules })
    })
    .await;

    let InitialData { new_messages, vacation, rules } = match initial {
        Ok(data) => data,
        Err(e) => {
            tracing::warn!(error = %e, "process_new_messages: failed to open DB or query new messages");
            return;
        }
    };

    if new_messages.is_empty() {
        return;
    }
    // Not the inbox's first load (all its mail looks new then).
    if max_uid_before > 0 {
        db_pool_manager.stats().messages(user_hash, crate::internal_stats::Key::MailReceived, crate::internal_stats::Key::MailReceivedBytes, new_messages.len() as u64, new_messages.iter().map(|m| u64::from(m.size)).sum());
    }

    // --- Vacation responder ---
    if vacation.enabled {
        let today = chrono_today();
        let in_range = vacation_in_date_range(&vacation, &today);
        if in_range {
            // Replies go out like mail sent from the user's own address: through
            // its Send through server (e.g. a connected account) when it has one,
            // else SMTP_HOST with the user's login, else not at all.
            let own = match crate::smtp::identity::credentials(
                db_pool_manager,
                user_hash,
                None,
                &creds.email,
                config,
                crate::fetch::global().map(|f| f.as_ref()),
            )
            .await
            {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "vacation: the address's Send through server cannot be used");
                    None
                }
            };
            // The configured SMTP server only for a login to the configured
            // IMAP server (the SMTP server of another one is not known here).
            let smtp_creds = own.or_else(|| {
                transport.smtp_login(config, &ServerEndpoint::of_imap(creds), None, &creds.email, &creds.password)
            });
            if let Some(smtp_creds) = smtp_creds {
                for msg in &new_messages {
                    // Don't reply to own address, empty sender, or automated mail.
                    if msg.from_address.is_empty()
                        || msg.from_address.eq_ignore_ascii_case(&creds.email)
                        || is_automated_sender(&msg.from_address)
                    {
                        continue;
                    }
                    let should_reply = db::pool::with_user_db(db_pool_manager, user_hash, {
                        let from_address = msg.from_address.clone();
                        let reply_interval_hours = vacation.reply_interval_hours;
                        move |conn| db::vacation::should_reply_and_record(conn, &from_address, reply_interval_hours)
                    })
                    .await;
                    match should_reply {
                        Ok(true) => {
                            let reply = SendableMessage {
                                from: creds.email.clone(),
                                to: vec![msg.from_address.clone()],
                                cc: vec![],
                                bcc: vec![],
                                subject: vacation.subject.clone(),
                                text_body: vacation.body.clone(),
                                html_body: None,
                                in_reply_to: None,
                                reply_to: None,
                                references: None,
                                attachments: vec![],
                                auto_submitted: true,
                                filter_forward: false,
                                pgp: None,
                                calendar: None,
                            };
                            if let Err(e) = smtp_client.send_message(&smtp_creds, &reply).await {
                                tracing::warn!(
                                    error = %e,
                                    to = %msg.from_address,
                                    "vacation: failed to send reply"
                                );
                            }
                        }
                        Ok(false) => {}
                        Err(e) => tracing::warn!(error = %e, "vacation: DB error"),
                    }
                }
                let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
                    let reply_interval_hours = vacation.reply_interval_hours;
                    move |conn| db::vacation::purge_old_replies(conn, reply_interval_hours)
                })
                .await;
            }
        }
    }

    // --- Filter rules ---
    // UIDs that a filter moved or deleted out of INBOX - excluded from the
    // NewMail notification below since they're no longer there to see.
    let mut removed_uids: HashSet<u32> = HashSet::new();

    // Delete files into the account's trash folder (not a literal "Trash").
    let trash = db::pool::with_user_db(db_pool_manager, user_hash, |conn| Ok(crate::routes::filters::trash_folder(conn)))
        .await
        .unwrap_or_else(|_| "Trash".to_string());

    // The server's Sieve filters only mail of the configured server, and only
    // with the rules Rave pushed there: when the last push failed (or none was
    // made since a restart), push now; if that fails too, Rave runs every rule.
    let imap = ServerEndpoint::of_imap(creds);
    let mut sieve_active = crate::sieve::pushes_filters(config, &imap) && !rules.is_empty();
    if sieve_active && !crate::sieve::pushed(&creds.email, &rules, &trash) {
        sieve_active = crate::sieve::push_filters(config, &imap, &creds.email, &creds.password, &rules, &trash, None).await.is_ok();
    }

    // With a server-side script as the source of truth the server filters new mail;
    // applying rules here too would act on it twice.
    if !rules.is_empty() && !crate::sieve::server_mode(config) {
    let mut forward_guard = crate::routes::filters::ForwardGuard::new(config, &creds.email, user_hash);
    'msg: for msg in &new_messages {
        let matched = db::pool::with_user_db(db_pool_manager, user_hash, {
            let ctx = OwnedMessageContext {
                from_address: msg.from_address.clone(),
                from_name: msg.from_name.clone(),
                to_addresses: msg.to_addresses.clone(),
                cc_addresses: msg.cc_addresses.clone(),
                subject: msg.subject.clone(),
                body_snippet: msg.snippet.clone(),
                size: msg.size,
                has_attachments: msg.has_attachments,
                is_reply: msg.in_reply_to.is_some(),
            };
            move |conn| db::filters::matching_rules(
                conn,
                &db::filters::MessageContext {
                    from_address: &ctx.from_address,
                    from_name: &ctx.from_name,
                    to_addresses: &ctx.to_addresses,
                    cc_addresses: &ctx.cc_addresses,
                    subject: &ctx.subject,
                    body_snippet: &ctx.body_snippet,
                    size: ctx.size,
                    has_attachments: ctx.has_attachments,
                    is_reply: ctx.is_reply,
                },
            )
        })
        .await;
        let matched = match matched {
            Ok(m) => m,
            Err(e) => { tracing::warn!(error = %e, "filters: matching_rules error"); continue; }
        };

        for rule in matched {
            if sieve_active && crate::sieve::is_sieve_capable(&rule) {
                // The server ran it; its stop holds for the rules after it here too.
                if rule.stop_processing {
                    break;
                }
                continue;
            }
            for action in &rule.actions {
                match action.action_type.as_str() {
                    "mark_read" => {
                        if let Err(e) = imap_client
                            .add_flags(creds, "INBOX", msg.uid, &["\\Seen"])
                            .await
                        {
                            tracing::warn!(error = %e, uid = msg.uid, "filter mark_read failed");
                        } else {
                            let uid = msg.uid;
                            let _ = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                                db::messages::update_message_flags(conn, "INBOX", uid, "\\Seen")
                            })
                            .await;
                        }
                    }
                    "mark_starred" => {
                        if let Err(e) = imap_client
                            .add_flags(creds, "INBOX", msg.uid, &["\\Flagged"])
                            .await
                        {
                            tracing::warn!(error = %e, uid = msg.uid, "filter mark_starred failed");
                        } else {
                            let uid = msg.uid;
                            let _ = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                                db::messages::update_message_flags(conn, "INBOX", uid, "\\Flagged")
                            })
                            .await;
                        }
                    }
                    "move" => {
                        if let Some(ref target) = action.action_value {
                            if let Err(e) = imap_client
                                .move_message(creds, "INBOX", msg.uid, target)
                                .await
                            {
                                tracing::warn!(error = %e, uid = msg.uid, target = %target, "filter move failed");
                            } else {
                                let uid = msg.uid;
                                let _ = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                                    db::messages::delete_message(conn, "INBOX", uid)
                                })
                                .await;
                                removed_uids.insert(msg.uid);
                                // Message is no longer in INBOX; skip remaining actions.
                                continue 'msg;
                            }
                        }
                    }
                    "delete" => {
                        if let Err(e) = imap_client
                            .move_message(creds, "INBOX", msg.uid, &trash)
                            .await
                        {
                            tracing::warn!(error = %e, uid = msg.uid, "filter delete failed");
                        } else {
                            let uid = msg.uid;
                            let _ = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                                db::messages::delete_message(conn, "INBOX", uid)
                            })
                            .await;
                            removed_uids.insert(msg.uid);
                            continue 'msg;
                        }
                    }
                    "tag" => {
                        if let Some(ref tag_id) = action.action_value {
                            let tag_id = tag_id.clone();
                            let tag = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                                db::tags::get_tag(conn, &tag_id)
                            })
                            .await;
                            if let Ok(Some(tag)) = tag {
                                let ctx = crate::routes::tags::TagCtx { imap_client: imap_client.as_ref(), creds, db_pool_manager, user_hash };
                                if let Err(e) = crate::routes::tags::set_tag_on_messages(ctx, &tag, "INBOX", vec![msg.uid], true).await {
                                    tracing::warn!(error = %e, uid = msg.uid, "filter tag failed");
                                }
                            }
                        }
                    }
                    "forward" => {
                        if let Some(ref forward_to) = action.action_value {
                            let smtp_creds = transport.smtp_login(
                                config,
                                &ServerEndpoint::of_imap(creds),
                                None,
                                &creds.email,
                                &creds.password,
                            );
                            if let Some(smtp_creds) = smtp_creds
                                && forward_guard.allows(db_pool_manager, imap_client.as_ref(), creds, msg.uid, &msg.from_address).await
                            {
                                let fwd = crate::routes::filters::forward_message(&creds.email, forward_to, msg);
                                if let Err(e) = smtp_client.send_message(&smtp_creds, &fwd).await {
                                    tracing::warn!(error = %e, uid = msg.uid, to = %forward_to, "filter forward failed");
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if rule.stop_processing {
                break;
            }
        }
    }
    }

    db_pool_manager.stats().add(user_hash, crate::internal_stats::Key::FilterMoved, removed_uids.len() as u64);

    // --- Notify: only messages that survived filtering count as "new mail" ---
    let survivors: Vec<&db::messages::CachedMessage> = new_messages
        .iter()
        .filter(|m| !removed_uids.contains(&m.uid))
        .collect();

    // Outgoing webhooks: one `message.received` per survivor (crate::webhooks).
    if let Some(hooks) = crate::webhooks::global()
        && !survivors.is_empty()
        && hooks.wants_mail(user_hash).await
    {
        let uid_validity = db::pool::with_user_db(db_pool_manager, user_hash, |conn| {
            Ok(db::folders::get_folder(conn, "INBOX")?.map(|f| f.uid_validity).unwrap_or(0))
        })
        .await
        .unwrap_or(0);
        let metas = survivors
            .iter()
            .map(|m| crate::webhooks::MailMeta {
                folder: "INBOX".to_string(),
                uid: m.uid,
                uid_validity,
                message_id: m.message_id.clone(),
                subject: m.subject.clone(),
                from_name: m.from_name.clone(),
                from_address: m.from_address.clone(),
                date_epoch: m.date_epoch,
                size: m.size,
                has_attachments: m.has_attachments,
                account: m.fetched_from.clone(),
                arrived: None,
            })
            .collect();
        hooks.mail_received(user_hash, &creds.email, metas, max_uid_before == 0).await;
    }

    if let Some(latest) = survivors.last() {
        event_bus
            .publish(
                user_hash,
                MailEvent::NewMail {
                    folder: "INBOX".to_string(),
                    count: survivors.len() as u32,
                    latest_sender: Some(latest.from_address.clone()).filter(|s| !s.is_empty()),
                    latest_subject: Some(latest.subject.clone()),
                    latest_from_name: Some(latest.from_name.clone()).filter(|s| !s.is_empty()),
                    latest_uid: Some(latest.uid),
                },
            )
            .await;
    }
}

fn chrono_today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Returns true for senders that should never receive an auto-reply.
/// Covers RFC 3834 automated-sender conventions and common bounce patterns.
fn is_automated_sender(from: &str) -> bool {
    let from = from.to_lowercase();
    let local = from.split('@').next().unwrap_or("");
    // Exact local-part matches.
    matches!(local, "mailer-daemon" | "postmaster" | "noreply" | "no-reply"
        | "donotreply" | "do-not-reply" | "auto-reply" | "auto_reply" | "autoreply")
    // Prefix patterns common in bounce/bulk addresses.
    || local.starts_with("bounce")
    || local.starts_with("return")
    || local.starts_with("prvs=")   // BATV bounce validation token
    // Substring patterns in the full address.
    || from.contains("noreply")
    || from.contains("no-reply")
    || from.contains("donotreply")
    || from.contains("auto-reply")
    || from.contains("bounces+")
    || from.contains("+caf_=")      // Google forwarding bounce marker
}

fn vacation_in_date_range(vacation: &db::vacation::VacationResponder, today: &str) -> bool {
    if let Some(ref start) = vacation.start_date
        && today < start.as_str()
    {
        return false;
    }
    if let Some(ref end) = vacation.end_date
        && today > end.as_str()
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::vacation::VacationResponder;

    /// Mail an import put in INBOX is no new mail: no NewMail (so no
    /// notification or push), no rules.
    #[tokio::test]
    async fn imported_mail_is_not_new_mail() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "u1").unwrap();
        let dbm = db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10);
        db::pool::with_user_db(&dbm, "u1", |c| {
            db::folders::upsert_folder(c, db::folders::UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 2, unread_count: 2, uid_validity: 1, highest_modseq: 0 })?;
            for (uid, mid) in [(1, "<old@x.example>"), (2, "<new@x.example>")] {
                db::messages::upsert_message(c, "INBOX", uid, db::messages::UpsertMessageParams { message_id: Some(mid), in_reply_to: None, references_header: None, subject: "s", from_address: "a@x.example", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })?;
            }
            db::fetch_import::quiet_by_uid(c, "INBOX", 1, 1)
        })
        .await
        .unwrap();
        let config: AppConfig = figment::Figment::new().extract().unwrap();
        let transport = MailTransport::from_config(&config);
        let smtp: Arc<dyn SmtpClient> = Arc::new(crate::smtp::client::mock::MockSmtpClient::new());
        let imap: Arc<dyn ImapClient> = Arc::new(crate::imap::client::mock::MockImapClient::new());
        let bus = EventBus::new();
        let creds = ImapCredentials { host: "h".into(), port: 993, tls: true, email: "anna@here.example".into(), password: "pw".into() };
        let mut rx = bus.subscribe("u1").await;
        let ctx = || MessageProcessingCtx { user_hash: "u1", config: &config, creds: &creds, smtp_client: &smtp, imap_client: &imap, transport: &transport, event_bus: &bus, db_pool_manager: &dbm };
        process_new_messages(ctx(), 0).await;
        match rx.try_recv() {
            Ok(MailEvent::NewMail { count, latest_uid, .. }) => assert_eq!((count, latest_uid), (1, Some(2)), "only the real new mail"),
            other => panic!("{other:?}"),
        }
        db::pool::with_user_db(&dbm, "u1", |c| db::fetch_import::quiet_by_id(c, "INBOX", "<new@x.example>", 1)).await.unwrap();
        process_new_messages(ctx(), 0).await;
        assert!(rx.try_recv().is_err(), "only imported mail: no NewMail");
    }

    /// ManageSieve push (SIEVE_HOST without SIEVE_SCRIPT): a rule the server
    /// could run is left to it only while the server has the rules Rave
    /// pushed. When the push failed (here: nothing listens), Rave runs it.
    #[tokio::test]
    async fn sieve_rules_run_here_when_the_push_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "u1").unwrap();
        let dbm = db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10);
        let arrive = |uid: u32| {
            let dbm = &dbm;
            async move {
                db::pool::with_user_db(dbm, "u1", move |c| {
                    db::folders::upsert_folder(c, db::folders::UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 1, uid_validity: 1, highest_modseq: 0 })?;
                    db::messages::upsert_message(c, "INBOX", uid, db::messages::UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "s", from_address: "shop@x.example", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })
                })
                .await
                .unwrap();
            }
        };
        let in_inbox = |uid: u32| {
            let dbm = &dbm;
            async move { db::pool::with_user_db(dbm, "u1", move |c| db::messages::get_single_message(c, "INBOX", uid)).await.unwrap().is_some() }
        };
        let rules = db::pool::with_user_db(&dbm, "u1", |c| {
            db::filters::create_filter(c, &db::filters::CreateFilterRule {
                name: "Shop".into(), enabled: true, priority: 0,
                conditions: vec![db::filters::FilterCondition { field: "from".into(), op: "contains".into(), value: "shop@".into() }],
                match_mode: "all".into(),
                actions: vec![db::filters::FilterAction { action_type: "move".into(), action_value: Some("Receipts".into()) }],
                stop_processing: false,
            })?;
            db::filters::list_filters(c)
        })
        .await
        .unwrap();
        assert!(crate::sieve::is_sieve_capable(&rules[0]));
        // A port nothing listens on: every push fails.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let config: AppConfig = figment::Figment::new()
            .merge(("imap_host", "h"))
            .merge(("sieve_host", "127.0.0.1"))
            .merge(("sieve_port", port))
            .extract()
            .unwrap();
        let transport = MailTransport::from_config(&config);
        let smtp: Arc<dyn SmtpClient> = Arc::new(crate::smtp::client::mock::MockSmtpClient::new());
        let imap: Arc<dyn ImapClient> = Arc::new(crate::imap::client::mock::MockImapClient::new());
        let bus = EventBus::new();
        let creds = ImapCredentials { host: "h".into(), port: 993, tls: true, email: "push-fails@here.example".into(), password: "pw".into() };
        assert!(crate::sieve::pushes_filters(&config, &ServerEndpoint::of_imap(&creds)));
        let ctx = || MessageProcessingCtx { user_hash: "u1", config: &config, creds: &creds, smtp_client: &smtp, imap_client: &imap, transport: &transport, event_bus: &bus, db_pool_manager: &dbm };

        arrive(1).await;
        process_new_messages(ctx(), 0).await;
        assert!(!in_inbox(1).await, "the push failed: Rave filed it");

        // Once the server has these rules, it files the mail; Rave leaves it.
        crate::sieve::note_accepted(&creds.email, &rules, "Trash");
        arrive(2).await;
        process_new_messages(ctx(), 1).await;
        assert!(in_inbox(2).await, "the server runs it");
        // Usage counts: not the inbox's first load; filed by Rave's rule once.
        let stats = dbm.stats();
        assert_eq!(stats.pending("u1", crate::internal_stats::Key::MailReceived), 1);
        assert_eq!(stats.pending("u1", crate::internal_stats::Key::MailReceivedBytes), 1);
        assert_eq!(stats.pending("u1", crate::internal_stats::Key::FilterMoved), 1);
    }

    /// Mail of a muted conversation still in INBOX (the move failed) is no
    /// new mail either.
    #[tokio::test]
    async fn muted_mail_is_not_new_mail() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "u1").unwrap();
        let dbm = db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10);
        db::pool::with_user_db(&dbm, "u1", |c| {
            db::folders::upsert_folder(c, db::folders::UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 1, uid_validity: 1, highest_modseq: 0 })?;
            db::messages::upsert_message(c, "INBOX", 1, db::messages::UpsertMessageParams { message_id: Some("<re@x.example>"), in_reply_to: Some("<root@x.example>"), references_header: Some("<root@x.example>"), subject: "Re: s", from_address: "a@x.example", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })?;
            db::mute::mute(c, "<root@x.example>", "s", 1)
        })
        .await
        .unwrap();
        let config: AppConfig = figment::Figment::new().extract().unwrap();
        let transport = MailTransport::from_config(&config);
        let smtp: Arc<dyn SmtpClient> = Arc::new(crate::smtp::client::mock::MockSmtpClient::new());
        let imap: Arc<dyn ImapClient> = Arc::new(crate::imap::client::mock::MockImapClient::new());
        let bus = EventBus::new();
        let creds = ImapCredentials { host: "h".into(), port: 993, tls: true, email: "anna@here.example".into(), password: "pw".into() };
        let mut rx = bus.subscribe("u1").await;
        process_new_messages(MessageProcessingCtx { user_hash: "u1", config: &config, creds: &creds, smtp_client: &smtp, imap_client: &imap, transport: &transport, event_bus: &bus, db_pool_manager: &dbm }, 0).await;
        assert!(rx.try_recv().is_err(), "no NewMail for muted mail");
    }

    // --- IdleManager subscriptions ---

    fn idle_forever() -> JoinHandle<()> {
        tokio::spawn(std::future::pending())
    }

    fn key() -> (String, String) {
        ("user".to_string(), "INBOX".to_string())
    }

    #[tokio::test]
    async fn overlapping_sockets_share_one_task_until_last_disconnect() {
        let manager = IdleManager::new();
        let mut spawned = 0;
        manager.subscribe(key(), || false, || { spawned += 1; idle_forever() });
        manager.subscribe(key(), || false, || { spawned += 1; idle_forever() });
        assert_eq!(spawned, 1, "second socket must reuse the running task");

        manager.stop_idle("user", "INBOX").await;
        let handle = manager.tasks.get(&key()).expect("task must survive first disconnect");
        assert!(!handle.handle.is_finished());
        drop(handle);

        manager.stop_idle("user", "INBOX").await;
        assert!(manager.tasks.get(&key()).is_none());
    }

    #[tokio::test]
    async fn last_disconnect_aborts_the_task() {
        let manager = IdleManager::new();
        manager.subscribe(key(), || false, idle_forever);
        let probe = manager.tasks.get(&key()).unwrap().handle.abort_handle();

        manager.stop_idle("user", "INBOX").await;
        tokio::task::yield_now().await;
        assert!(probe.is_finished());
    }

    #[tokio::test]
    async fn finished_task_is_restarted_on_subscribe() {
        let manager = IdleManager::new();
        manager.subscribe(key(), || false, || tokio::spawn(async {}));
        while !manager.tasks.get(&key()).unwrap().handle.is_finished() {
            tokio::task::yield_now().await;
        }

        let mut respawned = false;
        manager.subscribe(key(), || false, || { respawned = true; idle_forever() });
        assert!(respawned);
        assert_eq!(manager.tasks.get(&key()).unwrap().subscribers, 2);
    }

    #[tokio::test]
    async fn users_are_independent() {
        let manager = IdleManager::new();
        manager.subscribe(key(), || false, idle_forever);
        manager.subscribe(("other".into(), "INBOX".into()), || false, idle_forever);

        manager.stop_idle("other", "INBOX").await;
        assert!(manager.tasks.get(&key()).is_some());
        // Stopping an unknown subscription is harmless.
        manager.stop_idle("other", "INBOX").await;
    }

    // --- is_automated_sender ---

    #[test]
    fn automated_exact_local_parts() {
        for addr in &[
            "mailer-daemon@example.com",
            "postmaster@example.com",
            "noreply@example.com",
            "no-reply@example.com",
            "donotreply@example.com",
            "do-not-reply@example.com",
            "auto-reply@example.com",
            "auto_reply@example.com",
            "autoreply@example.com",
        ] {
            assert!(is_automated_sender(addr), "expected automated: {addr}");
        }
    }

    #[test]
    fn automated_prefix_patterns() {
        assert!(is_automated_sender("bounce+abc@example.com"));
        assert!(is_automated_sender("bounces+xyz@lists.example.com"));
        assert!(is_automated_sender("return-1234@example.com"));
        assert!(is_automated_sender("prvs=tag=addr@example.com"));
    }

    #[test]
    fn automated_substring_in_address() {
        assert!(is_automated_sender("notifications+noreply@github.com"));
        assert!(is_automated_sender("support+no-reply@service.com"));
        assert!(is_automated_sender("user+bounces+token@googlegroups.com"));
        assert!(is_automated_sender("me+caf_=dest@example.com"));
    }

    #[test]
    fn automated_case_insensitive() {
        assert!(is_automated_sender("MAILER-DAEMON@EXAMPLE.COM"));
        assert!(is_automated_sender("NoReply@Example.Com"));
        assert!(is_automated_sender("Bounce+Token@example.com"));
    }

    #[test]
    fn real_senders_not_automated() {
        for addr in &[
            "alice@example.com",
            "bob.smith@company.org",
            "support@helpdesk.com",
            "newsletter@news.example.com",
            "info@company.com",
            // "reply" alone should not match
            "reply@example.com",
        ] {
            assert!(!is_automated_sender(addr), "expected real sender: {addr}");
        }
    }

    // --- vacation_in_date_range ---

    fn base_vacation() -> VacationResponder {
        VacationResponder {
            enabled: true,
            subject: "OOO".to_string(),
            body: String::new(),
            start_date: None,
            end_date: None,
            reply_interval_hours: 24,
        }
    }

    #[test]
    fn no_date_constraints_always_in_range() {
        let v = base_vacation();
        assert!(vacation_in_date_range(&v, "2026-01-01"));
        assert!(vacation_in_date_range(&v, "2099-12-31"));
    }

    #[test]
    fn start_date_gates_early_dates() {
        let v = VacationResponder { start_date: Some("2026-07-01".to_string()), ..base_vacation() };
        assert!(!vacation_in_date_range(&v, "2026-06-30"));
        assert!(vacation_in_date_range(&v, "2026-07-01"));
        assert!(vacation_in_date_range(&v, "2026-07-02"));
    }

    #[test]
    fn end_date_gates_late_dates() {
        let v = VacationResponder { end_date: Some("2026-07-31".to_string()), ..base_vacation() };
        assert!(vacation_in_date_range(&v, "2026-07-31"));
        assert!(!vacation_in_date_range(&v, "2026-08-01"));
    }

    #[test]
    fn both_dates_form_closed_range() {
        let v = VacationResponder {
            start_date: Some("2026-07-01".to_string()),
            end_date: Some("2026-07-14".to_string()),
            ..base_vacation()
        };
        assert!(!vacation_in_date_range(&v, "2026-06-30"));
        assert!(vacation_in_date_range(&v, "2026-07-01"));
        assert!(vacation_in_date_range(&v, "2026-07-14"));
        assert!(!vacation_in_date_range(&v, "2026-07-15"));
    }
}
