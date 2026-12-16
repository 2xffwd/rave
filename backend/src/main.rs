#![forbid(clippy::too_many_arguments)]

mod calendar;
mod config;
mod contacts;
mod dav;
mod csp;
mod data_lock;
mod demo;
mod error;
mod extra_ca;
mod db;
mod fetch;
mod files;
mod files_import;
mod follow_up;
mod filter_suggest;
mod email_theme;
mod folder_cipher;
mod folder_kind;
mod auto_empty;
mod healthcheck;
mod image_proxy;
mod immich;
mod avatars;
mod inline_parts;
mod internal_stats;
mod imap;
mod imap_utf7;
mod tag_jobs;
mod bulk_jobs;
mod tag_keywords;
mod link_proxy;
mod mail_transport;
mod mfa;
mod mute;
mod notebook;
mod net_guard;
mod ocr;
mod office_preview;
mod sieve;
mod smtp;
mod auth;
mod body_cache;
mod realtime;
mod remote_images;
mod routes;
mod search;
mod sender_trust;
mod secret_box;
mod snippet;
mod unsubscribe;
mod users;
mod mcp;
mod log_filter;
#[cfg(feature = "matrix")]
mod matrix;
mod shutdown;
mod snooze;
mod tasks;
mod unread_badge;
mod native_push;
mod push_images;
mod web_push;
mod webhooks;
mod webdav;
#[cfg(test)]
mod test_support;

use std::future::IntoFuture;
use std::sync::Arc;
use std::time::Duration;

use config::AppConfig;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

use crate::auth::session::SessionStore;
use crate::imap::client::RealImapClient;
use crate::mail_transport::MailTransport;
use crate::mfa::crypto::MfaCrypto;
use crate::mfa::passkey::PasskeyService;
use crate::routes::AppServices;
use crate::smtp::client::RealSmtpClient;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `rav-email-server ocr-worker ...`: one file on stdin, its text on
    // stdout (ocr/worker.rs). Started by the server itself with resource
    // limits; it runs before (and without) the async runtime, on one thread.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("ocr-worker") {
        std::process::exit(ocr::worker::run(&args[2..]));
    }
    server_main()
}

