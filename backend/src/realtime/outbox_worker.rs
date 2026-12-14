use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, Utc};
use dashmap::DashMap;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::config::AppConfig;
use crate::db;
use crate::db::outbox::OutboxEntry;
use crate::error::AppError;
use crate::imap::client::ImapClient;
use crate::mail_transport::MailTransport;
use crate::realtime::events::{EventBus, MailEvent};
use crate::routes::send::{self, SendCredentials, SendJob};
use crate::smtp::client::SmtpClient;
use crate::smtp::types::PgpSendParams;

/// How long a worker waits for a wake-up (enqueue/undo/retry) before
/// shutting itself down, when there's nothing scheduled to wait for.
/// A later `ensure_worker` call (next login, next enqueue) respawns it.
const WORKER_IDLE_TIMEOUT_SECS: u64 = 600;

/// Failed sends are retried with exponential backoff up to this many times
/// before the entry is marked permanently `failed` and left for the user
/// to retry manually from the Outbox view.
const MAX_ATTEMPTS: i64 = 5;

fn now_iso() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Exponential backoff: 30s, 60s, 120s, 240s, 480s, capped at 30 minutes.
fn backoff_duration(attempt_count: i64) -> Duration {
    let secs = 30_u64.saturating_mul(1_u64 << attempt_count.clamp(0, 6) as u32);
    Duration::from_secs(secs.min(1800))
}

/// Parses timestamps in the app's own `now_iso()`/`send_after` format
/// (`"%Y-%m-%dT%H:%M:%SZ"`, always UTC). Must use `NaiveDateTime`, not
/// `DateTime::parse_from_str` — the trailing `Z` here is a literal
/// character, not a `%z`/`%Z` offset specifier, so `DateTime::parse_from_str`
/// has no offset to construct a `FixedOffset` from and always fails.
fn parse_iso(ts: &str) -> Option<DateTime<Utc>> {
    NaiveDateTime::parse_from_str(ts, "%Y-%m-%dT%H:%M:%SZ")
        .ok()
        .map(|naive| naive.and_utc())
}

/// Owns exactly one background outbox-draining worker per user, mirroring
/// `SyncWorkerManager`'s shape. Credentials are captured once when a
/// worker is first spawned and held only in that task's memory for its
/// lifetime — never persisted. If the process restarts, scheduled entries
/// stay in the DB untouched and simply wait for the next `ensure_worker`
/// call (the user's next login, their next enqueue, or — for mail scheduled
/// with "Send later" — the background watch's check right after startup and
/// every minute, which uses its stored login) to resume.
/// A running worker's bell (to poke it) and its `JoinHandle` (to check
/// whether it's still alive). Held together in one map entry so
/// check-then-spawn is a single atomic operation per user — splitting this
/// into two maps let two concurrent `ensure_worker` calls both see "no
/// worker" and both spawn, with the second silently orphaning the first.
struct Worker {
    bell: Arc<Notify>,
    handle: JoinHandle<()>,
    /// Read before each batch of sends, so `update_password` reaches a
    /// running worker without interrupting a send in progress.
    creds: Arc<RwLock<SendCredentials>>,
}

pub struct OutboxWorkerManager {
    config: Arc<AppConfig>,
    imap_client: Arc<dyn ImapClient>,
    smtp_client: Arc<dyn SmtpClient>,
    transport: Arc<MailTransport>,
    event_bus: Arc<EventBus>,
    db_pool_manager: Arc<db::pool::DbPoolManager>,
    workers: DashMap<String, Worker>,
}

impl OutboxWorkerManager {
    pub fn new(
        config: Arc<AppConfig>,
        imap_client: Arc<dyn ImapClient>,
        smtp_client: Arc<dyn SmtpClient>,
        transport: Arc<MailTransport>,
        event_bus: Arc<EventBus>,
        db_pool_manager: Arc<db::pool::DbPoolManager>,
    ) -> Self {
        Self {
            config,
            imap_client,
            smtp_client,
            transport,
            event_bus,
            db_pool_manager,
            workers: DashMap::new(),
        }
    }

