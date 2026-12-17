use std::sync::Arc;

use axum::{Extension, Json};
use serde::Serialize;

use crate::config::AppConfig;

#[derive(Serialize)]
pub struct HealthResponse {
    pub status: String,
    /// Enabled optional capabilities on this server instance.
    pub capabilities: Vec<&'static str>,
    /// The push relay the Android app registers with (`NATIVE_PUSH_RELAY`);
    /// left out when native push is off. Public: the app reads it before sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_push_relay: Option<String>,
    /// The demo's "About Rave" link (`DEMO_HOME_URL`); only in demo mode,
    /// left out when not set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demo_home_url: Option<String>,
    /// Where the editors' bridge page is served (`OFFICE_EDITOR_URL`, the
    /// rave-office web origin); left out without it. Its origin is in the
    /// CSP's `frame-src` of every page anyway.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub office_editor_url: Option<String>,
}

/// Handler for `GET /api/health`.
///
/// Returns `200 OK` with server status and the set of enabled capabilities.
pub async fn health_check(
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(fetch): Extension<Option<Arc<crate::fetch::FetchService>>>,
    Extension(office): Extension<Option<Arc<crate::office_preview::OfficePreview>>>,
) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        capabilities: capabilities(&config, fetch.is_some(), office.is_some()),
        native_push_relay: crate::native_push::relay_url(&config),
        demo_home_url: demo_home_url(&config),
        office_editor_url: config.office_editor().map(|e| e.url),
    })
}

/// `DEMO_HOME_URL`, in demo mode.
fn demo_home_url(config: &AppConfig) -> Option<String> {
    if !config.demo.mode {
        return None;
    }
    config.demo.home_url().ok().flatten()
}

/// The optional features this server has on.
/// Whether Files offers Immich: Files on, not the demo, and the service
/// ready (`immich::init` succeeded).
fn immich_offered(config: &AppConfig, ready: bool) -> bool {
    ready && config.files_enabled && !config.demo.mode
}