#[tokio::main]
async fn server_main() -> Result<(), Box<dyn std::error::Error>> {
    // `rav-email-server user-dir <login>` prints the user's data directory
    // (DATA_DIR/<hash of the login>) and exits; used by deploy/stack/rave-stack
    // to export or remove one user's data.
    let args: Vec<String> = std::env::args().collect();
    // `rav-email-server healthcheck`: exit 0 when this host's server answers
    // /api/health (the image's HEALTHCHECK, Podman Quadlet's HealthCmd=).
    if args.get(1).map(String::as_str) == Some("healthcheck") {
        std::process::exit(healthcheck::run().await);
    }
    // `rav-email-server user-directory passwd-file <path>` is the built-in
    // user directory helper (users/directory.rs): one JSON request on stdin.
    if args.get(1).map(String::as_str) == Some("user-directory") {
        std::process::exit(users::directory::run_cli(&args[2..]));
    }
    // `rav-email-server server-db forget|pending|restore|purged ...`: what
    // rave-stack deluser, list, restore and purge need from DATA_DIR/server.sqlite.
    if args.get(1).map(String::as_str) == Some("server-db") {
        let config = AppConfig::load()?;
        config.check_login_case()?;
        std::process::exit(users::server_db_cli(&config, &args[2..]).await);
    }
    // `rav-email-server user-reset-mail <login>`: forget the cached mail and
    // search index when the login's mailbox behind the server changed.
    if args.get(1).map(String::as_str) == Some("user-reset-mail") {
        let config = AppConfig::load()?;
        config.check_login_case()?;
        std::process::exit(users::mail_reset::reset_mail_cli(&config, &args[2..]).await);
    }
    // `rav-email-server files-move`: with Rave stopped (it holds
    // DATA_DIR/rave.lock), move every user's files from DATA_DIR/<user>/files
    // to FILES_DIR/<user> (files::relocate).
    if args.get(1).map(String::as_str) == Some("files-move") {
        let config = AppConfig::load()?;
        std::process::exit(files::relocate::cli(&config).await);
    }
    if args.get(1).map(String::as_str) == Some("user-dir") {
        let Some(login) = args.get(2).filter(|l| !l.is_empty()) else {
            eprintln!("usage: rav-email-server user-dir <login>");
            std::process::exit(2);
        };
        let config = AppConfig::load()?;
        config.check_login_case()?;
        // As sign-in to the configured server finds it (users::login_case).
        let server_db = db::server::ServerDb::open(&config.data_dir)?;
        match users::login_case::user_dir(&config, &server_db, login).await {
            Ok(dir) => println!("{}", dir.display()),
            Err(e) => {
                eprintln!("user-dir: {e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    // `rav-email-server user-dirs <login>`: every data directory on disk that
    // could be the login's (another spelling's too), one per line; removing a
    // user (rave-stack / rave-admin deluser and purge) removes them all.
    if args.get(1).map(String::as_str) == Some("user-dirs") {
        let Some(login) = args.get(2).map(|l| l.trim()).filter(|l| !l.is_empty()) else {
            eprintln!("usage: rav-email-server user-dirs <login>");
            std::process::exit(2);
        };
        let config = AppConfig::load()?;
        config.check_login_case()?;
        let server_db = db::server::ServerDb::open(&config.data_dir)?;
        match users::login_case::existing_dirs(&config, &server_db, login).await {
            Ok(dirs) => {
                for d in dirs {
                    println!("{}", std::path::Path::new(&config.data_dir).join(d).display());
                }
            }
            Err(e) => {
                eprintln!("user-dirs: {e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    // Structured JSON logging. RUST_LOG (default INFO), with the chat SDK's
    // crates at WARN unless RUST_LOG names them (log_filter.rs).
    let filter = EnvFilter::try_new(log_filter::log_filter(std::env::var("RUST_LOG").ok().as_deref()))
        .unwrap_or_else(|_| EnvFilter::new(log_filter::log_filter(None)));
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().json())
        .init();

    // SIGTERM / SIGINT from here on start a graceful shutdown (see shutdown.rs)
    // instead of killing the process; in a container the binary is PID 1,
    // which the kernel gives no default handling, so without this
    // `docker stop` / `podman stop` waited for the SIGKILL.
    let signal = shutdown::listen()?;
    tokio::spawn(async move {
        let name = signal.await;
        tracing::info!(signal = name, "Shutting down");
        shutdown::global().begin();
    });

    // Load configuration via figment (serde defaults + env vars).
    let config = Arc::new(AppConfig::load()?);
    config.check_login_case()?;
    config.check_custom_servers()?;
    config.check_demo()?;
    config.check_cookie_secure()?;
    // Held while the server runs: `files-move` refuses beside it.
    data_lock::hold_for_server(&config.data_dir).await?;
    config.check_files_dir()?;
    {
        // What deletions and a files-move that stopped half-way left behind.
        let (data, files) = (std::path::PathBuf::from(&config.data_dir), config.files_dir().map(std::path::PathBuf::from));
        tokio::task::spawn_blocking(move || {
            let n = users::shutdown::sweep_leftovers(&data, files.as_deref());
            if n > 0 {
                tracing::info!(dirs = n, "Removed what deletions or a files-move left half-done");
            }
        });
    }
    routes::log_cookie_mode(&config);
    mcp::oauth::log_at_start(&config);
    // The administrator made on the first-run page, if any (routes::setup).
    routes::setup::load(&config);
    if config.demo.mode {
        tracing::warn!(user = ?config.demo.user, "DEMO_MODE: public demo, uploads, other servers and account changes are refused");
    }

    // In locked mode IMAP_HOST must be set - there is no fallback at login time.
    if !config.allow_custom_mail_servers && config.imap_host.is_none() {
        return Err(
            "ALLOW_CUSTOM_MAIL_SERVERS is false but IMAP_HOST is not set. \
             Set IMAP_HOST or enable custom mail servers."
                .into(),
        );
    }

    // Create the in-memory session store with the configured timeout, optionally
    // backed by encrypted files so sessions survive a restart.
    let mut session_store = SessionStore::new(Duration::from_secs(config.session_timeout_hours * 3600));
    if config.session_persist {
        let dir = std::path::Path::new(&config.data_dir).join("sessions");
        session_store = session_store.with_persistence(crate::auth::session_persist::SessionPersist::new(dir)?);
        tracing::info!("Session persistence enabled");
    }
    let store = Arc::new(session_store);

    // Spawn a background task that periodically purges expired sessions.
    {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(300));
            loop {
                interval.tick().await;
                store.purge_expired();
                // Logins kept for fetching go with the last session, also a timed-out one.
                if let Some(fetch) = fetch::global() {
                    fetch.retain_sessions(|user| store.has_user_sessions(user));
                }
                tracing::debug!("Purged expired sessions");
            }
        });
    }

    // TLS_CA_CERT_PATH for other accounts and identity SMTP servers, and the
    // ports identities may send through (FETCH_SMTP_ALLOWED_PORTS).
    extra_ca::init(config.tls_ca_cert_path.as_deref());
    smtp::identity::set_allowed_ports(config::FetchSmtpConfig::load()?.allowed_ports());

    // Build transport config once: cert loading, TLS connector, connect addresses.
    let transport = Arc::new(MailTransport::from_config(&config));

    // Create the IMAP and SMTP clients for production use.
    let imap_client: Arc<dyn imap::client::ImapClient> = Arc::new(RealImapClient::new(Arc::clone(&transport)));
    // In the demo, mail never leaves: the sink delivers to the demo's own domain only.
    let smtp_client: Arc<dyn smtp::client::SmtpClient> =
        if config.demo.mode { Arc::new(demo::DemoSink::new(&config)) } else { Arc::new(RealSmtpClient) };

    // Shared HTTP client for rspamd and any other outbound HTTP calls.
    let http_client = Arc::new(
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("HTTP client should build"),
    );

    // Attachment text for the search index: Rave's own readers, the
    // built-in OCR and, optionally, Tika (TIKA_URL).
    search::extract::init(&config);
    // HEIC/HEIF thumbnails and previews, decoded by the OCR worker.
    ocr::render::init(&config);
    auth::app_tokens::set_webdav_idle_days(config.files_webdav_idle_days);
    match ocr::video::ffmpeg_path() {
        Some(p) => tracing::info!(ffmpeg = %p.display(), "Video thumbnails in Files"),
        None => tracing::info!("Video thumbnails in Files are off: ffmpeg is not installed"),
    }

    // Build the per-user SQLite connection pool manager and spawn its idle
    // eviction sweep.
    let db_pool_manager = Arc::new(db::pool::DbPoolManager::new(
        config.data_dir.clone(),
        config.db_pool_max_connections_per_user,
        Duration::from_secs(config.db_pool_idle_timeout_secs),
        config.db_pool_max_users,
    ));
    Arc::clone(&db_pool_manager).spawn_eviction_sweep();
    internal_stats::spawn_flusher(Arc::clone(&db_pool_manager));

    // The server database (users, administrators' log), migrated now.
    let server_db = Arc::new(db::server::ServerDb::open(&config.data_dir)?);
    // The built-in OCR's languages, from the users' interface languages
    // (unless OCR_LANGS sets them), before any attachment is read.
    if let Some(ocr) = search::extract::global().and_then(|x| x.ocr.clone()) {
        ocr::langs::start(ocr, server_db.clone(), db_pool_manager.clone(), config.data_dir.clone()).await;
    }
    // Disabled users stay disabled across a restart: before anything starts work for them.
    let (disabled, must_change) = users::load_flags(&server_db, &db_pool_manager).await?;
    tracing::info!(disabled, must_change, "User flags loaded from the server database");
    // Data directories from before the server database recorded sign-ins:
    // their logins, so sign-in finds them for every spelling (users::login_case).
    match users::login_case::backfill_logins(&config.data_dir, &server_db).await {
        Ok((recorded, unknown)) => {
            if recorded > 0 {
                tracing::info!(recorded, "Logins of older data directories recorded in the server database");
            }
            if !unknown.is_empty() {
                tracing::warn!(
                    count = unknown.len(),
                    directories = ?unknown,
                    "Data directories whose login is unknown (no identity names it): another spelling of that \
                     login would get a new directory; `rav-email-server user-dir <login>` shows which one sign-in uses"
                );
            }
        }
        Err(e) => tracing::error!(error = %e, "Could not look for the logins of older data directories"),
    }
    // Once: tokens of directories that another mail server could reach.
    match users::login_case::revoke_custom_server_tokens(&server_db).await {
        Ok(Some((dirs, revoked))) if revoked > 0 => tracing::warn!(
            revoked,
            directories = ?dirs,
            "App and AI agent tokens of data directories used with another mail server than IMAP_HOST revoked \
             (they could be reached from another port of that server's host); their owners make new ones"
        ),
        Ok(_) => {}
        Err(e) => tracing::error!(error = %e, "Could not revoke the tokens of custom mail server directories"),
    }
    // Once per classifier version, in the background: cached email themes are
    // cleared, so mail is classified again by the current classifier when opened.
    {
        let (server_db, db_pool_manager, data_dir) = (server_db.clone(), db_pool_manager.clone(), config.data_dir.clone());
        tokio::spawn(async move {
            match db::messages::reclassify_email_themes(&server_db, &db_pool_manager, &data_dir).await {
                Ok(Some(cleared)) => tracing::info!(
                    cleared,
                    marker = db::messages::EMAIL_THEME_MARKER,
                    "Cached email themes cleared; mail is classified again when opened"
                ),
                Ok(None) => {}
                Err(e) => tracing::error!(error = %e, "Could not clear cached email themes"),
            }
        });
    }
    // Deleted users' mail is purged once their grace period is over (daily).
    if let Some(ctx) = users::deletion::PurgeCtx::new(config.clone(), server_db.clone(), db_pool_manager.clone()) {
        users::deletion::spawn(ctx);
        tracing::info!(grace_days = config.user_delete_grace_days, "Deleted users are purged after the grace period");
    }

    // Create the Tantivy search engine for full-text indexing. It shares the
    // pools' gate: a deleted user's index is not made again.
    let search_engine = Arc::new(
        search::engine::SearchEngine::new(std::path::PathBuf::from(&config.data_dir))
            .with_gate(db_pool_manager.gate().clone()),
    );

    // Message bodies outside the cache policy are dropped (they are in the
    // search index and on the IMAP server), and the disk space given back.
    body_cache::init(&config);
    body_cache::spawn_maintenance(Arc::clone(&db_pool_manager), config.data_dir.clone());

    // Sign in with Google / Microsoft: say so when it is only half set up.
    fetch::oauth::warn_incomplete(&config);

    // Google calendars, when an OAuth client is configured.
    if let Err(e) = calendar::google::init(&config) {
        tracing::warn!(error = %e, "Google calendars disabled");
    }

    // Pictures in notifications (signed paths the devices fetch, see push_images).
    if let Err(e) = push_images::init(&config.data_dir, Arc::clone(&db_pool_manager)) {
        tracing::warn!(error = %e, "Pictures in notifications disabled");
    }
    // Web Push: notifications while Rav is not open.
    if let Err(e) = web_push::init(&config.data_dir, config.push_subject.clone(), native_push::relay_url(&config), Arc::clone(&db_pool_manager)).await {
        tracing::warn!(error = %e, "Web Push disabled");
    }

    // Calendar reminders as push notifications.
    calendar::reminders::spawn(Arc::clone(&db_pool_manager));

    // Calendar subscriptions (ICS feeds), refreshed in the background (not in demo mode).
    if let Err(e) = calendar::subscriptions::init(&config, Arc::clone(&db_pool_manager)).await {
        tracing::warn!(error = %e, "Calendar subscriptions disabled");
    }
    // CalDAV accounts, synced in the background (not in demo mode); writable
    // where the server allows it.
    if let Err(e) = calendar::caldav_accounts::init(&config, Arc::clone(&db_pool_manager)).await {
        tracing::warn!(error = %e, "CalDAV accounts disabled");
    }

    // Immich servers browsed from Files (with FILES_ENABLED; not in demo mode).
    if let Err(e) = immich::init(&config) {
        tracing::warn!(error = %e, "Immich disabled");
    }

    // Outgoing webhooks (Settings → Webhooks; not in demo mode).
    if let Err(e) = webhooks::init(&config, Arc::clone(&db_pool_manager), Arc::clone(&server_db)).await {
        tracing::warn!(error = %e, "Webhooks disabled");
    }

    // Create the real-time event bus and IDLE manager.
    let event_bus = Arc::new(realtime::events::EventBus::new());
    let idle_manager = Arc::new(realtime::idle::IdleManager::new());
    let sync_worker_manager = Arc::new(realtime::worker::SyncWorkerManager::new(
        config.clone(),
        imap_client.clone(),
        event_bus.clone(),
        search_engine.clone(),
        smtp_client.clone(),
        transport.clone(),
        db_pool_manager.clone(),
    ));

    let outbox_worker_manager = Arc::new(realtime::outbox_worker::OutboxWorkerManager::new(
        config.clone(),
        imap_client.clone(),
        smtp_client.clone(),
        transport.clone(),
        event_bus.clone(),
        db_pool_manager.clone(),
    ));

    // Matrix chat (feature `matrix`): clients of users who connected an account.
    #[cfg(feature = "matrix")]
    matrix::media::set_db_pool(db_pool_manager.clone());
    #[cfg(feature = "matrix")]
    matrix::index::init(search_engine.clone(), db_pool_manager.clone());
    #[cfg(feature = "matrix")]
    if let Err(e) = matrix::init(&config.data_dir, event_bus.clone(), Arc::clone(&db_pool_manager), config.demo.mode).await {
        tracing::warn!(error = %e, "Matrix chat disabled");
    }

    // Keep watching mail for push notifications and the vacation responder,
    // and sending scheduled mail, while no Rav window is open.
    if !config.background_watch {
        tracing::info!("Background mail watch off (BACKGROUND_WATCH=false)");
    } else if let Err(e) = realtime::background::init(
        &config.data_dir,
        Duration::from_secs(config.session_timeout_hours * 3600),
        Arc::clone(&idle_manager),
        Arc::clone(&sync_worker_manager),
        Arc::clone(&outbox_worker_manager),
        transport.clone(),
        Arc::clone(&db_pool_manager),
    )
    .await
    {
        tracing::warn!(error = %e, "Background mail watch disabled");
    }

    // Sending through another server per identity: the key for custom SMTP passwords.
    if config.identity_smtp_enabled
        && let Err(e) = smtp::identity::init(&config.data_dir)
    {
        tracing::warn!(error = %e, "Identity SMTP passwords cannot be stored");
    }

    if config.identity_smtp_enabled {
        let (migrated, unreadable, failed) = smtp::identity::migrate_secrets(&db_pool_manager, &config.data_dir).await;
        tracing::info!(migrated, unreadable, failed, "Identity SMTP: stored passwords checked");
    }

    // Other accounts: fetch mail from the users' other IMAP accounts.
    let fetch_service = match fetch::init(&config, Arc::clone(&db_pool_manager), imap_client.clone()).await {
        Ok(svc) => svc,
        Err(e) => {
            tracing::warn!(error = %e, "Other accounts disabled");
            None
        }
    };

    // Outlook.com / Microsoft 365 calendars through Microsoft Graph, borrowing
    // the Microsoft accounts' sign-in (not in demo mode).
    if let Err(e) = calendar::graph_accounts::init(&config, Arc::clone(&db_pool_manager), fetch_service.clone()).await {
        tracing::warn!(error = %e, "Microsoft calendars disabled");
    }

    // Load or generate the MFA encryption key from the data directory.
    let mfa_crypto = Arc::new(MfaCrypto::from_data_dir(&config.data_dir)?);

    // If link proxy is enabled, load or generate the signing secret.
    let link_proxy_secret = if config.link_proxy_enabled {
        let secret = link_proxy::load_or_create_secret(&config.data_dir)?;
        Some(Arc::new(link_proxy::LinkProxySecret(secret)))
    } else {
        None
    };

    // Privacy image proxy (remote images in mail), with a daily prune of images
    // nobody has looked at for 60 days.
    // Sender images use the proxy's client and cache, also when remote images
    // in mail are not proxied.
    if config.image_proxy_enabled || config.avatars_enabled {
        let proxy = Arc::new(
            image_proxy::ImageProxy::new(&config.data_dir, config.image_prefetch_days)?
                .with_gate(db_pool_manager.gate().clone()),
        );
        if config.image_proxy_enabled {
            image_proxy::install(Arc::clone(&proxy));
        }
        if config.avatars_enabled {
            avatars::install(Arc::new(avatars::AvatarService::new(Arc::clone(&proxy))));
            tracing::info!("Sender images enabled");
        }
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(24 * 3600));
            loop {
                interval.tick().await;
                proxy.prune(Duration::from_secs(60 * 24 * 3600)).await;
            }
        });
        if config.image_proxy_enabled {
            tracing::info!(prefetch_days = config.image_prefetch_days, "Image proxy enabled");
        }
    }

    // Build the passkey service (disabled when RP_ID / RP_ORIGIN are not set).
    let passkey_service = Arc::new(PasskeyService::from_config(&config)?);

    // Spawn background task to purge stale pending ceremonies every 5 minutes.
    {
        let pk_svc = Arc::clone(&passkey_service);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
            loop {
                interval.tick().await;
                pk_svc.purge_stale();
            }
        });
    }

    // Build the application router with auth, session, and static file serving.
    // Office attachment previews (OFFICE_CONVERTER_URL).
    let office_preview = office_preview::OfficePreview::from_config(&config);
    if let Some(p) = &office_preview {
        p.spawn_age_sweep();
    }
    // Files (FILES_ENABLED): stray uploads, old versions and the trash.
    files::spawn_sweep(config.clone(), Arc::clone(&db_pool_manager));
    // Files sharing: old log entries and long-dead links.
    files::sharing::spawn_prune(config.clone(), Arc::clone(&server_db));
    // Files search: the text inside files, and reading what is not read yet.
    files::text::spawn(config.clone(), search_engine.clone(), Arc::clone(&db_pool_manager));
    // Notes (NOTES_ENABLED): old revisions and the notebook's trash.
    notebook::spawn_sweep(config.clone(), Arc::clone(&db_pool_manager), search_engine.clone());
    // Imports into Files (Google Drive, Takeout) that were running.
    files_import::spawn_resume(files_import::Env::new(config.clone(), Arc::clone(&db_pool_manager), Arc::clone(&server_db), Arc::clone(&event_bus)));

    let pools_at_exit = Arc::clone(&db_pool_manager);
    let admin: Arc<routes::admin::AdminState> = Default::default();
    // No users yet: the setup code for the first administrator, in the log.
    routes::setup::spawn_check(config.clone(), admin.clone());
    let app = routes::create_router(AppServices {
        config: config.clone(),
        transport,
        store,
        imap_client,
        smtp_client,
        http_client,
        search_engine,
        event_bus,
        idle_manager,
        sync_worker_manager,
        outbox_worker_manager,
        mfa_crypto,
        passkey_service,
        link_proxy_secret,
        draft_locks: Arc::new(routes::drafts::DraftLocks::new()),
        db_pool_manager,
        server_db,
        fetch: fetch_service,
        admin,
        office_preview,
        mcp: Default::default(),
    });

    // Bind to the configured host and port.
    let bind_addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;

    tracing::info!(
        host = %config.host,
        port = %config.port,
        static_dir = %config.static_dir,
        "rav-email server starting"
    );

    let started = std::time::Instant::now();
    let mut server = tokio::spawn(
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        // Stops accepting connections and waits for the open ones (WebSockets
        // close themselves on the same signal, see realtime::ws).
        .with_graceful_shutdown(shutdown::global().requested())
        .into_future(),
    );
    tokio::select! {
        result = &mut server => {
            // Ended without a signal: an accept error.
            result??;
            return Ok(());
        }
        _ = shutdown::global().requested() => {}
    }

    // Requests in flight and running sync cycles or sends get GRACE in all.
    let stop_started = std::time::Instant::now();
    match tokio::time::timeout(shutdown::GRACE, &mut server).await {
        Ok(_) => tracing::info!("HTTP connections closed"),
        Err(_) => tracing::warn!(grace_secs = shutdown::GRACE.as_secs(), "Connections still open at the end of the grace period, closed"),
    }
    let left = shutdown::GRACE.saturating_sub(stop_started.elapsed());
    if !shutdown::global().drained(left).await {
        tracing::warn!("Sync or send still running at the end of the grace period, stopped (it resumes at the next start)");
    }
    // The usage counts still in memory (crate::internal_stats).
    let _ = tokio::time::timeout(Duration::from_secs(1), internal_stats::flush_all(&pools_at_exit)).await;
    // Fold the WAL files back into the databases.
    let checkpointed = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || pools_at_exit.close_all()),
    )
    .await;
    tracing::info!(
        databases = checkpointed.ok().and_then(Result::ok).unwrap_or(0),
        stop_ms = stop_started.elapsed().as_millis() as u64,
        uptime_secs = started.elapsed().as_secs(),
        "rav-email server stopped"
    );
    // Not a return from main: the runtime would wait for blocking tasks
    // (IMAP sessions, indexing) that have no reason to finish.
    std::process::exit(0);
}