    /// Ensure an outbox worker is running for this user, spawning one with
    /// the given credentials if none is running. If a worker is already
    /// running, the credentials passed here are ignored (the running
    /// worker keeps whatever it was spawned with) — call this again after
    /// login to guarantee a worker with fresh credentials exists.
    pub fn ensure_worker(&self, login: SendCredentials) -> Arc<Notify> {
        let user_hash = login.user_hash.clone();
        use dashmap::mapref::entry::Entry;

        // Holds this shard's lock for the whole check-then-spawn, so two
        // concurrent callers for the same user can't both decide to spawn.
        match self.workers.entry(user_hash.clone()) {
            Entry::Occupied(occupied) if !occupied.get().handle.is_finished() => {
                tracing::debug!(user_hash = %user_hash, "Outbox worker: reusing existing worker");
                occupied.get().bell.clone()
            }
            // Shut down (see `crate::users::shutdown`): a bell nobody listens to.
            _ if self.db_pool_manager.gate().is_closed(&user_hash) => Arc::new(Notify::new()),
            entry => {
                tracing::debug!(user_hash = %user_hash, "Outbox worker: spawning new worker");
                let bell = Arc::new(Notify::new());

                let worker_bell = bell.clone();
                let creds = Arc::new(RwLock::new(login));
                let worker_creds = creds.clone();
                let deps = OutboxDeps {
                    config: self.config.clone(),
                    imap_client: self.imap_client.clone(),
                    smtp_client: self.smtp_client.clone(),
                    transport: self.transport.clone(),
                    event_bus: self.event_bus.clone(),
                    db_pool_manager: self.db_pool_manager.clone(),
                };
                let handle = tokio::spawn(async move {
                    worker_loop(worker_creds, deps, worker_bell).await;
                });

                match entry {
                    Entry::Occupied(mut occupied) => { occupied.insert(Worker { bell: bell.clone(), handle, creds }); }
                    Entry::Vacant(vacant) => { vacant.insert(Worker { bell: bell.clone(), handle, creds }); }
                }

                bell
            }
        }
    }

    /// Stop the user's worker (aborted at its next await). Returns the task,
    /// to wait for it.
    pub fn stop(&self, user_hash: &str) -> Option<JoinHandle<()>> {
        let (_, worker) = self.workers.remove(user_hash)?;
        worker.handle.abort();
        Some(worker.handle)
    }

    /// Whether a worker is running for the user.
    #[cfg(test)]
    pub fn is_running(&self, user_hash: &str) -> bool {
        self.workers.get(user_hash).is_some_and(|w| !w.handle.is_finished())
    }

    /// Hand a running worker the user's new password (after a password
    /// change). Sends already in progress finish with the old one.
    pub fn update_password(&self, user_hash: &str, password: &str) {
        if let Some(worker) = self.workers.get(user_hash) {
            worker.creds.write().unwrap_or_else(|e| e.into_inner()).password = password.to_string();
        }
    }
}

/// Long-lived services an outbox worker's cycle needs, bundled so
/// `worker_loop` and `process_entry` take one param instead of threading
/// each `Arc` through separately.
#[derive(Clone)]
struct OutboxDeps {
    config: Arc<AppConfig>,
    imap_client: Arc<dyn ImapClient>,
    smtp_client: Arc<dyn SmtpClient>,
    transport: Arc<MailTransport>,
    event_bus: Arc<EventBus>,
    db_pool_manager: Arc<db::pool::DbPoolManager>,
}