pub fn capabilities(config: &AppConfig, fetch: bool, office_preview: bool) -> Vec<&'static str> {
    let mut capabilities: Vec<&'static str> = Vec::new();
    if crate::image_proxy::global().is_some() {
        capabilities.push("image_proxy");
    }
    // Sender images from BIMI, Gravatar/Libravatar and site icons (AVATARS_ENABLED).
    if crate::avatars::global().is_some() {
        capabilities.push("avatars");
    }
    if config.pgp_enabled {
        capabilities.push("pgp");
    }
    if config.password_helper().is_some() {
        capabilities.push("password_change");
    }
    // Administration needs a user directory; who is an administrator is told
    // to signed-in users only (their account's isAdmin).
    if config.user_directory_command.is_some() {
        capabilities.push("admin");
    }
    if config.identity_smtp_enabled {
        capabilities.push("identity_smtp");
    }
    // A default outgoing server (SMTP_HOST): addresses without a route of
    // their own send through it. Without one they cannot send until one is chosen.
    if config.smtp_host.as_deref().is_some_and(|h| !h.trim().is_empty()) {
        capabilities.push("smtp_default");
    }
    // Only whether the feature is there: how this server delivers and what it
    // allows is told to signed-in users (GET /api/fetch-accounts), not to anyone.
    if fetch {
        capabilities.push("fetch_accounts");
    }
    // Push to the Android app through a relay (NATIVE_PUSH_RELAY).
    if crate::native_push::relay_url(config).is_some() {
        capabilities.push("native_push");
    }
    // Office attachments previewed as PDF (OFFICE_CONVERTER_URL, or from the
    // cache only with OFFICE_PREVIEW_CACHE_ONLY).
    if office_preview {
        capabilities.push("office_preview");
    }
    // HEIC/HEIF pictures previewed as JPEG (cargo feature `heic`).
    if crate::ocr::render::available() {
        capabilities.push("heic_preview");
    }
    // Frames of videos as thumbnails (ffmpeg installed: the all-in-one image).
    if crate::ocr::video::available() {
        capabilities.push("video_thumbs");
    }
    // Photoshop files (PSD/PSB) previewed as JPEG: their composite image, in every build.
    capabilities.push("psd_preview");
    // JPEG 2000 files (JP2/J2K) previewed as JPEG, in every build.
    capabilities.push("jp2_preview");
    // Files (FILES_ENABLED): My files, versions, the trash, Save to Files.
    if config.files_enabled {
        capabilities.push("files");
    }
    // Immich in Files (#99): with Files, never in the demo (the server
    // fetches from the user's Immich server), and only when it was set up
    // (a bad IMMICH_ALLOWED_PRIVATE_HOSTS leaves it off).
    if immich_offered(config, crate::immich::global().is_some()) {
        capabilities.push("immich");
    }
    // Files sharing (#118): public links, and sharing with users of this server.
    if config.files_public_links_on() {
        capabilities.push("files_public_links");
    }
    if config.files_sharing_on() {
        capabilities.push("files_sharing");
    }
    // Files over WebDAV (/dav/files/, app passwords); never in the demo.
    if config.files_enabled && !config.demo.mode {
        capabilities.push("files_webdav");
    }
    // Notes (NOTES_ENABLED, on by default): the notebook; not in the demo.
    if config.notebook_on() {
        capabilities.push("notebook");
    }
    // The editors (OFFICE_EDITOR_URL, beta): Edit in Files.
    if config.office_editor().is_some() {
        capabilities.push("office_editor");
    }
    // Calendar subscriptions (.ics / webcal:// URLs): the server fetches
    // them, so never in the demo.
    if !config.demo.mode {
        capabilities.push("calendar_subscriptions");
        capabilities.push("calendar_caldav");
    }
    // AI agents (MCP). In the demo the server refuses it, and the web shows
    // the section locked rather than hidden.
    if config.mcp_enabled || config.demo.mode {
        capabilities.push("mcp");
    }
    // Apps may connect to MCP with OAuth (claude.ai connectors); never in the demo.
    if crate::mcp::oauth::enabled(config) {
        capabilities.push("mcp_oauth");
    }
    // Outgoing webhooks (Settings → Webhooks); never in the demo.
    if config.webhooks_enabled && !config.demo.mode {
        capabilities.push("webhooks");
    }
    // DEMO_MODE: the web shows the demo banner, signs in by itself and
    // shows what the demo refuses disabled, with a note on why.
    if config.demo.mode {
        capabilities.push("demo");
    }
    capabilities
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    #[test]
    fn native_push_is_a_capability_when_a_relay_is_set() {
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        assert!(!super::capabilities(&config, false, false).contains(&"native_push"));
        config.native_push_relay = Some("https://push.rave.example".into());
        assert!(super::capabilities(&config, false, false).contains(&"native_push"));
        assert_eq!(crate::native_push::relay_url(&config).as_deref(), Some("https://push.rave.example"));
    }

    #[test]
    fn the_demo_home_url_is_told_in_demo_mode_only() {
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        config.demo.home_url = "https://rave.example.com/".into();
        assert_eq!(super::demo_home_url(&config), None);
        config.demo.mode = true;
        assert_eq!(super::demo_home_url(&config).as_deref(), Some("https://rave.example.com/"));
        config.demo.home_url = String::new();
        assert_eq!(super::demo_home_url(&config), None);
        config.demo.home_url = "javascript:alert(1)".into();
        assert_eq!(super::demo_home_url(&config), None);
    }

    #[test]
    fn files_is_a_capability_when_enabled() {
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        assert!(!super::capabilities(&config, false, false).contains(&"files"));
        config.files_enabled = true;
        assert!(super::capabilities(&config, false, false).contains(&"files"));
    }

    #[test]
    fn notebook_is_a_capability_unless_off_or_the_demo() {
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        assert!(super::capabilities(&config, false, false).contains(&"notebook"), "on by default");
        config.notes_enabled = false;
        assert!(!super::capabilities(&config, false, false).contains(&"notebook"));
        config.notes_enabled = true;
        config.demo.mode = true;
        assert!(!super::capabilities(&config, false, false).contains(&"notebook"), "not in the demo");
    }

    #[test]
    fn immich_is_offered_with_files_when_it_was_set_up() {
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        config.files_enabled = true;
        // Immich comes with Files, never in the demo, and not when its set-up failed.
        assert!(super::immich_offered(&config, true));
        assert!(!super::immich_offered(&config, false));
        config.demo.mode = true;
        assert!(!super::immich_offered(&config, true));
        config.demo.mode = false;
        config.files_enabled = false;
        assert!(!super::immich_offered(&config, true));
    }

    #[test]
    fn office_editor_is_a_capability_with_files_and_a_url() {
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        config.office_editor_url = Some("https://office.example.com".into());
        assert!(!super::capabilities(&config, false, false).contains(&"office_editor"));
        config.files_enabled = true;
        assert!(super::capabilities(&config, false, false).contains(&"office_editor"));
    }

    #[test]
    fn office_preview_is_a_capability_when_a_converter_is_set() {
        let config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        assert!(!super::capabilities(&config, false, false).contains(&"office_preview"));
        assert!(super::capabilities(&config, false, true).contains(&"office_preview"));
    }

    use crate::routes::{AppServices, create_router};
    use crate::mfa::passkey::PasskeyService;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_check_returns_ok() {
        use std::time::Duration;
        use crate::auth::session::SessionStore;
        use crate::config::AppConfig;

        let config = Arc::new(AppConfig {
            host: "127.0.0.1".to_string(),
            port: 3001,
            imap_host: None,
            imap_port: 993,
            smtp_host: None,
            smtp_port: 587,
            tls_enabled: true,
            tls_ca_cert_path: None,
            imap_connect_host: None,
            smtp_connect_host: None,
            data_dir: "/tmp/rav-test".to_string(),
            session_timeout_hours: 24,
            static_dir: "nonexistent_static_dir".to_string(),
            environment: "development".to_string(),
            base_path: None,
            allow_custom_mail_servers: true,
            custom_servers_allow_plain_imap: false,
            rspamd_url: None,
            link_proxy_enabled: false,
            image_proxy_enabled: false,
            avatars_enabled: false,
            csp_enabled: true,
            session_persist: false,
            background_watch: true,
            image_prefetch_days: 14,
            push_subject: String::new(),
            native_push_relay: None,
            google_client_id: None,
            google_client_secret: None,
            google_redirect_uri: None,
            webauthn_rp_id: None,
            webauthn_rp_origin: None,
            passkey_android_apps: None,
            trusted_proxies: String::new(),
            client_ip_header: String::new(),
            pgp_enabled: true,
            sieve_host: None,
            sieve_port: 4190,
            sieve_script: None,
            db_pool_max_connections_per_user: 4,
            db_pool_idle_timeout_secs: 600,
            db_pool_max_users: 500,
            password_change_command: None,
            password_min_length: 8,
            password_change_timeout_secs: 10,
            user_directory_command: None,
            rave_admins: String::new(),
            rave_admin_require_2fa: true,
            doveadm_api_url: None,
            doveadm_api_key_file: None,
            doveadm_api_key: None,
            user_delete_grace_days: 30,
            login_case: "exact".to_string(),
            login_require_address: false,
            fetch_accounts_enabled: true,
            fetch_allowed_ports: "993,143".to_string(),
            fetch_allow_private_hosts: false,
            fetch_max_message_mb: 50,
            fetch_max_accounts: 10,
            fetch_import_daily_mb: 2048,
            fetch_max_parallel_downloads: 4,
            fetch_allow_plain_imap: false,
            calendar_allowed_private_hosts: String::new(),
            trusted_authserv_ids: String::new(),
            webhooks_enabled: true,
            webhook_allowed_private_hosts: String::new(),
            immich_allowed_private_hosts: String::new(),
            lmtp_host: None,
            lmtp_port: 24,
            lmtp_recipient: "{login}".to_string(),
            mail_proxy_login: String::new(),
            mail_proxy_user: String::new(),
            microsoft_client_id: None,
            microsoft_client_secret: None,
            microsoft_redirect_uri: None,
            microsoft_tenant: None,
            extract_max_bytes: None,
            extract_timeout_secs: None,
            tika_url: None,
            tika_max_bytes: 20 * 1024 * 1024,
            tika_timeout_secs: None,
            tika_content_types: None,
            tika_ocr: false,
            tika_min_image_bytes: 30 * 1024,
            tika_generation: 0,
            ocr_enabled: false,
            ocr_langs: None,
            ocr_tessdata: None,
            ocr_concurrency: 1,
            ocr_timeout_secs: 60,
            ocr_memory_mb: 1024,
            ocr_max_pages: 20,
            ocr_max_bytes: 20 * 1024 * 1024,
            ocr_min_image_bytes: 30 * 1024,
            office_converter_url: None,
            office_preview_max_mb: 25,
            office_preview_timeout_secs: 60,
            office_preview_cache_mb: 500,
            office_preview_concurrency: 2,
            office_preview_cache_only: false,
            office_cli_url: None,
            office_editor_url: None,
            files_enabled: false,
            files_quota_mb: 5120,
            files_max_upload_mb: 2048,
            files_webdav_idle_days: 90,
            files_dir: None,
            files_public_links: true,
            files_public_link_max_days: 0,
            files_sharing: true,
            notes_enabled: true,
            server_search: "auto".into(),
            body_cache_days: "30".into(),
            body_cache_recent_open_days: 14,
            body_cache_vacuum_hours: "2-5".into(),
            demo: Default::default(),
            cookie_secure: "auto".to_string(),
            first_admin: Default::default(),
            identity_smtp_enabled: true,
            mcp_enabled: true,
            mcp_oauth_enabled: true,
        });
        let store = Arc::new(SessionStore::new(Duration::from_secs(3600)));
        let transport = Arc::new(crate::mail_transport::MailTransport {
            imap_connector: async_native_tls::TlsConnector::new(),
            imap_connect_host: "127.0.0.1".to_string(),
            smtp_connect_host: "127.0.0.1".to_string(),
            smtp_tls_params: None,
            imap_host: None,
            smtp_host: None,
        });
        let passkey_service = Arc::new(
            PasskeyService::from_config(&config).expect("test passkey_service"),
        );
        let imap_client: Arc<dyn crate::imap::client::ImapClient> =
            Arc::new(crate::imap::client::mock::MockImapClient::new());
        let smtp_client: Arc<dyn crate::smtp::client::SmtpClient> =
            Arc::new(crate::smtp::client::mock::MockSmtpClient::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(
            std::path::PathBuf::from("/tmp/rav-test"),
        ));
        let event_bus = Arc::new(crate::realtime::events::EventBus::new());
        let db_pool_manager = Arc::new(crate::db::pool::DbPoolManager::new(
            "/tmp/rav-test".to_string(),
            4,
            Duration::from_secs(600),
            500,
        ));
        let sync_worker_manager = Arc::new(crate::realtime::worker::SyncWorkerManager::new(
            config.clone(),
            imap_client.clone(),
            event_bus.clone(),
            search_engine.clone(),
            smtp_client.clone(),
            transport.clone(),
            db_pool_manager.clone(),
        ));
        let outbox_worker_manager = Arc::new(crate::realtime::outbox_worker::OutboxWorkerManager::new(
            config.clone(),
            imap_client.clone(),
            smtp_client.clone(),
            transport.clone(),
            event_bus.clone(),
            db_pool_manager.clone(),
        ));
        let app = create_router(AppServices {
            config: config.clone(),
            transport,
            store,
            imap_client,
            smtp_client,
            http_client: Arc::new(reqwest::Client::new()),
            search_engine,
            event_bus,
            idle_manager: Arc::new(crate::realtime::idle::IdleManager::new()),
            sync_worker_manager,
            outbox_worker_manager,
            db_pool_manager,
            mfa_crypto: Arc::new(
                crate::mfa::crypto::MfaCrypto::from_data_dir("/tmp/rav-test-mfa")
                    .expect("test mfa_crypto"),
            ),
            passkey_service,
            link_proxy_secret: None,
            draft_locks: Arc::new(crate::routes::drafts::DraftLocks::new()),
            server_db: Arc::new(crate::db::server::ServerDb::open_in_memory()),
            fetch: None,
            admin: Default::default(),
            office_preview: None,
            mcp: Default::default(),
        });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should succeed");

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .expect("body should collect")
            .to_bytes();

        let json: serde_json::Value =
            serde_json::from_slice(&body).expect("body should be valid JSON");
        assert_eq!(json["status"], "ok");
        let mut expected = vec!["pgp", "identity_smtp"];
        // HEIC previews in a build with the decoders (feature `heic`).
        if crate::ocr::render::available() {
            expected.push("heic_preview");
        }
        // Video frames where ffmpeg is installed (CI runners have it).
        if crate::ocr::video::available() {
            expected.push("video_thumbs");
        }
        // PSD previews come from the picture's composite in every build.
        expected.push("psd_preview");
        expected.push("jp2_preview");
        // Notes, on by default.
        expected.push("notebook");
        expected.extend(["calendar_subscriptions", "calendar_caldav", "mcp", "webhooks"]);
        assert_eq!(json["capabilities"], serde_json::json!(expected));
        // Not in the demo: subscriptions fetch from other servers.
        let mut demo = (*config).clone();
        demo.demo.mode = true;
        assert!(!super::capabilities(&demo, false, false).contains(&"calendar_subscriptions"));
        assert!(!super::capabilities(&demo, false, false).contains(&"calendar_caldav"));
        // Webhooks: never in the demo.
        assert!(!super::capabilities(&demo, false, false).contains(&"webhooks"));
        // MCP: told when on; in the demo too (its section shows locked there).
        demo.mcp_enabled = false;
        assert!(super::capabilities(&demo, false, false).contains(&"mcp"));
        let mut off = (*config).clone();
        off.mcp_enabled = false;
        assert!(!super::capabilities(&off, false, false).contains(&"mcp"));
        // OAuth: only with Rave's public address, with MCP on, and never in the demo.
        assert!(!super::capabilities(&config, false, false).contains(&"mcp_oauth"), "no WEBAUTHN_RP_ORIGIN");
        let mut public = (*config).clone();
        public.webauthn_rp_origin = Some("https://mail.example.com".into());
        assert!(super::capabilities(&public, false, false).contains(&"mcp_oauth"));
        off.webauthn_rp_origin = public.webauthn_rp_origin.clone();
        demo.webauthn_rp_origin = public.webauthn_rp_origin.clone();
        assert!(!super::capabilities(&off, false, false).contains(&"mcp_oauth"));
        assert!(!super::capabilities(&demo, false, false).contains(&"mcp_oauth"));
        let mut no_oauth = public.clone();
        no_oauth.mcp_oauth_enabled = false;
        assert!(!super::capabilities(&no_oauth, false, false).contains(&"mcp_oauth"));

        // With SMTP_HOST, addresses without a route of their own can send.
        let mut with_smtp = (*config).clone();
        with_smtp.smtp_host = Some("smtp.example.com".into());
        assert!(super::capabilities(&with_smtp, false, false).contains(&"smtp_default"));
        with_smtp.smtp_host = Some(" ".into());
        assert!(!super::capabilities(&with_smtp, false, false).contains(&"smtp_default"));
    }
}