async fn worker_loop(shared_creds: Arc<RwLock<SendCredentials>>, deps: OutboxDeps, bell: Arc<Notify>) {
    let user_hash = shared_creds.read().unwrap_or_else(|e| e.into_inner()).user_hash.clone();
    let db_pool_manager = deps.db_pool_manager.clone();
    loop {
        let due_result = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::outbox::list_due(conn, &now_iso())
        })
        .await;

        let due = match due_result {
            Ok(due) => due,
            Err(e) => {
                tracing::warn!(user_hash = %user_hash, error = %e, "Outbox worker: failed to open DB, retrying after idle timeout");
                tokio::time::sleep(Duration::from_secs(WORKER_IDLE_TIMEOUT_SECS)).await;
                continue;
            }
        };

        tracing::debug!(user_hash = %user_hash, due_count = due.len(), "Outbox worker: tick");

        let creds = shared_creds.read().unwrap_or_else(|e| e.into_inner()).clone();
        for entry in due {
            // Stopping: what is not yet sending goes at the next start.
            if crate::shutdown::is_requested() {
                return;
            }
            let _busy = crate::shutdown::busy();
            process_entry(&entry, &creds, &deps).await;
        }

        let next_deadline_result = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::outbox::next_send_after(conn)
        })
        .await;

        let next_deadline = match next_deadline_result {
            Ok(deadline) => deadline,
            Err(e) => {
                tracing::warn!(user_hash = %user_hash, error = %e, "Outbox worker: failed to query next send_after, retrying after idle timeout");
                tokio::time::sleep(Duration::from_secs(WORKER_IDLE_TIMEOUT_SECS)).await;
                continue;
            }
        };

        tracing::debug!(user_hash = %user_hash, next_deadline = ?next_deadline, "Outbox worker: next_deadline computed");

        match next_deadline.as_deref().and_then(parse_iso) {
            Some(deadline) => {
                let wait = (deadline - Utc::now()).to_std().unwrap_or(Duration::ZERO);
                tracing::debug!(user_hash = %user_hash, deadline = %deadline, wait_secs = wait.as_secs(), "Outbox worker: sleeping until next due entry");
                tokio::select! {
                    _ = bell.notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                }
            }
            None => {
                tokio::select! {
                    _ = bell.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(WORKER_IDLE_TIMEOUT_SECS)) => {
                        tracing::debug!(user_hash = %user_hash, "Outbox worker idle timeout, shutting down");
                        return;
                    }
                }
            }
        }
    }
}

async fn process_entry(entry: &OutboxEntry, creds: &SendCredentials, deps: &OutboxDeps) {
    let user_hash = creds.user_hash.as_str();
    let OutboxDeps { config, imap_client, smtp_client, transport, event_bus, db_pool_manager } = deps;
    tracing::debug!(id = %entry.id, user_hash = %user_hash, attempt = entry.attempt_count + 1, "Outbox worker: attempting send");

    let mark_sending_result = db::pool::with_user_db(db_pool_manager, user_hash, {
        let id = entry.id.clone();
        move |conn| db::outbox::mark_sending(conn, &id)
    })
    .await;
    // Not claimed: cancelled, or replaced by sending its draft again.
    if !matches!(mark_sending_result, Ok(true)) {
        return;
    }

    event_bus
        .publish(user_hash, MailEvent::OutboxStateChanged {
            id: entry.id.clone(),
            state: "sending".to_string(),
            fail_reason: None,
        })
        .await;

    // OpenPGP settings that no longer parse fail the send: without them the
    // message would go out unencrypted and unsigned.
    let pgp: Result<Option<PgpSendParams>, AppError> = match &entry.pgp_json {
        Some(json) => serde_json::from_str(json)
            .map(Some)
            .map_err(|_| AppError::BadRequest("The OpenPGP settings of this message cannot be read".to_string())),
        None => Ok(None),
    };

    let result = match pgp {
        Ok(pgp) => {
            let job = SendJob {
                // Entries queued before recipients were cleaned at enqueue time.
                to: entry.to_addrs.iter().map(|a| crate::routes::send::clean_recipient(a)).collect(),
                cc: entry.cc_addrs.iter().map(|a| crate::routes::send::clean_recipient(a)).collect(),
                bcc: entry.bcc_addrs.iter().map(|a| crate::routes::send::clean_recipient(a)).collect(),
                subject: entry.subject.clone(),
                text_body: entry.text_body.clone(),
                html_body: entry.html_body.clone(),
                in_reply_to: entry.in_reply_to.clone(),
                references: entry.references_hdr.clone(),
                draft_id: entry.draft_id.clone(),
                from_identity_id: entry.from_identity_id,
                pgp,
                calendar: None,
            };
            send::send_and_keep(config, transport, smtp_client, imap_client, db_pool_manager, creds, job).await
        }
        Err(e) => Err(e),
    };

    match result {
        Ok(send::Sent { message_id, copy }) => {
            let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
                let id = entry.id.clone();
                let thread = db::messages::compute_thread_id(Some(&message_id), entry.in_reply_to.as_deref(), entry.references_hdr.as_deref());
                move |conn| {
                    // A follow-up reminder chosen in Compose counts from now,
                    // about the copy in the Sent folder.
                    if let Err(e) = db::follow_up::attach_sent(conn, &id, &message_id, thread.as_deref(), chrono::Utc::now().timestamp(), copy.as_ref()) {
                        tracing::warn!(error = %e, "Follow-up: could not start the reminder");
                    }
                    db::outbox::delete(conn, &id)
                }
            })
            .await;
            event_bus
                .publish(user_hash, MailEvent::OutboxStateChanged {
                    id: entry.id.clone(),
                    state: "sent".to_string(),
                    fail_reason: None,
                })
                .await;
        }
        Err(e) if send::is_retryable(&e) && entry.attempt_count + 1 < MAX_ATTEMPTS => {
            let reason = e.to_string();
            let next = Utc::now() + chrono::Duration::from_std(backoff_duration(entry.attempt_count)).unwrap_or_default();
            let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
                let id = entry.id.clone();
                let next_str = next.format("%Y-%m-%dT%H:%M:%SZ").to_string();
                let reason = reason.clone();
                move |conn| db::outbox::mark_retry(conn, &id, &next_str, &reason)
            })
            .await;
            tracing::warn!(id = %entry.id, error = %reason, attempt = entry.attempt_count + 1, "Outbox send failed, will retry");
        }
        Err(e) => {
            let reason = e.to_string();
            let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
                let id = entry.id.clone();
                let reason = reason.clone();
                move |conn| db::outbox::mark_failed(conn, &id, &reason)
            })
            .await;
            tracing::warn!(id = %entry.id, error = %reason, "Outbox send permanently failed");
            event_bus
                .publish(user_hash, MailEvent::OutboxStateChanged {
                    id: entry.id.clone(),
                    state: "failed".to_string(),
                    fail_reason: Some(reason),
                })
                .await;
        }
    }
}

#[cfg(test)]
mod identity_transport_tests {
    use super::*;
    use crate::db::outbox::NewOutboxEntry;
    use crate::smtp::client::mock::MockSmtpClient;

    const USER: &str = "cafe01";

    struct Env {
        _tmp: tempfile::TempDir,
        deps: OutboxDeps,
        smtp: Arc<MockSmtpClient>,
    }

    fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
        let config: AppConfig = figment::Figment::new()
            .merge(("imap_host", "imap.local"))
            .merge(("smtp_host", "smtp.local"))
            .merge(("data_dir", dir.clone()))
            // No DNS in tests.
            .merge(("fetch_allow_private_hosts", true))
            .extract()
            .unwrap();
        let smtp = Arc::new(MockSmtpClient::new());
        let deps = OutboxDeps {
            config: Arc::new(config),
            imap_client: Arc::new(crate::imap::client::mock::MockImapClient::new()),
            smtp_client: smtp.clone(),
            transport: Arc::new(MailTransport {
                imap_connector: async_native_tls::TlsConnector::new(),
                imap_connect_host: "127.0.0.1".into(),
                smtp_connect_host: "127.0.0.1".into(),
                smtp_tls_params: None,
                imap_host: None,
                smtp_host: None,
            }),
            event_bus: Arc::new(EventBus::new()),
            db_pool_manager: Arc::new(db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10)),
        };
        Env { _tmp: tmp, deps, smtp }
    }

    /// An identity sending through a Mailgun-like relay.
    async fn relayed_identity(e: &Env) -> i64 {
        db::pool::with_user_db(&e.deps.db_pool_manager, USER, |c| {
            c.execute("INSERT INTO identities (display_name, email) VALUES ('Anna', 'anna@company.example')", []).unwrap();
            let id = c.last_insert_rowid();
            let input = crate::smtp::identity::Input {
                mode: "custom".into(),
                account_id: None,
                host: "smtp.eu.mailgun.org".into(),
                port: 587,
                security: "starttls".into(),
                username: "postmaster@company.example".into(),
                password: Some("mg".into()),
            };
            let s = crate::smtp::identity::settings_from(&input, None, None, USER, id).map_err(|e| e.to_string())?;
            crate::smtp::identity::set(c, id, s.as_ref())?;
            Ok(id)
        })
        .await
        .unwrap()
    }

    async fn scheduled(e: &Env, from_identity_id: Option<i64>) -> OutboxEntry {
        scheduled_for(e, USER, from_identity_id).await
    }

    async fn scheduled_for(e: &Env, user: &str, from_identity_id: Option<i64>) -> OutboxEntry {
        db::pool::with_user_db(&e.deps.db_pool_manager, user, move |c| {
            let to = vec!["kund@example.com".to_string()];
            db::outbox::enqueue(
                c,
                &NewOutboxEntry {
                    id: &uuid::Uuid::new_v4().to_string(),
                    draft_id: None,
                    to_addrs: &to,
                    cc_addrs: &[],
                    bcc_addrs: &[],
                    subject: "Offert",
                    text_body: "Hej",
                    html_body: None,
                    in_reply_to: None,
                    references_hdr: None,
                    from_identity_id,
                    pgp_json: None,
                    send_after: "2026-01-01T00:00:00Z",
                    scheduled: true,
                },
            )
        })
        .await
        .unwrap()
    }

    fn creds() -> SendCredentials {
        SendCredentials {
            user_hash: USER.into(),
            email: "bob@family.example".into(),
            password: "own".into(),
            imap: crate::auth::session::ServerEndpoint { host: "imap.local".into(), port: 993, tls: true },
            smtp: None,
        }
    }

    #[tokio::test]
    async fn scheduled_mail_goes_through_its_identity_server() {
        let e = env();
        let id = relayed_identity(&e).await;
        let entry = scheduled(&e, Some(id)).await;
        process_entry(&entry, &creds(), &e.deps).await;
        let used = e.smtp.used.lock().unwrap().clone();
        assert_eq!(used, vec![("smtp.eu.mailgun.org".to_string(), 587, "postmaster@company.example".to_string(), false)]);
        assert!(e.smtp.last_sent().unwrap().from.contains("anna@company.example"));
        let left = db::pool::with_user_db(&e.deps.db_pool_manager, USER, move |c| db::outbox::get(c, &entry.id)).await.unwrap();
        assert!(left.is_none(), "sent and removed from the outbox");
    }

    #[tokio::test]
    async fn a_send_rings_the_sync_to_cache_the_sent_copy() {
        let e = env();
        // Its own user: the bells are shared by every test in the process.
        let user = "cafe02";
        crate::auth::user_data::provision_user_data(&e.deps.config.data_dir, user).unwrap();
        let mut events = e.deps.event_bus.subscribe(user).await;
        let bell = crate::realtime::worker::test_bell(user);
        let entry = scheduled_for(&e, user, None).await;
        process_entry(&entry, &SendCredentials { user_hash: user.into(), ..creds() }, &e.deps).await;
        tokio::time::timeout(Duration::from_secs(1), bell.notified()).await.expect("the sync worker was rung");
        let mut states = Vec::new();
        while let Ok(MailEvent::OutboxStateChanged { state, .. }) = events.try_recv() {
            states.push(state);
        }
        assert_eq!(states, ["sending", "sent"]);
    }

    #[tokio::test]
    async fn other_mail_uses_the_default_server() {
        let e = env();
        relayed_identity(&e).await;
        let entry = scheduled(&e, None).await;
        process_entry(&entry, &creds(), &e.deps).await;
        assert_eq!(e.smtp.used.lock().unwrap()[0], ("smtp.local".to_string(), 587, "bob@family.example".to_string(), false));
    }

    #[tokio::test]
    async fn a_rejected_login_fails_the_entry_with_the_auth_code() {
        let mut e = env();
        let smtp = Arc::new(MockSmtpClient::new().with_error(crate::smtp::error::SmtpError::AuthenticationFailed));
        e.deps.smtp_client = smtp;
        let id = relayed_identity(&e).await;
        let entry = scheduled(&e, Some(id)).await;
        process_entry(&entry, &creds(), &e.deps).await;
        let left = db::pool::with_user_db(&e.deps.db_pool_manager, USER, move |c| db::outbox::get(c, &entry.id)).await.unwrap().unwrap();
        assert_eq!(left.state, "failed");
    }

    #[tokio::test]
    async fn openpgp_settings_that_cannot_be_read_fail_the_entry_and_nothing_goes_out() {
        let e = env();
        let mut entry = scheduled(&e, None).await;
        entry.pgp_json = Some(r#"{"mode":"seal","micalg":"pgp-sha256"}"#.into());
        process_entry(&entry, &creds(), &e.deps).await;
        assert!(e.smtp.last_sent().is_none(), "not sent without OpenPGP");
        let left = db::pool::with_user_db(&e.deps.db_pool_manager, USER, move |c| db::outbox::get(c, &entry.id)).await.unwrap().unwrap();
        assert_eq!(left.state, "failed");
    }

    #[tokio::test]
    async fn openpgp_settings_queued_before_signed_part_still_go_out_with_them() {
        let e = env();
        let mut entry = scheduled(&e, None).await;
        entry.pgp_json = Some(r#"{"mode":"encrypt","signature":null,"ciphertext":"-----BEGIN PGP MESSAGE-----","micalg":"pgp-sha256"}"#.into());
        process_entry(&entry, &creds(), &e.deps).await;
        let pgp = e.smtp.last_sent().unwrap().pgp.expect("sent with its OpenPGP settings");
        assert_eq!(pgp.mode, crate::smtp::types::PgpMode::Encrypt);
    }

    /// A draft with an attachment whose file is gone: only a send that reads
    /// the attachments fails on it.
    async fn with_missing_attachment(e: &Env, mut entry: OutboxEntry) -> OutboxEntry {
        let draft = uuid::Uuid::new_v4().to_string();
        db::pool::with_user_db(&e.deps.db_pool_manager, USER, {
            let draft = draft.clone();
            move |c| db::drafts::add_draft_attachment(c, "att1", &draft, "Bericht.pdf", "application/pdf", 8, "/nonexistent/Bericht.pdf")
        })
        .await
        .unwrap();
        entry.draft_id = Some(draft);
        entry
    }

    #[tokio::test]
    async fn an_openpgp_send_does_not_read_the_attachments() {
        let e = env();
        let mut entry = with_missing_attachment(&e, scheduled(&e, None).await).await;
        entry.pgp_json = Some(r#"{"mode":"encrypt","signature":null,"ciphertext":"-----BEGIN PGP MESSAGE-----","micalg":"pgp-sha256"}"#.into());
        process_entry(&entry, &creds(), &e.deps).await;
        let sent = e.smtp.last_sent().expect("sent without reading the attachment file");
        assert!(sent.attachments.is_empty());

        // Without OpenPGP the same draft is read, and fails on the missing file.
        let e = env();
        let entry = with_missing_attachment(&e, scheduled(&e, None).await).await;
        process_entry(&entry, &creds(), &e.deps).await;
        assert!(e.smtp.last_sent().is_none());
        let left = db::pool::with_user_db(&e.deps.db_pool_manager, USER, move |c| db::outbox::get(c, &entry.id)).await.unwrap().unwrap();
        assert_eq!(left.state, "failed");
        assert!(left.fail_reason.as_deref().unwrap_or("").contains("Failed to read attachment file"), "{:?}", left.fail_reason);
    }
}
