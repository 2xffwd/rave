    use super::*;
    use crate::db::folders::UpsertFolderParams;
    use crate::db::messages::UpsertMessageParams;
    use crate::mfa::passkey::PasskeyService;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use std::fs;
    use std::time::Duration;
    use tempfile::TempDir;
    use tower::ServiceExt;

    use crate::imap::client::mock::{KeywordStore, MockImapClient};
    use crate::imap::client::{
        EmailAddress, ImapAttachment, ImapError, ImapFolder, ImapMessageBody, ImapMessageHeader,
    };
    use crate::smtp::client::SmtpError;
    use crate::smtp::client::mock::MockSmtpClient;

    /// Helper: create a test AppConfig with the given static dir.
    fn test_config(static_dir: &str) -> Arc<AppConfig> {
        Arc::new(AppConfig {
            host: "127.0.0.1".to_string(),
            port: 3100,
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
            static_dir: static_dir.to_string(),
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
            pgp_enabled: true,
            webauthn_rp_id: None,
            webauthn_rp_origin: None,
            passkey_android_apps: None,
            trusted_proxies: String::new(),
            client_ip_header: String::new(),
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
        })
    }

    /// Helper: create a test AppConfig with IMAP host configured and a custom data dir.
    fn test_config_with_imap(static_dir: &str, data_dir: &str) -> Arc<AppConfig> {
        Arc::new(AppConfig {
            host: "127.0.0.1".to_string(),
            port: 3100,
            imap_host: Some("imap.example.com".to_string()),
            imap_port: 993,
            smtp_host: None,
            smtp_port: 587,
            tls_enabled: true,
            tls_ca_cert_path: None,
            imap_connect_host: None,
            smtp_connect_host: None,
            data_dir: data_dir.to_string(),
            session_timeout_hours: 24,
            static_dir: static_dir.to_string(),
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
            pgp_enabled: true,
            webauthn_rp_id: None,
            webauthn_rp_origin: None,
            passkey_android_apps: None,
            trusted_proxies: String::new(),
            client_ip_header: String::new(),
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
        })
    }

    /// Helper: create a test AppConfig with IMAP + SMTP hosts configured.
    fn test_config_with_smtp(static_dir: &str, data_dir: &str) -> Arc<AppConfig> {
        Arc::new(AppConfig {
            host: "127.0.0.1".to_string(),
            port: 3001,
            imap_host: Some("imap.example.com".to_string()),
            imap_port: 993,
            smtp_host: Some("smtp.example.com".to_string()),
            smtp_port: 587,
            tls_enabled: true,
            tls_ca_cert_path: None,
            imap_connect_host: None,
            smtp_connect_host: None,
            data_dir: data_dir.to_string(),
            session_timeout_hours: 24,
            static_dir: static_dir.to_string(),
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
            pgp_enabled: true,
            webauthn_rp_id: None,
            webauthn_rp_origin: None,
            passkey_android_apps: None,
            trusted_proxies: String::new(),
            client_ip_header: String::new(),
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
        })
    }

    /// Helper: a MailTransport with system CA roots whose connect address,
    /// 127.0.0.1, stands in for the test configs' imap.example.com and smtp.example.com.
    fn test_transport() -> Arc<crate::mail_transport::MailTransport> {
        Arc::new(crate::mail_transport::MailTransport {
            imap_connector: async_native_tls::TlsConnector::new(),
            imap_connect_host: "127.0.0.1".to_string(),
            smtp_connect_host: "127.0.0.1".to_string(),
            smtp_tls_params: None,
            imap_host: Some("imap.example.com".to_string()),
            smtp_host: Some("smtp.example.com".to_string()),
        })
    }

    /// Helper: create a fresh SessionStore for tests.
    fn test_store() -> Arc<SessionStore> {
        Arc::new(SessionStore::new(Duration::from_secs(3600)))
    }

    /// Helper: create a default mock IMAP client.
    fn test_imap_client() -> Arc<dyn ImapClient> {
        Arc::new(MockImapClient::new())
    }

    /// Helper: create a default mock SMTP client.
    fn test_smtp_client() -> Arc<dyn SmtpClient> {
        Arc::new(MockSmtpClient::new())
    }

    /// Helper: create a shared HTTP client for tests.
    fn test_http_client() -> Arc<reqwest::Client> {
        Arc::new(reqwest::Client::new())
    }

    /// Helper: create a temporary static directory with an index.html.
    fn setup_static_dir() -> TempDir {
        let dir = TempDir::new().expect("should create temp dir");
        fs::write(
            dir.path().join("index.html"),
            "<!DOCTYPE html><html><body>SPA</body></html>",
        )
        .expect("should write index.html");
        dir
    }

    /// Helper: create a test SearchEngine backed by the given data directory.
    fn test_search_engine(data_dir: &str) -> Arc<crate::search::engine::SearchEngine> {
        Arc::new(crate::search::engine::SearchEngine::new(
            std::path::PathBuf::from(data_dir),
        ))
    }

    /// Helper: index messages whose body text is "needle".
    fn index_needles(data_dir: &str, user_hash: &str, folder: &str, uids: &[u32]) {
        let index = test_search_engine(data_dir).open_user_index(user_hash).unwrap();
        let messages: Vec<_> = uids
            .iter()
            .map(|&uid| crate::search::engine::IndexableMessage {
                uid,
                folder: folder.to_string(),
                subject: "Test".into(),
                from_address: "a@b.com".into(),
                from_name: "A".into(),
                to_addresses: "[]".into(),
                body_text: "needle".into(),
                date_epoch: 0,
                has_attachments: false,
                attachments: None,
            })
            .collect();
        index.index_messages_batch(&messages).unwrap();
    }

    /// Helper: sorted (folder, uid) of every indexed message matching "needle".
    fn needle_hits(data_dir: &str, user_hash: &str) -> Vec<(String, u32)> {
        let index = test_search_engine(data_dir).open_user_index(user_hash).unwrap();
        let (results, _) = index
            .search(&crate::search::engine::SearchQuery {
                text: "needle".into(),
                limit: 50,
                ..Default::default()
            })
            .unwrap();
        let mut hits: Vec<_> = results.into_iter().map(|r| (r.folder, r.uid)).collect();
        hits.sort();
        hits
    }

    /// Helper: create a test EventBus.
    fn test_event_bus() -> Arc<crate::realtime::events::EventBus> {
        Arc::new(crate::realtime::events::EventBus::new())
    }

    /// Helper: create a test DbPoolManager backed by the given data directory.
    /// Must match whatever data_dir the test's AppConfig uses, or the router
    /// won't find data seeded directly into that directory.
    fn test_db_pool_manager(data_dir: &str) -> Arc<crate::db::pool::DbPoolManager> {
        Arc::new(crate::db::pool::DbPoolManager::new(
            data_dir.to_string(),
            4,
            std::time::Duration::from_secs(600),
            500,
        ))
    }

    /// Helper: create a test IdleManager.
    fn test_idle_manager() -> Arc<crate::realtime::idle::IdleManager> {
        Arc::new(crate::realtime::idle::IdleManager::new())
    }

    /// Helper: create an in-memory MfaCrypto using a fixed test key.
    fn test_mfa_crypto() -> Arc<crate::mfa::crypto::MfaCrypto> {
        Arc::new(
            crate::mfa::crypto::MfaCrypto::from_data_dir("/tmp/rav-test-mfa")
                .expect("test MfaCrypto"),
        )
    }

    /// Helper: create a PasskeyService with WebAuthn enabled (localhost RP).
    fn test_passkey_service_with_webauthn() -> Arc<PasskeyService> {
        Arc::new(PasskeyService::from_config(&AppConfig {
            host: "127.0.0.1".to_string(),
            port: 3100,
            imap_host: None,
            imap_port: 993,
            smtp_host: None,
            smtp_port: 587,
            tls_enabled: false,
            tls_ca_cert_path: None,
            imap_connect_host: None,
            smtp_connect_host: None,
            data_dir: "/tmp/rav-test".to_string(),
            session_timeout_hours: 24,
            static_dir: "/tmp".to_string(),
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
            pgp_enabled: true,
            webauthn_rp_id: Some("localhost".to_string()),
            webauthn_rp_origin: Some("http://localhost:3100".to_string()),
            passkey_android_apps: None,
            trusted_proxies: String::new(),
            client_ip_header: String::new(),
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
        }).expect("test PasskeyService with WebAuthn"))
    }

    /// Helper: create a PasskeyService with WebAuthn disabled (no RP configured).
    fn test_passkey_service() -> Arc<PasskeyService> {
        Arc::new(PasskeyService::from_config(&AppConfig {
            host: "127.0.0.1".to_string(),
            port: 3100,
            imap_host: None,
            imap_port: 993,
            smtp_host: None,
            smtp_port: 587,
            tls_enabled: false,
            tls_ca_cert_path: None,
            imap_connect_host: None,
            smtp_connect_host: None,
            data_dir: "/tmp/rav-test".to_string(),
            session_timeout_hours: 24,
            static_dir: "/tmp".to_string(),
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
            pgp_enabled: true,
            webauthn_rp_id: None,
            webauthn_rp_origin: None,
            passkey_android_apps: None,
            trusted_proxies: String::new(),
            client_ip_header: String::new(),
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
        }).expect("test PasskeyService"))
    }

    /// Helper: build a default AppServices for tests using the given static dir.
    /// Override individual fields with struct update syntax for custom behaviour.
    fn test_services(static_dir: &str) -> AppServices {
        let db_pool_manager = Arc::new(crate::db::pool::DbPoolManager::new(
            "/tmp/rav-test".to_string(),
            4,
            std::time::Duration::from_secs(600),
            500,
        ));
        AppServices {
            config: test_config(static_dir),
            transport: test_transport(),
            store: test_store(),
            imap_client: test_imap_client(),
            smtp_client: test_smtp_client(),
            http_client: test_http_client(),
            search_engine: test_search_engine("/tmp/rav-test"),
            event_bus: test_event_bus(),
            idle_manager: test_idle_manager(),
            sync_worker_manager: Arc::new(crate::realtime::worker::SyncWorkerManager::new(
                test_config(static_dir),
                test_imap_client(),
                test_event_bus(),
                test_search_engine("/tmp/rav-test"),
                test_smtp_client(),
                test_transport(),
                db_pool_manager.clone(),
            )),
            outbox_worker_manager: Arc::new(crate::realtime::outbox_worker::OutboxWorkerManager::new(
                test_config(static_dir),
                test_imap_client(),
                test_smtp_client(),
                test_transport(),
                test_event_bus(),
                db_pool_manager.clone(),
            )),
            mfa_crypto: test_mfa_crypto(),
            passkey_service: test_passkey_service(),
            link_proxy_secret: None,
            draft_locks: Arc::new(crate::routes::drafts::DraftLocks::new()),
            db_pool_manager,
            server_db: Arc::new(crate::db::server::ServerDb::open_in_memory()),
            fetch: None,
            admin: Default::default(),
            office_preview: None,
            mcp: Default::default(),
        }
    }

    /// Helper: create a multi-account session for testing protected routes.
    /// Returns (browser_id, account_id, token) for use in request headers.
    fn setup_test_account(
        store: &SessionStore,
        email: &str,
    ) -> (String, String, String) {
        let browser_id = store.create_browser();
        let (token, account_id) = store.add_account_to_browser(&browser_id, email.to_string(), crate::test_support::FAKE_PASSWORD.to_string(), crate::auth::user_data::hash_email(email), ServerEndpoint { host: "imap.example.com".to_string(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".to_string(), port: 587, tls: true });
        (browser_id, account_id, token)
    }

    /// Helper: build auth headers for multi-account requests.
    fn auth_headers(browser_id: &str, account_id: &str, token: &str) -> Vec<(&'static str, String)> {
        vec![
            ("cookie", format!("rav_browser={browser_id}; rav_session_{account_id}={token}")),
            ("x-active-account", account_id.to_string()),
        ]
    }

    /// Helper: provision a user database so that route handlers can open it.
    fn provision_user_db(data_dir: &str, user_hash: &str) {
        crate::auth::user_data::provision_user_data(data_dir, user_hash).unwrap();
    }

    /// Helper: open a direct (unpooled) connection to an already-provisioned
    /// user database, for seeding fixture data before a test's HTTP request
    /// goes through the pooled router.
    fn test_open_db(data_dir: &str, user_hash: &str) -> rusqlite::Connection {
        let path = std::path::Path::new(data_dir).join(user_hash).join("db.sqlite");
        rusqlite::Connection::open(path).unwrap()
    }

    // -----------------------------------------------------------------------
    // Existing tests (updated to pass imap_client)
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn api_health_works_with_static_fallback() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "ok");
    }

    #[tokio::test]
    async fn root_serves_index_html() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert!(html.contains("SPA"));
    }

    #[tokio::test]
    async fn unknown_path_falls_back_to_index_html() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/login")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert!(html.contains("SPA"));
    }

    #[tokio::test]
    async fn static_file_is_served_directly() {
        let dir = setup_static_dir();
        fs::write(dir.path().join("style.css"), "body { color: red; }").unwrap();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/style.css")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let css = String::from_utf8(body.to_vec()).unwrap();
        assert!(css.contains("color: red"));
    }

    #[tokio::test]
    async fn responses_are_compressed_except_images() {
        let dir = setup_static_dir();
        fs::write(dir.path().join("app.js"), "console.log('rave');\n".repeat(200)).unwrap();
        fs::write(dir.path().join("pic.png"), vec![0u8; 4096]).unwrap();
        let config = test_config(dir.path().to_str().unwrap());
        let app = create_router(AppServices { config, store: test_store(), ..test_services("/tmp") });

        let get = |uri: &str, accept: &str| {
            Request::builder().uri(uri).header("accept-encoding", accept).body(Body::empty()).unwrap()
        };
        let encoding = |r: &axum::response::Response| {
            r.headers().get("content-encoding").map(|v| v.to_str().unwrap().to_string())
        };

        let br = app.clone().oneshot(get("/app.js", "gzip, deflate, br")).await.unwrap();
        assert_eq!(encoding(&br).as_deref(), Some("br"));
        let gz = app.clone().oneshot(get("/app.js", "gzip")).await.unwrap();
        assert_eq!(encoding(&gz).as_deref(), Some("gzip"));
        let plain = app.clone().oneshot(get("/app.js", "identity")).await.unwrap();
        assert_eq!(encoding(&plain), None);
        let png = app.clone().oneshot(get("/pic.png", "gzip, br")).await.unwrap();
        assert_eq!(png.status(), StatusCode::OK);
        assert_eq!(encoding(&png), None);
    }

    #[tokio::test]
    async fn nested_spa_path_falls_back_to_index() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/inbox/some-message-id")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert!(html.contains("SPA"));
    }

    #[tokio::test]
    async fn login_without_csrf_header_returns_403() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(format!(
                        r#"{{"email":"test@test.com","password":"{}"}}"#,
                        crate::test_support::FAKE_PASSWORD
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn login_no_imap_host_returns_503() {
        let dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let mut cfg = (*test_config(dir.path().to_str().unwrap())).clone();
        cfg.data_dir = data_dir.path().to_str().unwrap().to_string();
        let config = Arc::new(cfg);
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(format!(
                        r#"{{"email":"test@test.com","password":"{}"}}"#,
                        crate::test_support::FAKE_PASSWORD
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "SERVICE_UNAVAILABLE");
        assert_eq!(json["error"]["message"], "IMAP server not configured");
    }

    #[tokio::test]
    async fn login_empty_email_returns_400() {
        let dir = setup_static_dir();
        let mut cfg = (*test_config(dir.path().to_str().unwrap())).clone();
        cfg.imap_host = Some("127.0.0.1".to_string());
        let config = Arc::new(cfg);
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(format!(
                        r#"{{"email":"","password":"{}"}}"#,
                        crate::test_support::FAKE_PASSWORD
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "CREDENTIALS_REQUIRED");
    }

    #[tokio::test]
    async fn login_empty_password_returns_400() {
        let dir = setup_static_dir();
        let mut cfg = (*test_config(dir.path().to_str().unwrap())).clone();
        cfg.imap_host = Some("127.0.0.1".to_string());
        let config = Arc::new(cfg);
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(
                        r#"{"email":"test@test.com","password":""}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    /// Collects log output written by a test-local tracing subscriber.
    #[derive(Clone, Default)]
    struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
        type Writer = LogBuffer;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// A rejected login is logged with the real client IP (from
    /// X-Forwarded-For, since the connection comes from a trusted proxy), in
    /// a form fail2ban can match.
    #[tokio::test]
    async fn rejected_login_is_logged_with_client_ip() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let data_path = data_dir.path().to_str().unwrap();
        let mut cfg = (*test_config_with_imap(static_dir.path().to_str().unwrap(), data_path)).clone();
        cfg.trusted_proxies = "127.0.0.1/32".to_string();
        let config = Arc::new(cfg);

        // A passkey-only account rejects password logins without contacting IMAP.
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_path, &user_hash);
        let db_pool_manager = test_db_pool_manager(data_path);
        crate::db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            crate::db::mfa::set_passkey_only(conn, true)
        })
        .await
        .unwrap();

        let logs = LogBuffer::default();
        let subscriber = tracing_subscriber::fmt().json().with_writer(logs.clone()).finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let app = create_router(AppServices { config, store: test_store(), db_pool_manager, ..test_services("/tmp") });
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header("content-type", "application/json")
            .header("x-requested-with", "XMLHttpRequest")
            .header("x-forwarded-for", "203.0.113.7")
            .body(Body::from(format!(
                r#"{{"email":"alice@example.com","password":"{}"}}"#,
                crate::test_support::FAKE_PASSWORD
            )))
            .unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo("127.0.0.1:40000".parse::<std::net::SocketAddr>().unwrap()));

        let response = app.oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        // The same code as a wrong password: a passkey-only account is not given away.
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "INVALID_CREDENTIALS");

        let output = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains(r#""message":"Login failed","client_ip":"203.0.113.7""#),
            "expected a Login failed line with the client IP, got: {output}"
        );
        assert!(output.contains(r#""reason":"passkey_only""#));
    }

    #[tokio::test]
    async fn login_unreachable_imap_returns_503() {
        let dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let mut cfg = (*test_config(dir.path().to_str().unwrap())).clone();
        cfg.imap_host = Some("127.0.0.1".to_string());
        cfg.imap_port = 19999; // Nothing listening here
        cfg.tls_enabled = false;
        cfg.data_dir = data_dir.path().to_str().unwrap().to_string();
        let config = Arc::new(cfg);
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(format!(
                        r#"{{"email":"test@test.com","password":"{}"}}"#,
                        crate::test_support::FAKE_PASSWORD
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "SERVER_CONNECTION_REFUSED");
        assert!(json["error"]["message"].as_str().unwrap().contains("Connection refused"));
    }

    #[tokio::test]
    async fn get_session_without_auth_returns_401() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/auth/session")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn get_session_with_valid_session_returns_200() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri("/api/auth/session");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["user"]["email"], "alice@example.com");
    }

    /// A user shut down by an administrator: a session that is still (or
    /// again, restored from disk) in the store is refused and signed out.
    #[tokio::test]
    async fn session_of_a_shut_down_user_returns_401() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "anna@example.com");
        let svc = test_services("/tmp");
        svc.db_pool_manager.gate().close(&crate::auth::user_data::hash_email("anna@example.com"));
        let app = create_router(AppServices { config, store: store.clone(), ..svc });

        let mut req = Request::builder().uri("/api/auth/session");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(!store.account_signed_in(&account_id));
    }

    #[tokio::test]
    async fn logout_without_auth_returns_401() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/logout")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn logout_with_valid_session_returns_200() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let app = create_router(AppServices { config, store: store.clone(), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/auth/logout")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "logged_out");

        // Session should be removed from the store.
        assert!(store.get(&token).is_none());
    }

    #[tokio::test]
    async fn logout_clears_cookie() {
        let dir = setup_static_dir();
        let config = test_config(dir.path().to_str().unwrap());
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/auth/logout")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let set_cookie = response
            .headers()
            .get_all("set-cookie");
        // Should have clearing cookies for both browser and account session
        let cookie_str = format!("{:?}", set_cookie);
        assert!(cookie_str.contains("rav_browser=;") || cookie_str.contains("Max-Age=0"));
    }

    // -----------------------------------------------------------------------
    // New tests for folders and messages routes
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn get_folders_returns_200_with_folder_list() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        // Provision user database.
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let mock = MockImapClient::new().with_folders(vec![
            ImapFolder {
                name: "INBOX".to_string(),
                delimiter: Some("/".to_string()),
                attributes: vec!["\\HasNoChildren".to_string()],
            },
            ImapFolder {
                name: "Sent".to_string(),
                delimiter: Some("/".to_string()),
                attributes: vec![],
            },
        ]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri("/api/folders")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        let folders = json["folders"].as_array().unwrap();
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0]["name"], "INBOX");
        assert_eq!(folders[1]["name"], "Sent");
        // recent_messages is always present, empty when no messages are cached.
        assert_eq!(folders[0]["recent_messages"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn get_folders_includes_recent_messages_when_cached() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        // Seed a folder and a message before the request so they appear in recent_messages.
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();
        crate::db::messages::upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Hello world", from_address: "a@b.com", from_name: "Alice", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 0, flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None }).unwrap();
        drop(conn);

        let mock = MockImapClient::new().with_folders(vec![ImapFolder {
            name: "INBOX".to_string(),
            delimiter: Some("/".to_string()),
            attributes: vec![],
        }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices {
            config,
            store,
            imap_client,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .uri("/api/folders")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        let inbox = &json["folders"][0];
        assert_eq!(inbox["name"], "INBOX");
        let recent = inbox["recent_messages"].as_array().unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0]["subject"], "Hello world");
        assert_eq!(recent[0]["uid"], 1);
    }

    /// The previews seed the folder's list, which counts conversations:
    /// their count comes along (the folder's own counts messages, #84).
    #[tokio::test]
    async fn get_folders_counts_the_conversations_of_the_previews() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dir = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dir);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dir, &user_hash);

        // Three messages: a question and its answer, and one on its own.
        let conn = test_open_db(dir, &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "Sent", delimiter: None, parent: None, flags_csv: "\\Sent", is_subscribed: true, total_count: 3, unread_count: 0, uid_validity: 1, highest_modseq: 0 }).unwrap();
        for (uid, mid, refs) in [(1, "<q@example.com>", None), (2, "<a@example.com>", Some("<q@example.com>")), (3, "<other@example.com>", None)] {
            crate::db::messages::upsert_message(&conn, "Sent", uid, UpsertMessageParams { message_id: Some(mid), in_reply_to: refs, references_header: refs, subject: "Hello", from_address: "alice@example.com", from_name: "Alice", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: i64::from(uid), flags_csv: "\\Seen", size: 0, has_attachments: false, snippet: "", reaction: None }).unwrap();
        }
        drop(conn);

        let mock = MockImapClient::new().with_folders(vec![ImapFolder { name: "Sent".to_string(), delimiter: Some("/".to_string()), attributes: vec!["\\Sent".to_string()] }]);
        let app = create_router(AppServices { config, store, imap_client: Arc::new(mock), search_engine: test_search_engine(dir), db_pool_manager: test_db_pool_manager(dir), ..test_services("/tmp") });

        for (uri, threads) in [("/api/folders", serde_json::json!(2)), ("/api/folders?previews=false", serde_json::Value::Null)] {
            let mut req = Request::builder().uri(uri).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            let response = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let sent = &json["folders"][0];
            assert_eq!(sent["total_count"], 3, "{uri}");
            assert_eq!(sent["thread_total"], threads, "{uri}");
        }
    }

    #[tokio::test]
    async fn get_folders_returns_503_when_imap_fails() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let mock = MockImapClient::new()
            .with_error(ImapError::ConnectionFailed(crate::error::ConnectError::Unreachable));
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri("/api/folders")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn get_folders_returns_401_without_auth() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let app = create_router(AppServices { config, store, ..test_services("/tmp") });

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/folders")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn get_messages_returns_200_with_paginated_list() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");

        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let mock = MockImapClient::new().with_headers(vec![
            ImapMessageHeader {
                uid: 1,
                subject: Some("Hello World".to_string()),
                from: vec![EmailAddress {
                    name: Some("Alice".to_string()),
                    address: "alice@example.com".to_string(),
                }],
                to: vec![EmailAddress {
                    name: None,
                    address: "bob@example.com".to_string(),
                }],
                date: Some("2024-01-01T10:00:00Z".to_string()),
                date_epoch: 0,
                flags: vec!["\\Seen".to_string()],
                has_attachments: false,
                size: 2048,
                message_id: None,
                in_reply_to: None,
                references: None,
                cc: vec![],
                reaction: None, fetched_from: None, delivered_to: vec![], arrived: None,
            },
            ImapMessageHeader {
                uid: 2,
                subject: Some("Second message".to_string()),
                from: vec![EmailAddress {
                    name: Some("Bob".to_string()),
                    address: "bob@example.com".to_string(),
                }],
                to: vec![EmailAddress {
                    name: None,
                    address: "alice@example.com".to_string(),
                }],
                date: Some("2024-01-02T10:00:00Z".to_string()),
                date_epoch: 0,
                flags: vec![],
                has_attachments: false,
                size: 4096,
                message_id: None,
                in_reply_to: None,
                references: None,
                cc: vec![],
                reaction: None, fetched_from: None, delivered_to: vec![], arrived: None,
            },
        ]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri(format!("/api/folders/{inbox_id}/messages?page=0&per_page=50"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        assert_eq!(json["total_count"], 2);
        assert_eq!(json["page"], 0);
        assert_eq!(json["per_page"], 50);

        let messages = json["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        // Synced while opening (nothing cached before): the folder's count
        // comes along, agreeing with the one unread row.
        assert_eq!(json["folder_unread"], 1);
    }

    /// The list brings the folder's unread count, counted from the same cache
    /// as the rows' unread dots: mail stored without the folder list hearing
    /// of it (its stored count still 0) shows up in both at once.
    #[tokio::test]
    async fn list_brings_the_folder_unread_count_of_its_rows() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        {
            let conn = test_open_db(dd, &user_hash);
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 3, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
            for (uid, flags) in [(1, "\\Seen"), (2, ""), (3, "")] {
                crate::db::messages::upsert_message(&conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: flags, size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
            }
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", []).unwrap();
        }
        // The cache is fresh: no IMAP call is needed.
        let mock = MockImapClient::new().with_error(crate::imap::error::ImapError::AuthenticationFailed);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });

        let list = |folder_id: crate::folder_cipher::FolderId| {
            let app = app.clone();
            let mut req = Request::builder()
                .uri(format!("/api/folders/{folder_id}/messages?page=0&per_page=50"))
                .header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            async move {
                let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = response.into_body().collect().await.unwrap().to_bytes();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };

        let json = list(inbox_id).await;
        let dots = json["messages"].as_array().unwrap().iter().filter(|m| m["unread_count"].as_u64() > Some(0)).count();
        assert_eq!(dots, 2);
        assert_eq!(json["folder_unread"], 2, "the count agrees with the unread rows");
        let conn = test_open_db(dd, &user_hash);
        assert_eq!(crate::db::folders::get_folder(&conn, "INBOX").unwrap().unwrap().unread_count, 2, "and is stored for the folder list");
    }

    /// "Mark all as read" on the Mail icon: every folder the badge counts
    /// with unread mail is marked on the server and in the cache; spam,
    /// trash, drafts, sent, unsubscribed and read folders are left alone.
    #[tokio::test]
    async fn mark_all_folders_read_marks_what_the_badge_counts() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        let folders: [(&str, &str, bool, &[&str]); 7] = [
            ("INBOX", "", true, &["", "", "\\Seen"]),
            ("Work", "\\HasNoChildren", true, &[""]),
            ("Junk", "\\Junk", true, &["", ""]),
            ("Trash", "", true, &[""]),
            ("Sent", "\\Sent", true, &[""]),
            ("Old", "", false, &[""]),
            ("Read", "", true, &["\\Seen"]),
        ];
        {
            let conn = test_open_db(dd, &user_hash);
            for (name, flags, subscribed, rows) in folders {
                crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: subscribed, total_count: rows.len() as u32, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
                for (i, f) in rows.iter().enumerate() {
                    let uid = i as u32 + 1;
                    crate::db::messages::upsert_message(&conn, name, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: f, size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
                }
            }
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", []).unwrap();
        }
        let mock = Arc::new(MockImapClient::new());
        let imap_client: Arc<dyn ImapClient> = mock.clone();
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/folders/mark-all-read")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::from("{}")).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json, serde_json::json!({ "folders": 2, "marked": 3, "failed": 0 }));

        let mut marked = mock.marked_all_read.lock().unwrap().clone();
        marked.sort();
        assert_eq!(marked, vec!["INBOX".to_string(), "Work".to_string()]);
        let conn = test_open_db(dd, &user_hash);
        let unread = |name: &str| crate::db::folders::get_folder(&conn, name).unwrap().unwrap().unread_count;
        assert_eq!((unread("INBOX"), unread("Work")), (0, 0), "marked in the cache too");
        assert_eq!((unread("Junk"), unread("Trash"), unread("Sent"), unread("Old")), (2, 1, 1, 1), "the rest stays unread");
    }

    /// Tapping the Mail icon opens the oldest unread message the badge
    /// counts (not spam, trash, sent or unsubscribed folders), skipping the
    /// one open now; nothing left answers null.
    #[tokio::test]
    async fn oldest_unread_is_what_the_mail_icon_opens() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        // (folder, attributes, subscribed, [(uid, date, flags)])
        type Row<'a> = (u32, i64, &'a str);
        let folders: [(&str, &str, bool, &[Row]); 5] = [
            ("INBOX", "", true, &[(1, 50, "\\Seen"), (2, 300, ""), (3, 400, "")]),
            ("Work", "", true, &[(7, 200, "")]),
            ("Junk", "\\Junk", true, &[(1, 10, "")]),
            ("Sent", "\\Sent", true, &[(1, 20, "")]),
            ("Old", "", false, &[(1, 30, "")]),
        ];
        {
            let conn = test_open_db(dd, &user_hash);
            for (name, flags, subscribed, rows) in folders {
                crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: subscribed, total_count: rows.len() as u32, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
                for &(uid, date, f) in rows.iter() {
                    crate::db::messages::upsert_message(&conn, name, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: date, flags_csv: f, size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
                }
            }
        }
        let app = create_router(AppServices { config, store, imap_client: Arc::new(MockImapClient::new()), search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });
        let ask = |body: &'static str| {
            let app = app.clone();
            let headers = auth_headers(&browser_id, &account_id, &token);
            async move {
                let mut req = Request::builder()
                    .method("POST")
                    .uri("/api/folders/oldest-unread")
                    .header("x-requested-with", "XMLHttpRequest")
                    .header("content-type", "application/json");
                for (name, value) in headers {
                    req = req.header(name, value);
                }
                let response = app.oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = response.into_body().collect().await.unwrap().to_bytes();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };
        assert_eq!(ask("{}").await, serde_json::json!({ "folder": "Work", "uid": 7 }));
        assert_eq!(ask(r#"{"skip":{"folder":"Work","uid":7}}"#).await, serde_json::json!({ "folder": "INBOX", "uid": 2 }));
        // Taps before, still unread: on to the next, not back.
        assert_eq!(
            ask(r#"{"skip":{"folder":"INBOX","uid":2},"skips":[{"folder":"Work","uid":7}]}"#).await,
            serde_json::json!({ "folder": "INBOX", "uid": 3 })
        );
        {
            let conn = test_open_db(dd, &user_hash);
            conn.execute("UPDATE messages SET flags = '\\Seen' WHERE folder IN ('INBOX', 'Work')", []).unwrap();
        }
        assert_eq!(ask("{}").await, serde_json::Value::Null);
    }

    /// When the server refuses every folder, the route says so.
    #[tokio::test]
    async fn mark_all_folders_read_fails_when_the_server_refuses() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        {
            let conn = test_open_db(dd, &user_hash);
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
            crate::db::messages::upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", []).unwrap();
        }
        let mock = MockImapClient::new().with_error(crate::imap::error::ImapError::AuthenticationFailed);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/folders/mark-all-read")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::from("{}")).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let conn = test_open_db(dd, &user_hash);
        assert_eq!(crate::db::folders::get_folder(&conn, "INBOX").unwrap().unwrap().unread_count, 1);
    }

    #[tokio::test]
    async fn stale_cached_folder_is_served_without_waiting_for_imap() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        {
            let conn = test_open_db(dd, &user_hash);
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
            crate::db::messages::upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<a@ex>"), in_reply_to: None, references_header: None, subject: "Cached", from_address: "a@ex", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
            // Synced an hour ago: past the freshness window, not invalidated.
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 hour')", []).unwrap();
        }

        // Any IMAP call fails: the answer must come from the cache.
        let mock = MockImapClient::new().with_error(crate::imap::error::ImapError::AuthenticationFailed);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });

        let get = |refresh: bool| {
            let mut req = Request::builder()
                .uri(format!("/api/folders/{inbox_id}/messages?page=0&per_page=50{}", if refresh { "&refresh=true" } else { "" }))
                .header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            req.body(Body::empty()).unwrap()
        };
        let response = app.clone().oneshot(get(false)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["messages"][0]["subject"], "Cached");

        // An explicit refresh still asks the server first.
        let response = app.oneshot(get(true)).await.unwrap();
        assert_ne!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn list_without_threads_returns_every_message() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        {
            let conn = test_open_db(dd, &user_hash);
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 3, unread_count: 2, uid_validity: 7, highest_modseq: 0 }).unwrap();
            // A conversation of two (the reply unread) and a single unread message.
            let msg = |uid: u32, id: &'static str, reply_to: Option<&'static str>, flags: &'static str, epoch: i64| {
                crate::db::messages::upsert_message(&conn, "INBOX", uid, UpsertMessageParams { message_id: Some(id), in_reply_to: reply_to, references_header: reply_to, subject: "S", from_address: "a@ex", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: flags, size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
            };
            msg(1, "<root@ex>", None, "\\Seen", 1);
            msg(2, "<reply@ex>", Some("<root@ex>"), "", 3);
            msg(3, "<other@ex>", None, "", 2);
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", []).unwrap();
        }
        // The cache is fresh: no IMAP call is needed.
        let mock = MockImapClient::new().with_error(crate::imap::error::ImapError::AuthenticationFailed);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });

        let list = |query: &'static str| {
            let app = app.clone();
            let mut req = Request::builder()
                .uri(format!("/api/folders/{inbox_id}/messages?{query}"))
                .header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            async move {
                let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = response.into_body().collect().await.unwrap().to_bytes();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };

        // Default: conversations.
        let json = list("page=0&per_page=50").await;
        assert_eq!(json["total_count"], 2);
        let rows = json["messages"].as_array().unwrap();
        assert_eq!(rows.iter().map(|m| m["uid"].as_u64().unwrap()).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(rows[0]["thread_count"], 2);
        assert_eq!(rows[0]["unread_count"], 1);

        // threads=false: every message, newest first, each its own row.
        let json = list("page=0&per_page=50&threads=false").await;
        assert_eq!(json["total_count"], 3);
        let rows = json["messages"].as_array().unwrap();
        assert_eq!(rows.iter().map(|m| m["uid"].as_u64().unwrap()).collect::<Vec<_>>(), vec![2, 3, 1]);
        assert!(rows.iter().all(|m| m["thread_count"] == 1));
        assert_eq!(rows.iter().map(|m| m["unread_count"].as_u64().unwrap()).collect::<Vec<_>>(), vec![1, 1, 0]);

        // Paging counts messages, not conversations.
        let json = list("threads=false&per_page=2&page=1").await;
        assert_eq!(json["messages"].as_array().unwrap().len(), 1);
        assert_eq!(json["messages"][0]["uid"], 1);
    }

    #[tokio::test]
    async fn archive_by_year_counts_and_lists_one_year() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let archive_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("Archive");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        // 2025-01-01T00:00:00Z
        const NEW_YEAR: i64 = 1_735_689_600;
        {
            let conn = test_open_db(dd, &user_hash);
            // The server has 7 messages; 6 are cached so far.
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "Archive", delimiter: Some("/"), parent: None, flags_csv: "\\Archive", is_subscribed: true, total_count: 7, unread_count: 1, uid_validity: 7, highest_modseq: 0 }).unwrap();
            let msg = |uid: u32, epoch: i64, flags: &'static str| {
                let id = format!("<m{uid}@example.com>");
                crate::db::messages::upsert_message(&conn, "Archive", uid, UpsertMessageParams { message_id: Some(&id), in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: flags, size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
            };
            // 2025: five messages, one unread; the first at 00:30 UTC on New Year's Day.
            msg(1, NEW_YEAR + 1800, "\\Seen");
            msg(2, NEW_YEAR + 86_400, "");
            msg(3, NEW_YEAR + 2 * 86_400, "\\Seen");
            msg(4, NEW_YEAR + 3 * 86_400, "\\Seen");
            msg(5, NEW_YEAR + 4 * 86_400, "\\Seen");
            // 2024.
            msg(6, NEW_YEAR - 10 * 86_400, "\\Seen");
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", []).unwrap();
        }
        let mock = MockImapClient::new().with_error(crate::imap::error::ImapError::AuthenticationFailed);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });

        let call = |path: String| {
            let app = app.clone();
            let mut req = Request::builder().uri(path).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            async move {
                let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
                let status = response.status();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default())
            }
        };

        // Years, newest first, with their unread messages; not complete yet (6 of 7).
        let (status, json) = call(format!("/api/folders/{archive_id}/years?tz_offset=60")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["years"], serde_json::json!([{ "year": 2025, "count": 5, "unread": 1 }, { "year": 2024, "count": 1, "unread": 0 }]));
        assert_eq!(json["cached_count"], 6);
        assert_eq!(json["total_count"], 7);
        assert_eq!(json["complete"], false);
        // UTC-5: the message of 00:30 UTC on New Year's Day is still 2024 there.
        let (_, json) = call(format!("/api/folders/{archive_id}/years?tz_offset=-300")).await;
        assert_eq!(json["years"][0]["count"], 4);
        assert_eq!(json["years"][1]["count"], 2);

        // Page 2 of 2025 (two per page), newest first.
        let (status, json) = call(format!("/api/folders/{archive_id}/messages?year=2025&tz_offset=60&per_page=2&page=1")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["total_count"], 5);
        let uids: Vec<u64> = json["messages"].as_array().unwrap().iter().map(|m| m["uid"].as_u64().unwrap()).collect();
        assert_eq!(uids, vec![3, 2]);
        let (_, json) = call(format!("/api/folders/{archive_id}/messages?year=2025&tz_offset=60&per_page=2&page=2&threads=false")).await;
        assert_eq!(json["messages"].as_array().unwrap().iter().map(|m| m["uid"].as_u64().unwrap()).collect::<Vec<_>>(), vec![1]);
        // In UTC-5 the New Year's Day message belongs to 2024.
        let (_, json) = call(format!("/api/folders/{archive_id}/messages?year=2024&tz_offset=-300")).await;
        assert_eq!(json["total_count"], 2);
        // Without a year: the whole folder, as before.
        let (_, json) = call(format!("/api/folders/{archive_id}/messages?per_page=50")).await;
        assert_eq!(json["total_count"], 6);

        // Input validation.
        for query in ["year=1899", "year=10000", "year=abc", "year=2025&tz_offset=841", "year=2025&tz_offset=-721"] {
            let (status, _) = call(format!("/api/folders/{archive_id}/messages?{query}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        }
        for query in ["tz_offset=900", "tz_offset=x"] {
            let (status, _) = call(format!("/api/folders/{archive_id}/years?{query}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        }

        // Once every message is cached the counts are complete.
        {
            let conn = test_open_db(dd, &user_hash);
            conn.execute("UPDATE folders SET total_count = 6 WHERE name = 'Archive'", []).unwrap();
        }
        let (_, json) = call(format!("/api/folders/{archive_id}/years")).await;
        assert_eq!(json["complete"], true);
    }

    #[tokio::test]
    async fn per_account_inbox_and_quick_filters() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        let (work, elsewhere) = {
            let conn = test_open_db(dd, &user_hash);
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 9, unread_count: 5, uid_validity: 7, highest_modseq: 0 }).unwrap();
            let fields = |name: &str, deliver_folder: Option<&str>| crate::db::fetch_accounts::AccountFields {
                name: name.into(), host: "imap.example.com".into(), port: 993, security: "tls".into(), username: format!("{}@example.com", name.to_lowercase()),
                auth: "password".into(), fetch_spam: false, enabled: true, apply_filters: false, cleanup_days: None, backfill_days: None,
                local_login: "alice@example.com".into(), deliver_folder: deliver_folder.map(str::to_string), mirror_deletes: None,
            };
            let work = crate::db::fetch_accounts::insert_account(&conn, &fields("Work", None), b"x", 1).unwrap();
            let elsewhere = crate::db::fetch_accounts::insert_account(&conn, &fields("Lists", Some("Lists")), b"x", 1).unwrap();
            let msg = |uid: u32, flags: &str, attach: bool, source: Option<&str>| {
                let id = format!("<q{uid}@example.com>");
                crate::db::messages::upsert_message(&conn, "INBOX", uid, UpsertMessageParams { message_id: Some(&id), in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid) * 1000, flags_csv: flags, size: 1, has_attachments: attach, snippet: "", reaction: None }).unwrap();
                crate::db::messages::set_fetched_from(&conn, "INBOX", uid, source).unwrap();
            };
            // From Work: 1-4 (2 and 4 unread, 3 starred with an attachment).
            msg(1, "\\Seen", false, Some("Work"));
            msg(2, "", false, Some("Work"));
            msg(3, "\\Seen,\\Flagged", true, Some("Work"));
            msg(4, "", true, Some("Work"));
            // Direct: 5-8 (5, 6 and 8 unread, 8 starred).
            msg(5, "", false, Some(""));
            msg(6, "", true, Some(""));
            msg(7, "\\Seen", false, Some(""));
            msg(8, "\\Flagged", false, Some(""));
            // Not known yet.
            msg(9, "\\Seen", false, None);
            // Outside the inbox: shown in the folder an account delivers into, not elsewhere.
            for folder in ["Lists", "Archive"] {
                crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: folder, delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
                crate::db::messages::upsert_message(&conn, folder, 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "L", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1000, flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
                crate::db::messages::set_fetched_from(&conn, folder, 1, Some("Lists")).unwrap();
            }
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", []).unwrap();
            (work, elsewhere)
        };
        let mock = MockImapClient::new().with_error(crate::imap::error::ImapError::AuthenticationFailed);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(dd), db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });
        let call = |path: String| {
            let app = app.clone();
            let mut req = Request::builder().uri(path).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            async move {
                let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
                let status = response.status();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default())
            }
        };
        let uids = |json: &serde_json::Value| -> Vec<u64> { json["messages"].as_array().unwrap().iter().map(|m| m["uid"].as_u64().unwrap()).collect() };

        // The accounts delivering into the inbox (not the one with its own folder).
        let (status, json) = call(format!("/api/folders/{inbox_id}/sources")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["accounts"], serde_json::json!([{ "id": work, "name": "Work", "username": "work@example.com", "auth": "password", "host": "imap.example.com", "unread": 2 }]));
        assert_eq!(json["direct_unread"], 3);
        assert_eq!(json["unknown"], 1);

        // One account's inbox, and the direct mail, paged.
        let (status, json) = call(format!("/api/folders/{inbox_id}/messages?source={work}&per_page=3")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((json["total_count"].as_u64(), uids(&json)), (Some(4), vec![4, 3, 2]));
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?source={work}&per_page=3&page=1")).await;
        assert_eq!(uids(&json), vec![1]);
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?source=direct&threads=false")).await;
        assert_eq!((json["total_count"].as_u64(), uids(&json)), (Some(4), vec![8, 7, 6, 5]));
        // Each message says which account it came through: none for direct mail.
        assert!(json["messages"].as_array().unwrap().iter().all(|m| m["fetched_from"].is_null()));
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?threads=false")).await;
        let from: Vec<(u64, serde_json::Value)> = json["messages"].as_array().unwrap().iter().map(|m| (m["uid"].as_u64().unwrap(), m["fetched_from"].clone())).collect();
        assert_eq!(from[..2], [(9, serde_json::Value::Null), (8, serde_json::Value::Null)], "not known yet, direct");
        assert!(from.iter().filter(|(uid, _)| *uid <= 4).all(|(_, f)| f == "Work"));
        // Outside the inbox only in a folder an account delivers into: elsewhere (moved
        // there) the stored source is not shown.
        for (folder, shown) in [("Lists", serde_json::json!("Lists")), ("Archive", serde_json::Value::Null)] {
            let id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt(folder);
            let (_, json) = call(format!("/api/folders/{id}/messages?threads=false")).await;
            assert_eq!((uids(&json), json["messages"][0]["fetched_from"].clone()), (vec![1], shown), "{folder}");
        }

        // Quick filters, alone, together, and with an account.
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?unread=1&per_page=2&page=1")).await;
        assert_eq!((json["total_count"].as_u64(), uids(&json)), (Some(5), vec![5, 4]));
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?flagged=1")).await;
        assert_eq!(uids(&json), vec![8, 3]);
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?has_attachment=true")).await;
        assert_eq!(uids(&json), vec![6, 4, 3]);
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?unread=1&has_attachment=1")).await;
        assert_eq!(uids(&json), vec![6, 4]);
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?source=direct&unread=1&flagged=1")).await;
        assert_eq!((json["total_count"].as_u64(), uids(&json)), (Some(1), vec![8]));
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?unread=0")).await;
        assert_eq!(json["total_count"], 9);

        // An account that does not exist; bad values.
        let (status, _) = call(format!("/api/folders/{inbox_id}/messages?source=999")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let _ = elsewhere;
        for query in ["source=abc", "source=-1", "unread=yes", "flagged=2"] {
            let (status, _) = call(format!("/api/folders/{inbox_id}/messages?{query}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        }
    }

    /// New inbox mail addressed to a connected account (its login or one of
    /// its identities) counts as that account's, also when it did not pass
    /// through Rave's fetcher.
    #[tokio::test]
    async fn per_account_inbox_counts_mail_addressed_to_the_account() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(dd, &user_hash);
        let search_engine = test_search_engine(dd);
        let work = {
            let conn = test_open_db(dd, &user_hash);
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 6, unread_count: 5, uid_validity: 7, highest_modseq: 0 }).unwrap();
            let fields = |name: &str, deliver_folder: Option<&str>| crate::db::fetch_accounts::AccountFields {
                name: name.into(), host: "imap.example.com".into(), port: 993, security: "tls".into(), username: format!("{}@example.com", name.to_lowercase()),
                auth: "password".into(), fetch_spam: false, enabled: true, apply_filters: false, cleanup_days: None, backfill_days: None,
                local_login: "alice@example.com".into(), deliver_folder: deliver_folder.map(str::to_string), mirror_deletes: None,
            };
            let work = crate::db::fetch_accounts::insert_account(&conn, &fields("Work", None), b"x", 1).unwrap();
            crate::db::fetch_accounts::insert_account(&conn, &fields("Lists", Some("Lists")), b"x", 1).unwrap();
            crate::db::identities::ensure_account_identity(&conn, work, "Alias@Example.net", "").unwrap();
            let addr = |a: &str| vec![EmailAddress { name: None, address: a.to_string() }];
            let header = |uid: u32, seen: bool, fetched_from: Option<&str>, delivered_to: &[&str], to: &str| ImapMessageHeader {
                uid,
                subject: Some("S".into()),
                from: addr("sender@example.org"),
                to: addr(to),
                date: None,
                date_epoch: i64::from(uid),
                flags: if seen { vec!["\\Seen".into()] } else { vec![] },
                has_attachments: false,
                size: 1,
                message_id: Some(format!("<r{uid}@example.org>")),
                in_reply_to: None,
                references: None,
                cc: vec![],
                reaction: None,
                fetched_from: fetched_from.map(str::to_string),
                delivered_to: delivered_to.iter().map(|a| a.to_string()).collect(), arrived: None,
            };
            let headers = vec![
                // Forwarded: Delivered-To names the account.
                header(1, false, Some(""), &["alice@example.com", "work@example.com"], "someone@example.org"),
                // To an identity of the account.
                header(2, false, Some(""), &[], "alias@example.net"),
                // To an account that delivers into another folder: direct here.
                header(3, false, Some(""), &[], "lists@example.com"),
                // Read: not in the unread counts.
                header(4, true, Some(""), &[], "WORK@example.com"),
                // Fetched by Rave from another account but addressed to this
                // one (forwarded there): the address it was sent to wins.
                header(5, false, Some("Old account"), &[], "work@example.com"),
                // No header fields from the server: not known yet.
                header(6, false, None, &[], "work@example.com"),
            ];
            crate::routes::messages::upsert_and_index_headers(&conn, "INBOX", &headers, &search_engine, &user_hash).unwrap();
            conn.execute("UPDATE folders SET messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", []).unwrap();
            work
        };
        let mock = MockImapClient::new().with_error(crate::imap::error::ImapError::AuthenticationFailed);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine, db_pool_manager: test_db_pool_manager(dd), ..test_services("/tmp") });
        let call = |path: String| {
            let app = app.clone();
            let mut req = Request::builder().uri(path).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            async move {
                let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
                let status = response.status();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default())
            }
        };

        let (status, json) = call(format!("/api/folders/{inbox_id}/sources")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["accounts"][0]["name"], "Work");
        assert_eq!(json["accounts"][0]["unread"], 3);
        assert_eq!(json["direct_unread"], 1);
        assert_eq!(json["unknown"], 1);
        let (_, json) = call(format!("/api/folders/{inbox_id}/messages?source={work}&threads=false")).await;
        let uids: Vec<u64> = json["messages"].as_array().unwrap().iter().map(|m| m["uid"].as_u64().unwrap()).collect();
        assert_eq!(uids, vec![5, 4, 2, 1]);
    }

    #[tokio::test]
    async fn display_preferences_carry_layout_options() {
        let t = TagTestApp::new();
        let (status, prefs) = t.call("GET", "/api/settings/display", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(prefs["reading_pane"], "right");
        assert_eq!(prefs["conversation_view"], true);
        assert_eq!(prefs["mark_read_delay"], 0);
        assert_eq!(prefs["archive_by_year"], true);
        assert_eq!(prefs["keyboard_shortcuts"], "gmail");

        // The shortcut set follows the account; an unknown one is refused.
        let (status, prefs) = t
            .call("PUT", "/api/settings/display", Some(serde_json::json!({ "keyboard_shortcuts": "thunderbird" })))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(prefs["keyboard_shortcuts"], "thunderbird");
        let (status, _) = t
            .call("PUT", "/api/settings/display", Some(serde_json::json!({ "keyboard_shortcuts": "emacs" })))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, prefs) = t.call("GET", "/api/settings/display", None).await;
        assert_eq!(prefs["keyboard_shortcuts"], "thunderbird");

        // Quick filter chips: null = all (the default), "" = none, a subset;
        // an unknown chip is refused.
        assert!(prefs["quick_filters"].is_null());
        let (status, prefs) = t
            .call("PUT", "/api/settings/display", Some(serde_json::json!({ "quick_filters": "flagged,unread" })))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(prefs["quick_filters"], "unread,flagged");
        let (status, body) = t
            .call("PUT", "/api/settings/display", Some(serde_json::json!({ "quick_filters": "unread,important" })))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (_, prefs) = t.call("GET", "/api/settings/display", None).await;
        assert_eq!(prefs["quick_filters"], "unread,flagged");
        let (_, prefs) = t.call("PUT", "/api/settings/display", Some(serde_json::json!({ "quick_filters": "" }))).await;
        assert_eq!(prefs["quick_filters"], "");
        let (_, prefs) = t.call("PUT", "/api/settings/display", Some(serde_json::json!({ "quick_filters": null }))).await;
        assert!(prefs["quick_filters"].is_null());

        let (status, prefs) = t
            .call("PUT", "/api/settings/display", Some(serde_json::json!({ "archive_by_year": false })))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(prefs["archive_by_year"], false);

        let (status, prefs) = t
            .call("PUT", "/api/settings/display", Some(serde_json::json!({ "reading_pane": "bottom", "conversation_view": false, "mark_read_delay": 5 })))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(prefs["reading_pane"], "bottom");
        assert_eq!(prefs["conversation_view"], false);
        assert_eq!(prefs["mark_read_delay"], 5);

        // Another setting leaves them alone; a later read (another device) sees them.
        t.call("PUT", "/api/settings/display", Some(serde_json::json!({ "density": "compact" }))).await;
        let (_, prefs) = t.call("GET", "/api/settings/display", None).await;
        assert_eq!(prefs["reading_pane"], "bottom");
        assert_eq!(prefs["conversation_view"], false);
        assert_eq!(prefs["mark_read_delay"], 5);

        // Bad values are refused with 400 and change nothing.
        for bad in [serde_json::json!({ "reading_pane": "left" }), serde_json::json!({ "mark_read_delay": 61 }), serde_json::json!({ "mark_read_delay": -2 })] {
            let (status, _) = t.call("PUT", "/api/settings/display", Some(bad)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        let (_, prefs) = t.call("GET", "/api/settings/display", None).await;
        assert_eq!(prefs["reading_pane"], "bottom");
        assert_eq!(prefs["mark_read_delay"], 5);
    }

    #[tokio::test]
    async fn get_message_returns_sanitized_html() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");

        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        // First, we need the message header in cache (fetch_headers first).
        let mock = MockImapClient::new()
            .with_headers(vec![ImapMessageHeader {
                uid: 42,
                subject: Some("Test Subject".to_string()),
                from: vec![EmailAddress {
                    name: Some("Alice".to_string()),
                    address: "alice@example.com".to_string(),
                }],
                to: vec![EmailAddress {
                    name: None,
                    address: "bob@example.com".to_string(),
                }],
                date: Some("2024-01-01T10:00:00Z".to_string()),
                date_epoch: 0,
                flags: vec!["\\Seen".to_string()],
                has_attachments: false,
                size: 1024,
                message_id: None,
                in_reply_to: None,
                references: None,
                cc: vec![],
                reaction: None, fetched_from: None, delivered_to: vec![], arrived: None,
            }])
            .with_bodies(vec![ImapMessageBody {
                uid: 42,
                text_plain: Some("Hello plain text".to_string()),
                text_html: Some(
                    "<p>Hello</p><script>alert('xss')</script><b>bold</b>".to_string(),
                ),
                attachments: vec![],
                raw_headers: String::new(),
                pgp_status: None,
            }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config: config.clone(), store: store.clone(), imap_client: imap_client.clone(), search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        // First, populate the message cache by listing messages.
        let mut req1 = Request::builder()
            .uri(format!("/api/folders/{inbox_id}/messages"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req1 = req1.header(name, value);
        }
        let response = app
            .oneshot(req1.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        // Now get the full message.
        let app2 = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });
        let inbox_id2 = cipher.encrypt("INBOX");
        let mut req2 = Request::builder()
            .uri(format!("/api/messages/{inbox_id2}/42"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req2 = req2.header(name, value);
        }
        let response = app2
            .oneshot(req2.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        assert_eq!(json["uid"], 42);
        assert_eq!(json["subject"], "Test Subject");

        // Script tag is preserved (frontend handles security via iframe sandbox).
        let html = json["html"].as_str().unwrap();
        assert!(html.contains("script"));
        assert!(html.contains("<b>bold</b>"));
        assert!(html.contains("<p>Hello</p>"));

        // Plain text should be preserved.
        assert_eq!(json["text"], "Hello plain text");

        // Flags should be an array.
        assert!(json["flags"].is_array());

        // to_addresses should be an array.
        assert!(json["to_addresses"].is_array());
    }

    #[tokio::test]
    async fn update_flags_returns_200() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        // Seed a message in the cache.
        let conn = test_open_db(
            data_dir.path().to_str().unwrap(),
            &user_hash,
        );
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        crate::db::messages::upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Test", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 0, flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None })
        .unwrap();
        drop(conn);

        let mock = MockImapClient::new();
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("PATCH")
            .uri(format!("/api/messages/{inbox_id}/1/flags"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"flags":["\\Seen","\\Flagged"],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn update_flags_rejects_invalid_flag_characters() {
        // Flag values must be IMAP atom characters (RFC 3501 §9). A value
        // containing a space — e.g. two flags accidentally joined into one
        // string — must be rejected with 400 before reaching the IMAP client.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let mock = MockImapClient::new();
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("PATCH")
            .uri("/api/messages/INBOX/1/flags")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"flags":["\\Seen \\Flagged"],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        // BAD_REQUEST confirms rejection at the validation layer — the IMAP
        // error path returns SERVICE_UNAVAILABLE (503), not 400.
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "BAD_REQUEST");
    }

    #[tokio::test]
    async fn update_flags_rejects_empty_flag() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let mock = MockImapClient::new();
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("PATCH")
            .uri("/api/messages/INBOX/1/flags")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"flags":[""],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn move_message_returns_200() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");
        let archive_id = cipher.encrypt("Archive");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        // Seed a message in the cache.
        let conn = test_open_db(
            data_dir.path().to_str().unwrap(),
            &user_hash,
        );
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        crate::db::messages::upsert_message(&conn, "INBOX", 42, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Test", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 0, flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None })
        .unwrap();
        drop(conn);
        index_needles(data_dir.path().to_str().unwrap(), &user_hash, "INBOX", &[42, 43]);

        let mock = MockImapClient::new();
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let move_body = format!(r#"{{"from_folder":"{inbox_id}","to_folder":"{archive_id}","uid":42}}"#);
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/move")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(move_body)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        // The moved message left the index; the other one stayed.
        assert_eq!(
            needle_hits(data_dir.path().to_str().unwrap(), &user_hash),
            vec![("INBOX".to_string(), 43)]
        );
    }

    /// Move INBOX/42 (with this Message-ID) to Archive through the API; returns
    /// the response JSON and how often the mock searched by Message-ID.
    async fn move_42(mock: MockImapClient, message_id: Option<&str>) -> (serde_json::Value, u32) {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        crate::db::messages::upsert_message(&conn, "INBOX", 42, UpsertMessageParams { message_id, in_reply_to: None, references_header: None, subject: "Test", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 0, flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None })
            .unwrap();
        drop(conn);

        let mock = Arc::new(mock);
        let imap_client: Arc<dyn ImapClient> = mock.clone();
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });
        let move_body = format!(r#"{{"from_folder":"{}","to_folder":"{}","uid":42}}"#, cipher.encrypt("INBOX"), cipher.encrypt("Archive"));
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/move")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::from(move_body)).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let searches = *mock.message_id_searches.lock().unwrap();
        (serde_json::from_slice(&body).unwrap(), searches)
    }

    #[tokio::test]
    async fn move_takes_the_new_uid_from_copyuid() {
        let mock = MockImapClient::new().with_copyuid(vec![(41, 900), (42, 901)]).with_message_id_uid(5);
        let (json, searches) = move_42(mock, Some("<m@x>")).await;
        assert_eq!(json["new_uid"], 901);
        assert_eq!(searches, 0, "no Message-ID search when the server gave COPYUID");
    }

    #[tokio::test]
    async fn move_without_copyuid_searches_by_message_id() {
        let mock = MockImapClient::new().with_message_id_uid(77);
        let (json, searches) = move_42(mock, Some("<m@x>")).await;
        assert_eq!(json["new_uid"], 77);
        assert_eq!(searches, 1);

        // No COPYUID and no Message-ID: the new UID is unknown.
        let (json, searches) = move_42(MockImapClient::new().with_message_id_uid(77), None).await;
        assert!(json["new_uid"].is_null());
        assert_eq!(searches, 0);
    }

    #[tokio::test]
    async fn delete_message_returns_200() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        // Seed a message in the cache.
        let conn = test_open_db(
            data_dir.path().to_str().unwrap(),
            &user_hash,
        );
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        crate::db::messages::upsert_message(&conn, "INBOX", 7, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Test", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 0, flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None })
        .unwrap();
        drop(conn);
        index_needles(data_dir.path().to_str().unwrap(), &user_hash, "INBOX", &[7, 8]);

        let mock = MockImapClient::new();
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("DELETE")
            .uri(format!("/api/messages/{inbox_id}/7"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        // The deleted message left the index; the other one stayed.
        assert_eq!(
            needle_hits(data_dir.path().to_str().unwrap(), &user_hash),
            vec![("INBOX".to_string(), 8)]
        );
    }

    /// Seeds two messages (uids 1 and 2) in `folder` and returns the app + encrypted folder id.
    fn setup_bulk_test_messages(
        data_dir: &TempDir,
        folder: &str,
    ) -> (axum::Router, crate::folder_cipher::FolderId, String, String, String, String) {
        setup_bulk_test_messages_with(data_dir, folder, MockImapClient::new())
    }

    fn setup_bulk_test_messages_with(
        data_dir: &TempDir,
        folder: &str,
        mock: MockImapClient,
    ) -> (axum::Router, crate::folder_cipher::FolderId, String, String, String, String) {
        let static_dir = setup_static_dir();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let folder_id = cipher.encrypt(folder);

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: folder, delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        crate::db::messages::upsert_message(&conn, folder, 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Test 1", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 0, flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None })
        .unwrap();
        crate::db::messages::upsert_message(&conn, folder, 2, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Test 2", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 0, flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None })
        .unwrap();
        drop(conn);

        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices {
            config,
            store,
            imap_client,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()),
            db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        (app, folder_id, browser_id, account_id, token, user_hash)
    }

    #[tokio::test]
    async fn bulk_update_flags_marks_all_valid_uids() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");

        let mut req = Request::builder()
            .method("PATCH")
            .uri(format!("/api/messages/{folder_id}/flags/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"uids":[1,2],"flags":["\\Seen"],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([]));

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let flags1: String = conn
            .query_row("SELECT flags FROM messages WHERE folder='INBOX' AND uid=1", [], |r| r.get(0))
            .unwrap();
        let flags2: String = conn
            .query_row("SELECT flags FROM messages WHERE folder='INBOX' AND uid=2", [], |r| r.get(0))
            .unwrap();
        assert!(flags1.contains("\\Seen"));
        assert!(flags2.contains("\\Seen"));
    }

    #[tokio::test]
    async fn bulk_update_flags_reports_failed_uids_but_still_applies_valid_ones() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");

        // uid 999 does not exist in this folder.
        let mut req = Request::builder()
            .method("PATCH")
            .uri(format!("/api/messages/{folder_id}/flags/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"uids":[1,999],"flags":["\\Seen"],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([999]));

        // The valid uid was still updated despite the invalid one in the batch.
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let flags1: String = conn
            .query_row("SELECT flags FROM messages WHERE folder='INBOX' AND uid=1", [], |r| r.get(0))
            .unwrap();
        assert!(flags1.contains("\\Seen"));
    }

    #[tokio::test]
    async fn bulk_update_flags_all_invalid_uids_is_noop_not_error() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, _user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");

        let mut req = Request::builder()
            .method("PATCH")
            .uri(format!("/api/messages/{folder_id}/flags/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"uids":[998,999],"flags":["\\Seen"],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([998, 999]));
    }

    #[tokio::test]
    async fn bulk_update_flags_empty_uids_is_noop() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, _user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");

        let mut req = Request::builder()
            .method("PATCH")
            .uri(format!("/api/messages/{folder_id}/flags/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"uids":[],"flags":["\\Seen"],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn bulk_move_messages_moves_all_valid_uids() {
        let data_dir = TempDir::new().unwrap();
        let (app, inbox_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let archive_id = cipher.encrypt("Archive");

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        drop(conn);

        let move_body = format!(
            r#"{{"from_folder":"{inbox_id}","to_folder":"{archive_id}","uids":[1,2]}}"#
        );
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/move/bulk")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(move_body)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([]));

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[tokio::test]
    async fn bulk_move_messages_reports_failed_uids_but_still_moves_valid_ones() {
        let data_dir = TempDir::new().unwrap();
        let (app, inbox_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let archive_id = cipher.encrypt("Archive");

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        drop(conn);

        index_needles(data_dir.path().to_str().unwrap(), &user_hash, "INBOX", &[1, 2]);

        let move_body = format!(
            r#"{{"from_folder":"{inbox_id}","to_folder":"{archive_id}","uids":[1,999]}}"#
        );
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/move/bulk")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(move_body)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([999]));

        // uid 1 was removed from the source cache; uid 2 (not requested) stayed put.
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX' AND uid=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
        let untouched: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX' AND uid=2", [], |r| r.get(0))
            .unwrap();
        assert_eq!(untouched, 1);
        drop(conn);
        assert_eq!(
            needle_hits(data_dir.path().to_str().unwrap(), &user_hash),
            vec![("INBOX".to_string(), 2)]
        );
    }

    #[tokio::test]
    async fn bulk_move_messages_reports_uids_the_server_no_longer_has() {
        // The server moved only uid 1 (COPYUID 1 -> 7); uid 2 was still in the
        // cache but gone from the server: not found, and its row is dropped.
        let data_dir = TempDir::new().unwrap();
        let (app, inbox_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages_with(&data_dir, "INBOX", MockImapClient::new().with_copyuid(vec![(1, 7)]));
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let trash_id = cipher.encrypt("Trash");
        let body = format!(r#"{{"from_folder":"{inbox_id}","to_folder":"{trash_id}","uids":[1,2]}}"#);
        let (status, json) = post_json(app, "/api/messages/move/bulk", body, (&browser_id, &account_id, &token)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["failed_uids"], serde_json::json!([2]));
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[tokio::test]
    async fn conversation_uids_resolve_a_rows_whole_conversation_in_the_list() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, user_hash) = setup_bulk_test_messages(&data_dir, "Homelab");
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        // uids 1 and 2 are messages of their own; 10..=14 one conversation of alerts.
        for uid in 10..=14u32 {
            let mid = format!("<alert{uid}@example.com>");
            crate::db::messages::upsert_message(&conn, "Homelab", uid, UpsertMessageParams { message_id: Some(&mid), in_reply_to: Some("<alerts@example.com>"), references_header: Some("<alerts@example.com>"), subject: "Alert", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: if uid == 14 { "" } else { "\\Seen" }, size: 0, has_attachments: false, snippet: "", reaction: None })
                .unwrap();
        }
        drop(conn);
        let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
        let uri = format!("/api/messages/{folder_id}/conversations");

        let (status, json) = post_json(app.clone(), &uri, r#"{"uids":[14,1,99]}"#.into(), auth).await;
        assert_eq!(status, StatusCode::OK);
        let mut uids: Vec<u32> = serde_json::from_value(json["uids"].clone()).unwrap();
        uids.sort_unstable();
        assert_eq!(uids, vec![1, 10, 11, 12, 13, 14]);
        assert_eq!(json["missing"], serde_json::json!([99]));

        // In the Unread list the row stands for the unread messages only.
        let (_, json) = post_json(app.clone(), &uri, r#"{"uids":[14],"list":"unread=1"}"#.into(), auth).await;
        assert_eq!(json["uids"], serde_json::json!([14]));

        let (status, _) = post_json(app, &uri, r#"{"uids":[14],"list":"year=abc"}"#.into(), auth).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    async fn post_json(app: axum::Router, uri: &str, body: String, auth: (&str, &str, &str)) -> (StatusCode, serde_json::Value) {
        let mut req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(auth.0, auth.1, auth.2) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    async fn send_json(app: axum::Router, method: &str, uri: &str, body: Option<String>, auth: (&str, &str, &str)) -> (StatusCode, serde_json::Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(auth.0, auth.1, auth.2) {
            req = req.header(name, value);
        }
        let body = body.map(Body::from).unwrap_or_else(Body::empty);
        let response = app.oneshot(req.body(body).unwrap()).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    #[tokio::test]
    async fn swipe_actions_are_saved_with_the_display_preferences() {
        let data_dir = TempDir::new().unwrap();
        let (app, _folder_id, browser_id, account_id, token, _user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
        let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());

        let (status, json) = send_json(app.clone(), "GET", "/api/settings/display", None, auth).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["swipe_right"], "read");
        assert_eq!(json["swipe_left"], "archive");

        let body = r#"{"swipe_right":"star","swipe_left":"snooze"}"#.to_string();
        let (status, json) = send_json(app.clone(), "PUT", "/api/settings/display", Some(body), auth).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["swipe_right"], "star");
        assert_eq!(json["swipe_left"], "snooze");

        let body = r#"{"swipe_left":"launch"}"#.to_string();
        let (status, json) = send_json(app.clone(), "PUT", "/api/settings/display", Some(body), auth).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");

        let (_, json) = send_json(app.clone(), "GET", "/api/settings/display", None, auth).await;
        assert_eq!(json["swipe_right"], "star");
        assert_eq!(json["swipe_left"], "snooze", "a rejected value leaves the saved one");

        // The opened message's swipes (V059).
        assert_eq!(json["reader_swipe_right"], "back");
        assert_eq!(json["reader_swipe_left"], "next");
        let body = r#"{"reader_swipe_right":"previous","reader_swipe_left":"none"}"#.to_string();
        let (status, json) = send_json(app.clone(), "PUT", "/api/settings/display", Some(body), auth).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["reader_swipe_right"], "previous");
        assert_eq!(json["reader_swipe_left"], "none");
        let body = r#"{"reader_swipe_left":"archive"}"#.to_string();
        let (status, json) = send_json(app.clone(), "PUT", "/api/settings/display", Some(body), auth).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    }

    #[tokio::test]
    async fn snoozing_moves_the_conversation_and_records_it() {
        let data_dir = TempDir::new().unwrap();
        let (app, inbox_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        conn.execute_batch(
            "UPDATE messages SET message_id = '<one@x>', thread_id = '<one@x>' WHERE uid = 1;
             UPDATE messages SET message_id = '<two@x>', thread_id = '<one@x>' WHERE uid = 2;",
        )
        .unwrap();
        drop(conn);

        let body = format!(r#"{{"folder_id":"{inbox_id}","uids":[2],"until":"2099-01-05T07:00:00Z"}}"#);
        let (status, json) = post_json(app, "/api/snooze", body, (&browser_id, &account_id, &token)).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["folder"], "Snoozed");

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX'", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "both messages of the conversation left INBOX");
        let rows: Vec<(String, String, i64)> = conn
            .prepare("SELECT message_id, original_folder, wake_at FROM snoozed_messages ORDER BY message_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "<one@x>");
        assert_eq!(rows[0].1, "INBOX");
        assert_eq!(rows[0].2, chrono::DateTime::parse_from_rfc3339("2099-01-05T07:00:00Z").unwrap().timestamp());
        assert!(crate::db::folders::get_folder(&conn, "Snoozed").unwrap().is_some());
    }

    #[tokio::test]
    async fn moving_out_of_snoozed_by_hand_cancels_the_snooze() {
        let data_dir = TempDir::new().unwrap();
        let (app, snoozed_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "Snoozed");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let archive_id = cipher.encrypt("Archive");
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        conn.execute_batch(
            "UPDATE messages SET message_id = '<one@x>' WHERE uid = 1;
             UPDATE messages SET message_id = '<two@x>' WHERE uid = 2;
             INSERT INTO snoozed_messages (message_id, snoozed_folder, original_folder, wake_at, subject, group_id, created_at)
             VALUES ('<one@x>', 'Snoozed', 'INBOX', 4070934000, 's', 'g1', 0),
                    ('<two@x>', 'Snoozed', 'INBOX', 4070934000, 's', 'g2', 0);",
        )
        .unwrap();
        drop(conn);

        let body = format!(r#"{{"from_folder":"{snoozed_id}","to_folder":"{archive_id}","uids":[1]}}"#);
        let (status, _) = post_json(app, "/api/messages/move/bulk", body, (&browser_id, &account_id, &token)).await;
        assert_eq!(status, StatusCode::OK);

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let left: Vec<String> = conn
            .prepare("SELECT message_id FROM snoozed_messages")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(left, vec!["<two@x>".to_string()]);
    }

    #[tokio::test]
    async fn bulk_move_messages_empty_uids_is_noop() {
        let data_dir = TempDir::new().unwrap();
        let (app, inbox_id, browser_id, account_id, token, _user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let archive_id = cipher.encrypt("Archive");

        let move_body = format!(
            r#"{{"from_folder":"{inbox_id}","to_folder":"{archive_id}","uids":[]}}"#
        );
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/move/bulk")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(move_body)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([]));
    }

    /// Emptying the trash: all of it for good, on the server and in the cache;
    /// another folder is refused.
    #[tokio::test]
    async fn empty_folder_empties_the_trash_and_refuses_other_folders() {
        let data_dir = TempDir::new().unwrap();
        let (_, _, browser_id, account_id, token, user_hash) = setup_bulk_test_messages(&data_dir, "Trash");
        let static_dir = setup_static_dir();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
        let mock = Arc::new(MockImapClient::new().with_mailbox(&[("Trash", 2), ("INBOX", 1)]));
        let store = test_store();
        let (browser_id2, account_id2, token2) = setup_test_account(&store, "alice@example.com");
        let _ = (browser_id, account_id, token);
        let app = create_router(AppServices {
            config,
            store,
            imap_client: mock.clone() as Arc<dyn ImapClient>,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()),
            db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token2);
        let post = |folder: &str| {
            let mut req = Request::builder()
                .method("POST")
                .uri(format!("/api/folders/{}/empty", cipher.encrypt(folder)))
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(&browser_id2, &account_id2, &token2) {
                req = req.header(name, value);
            }
            req.body(Body::from("{}")).unwrap()
        };

        let response = app.clone().oneshot(post("INBOX")).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(mock.mailbox()["INBOX"].len(), 1, "the inbox is never emptied");

        let response = app.oneshot(post("Trash")).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["deleted"], 2);
        assert!(mock.mailbox()["Trash"].is_empty(), "deleted on the server");
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM messages WHERE folder='Trash'", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "and in the cache");
    }

    /// Only the folder the web app offers to empty: a leaf name is not
    /// enough, and a plain "Trash" beside a folder flagged `\Trash` is refused.
    #[tokio::test]
    async fn empty_folder_takes_the_flagged_folder_and_whole_names_only() {
        let data_dir = TempDir::new().unwrap();
        let (_, _, _, _, _, user_hash) = setup_bulk_test_messages(&data_dir, "Trash");
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        for (name, flags) in [("Work/Trash", ""), ("firmware.bin", ""), ("Gelöscht", "\\HasNoChildren,\\Trash")] {
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name, delimiter: None, parent: None, flags_csv: flags, is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
                .unwrap();
        }
        let static_dir = setup_static_dir();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
        let mock = Arc::new(MockImapClient::new().with_mailbox(&[("Trash", 2), ("Work/Trash", 1), ("firmware.bin", 1), ("Gelöscht", 3)]));
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let app = create_router(AppServices {
            config,
            store,
            imap_client: mock.clone() as Arc<dyn ImapClient>,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()),
            db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let post = |folder: &str| {
            let mut req = Request::builder()
                .method("POST")
                .uri(format!("/api/folders/{}/empty", cipher.encrypt(folder)))
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            req.body(Body::from("{}")).unwrap()
        };

        for folder in ["Work/Trash", "firmware.bin", "Trash"] {
            let response = app.clone().oneshot(post(folder)).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{folder}");
            assert!(!mock.mailbox()[folder].is_empty(), "{folder} is left alone");
        }
        let response = app.oneshot(post("Gelöscht")).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(mock.mailbox()["Gelöscht"].is_empty(), "the folder flagged \\Trash is emptied");
    }

    #[tokio::test]
    async fn bulk_delete_messages_deletes_all_valid_uids() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");
        // Message 1 was fetched from another account (in the fetch ledger).
        test_open_db(data_dir.path().to_str().unwrap(), &user_hash)
            .execute_batch(
                "UPDATE messages SET message_id = '<f@x>' WHERE uid = 1;
                 INSERT INTO fetch_accounts (id, name, host, username, password_enc, created_at, updated_at)
                     VALUES (1, 'Gmail', 'imap.gmail.com', 'a@gmail.com', x'00', 0, 0);
                 INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result)
                     VALUES (1, 'INBOX', 9, 1, '<f@x>', 0, 0, 'lmtp');",
            )
            .unwrap();

        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/messages/{folder_id}/delete/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"uids":[1,2]}"#)).unwrap())
            .await
            .unwrap();
        // Deleted for good on purpose: cleanup at the source may trash it there.
        let tombstones: Vec<(String, String)> = test_open_db(data_dir.path().to_str().unwrap(), &user_hash)
            .prepare("SELECT message_key, origin FROM fetch_tombstones")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(tombstones, vec![("<f@x>".to_string(), "user".to_string())]);

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([]));

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[tokio::test]
    async fn bulk_delete_messages_reports_failed_uids_but_still_deletes_valid_ones() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");
        index_needles(data_dir.path().to_str().unwrap(), &user_hash, "INBOX", &[1, 2]);

        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/messages/{folder_id}/delete/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"uids":[1,999]}"#)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([999]));

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let uid1_remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX' AND uid=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(uid1_remaining, 0);
        let uid2_untouched: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX' AND uid=2", [], |r| r.get(0))
            .unwrap();
        assert_eq!(uid2_untouched, 1);
        drop(conn);
        assert_eq!(
            needle_hits(data_dir.path().to_str().unwrap(), &user_hash),
            vec![("INBOX".to_string(), 2)]
        );
    }

    #[tokio::test]
    async fn bulk_delete_messages_empty_uids_is_noop() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");

        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/messages/{folder_id}/delete/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"uids":[]}"#)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["failed_uids"], serde_json::json!([]));

        // Both seeded messages are untouched.
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE folder='INBOX'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 2);
    }

    #[tokio::test]
    async fn bulk_update_flags_rejects_invalid_flag_characters() {
        let data_dir = TempDir::new().unwrap();
        let (app, folder_id, browser_id, account_id, token, _user_hash) =
            setup_bulk_test_messages(&data_dir, "INBOX");

        let mut req = Request::builder()
            .method("PATCH")
            .uri(format!("/api/messages/{folder_id}/flags/bulk"))
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"uids":[1,2],"flags":["\\Seen \\Flagged"],"add":true}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    /// Whether the body text "Hello plain text" of INBOX/42 is in the index.
    fn body_indexed(data_dir: &str, user_hash: &str) -> bool {
        let index = test_search_engine(data_dir).open_user_index(user_hash).unwrap();
        let (results, _) = index
            .search(&crate::search::engine::SearchQuery { text: "plain".into(), limit: 10, ..Default::default() })
            .unwrap();
        results.iter().any(|r| r.folder == "INBOX" && r.uid == 42)
    }

    #[tokio::test]
    async fn get_message_indexes_a_fetched_body_but_not_a_cached_one() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let data_path = data_dir.path().to_str().unwrap().to_string();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(&data_path, &user_hash);

        let mock = MockImapClient::new()
            .with_headers(vec![ImapMessageHeader {
                uid: 42,
                subject: Some("Test Subject".to_string()),
                from: vec![EmailAddress { name: None, address: "alice@example.com".to_string() }],
                to: vec![],
                date: Some("2024-01-01T10:00:00Z".to_string()),
                date_epoch: 0,
                flags: vec![],
                has_attachments: false,
                size: 1024,
                message_id: None,
                in_reply_to: None,
                references: None,
                cc: vec![],
                reaction: None, fetched_from: None, delivered_to: vec![], arrived: None,
            }])
            .with_bodies(vec![ImapMessageBody {
                uid: 42,
                text_plain: Some("Hello plain text".to_string()),
                text_html: None,
                attachments: vec![],
                raw_headers: String::new(),
                pgp_status: None,
            }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(&data_path), db_pool_manager: test_db_pool_manager(&data_path), ..test_services("/tmp") });

        let get = |uri: String| {
            let mut req = Request::builder().uri(uri).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            req.body(Body::empty()).unwrap()
        };

        // Cache the header, then open the message: its body is fetched from IMAP.
        let response = app.clone().oneshot(get(format!("/api/folders/{inbox_id}/messages"))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app.clone().oneshot(get(format!("/api/messages/{inbox_id}/42"))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        // Indexing runs in the background; wait for it.
        let mut indexed = false;
        for _ in 0..100 {
            if body_indexed(&data_path, &user_hash) {
                indexed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(indexed, "a freshly fetched body must be indexed");

        // Opening it again serves the cached body and must not index again.
        // The background indexing task may still hold the index writer for a moment.
        let mut deleted = false;
        for _ in 0..100 {
            if test_search_engine(&data_path)
                .open_user_index(&user_hash)
                .and_then(|index| index.delete_message(42, "INBOX"))
                .is_ok()
            {
                deleted = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(deleted, "could not take the index writer");
        let response = app.oneshot(get(format!("/api/messages/{inbox_id}/42"))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!body_indexed(&data_path, &user_hash), "a cached body must not be indexed again");
    }

    fn body_row(data_dir: &str, user_hash: &str) -> (bool, i64, bool) {
        test_open_db(data_dir, user_hash)
            .query_row("SELECT body_cached, body_opened_at, indexed FROM messages WHERE uid = 42", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
    }

    /// Drop the body as the cache policy would once the mail is old.
    fn prune_body(data_dir: &str, user_hash: &str) {
        let far_future = crate::body_cache::now() + 1000 * 86400;
        let n = crate::body_cache::prune(&test_open_db(data_dir, user_hash), &crate::body_cache::Policy::default(), far_future, 10).unwrap();
        assert_eq!(n, 1);
        assert!(!body_row(data_dir, user_hash).0);
    }

    /// A body the cache policy dropped is fetched from IMAP when the message
    /// is opened (and cached again, as opened now), also for the reply quote
    /// (`by-message-id`). IMAP out of reach is an error, not a deleted message.
    #[tokio::test]
    async fn get_message_fetches_a_dropped_body_again() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let data_path = data_dir.path().to_str().unwrap().to_string();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(&data_path, &user_hash);

        let mock = Arc::new(
            MockImapClient::new()
                .with_headers(vec![ImapMessageHeader {
                    uid: 42,
                    subject: Some("Old mail".to_string()),
                    from: vec![EmailAddress { name: None, address: "bob@example.com".to_string() }],
                    to: vec![],
                    date: Some("2020-01-01T10:00:00Z".to_string()),
                    date_epoch: 1_577_872_800,
                    flags: vec![],
                    has_attachments: false,
                    size: 1024,
                    message_id: Some("<old-1@example.com>".to_string()),
                    in_reply_to: None,
                    references: None,
                    cc: vec![],
                    reaction: None, fetched_from: None, delivered_to: vec![], arrived: None,
                }])
                .with_bodies(vec![ImapMessageBody {
                    uid: 42,
                    text_plain: Some("Hello plain text".to_string()),
                    text_html: None,
                    attachments: vec![],
                    raw_headers: "Message-ID: <old-1@example.com>\r\n".to_string(),
                    pgp_status: None,
                }]),
        );
        let imap_client: Arc<dyn ImapClient> = mock.clone();
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(&data_path), db_pool_manager: test_db_pool_manager(&data_path), ..test_services("/tmp") });
        let request = |method: &str, uri: String, body: Option<&str>| {
            let mut req = Request::builder().method(method).uri(uri).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            match body {
                Some(b) => req.header("content-type", "application/json").body(Body::from(b.to_string())).unwrap(),
                None => req.body(Body::empty()).unwrap(),
            }
        };
        let text_of = |body: &[u8]| serde_json::from_slice::<serde_json::Value>(body).unwrap()["text"].as_str().map(String::from);

        let response = app.clone().oneshot(request("GET", format!("/api/folders/{inbox_id}/messages"), None)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app.clone().oneshot(request("GET", format!("/api/messages/{inbox_id}/42"), None)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let mut row = body_row(&data_path, &user_hash);
        for _ in 0..100 {
            if row.2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            row = body_row(&data_path, &user_hash);
        }
        assert!(row.0 && row.1 > 0 && row.2, "cached, opened and indexed: {row:?}");

        // Old mail: dropped once it is no longer recently opened.
        prune_body(&data_path, &user_hash);
        let response = app.clone().oneshot(request("GET", format!("/api/messages/{inbox_id}/42"), None)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(text_of(&body).as_deref(), Some("Hello plain text"));
        assert_eq!(mock.fetch_body_calls().len(), 2, "fetched again");
        assert!(body_row(&data_path, &user_hash).0, "and cached again");

        // A reply to it quotes the body: the draft asks for it by Message-ID.
        prune_body(&data_path, &user_hash);
        let response = app
            .clone()
            .oneshot(request("POST", "/api/messages/by-message-id".to_string(), Some(r#"{"message_id":"<old-1@example.com>"}"#)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(text_of(&body).as_deref(), Some("Hello plain text"));

        // IMAP out of reach: an error, and the message is not forgotten.
        prune_body(&data_path, &user_hash);
        mock.fail_with(Some(crate::imap::client::ImapError::ConnectionFailed(crate::error::ConnectError::Timeout)));
        let response = app.clone().oneshot(request("GET", format!("/api/messages/{inbox_id}/42"), None)).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let rows: i64 = test_open_db(&data_path, &user_hash).query_row("SELECT COUNT(*) FROM messages WHERE uid = 42", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1);
        mock.fail_with(None);
        let response = app.oneshot(request("GET", format!("/api/messages/{inbox_id}/42"), None)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    // -----------------------------------------------------------------------
    // Attachment download tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn download_attachment_returns_binary_with_correct_headers() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let attachment_data: Vec<u8> = vec![0xDE, 0xAD, 0xBE, 0xEF];
        let mock = MockImapClient::new().with_bodies(vec![ImapMessageBody {
            uid: 42,
            text_plain: Some("text".to_string()),
            text_html: None,
            attachments: vec![ImapAttachment {
                filename: Some("document.pdf".to_string()),
                content_type: "application/pdf".to_string(),
                size: 4,
                data: attachment_data.clone(),
                content_id: None,
            }],
            raw_headers: String::new(),
            pgp_status: None,
        }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri(format!("/api/messages/{inbox_id}/42/attachments/0"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        // Verify content-type header.
        let ct = response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(ct, "application/pdf");

        // Verify content-disposition header.
        let cd = response
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(cd.contains("inline"));
        assert!(cd.contains("document.pdf"));

        // Verify body bytes match the attachment data.
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(body.as_ref(), &attachment_data);
    }

    /// `GET /api/messages/{folder}/{uid}/raw`: the source as a `.eml`
    /// download named after the cached subject, behind the session guard.
    #[tokio::test]
    async fn download_raw_message_as_eml() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let data_path = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_path);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_path, &user_hash);
        {
            let conn = test_open_db(data_path, &user_hash);
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();
            crate::db::messages::upsert_message(&conn, "INBOX", 42, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Möte: plan/budget?", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 64, has_attachments: false, snippet: "", reaction: None }).unwrap();
            let huge = u32::try_from(crate::routes::messages::raw::MAX_RAW_BYTES + 1).unwrap();
            crate::db::messages::upsert_message(&conn, "INBOX", 43, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Huge", from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: 2, flags_csv: "", size: huge, has_attachments: true, snippet: "", reaction: None }).unwrap();
        }
        let imap_client: Arc<dyn ImapClient> = Arc::new(MockImapClient::new());
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_path), db_pool_manager: test_db_pool_manager(data_path), ..test_services("/tmp") });

        // No session: refused.
        let req = Request::builder().uri(format!("/api/messages/{inbox_id}/42/raw")).header("x-requested-with", "XMLHttpRequest");
        let response = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let get = |uid: u32| {
            let mut req = Request::builder().uri(format!("/api/messages/{inbox_id}/{uid}/raw")).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            req.body(Body::empty()).unwrap()
        };
        // Over the size cap: refused before IMAP is asked.
        let response = app.clone().oneshot(get(43)).await.unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

        let response = app.oneshot(get(42)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let h = response.headers().clone();
        assert_eq!(h["content-type"], "message/rfc822");
        assert_eq!(
            h["content-disposition"],
            "attachment; filename=\"M_te plan budget.eml\"; filename*=UTF-8''M%C3%B6te%20plan%20budget.eml"
        );
        assert_eq!(h["x-content-type-options"], "nosniff");
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(body.as_ref(), b"From: test@example.com\r\nSubject: Test\r\n\r\nBody");
    }

    /// `GET /api/messages/{folder}/{uid}/thread`: the conversation across
    /// folders, oldest first, from the cache; asks IMAP nothing and leaves
    /// the flags and the body cache alone (the list expands conversations
    /// with it, which must not mark anything read).
    #[tokio::test]
    async fn get_thread_lists_the_conversation_without_reading_it() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let data_path = data_dir.path().to_str().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_path);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_path, &user_hash);
        {
            let conn = test_open_db(data_path, &user_hash);
            for name in ["INBOX", "Sent"] {
                crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name, delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 2, unread_count: 1, uid_validity: 0, highest_modseq: 0 }).unwrap();
            }
            let msg = |message_id: Option<&'static str>, in_reply_to: Option<&'static str>, refs: Option<&'static str>, subject: &'static str, epoch: i64, flags: &'static str| UpsertMessageParams { message_id, in_reply_to, references_header: refs, subject, from_address: "a@example.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: flags, size: 64, has_attachments: false, snippet: "", reaction: None };
            crate::db::messages::upsert_message(&conn, "INBOX", 1, msg(Some("<a@x>"), None, None, "Plan", 100, "")).unwrap();
            crate::db::messages::upsert_message(&conn, "Sent", 5, msg(Some("<b@x>"), Some("<a@x>"), Some("<a@x>"), "Re: Plan", 200, "\\Seen")).unwrap();
            crate::db::messages::upsert_message(&conn, "INBOX", 2, msg(Some("<c@x>"), Some("<b@x>"), Some("<a@x> <b@x>"), "Re: Plan", 300, "")).unwrap();
            crate::db::messages::upsert_message(&conn, "INBOX", 3, msg(None, None, None, "Alone", 400, "")).unwrap();
        }
        // Any IMAP call would fail: the thread comes from the cache.
        let imap_client: Arc<dyn ImapClient> = Arc::new(MockImapClient::new());
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_path), db_pool_manager: test_db_pool_manager(data_path), ..test_services("/tmp") });

        let req = Request::builder().uri(format!("/api/messages/{inbox_id}/1/thread")).header("x-requested-with", "XMLHttpRequest");
        let response = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let get = |uid: u32| {
            let mut req = Request::builder().uri(format!("/api/messages/{inbox_id}/{uid}/thread")).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            req.body(Body::empty()).unwrap()
        };
        let thread_of = |body: &[u8]| -> Vec<(String, u64)> {
            let v: serde_json::Value = serde_json::from_slice(body).unwrap();
            v["thread"].as_array().unwrap().iter().map(|m| (m["folder_name"].as_str().unwrap().to_string(), m["uid"].as_u64().unwrap())).collect()
        };

        // From the newest message: all three, oldest first, the Sent reply included.
        let response = app.clone().oneshot(get(2)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(thread_of(&body), vec![("INBOX".into(), 1), ("Sent".into(), 5), ("INBOX".into(), 2)]);
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(v["thread"][1]["folder_id"].is_string());

        // Without a Message-ID: the message alone.
        let response = app.clone().oneshot(get(3)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(thread_of(&body), vec![("INBOX".into(), 3)]);

        // Not in the cache.
        let response = app.oneshot(get(99)).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        // Nothing was marked read or noted as opened.
        let conn = test_open_db(data_path, &user_hash);
        let flags: String = conn.query_row("SELECT flags FROM messages WHERE folder = 'INBOX' AND uid = 2", [], |r| r.get(0)).unwrap();
        assert!(!flags.contains("Seen"));
        let opened: i64 = conn.query_row("SELECT body_opened_at FROM messages WHERE folder = 'INBOX' AND uid = 2", [], |r| r.get(0)).unwrap();
        assert_eq!(opened, 0);
    }

    /// Download attachment 0 of INBOX/42, sent as application/octet-stream
    /// with the given name and data. Returns (content-type, content-disposition).
    async fn download_octet_stream(filename: &str, data: &[u8]) -> (String, String) {
        let h = download_typed(filename, "application/octet-stream", data).await;
        let header = |name: &str| h.get(name).unwrap().to_str().unwrap().to_string();
        (header("content-type"), header("content-disposition"))
    }

    /// Download attachment 0 of INBOX/42, sent as `content_type` with the
    /// given name and data; the response headers.
    async fn download_typed(filename: &str, content_type: &str, data: &[u8]) -> axum::http::HeaderMap {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let mock = MockImapClient::new().with_bodies(vec![ImapMessageBody {
            uid: 42,
            text_plain: Some("text".to_string()),
            text_html: None,
            attachments: vec![ImapAttachment {
                filename: Some(filename.to_string()),
                content_type: content_type.to_string(),
                size: data.len(),
                data: data.to_vec(),
                content_id: None,
            }],
            raw_headers: String::new(),
            pgp_status: None,
        }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri(format!("/api/messages/{inbox_id}/42/attachments/0"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.headers().clone()
    }

    #[tokio::test]
    async fn download_attachment_never_lets_a_senders_file_run_script() {
        // Script-capable types are downloads, and every type is sandboxed.
        for (name, ct) in [
            ("logo.svg", "image/svg+xml"),
            ("page.html", "text/html"),
            ("page.html", "text/html; charset=utf-8"),
            ("feed.xml", "text/xml"),
            ("page.xhtml", "application/xhtml+xml"),
            ("invite.ics", "text/calendar"),
            ("clip.mp4", "video/mp4"),
            ("song.mp3", "audio/mpeg"),
            ("photo.bmp", "image/bmp"),
        ] {
            let h = download_typed(name, ct, b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>").await;
            assert_eq!(h["content-type"], ct, "{ct}");
            assert!(h["content-disposition"].to_str().unwrap().starts_with("attachment;"), "{ct}");
            assert_eq!(h["x-content-type-options"], "nosniff", "{ct}");
            assert_eq!(h["content-security-policy"], crate::routes::untrusted::SANDBOX_CSP, "{ct}");
        }
        // Plain images, PDF and text stay inline (still sandboxed).
        for (name, ct) in [
            ("photo.png", "image/png"),
            ("photo.jpg", "image/jpeg"),
            ("anim.gif", "image/gif"),
            ("photo.webp", "image/webp"),
            ("notes.txt", "text/plain; charset=utf-8"),
            ("doc.pdf", "application/pdf"),
        ] {
            let h = download_typed(name, ct, b"x").await;
            assert!(h["content-disposition"].to_str().unwrap().starts_with("inline;"), "{ct}");
            assert_eq!(h["x-content-type-options"], "nosniff", "{ct}");
            assert_eq!(h["content-security-policy"], crate::routes::untrusted::SANDBOX_CSP, "{ct}");
        }
    }

    #[tokio::test]
    async fn download_attachment_serves_octet_stream_pdf_as_pdf() {
        let (content_type, disposition) = download_octet_stream("scan.pdf", b"%PDF-1.4 fake").await;
        assert_eq!(content_type, "application/pdf");
        assert!(disposition.starts_with("inline"), "{disposition}");
    }

    #[tokio::test]
    async fn download_attachment_keeps_octet_stream_when_data_is_no_pdf() {
        let (content_type, disposition) = download_octet_stream("scan.pdf", b"MZ\x90\0not a pdf").await;
        assert_eq!(content_type, "application/octet-stream");
        assert!(disposition.starts_with("attachment"), "{disposition}");
    }

    #[tokio::test]
    async fn download_attachment_strips_control_chars_from_filename() {
        // MIME decoders can surface control characters in attachment filenames
        // via quoted-pair escapes. Control characters must be stripped before
        // the filename is used in the Content-Disposition header.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let mock = MockImapClient::new().with_bodies(vec![ImapMessageBody {
            uid: 1,
            text_plain: Some("text".to_string()),
            text_html: None,
            attachments: vec![ImapAttachment {
                filename: Some("doc\r\nument.pdf".to_string()),
                content_type: "application/pdf".to_string(),
                size: 4,
                data: vec![0u8; 4],
                content_id: None,
            }],
            raw_headers: String::new(),
            pgp_status: None,
        }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri(format!("/api/messages/{inbox_id}/1/attachments/0"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let cd = response
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap();
        // Control characters stripped; the rest of the filename is intact.
        assert!(cd.contains("document.pdf"), "got: {cd}");
        assert!(!cd.contains('\r'));
        assert!(!cd.contains('\n'));
    }

    #[tokio::test]
    async fn download_attachment_returns_404_for_invalid_index() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let mock = MockImapClient::new().with_bodies(vec![ImapMessageBody {
            uid: 42,
            text_plain: Some("text".to_string()),
            text_html: None,
            attachments: vec![ImapAttachment {
                filename: Some("document.pdf".to_string()),
                content_type: "application/pdf".to_string(),
                size: 4,
                data: vec![0xDE, 0xAD, 0xBE, 0xEF],
                content_id: None,
            }],
            raw_headers: String::new(),
            pgp_status: None,
        }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri(format!("/api/messages/{inbox_id}/42/attachments/99"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn download_attachment_returns_400_for_non_numeric_id() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let mock = MockImapClient::new().with_bodies(vec![ImapMessageBody {
            uid: 42,
            text_plain: Some("text".to_string()),
            text_html: None,
            attachments: vec![ImapAttachment {
                filename: Some("document.pdf".to_string()),
                content_type: "application/pdf".to_string(),
                size: 4,
                data: vec![0xDE, 0xAD, 0xBE, 0xEF],
                content_id: None,
            }],
            raw_headers: String::new(),
            pgp_status: None,
        }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri("/api/messages/INBOX/42/attachments/abc")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    // -----------------------------------------------------------------------
    // Send message endpoint tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn send_returns_200_on_success() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let mock_smtp: Arc<dyn SmtpClient> = Arc::new(MockSmtpClient::new());
        let mock_imap: Arc<dyn ImapClient> = Arc::new(MockImapClient::new());
        let db_pool_manager = test_db_pool_manager(data_dir.path().to_str().unwrap());
        let app = create_router(AppServices { config, store, imap_client: mock_imap, smtp_client: mock_smtp, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: db_pool_manager.clone(), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/send")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"to":["bob@example.com"],"subject":"Hello","text_body":"Hi Bob"}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "sent");
        assert!(json["message_id"].as_str().is_some());
        // Usage counts (crate::internal_stats): one message, its size, by hour.
        let stats = db_pool_manager.stats();
        assert_eq!(stats.pending(&user_hash, crate::internal_stats::Key::MailSent), 1);
        assert_eq!(stats.pending(&user_hash, crate::internal_stats::Key::MailSentBytes), 6);
        assert_eq!(stats.pending(&user_hash, crate::internal_stats::Key::MailReplied), 0);
    }

    #[tokio::test]
    async fn send_returns_400_without_recipients() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/send")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"to":[],"subject":"Hello","text_body":"Hi"}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "NO_RECIPIENTS");
    }

    #[tokio::test]
    async fn send_returns_400_with_empty_body_and_subject() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/send")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"to":["bob@example.com"],"subject":"","text_body":""}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn send_returns_503_when_smtp_not_configured() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        // Use config WITHOUT smtp_host
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/send")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"to":["bob@example.com"],"subject":"Hello","text_body":"Hi"}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "SERVICE_UNAVAILABLE");
    }

    #[tokio::test]
    async fn send_returns_503_when_smtp_fails() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let failing_smtp: Arc<dyn SmtpClient> = Arc::new(
            MockSmtpClient::new()
                .with_error(SmtpError::SendFailed("relay denied".to_string())),
        );
        let app = create_router(AppServices { config, store, smtp_client: failing_smtp, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/send")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"to":["bob@example.com"],"subject":"Hello","text_body":"Hi"}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("relay denied"));
    }

    #[tokio::test]
    async fn send_rejects_path_traversal_draft_id() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        // Absolute path that would be removed by cleanup if it were trusted.
        let sentinel = data_dir.path().join("must-survive");
        fs::create_dir_all(&sentinel).unwrap();
        fs::write(sentinel.join("keep"), "keep").unwrap();

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/messages/send")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let payload = serde_json::json!({
            "to": ["bob@example.com"],
            "subject": "Hello",
            "text_body": "Hi",
            "draft_id": sentinel.to_str().unwrap(),
        })
        .to_string();
        let response = app
            .oneshot(req.body(Body::from(payload)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(sentinel.join("keep").exists(), "cleanup must not delete an absolute draft path");
    }

    #[tokio::test]
    async fn delete_draft_rejects_non_uuid_id() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("DELETE")
            .uri("/api/drafts/not-a-uuid")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_draft_attachment_over_axums_2_mb_default_is_taken() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);
        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let boundary = "XyZboundary";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"report.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"
        )
        .into_bytes();
        body.extend(std::iter::repeat_n(b'x', 3 * 1024 * 1024));
        body.extend(format!("\r\n--{boundary}--\r\n").into_bytes());
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/drafts/0b7c3c1e-1111-4222-8333-444455556666/attachments")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", format!("multipart/form-data; boundary={boundary}"));
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    // -----------------------------------------------------------------------
    // Outbox endpoint tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn outbox_enqueue_returns_id_and_send_after() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/outbox")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"to":["bob@example.com"],"subject":"Hello","text_body":"Hi Bob"}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(json["id"].as_str().is_some());
        assert!(json["send_after"].as_str().is_some());
    }

    #[tokio::test]
    async fn pgp_body_and_a_large_signed_send_are_taken() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);
        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let post = |uri: &str, body: String| {
            let mut req = Request::builder()
                .method("POST")
                .uri(uri)
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            req.body(Body::from(body)).unwrap()
        };

        // The body to sign: 7-bit, with the HTML.
        let response = app
            .clone()
            .oneshot(post(
                "/api/messages/pgp-body",
                r#"{"to":["bob@example.com"],"subject":"Hello","text_body":"Grüße","html_body":"<p>Grüße</p>"}"#.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let part = json["part"].as_str().unwrap().to_string();
        assert!(part.is_ascii() && part.contains("text/html") && part.contains("Gr=C3=BC=C3=9Fe"), "{part}");

        // Queued with it signed, attachments and all: far over axum's 2 MB default.
        let big = format!("{part}\r\n{}", "QUJD\r\n".repeat(1_000_000));
        let request = serde_json::json!({
            "to": ["bob@example.com"], "subject": "Hello", "text_body": "Grüße",
            "pgp": { "mode": "sign", "signature": "sig", "ciphertext": null, "micalg": "pgp-sha256", "signed_part": big },
        });
        let response = app.oneshot(post("/api/outbox", request.to_string())).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn outbox_enqueue_returns_400_without_recipients() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/outbox")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(
                r#"{"to":[],"subject":"Hello","text_body":"Hi"}"#,
            )).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn outbox_list_then_cancel_round_trip() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut enqueue_req = Request::builder()
            .method("POST")
            .uri("/api/outbox")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            enqueue_req = enqueue_req.header(name, value);
        }
        let enqueue_response = app
            .clone()
            .oneshot(enqueue_req.body(Body::from(
                r#"{"to":["bob@example.com"],"subject":"Hello","text_body":"Hi Bob"}"#,
            )).unwrap())
            .await
            .unwrap();
        let body = enqueue_response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let id = json["id"].as_str().unwrap().to_string();

        let mut list_req = Request::builder()
            .method("GET")
            .uri("/api/outbox")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            list_req = list_req.header(name, value);
        }
        let list_response = app.clone().oneshot(list_req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(list_response.status(), StatusCode::OK);
        let body = list_response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["entries"].as_array().unwrap().len(), 1);
        assert_eq!(json["entries"][0]["id"], id);
        assert_eq!(json["entries"][0]["state"], "scheduled");

        let mut delete_req = Request::builder()
            .method("DELETE")
            .uri(format!("/api/outbox/{id}"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            delete_req = delete_req.header(name, value);
        }
        let delete_response = app.clone().oneshot(delete_req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(delete_response.status(), StatusCode::OK);

        let mut list_req2 = Request::builder()
            .method("GET")
            .uri("/api/outbox")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            list_req2 = list_req2.header(name, value);
        }
        let list_response2 = app.oneshot(list_req2.body(Body::empty()).unwrap()).await.unwrap();
        let body = list_response2.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["entries"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn sending_a_scheduled_draft_replaces_the_scheduled_copy() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let draft = "6f1c2b9e-4a7d-4e3b-9c1a-2d5e8f0a1b3c";
        let send_at = (chrono::Utc::now() + chrono::Duration::days(2)).to_rfc3339();
        let call = |method: &str, uri: &str, body: String| {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            req.body(Body::from(body)).unwrap()
        };
        let json_of = |r: axum::response::Response| async move {
            let body = r.into_body().collect().await.unwrap().to_bytes();
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()
        };

        // "Send later" for the draft.
        let scheduled = app
            .clone()
            .oneshot(call("POST", "/api/outbox", format!(
                r#"{{"to":["bob@example.com"],"subject":"Hello","text_body":"Hi","draft_id":"{draft}","send_at":"{send_at}"}}"#
            )))
            .await
            .unwrap();
        assert_eq!(scheduled.status(), StatusCode::OK);
        let scheduled = json_of(scheduled).await;
        assert_eq!(scheduled["replaced_scheduled"], false);

        // The same draft opened from Drafts and sent: the scheduled copy goes.
        let sent = app
            .clone()
            .oneshot(call("POST", "/api/outbox", format!(
                r#"{{"to":["bob@example.com"],"subject":"Hello","text_body":"Hi again","draft_id":"{draft}"}}"#
            )))
            .await
            .unwrap();
        assert_eq!(sent.status(), StatusCode::OK);
        let sent = json_of(sent).await;
        assert_eq!(sent["replaced_scheduled"], true);

        let list = json_of(app.clone().oneshot(call("GET", "/api/outbox", String::new())).await.unwrap()).await;
        let entries = list["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "only one copy is queued: {list}");
        assert_eq!(entries[0]["id"], sent["id"]);
        assert_eq!(entries[0]["scheduled"], false);
        assert_eq!(entries[0]["text_body"], "Hi again");
    }

    #[tokio::test]
    async fn outbox_delete_returns_404_for_unknown_id() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_smtp(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("DELETE")
            .uri("/api/outbox/does-not-exist")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn export_contact_strips_control_chars_from_filename() {
        // A contact name containing control characters must have them stripped
        // before the name is used in the Content-Disposition header.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        // Insert a contact whose name contains a newline.
        let conn = test_open_db(
            data_dir.path().to_str().unwrap(),
            &user_hash,
        );
        let contact = crate::db::contacts::Contact {
            id: "c1".to_string(),
            email: "bob@example.com".to_string(),
            name: "Bob\nSmith".to_string(),
            company: String::new(),
            notes: String::new(),
            is_favorite: false,
            last_contacted: None,
            contact_count: 0,
            source: "manual".to_string(),
            created_at: "2024-01-01 00:00:00".to_string(),
            updated_at: "2024-01-01 00:00:00".to_string(),
            ..Default::default()
        };
        crate::db::contacts::upsert_contact(&conn, &contact).unwrap();
        drop(conn);

        let imap_client: Arc<dyn ImapClient> = Arc::new(MockImapClient::new());
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri("/api/contacts/c1/export")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let cd = response
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap();
        // Control character stripped; the rest of the name is intact.
        assert!(cd.contains("BobSmith.vcf"), "got: {cd}");
        assert!(!cd.contains('\n'));
    }

    // -----------------------------------------------------------------------
    // Spam reporting
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn report_spam_without_rspamd_returns_trained_false() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let inbox_id = cipher.encrypt("INBOX");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/messages/{inbox_id}/42/report-spam"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["trained"], false);
    }

    #[tokio::test]
    async fn report_ham_without_rspamd_returns_trained_false() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let junk_id = cipher.encrypt("Junk");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/messages/{junk_id}/42/report-ham"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["trained"], false);
    }

    // -----------------------------------------------------------------------
    // Vacation responder routes
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn get_vacation_returns_defaults() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri("/api/settings/vacation")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["enabled"], false);
        assert_eq!(json["subject"], "Out of office");
        assert_eq!(json["reply_interval_hours"], 24);
    }

    #[tokio::test]
    async fn put_vacation_updates_and_returns_new_values() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("PUT")
            .uri("/api/settings/vacation")
            .header("content-type", "application/json")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"enabled":true,"subject":"Away","body":"Back Monday","reply_interval_hours":48}"#)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["enabled"], true);
        assert_eq!(json["subject"], "Away");
        assert_eq!(json["body"], "Back Monday");
        assert_eq!(json["reply_interval_hours"], 48);
    }

    // -----------------------------------------------------------------------
    // Filter rule routes
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn list_filters_returns_empty_initially() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .uri("/api/filters")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["rules"], serde_json::json!([]));
        assert_eq!((json["source"].as_str(), json["sieve_push"].as_bool()), (Some("local"), Some(false)), "no SIEVE_HOST: every rule runs in Rave");
    }

    #[tokio::test]
    async fn a_filter_made_from_a_search_goes_first() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));
        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });
        let send = |method: &'static str, body: Option<serde_json::Value>| {
            let mut req = Request::builder().method(method).uri("/api/filters").header("content-type", "application/json").header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            let app = app.clone();
            async move {
                let response = app.oneshot(req.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let bytes = response.into_body().collect().await.unwrap().to_bytes();
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
            }
        };
        let rule = |name: &str, first: bool| serde_json::json!({
            "name": name, "first": first,
            "conditions": [{ "field": "from", "op": "contains", "value": name }],
            "actions": [{ "action_type": "move", "action_value": "Archive" }],
        });
        send("POST", Some(rule("old", false))).await;
        send("POST", Some(rule("settings", false))).await;
        send("POST", Some(rule("search", true))).await;
        send("POST", Some(rule("message", true))).await;
        let list = send("GET", None).await;
        let names: Vec<&str> = list["rules"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["message", "search", "old", "settings"], "from a search or message: first; from Settings: last");
    }

    #[tokio::test]
    async fn create_filter_then_list_and_delete() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        // POST - create
        let create_body = r#"{
            "name": "Move newsletters",
            "conditions": [{"field":"subject","op":"contains","value":"newsletter"}],
            "actions": [{"action_type":"move","action_value":"Newsletters"}]
        }"#;
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/filters")
            .header("content-type", "application/json")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .clone()
            .oneshot(req.body(Body::from(create_body)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(created["name"], "Move newsletters");
        assert_eq!(created["enabled"], true);
        let filter_id = created["id"].as_str().unwrap().to_string();

        // DELETE
        let mut req = Request::builder()
            .method("DELETE")
            .uri(format!("/api/filters/{filter_id}"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn delete_nonexistent_filter_returns_404() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices { config, store, search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()), ..test_services("/tmp") });

        let mut req = Request::builder()
            .method("DELETE")
            .uri("/api/filters/nonexistent-id")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    // -----------------------------------------------------------------------
    // MFA / passkey route tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn mfa_status_returns_passkey_fields() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(
            data_dir.path().to_str().unwrap(),
            &crate::auth::user_data::hash_email("alice@example.com"),
        );

        let app = create_router(AppServices {
            config,
            store,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .uri("/api/mfa/status")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["passkey_count"], 0);
        assert_eq!(json["passkey_only"], false);
        assert_eq!(json["totp_enabled"], false);
    }

    #[tokio::test]
    async fn passkey_register_begin_without_auth_returns_401() {
        let app = create_router(test_services("/tmp"));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mfa/passkey/register/begin")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(r#"{"name":"My Key"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    /// The badge API is wired outside the session guard (bearer token, no
    /// CSRF header); the token routes inside it. Behaviour: routes/badge.rs.
    #[tokio::test]
    async fn badge_and_token_routes_are_wired() {
        let app = create_router(test_services("/tmp"));
        for uri in ["/api/badge", "/api/badge/stream"] {
            let req = Request::builder().uri(uri).header("authorization", "Bearer rave_00_x").body(Body::empty()).unwrap();
            let response = app.clone().oneshot(req).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
            assert_eq!(response.headers()["www-authenticate"], "Bearer", "answered by the badge route: {uri}");
        }
        let req = Request::builder().uri("/api/tokens").body(Body::empty()).unwrap();
        let response = app.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.headers().get("www-authenticate").is_none(), "the session guard answers");
        let req = Request::builder().method("POST").uri("/api/tokens").body(Body::from("{}")).unwrap();
        assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN, "CSRF header required");
    }

    #[tokio::test]
    async fn passkey_login_begin_without_csrf_returns_403() {
        let app = create_router(test_services("/tmp"));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/mfa/passkey/login/begin")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"email":"alice@example.com"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn passkey_login_begin_without_webauthn_returns_503() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        provision_user_db(
            data_dir.path().to_str().unwrap(),
            &crate::auth::user_data::hash_email("alice@example.com"),
        );

        let app = create_router(AppServices {
            config,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/mfa/passkey/login/begin")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(r#"{"email":"alice@example.com"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn passkey_list_returns_empty_initially() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(
            data_dir.path().to_str().unwrap(),
            &crate::auth::user_data::hash_email("alice@example.com"),
        );

        let app = create_router(AppServices {
            config,
            store,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .uri("/api/mfa/passkeys")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["passkeys"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn passkey_only_set_without_passkeys_returns_400() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(
            data_dir.path().to_str().unwrap(),
            &crate::auth::user_data::hash_email("alice@example.com"),
        );

        // Changing how one signs in needs a recent re-authentication.
        let admin = Arc::new(crate::routes::admin::AdminState::default());
        admin.stamp_ago(&account_id, Duration::from_secs(1));
        let app = create_router(AppServices {
            config,
            store,
            admin,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .method("PUT")
            .uri("/api/mfa/settings/passkey-only")
            .header("content-type", "application/json")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"enabled":true}"#)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    // -----------------------------------------------------------------------
    // Security audit regression tests
    // -----------------------------------------------------------------------

    /// Fix #2: passkey login begin for a non-existent email must return 200
    /// (anti-enumeration fake challenge) rather than 500.
    #[tokio::test]
    async fn passkey_login_begin_nonexistent_user_returns_200() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap(); // empty - no user dirs
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let passkey_service = test_passkey_service_with_webauthn();
        let app = create_router(AppServices {
            config,
            passkey_service,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/mfa/passkey/login/begin")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(r#"{"email":"ghost@example.com"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        // Non-existent user must not return 500 - anti-enumeration: return a fake challenge.
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// Fix #1: the fake challenge returned for an unknown user must include a
    /// non-empty allowCredentials array so a timing observer cannot distinguish
    /// it from a real challenge.
    #[tokio::test]
    async fn passkey_login_begin_fake_challenge_has_nonempty_allow_credentials() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let passkey_service = test_passkey_service_with_webauthn();
        let app = create_router(AppServices {
            config,
            passkey_service,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/mfa/passkey/login/begin")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(r#"{"email":"ghost@example.com"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        let allow_creds = json["options"]["publicKey"]["allowCredentials"]
            .as_array()
            .expect("allowCredentials should be an array");
        assert!(
            !allow_creds.is_empty(),
            "fake challenge must have a non-empty allowCredentials to prevent enumeration"
        );
    }

    /// Fix #8: deleting the last passkey while passkey-only mode is enabled
    /// must be refused with 400 to prevent account lockout.
    #[tokio::test]
    async fn passkey_delete_last_key_with_passkey_only_returns_400() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::mfa::insert_passkey(
            &conn,
            crate::db::mfa::NewPasskey {
                credential_id: "cred-solo",
                passkey_json: r#"{"test":true}"#,
                prf_salt: &[0u8; 32],
                encrypted_imap: &[0u8; 16],
                imap_nonce: &[0u8; 12],
                name: "Solo Key",
            },
            ServerEndpoint { host: "imap.example.com".to_string(), port: 993, tls: true },
            ServerEndpoint { host: "smtp.example.com".to_string(), port: 587, tls: true },
        ).unwrap();
        crate::db::mfa::set_passkey_only(&conn, true).unwrap();
        drop(conn);

        let admin = Arc::new(crate::routes::admin::AdminState::default());
        admin.stamp_ago(&account_id, Duration::from_secs(1));
        let app = create_router(AppServices {
            config,
            store,
            admin,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .method("DELETE")
            .uri("/api/mfa/passkeys/cred-solo")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "BAD_REQUEST");
    }

    /// Fix #7: TOTP delete with a code alone (even while locked out) is
    /// refused: removing a factor takes a fresh re-authentication with the
    /// password and the factor (`POST /api/mfa/reauth`), not a code guess.
    #[tokio::test]
    async fn totp_delete_without_a_reauthentication_returns_401() {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let mfa_crypto = test_mfa_crypto();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);

        // Store a dummy encrypted TOTP secret so the route doesn't short-circuit with 400.
        let secret = crate::mfa::totp::generate_secret().unwrap();
        let (encrypted, nonce) = mfa_crypto.encrypt(secret.as_bytes()).unwrap();
        crate::db::mfa::upsert_totp_secret(&conn, &encrypted, &nonce).unwrap();

        // Activate the lockout directly via SQL.
        conn.execute(
            "UPDATE mfa_lockout SET locked_until = unixepoch() + 3600 WHERE id = 1",
            [],
        ).unwrap();
        drop(conn);

        let app = create_router(AppServices {
            config,
            store,
            mfa_crypto: mfa_crypto.clone(),
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .method("DELETE")
            .uri("/api/mfa/totp")
            .header("content-type", "application/json")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"code":"000000"}"#)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "REAUTH_REQUIRED");
    }

    // -----------------------------------------------------------------------
    // Folder ID security
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn raw_folder_name_in_url_returns_bad_request() {
        // Passing a plaintext folder name instead of an encrypted folder ID
        // must return 400 - the decryption guard rejects anything that is not
        // a valid AES-GCM ciphertext produced by the session cipher.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices {
            config,
            store,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .uri("/api/messages/INBOX/1")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "BAD_REQUEST");
    }

    #[tokio::test]
    async fn cross_session_folder_id_is_rejected() {
        // An encrypted folder ID from session A is silently invalid in session B
        // because the key is derived from the session token. Different sessions
        // produce different keys, so decryption fails and returns 400.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (_, _, token_a) = setup_test_account(&store, "alice@example.com");
        let (browser_b, account_b, token_b) = setup_test_account(&store, "bob@example.com");

        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("bob@example.com"));

        // Encrypt a folder ID under session A's key.
        let folder_id_from_a = crate::folder_cipher::FolderCipher::from_session_token(&token_a)
            .encrypt("INBOX");

        // Sanity: session B's cipher must fail to decrypt session A's ID.
        assert!(
            crate::folder_cipher::FolderCipher::from_session_token(&token_b)
                .decrypt(&folder_id_from_a)
                .is_err()
        );

        let app = create_router(AppServices {
            config,
            store,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .uri(format!("/api/messages/{folder_id_from_a}/1"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_b, &account_b, &token_b) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn tampered_folder_id_returns_bad_request() {
        // A folder ID with a flipped bit in the ciphertext is rejected by AES-GCM
        // tag verification. The server returns 400 with a generic "Invalid folder ID"
        // error and does not leak whether the key or the ciphertext was wrong.
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;

        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        let valid_id = cipher.encrypt("INBOX");

        // Flip a bit in the ciphertext area (bytes 12+ are ciphertext+tag).
        let mut bytes = URL_SAFE_NO_PAD.decode(valid_id.as_str()).unwrap();
        bytes[20] ^= 0xFF;
        let tampered_id = URL_SAFE_NO_PAD.encode(&bytes);

        let app = create_router(AppServices {
            config,
            store,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .uri(format!("/api/messages/{tampered_id}/1"))
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn search_without_q_returns_bad_request() {
        // POST /api/search with no q field, an empty q, or a whitespace-only q
        // must all return 400.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        for body in [r#"{}"#, r#"{"q":""}"#, r#"{"q":"   "}"#] {
            let config = test_config_with_imap(
                static_dir.path().to_str().unwrap(),
                data_dir.path().to_str().unwrap(),
            );
            let app = create_router(AppServices {
                config,
                store: store.clone(),
                search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
                ..test_services("/tmp")
            });
            let mut req = Request::builder()
                .method("POST")
                .uri("/api/search")
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            let response = app
                .oneshot(req.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "expected 400 for body: {body}"
            );
        }
    }

    #[tokio::test]
    async fn search_with_post_body_returns_results() {
        // POST /api/search with a valid q returns 200 with matching results.
        // The folder field in each result is an encrypted ID, not the raw IMAP name.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");

        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);

        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();
        crate::db::messages::upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Budget Report", from_address: "finance@example.com", from_name: "Finance", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 1_704_067_200, flags_csv: "", size: 1024, has_attachments: false, snippet: "", reaction: None })
        .unwrap();
        drop(conn);

        let app = create_router(AppServices {
            config,
            store,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/search")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"q":"Budget"}"#)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["query"], "Budget");
        let results = json["results"].as_array().unwrap();
        assert_eq!(results.len(), 1);

        // folder_id must be opaque - not the raw IMAP folder name.
        let result_folder_id = results[0]["folder_id"].as_str().unwrap();
        assert_ne!(result_folder_id, "INBOX", "folder_id must be encrypted in search results");
        let decrypted = crate::folder_cipher::FolderCipher::from_session_token(&token)
            .decrypt(&crate::folder_cipher::FolderId::from(result_folder_id))
            .unwrap();
        assert_eq!(decrypted, "INBOX");

        // folder_name is sent alongside it in plaintext, for display.
        assert_eq!(results[0]["folder_name"], "INBOX");
    }

    /// POST /api/search with `body` for alice, against `mock`, with
    /// SERVER_SEARCH=`mode`. Seeds INBOX 1 ("Budget Report", in the index with
    /// an attachment) and INBOX 2 (only the server's search finds it).
    async fn search_as_alice(mode: &str, mock: Arc<MockImapClient>, body: &str) -> serde_json::Value {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap())).clone();
        config.server_search = mode.to_string();
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        let data = data_dir.path().to_str().unwrap();
        provision_user_db(data, &user_hash);
        let conn = test_open_db(data, &user_hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();
        for (uid, subject) in [(1, "Budget Report"), (2, "Lunch")] {
            crate::db::messages::upsert_message(&conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject, from_address: "finance@example.com", from_name: "Finance", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: 1_704_067_200 + i64::from(uid), flags_csv: "", size: 1024, has_attachments: uid == 1, snippet: "", reaction: None }).unwrap();
        }
        conn.execute("UPDATE messages SET body_text = 'Hello, the quote is attached.', body_cached = 1 WHERE uid = 1", []).unwrap();
        drop(conn);
        test_search_engine(data)
            .open_user_index(&user_hash)
            .unwrap()
            .index_message(&crate::search::engine::IndexableMessage {
                uid: 1,
                folder: "INBOX".into(),
                subject: "Budget Report".into(),
                from_address: "finance@example.com".into(),
                from_name: "Finance".into(),
                to_addresses: "[]".into(),
                body_text: "Hello, the quote is attached.".into(),
                date_epoch: 1_704_067_201,
                has_attachments: true,
                attachments: Some(crate::search::engine::AttachmentFields {
                    names: vec!["offert.pdf".into()],
                    texts: Some(vec![crate::search::engine::AttachmentText { name: "offert.pdf".into(), text: "The xylophone costs 500 kr".into() }]),
                }),
            })
            .unwrap();

        let imap_client: Arc<dyn ImapClient> = mock;
        let app = create_router(AppServices {
            config: Arc::new(config),
            store,
            imap_client,
            search_engine: test_search_engine(data),
            db_pool_manager: test_db_pool_manager(data),
            ..test_services("/tmp")
        });
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/search")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app.oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn search_reports_the_attachment_that_matched() {
        let mock = Arc::new(MockImapClient::new());
        let json = search_as_alice("auto", mock.clone(), r#"{"q":"xylophone"}"#).await;
        let results = json["results"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["uid"], 1);
        assert_eq!(results[0]["attachment_match"]["name"], "offert.pdf");
        assert!(results[0]["attachment_match"]["snippet"].as_str().unwrap().contains("xylophone"));
        assert_eq!(results[0]["attachment_match"]["snippet_highlights"], serde_json::json!([[4, 13]]));
        // Without Tika, Rave does not cover attachments: the server is still asked.
        assert_eq!(json["server_search"], true);

        // filename: finds it by the attachment's name only.
        let json = search_as_alice("auto", mock.clone(), r#"{"q":"filename:offert"}"#).await;
        let results = json["results"].as_array().unwrap();
        assert_eq!(results.len(), 1, "{json}");
        assert_eq!(results[0]["attachment_match"]["name"], "offert.pdf");
        assert_eq!(results[0]["attachment_match"]["name_highlights"], serde_json::json!([[0, 6]]));
        assert_eq!(json["server_search"], false, "the server knows no filename:");
        let json = search_as_alice("auto", mock, r#"{"q":"filename:budget"}"#).await;
        assert_eq!(json["results"].as_array().unwrap().len(), 0, "the subject is not a file name");

        // A header match keeps its row and is told about the attachment too.
        let mock = Arc::new(MockImapClient::new());
        let json = search_as_alice("auto", mock, r#"{"q":"budget"}"#).await;
        assert_eq!(json["results"][0]["attachment_match"], serde_json::Value::Null);
        assert_eq!(json["results"][0]["highlights"]["subject"], serde_json::json!([[0, 6]]));
    }

    #[tokio::test]
    async fn search_highlights_terms_and_shows_the_body_around_a_match() {
        // A body match: the preview is the cached body around it, marked.
        let json = search_as_alice("off", Arc::new(MockImapClient::new()), r#"{"q":"quote -lunch"}"#).await;
        let r = &json["results"][0];
        assert_eq!(r["uid"], 1, "{json}");
        assert_eq!(r["snippet"], "Hello, the quote is attached.");
        assert_eq!(r["highlights"]["snippet"], serde_json::json!([[11, 16]]));
        assert_eq!(r["highlights"]["subject"], serde_json::json!([]));

        // A phrase in a row only; field filters mark their own field.
        let json = search_as_alice("off", Arc::new(MockImapClient::new()), r#"{"q":"\"quote is\" from:finance"}"#).await;
        let r = &json["results"][0];
        assert_eq!(r["highlights"]["snippet"], serde_json::json!([[11, 19]]), "{json}");
        assert_eq!(r["highlights"]["from_name"], serde_json::json!([[0, 7]]));
        assert_eq!(r["highlights"]["from_address"], serde_json::json!([[0, 7]]));
    }

    #[tokio::test]
    async fn server_search_follows_the_setting() {
        let hits = vec![("INBOX".to_string(), 2)];
        let mock = Arc::new(MockImapClient::new().with_search_hits(hits.clone()));
        let json = search_as_alice("always", mock.clone(), r#"{"q":"sandwich","server":true}"#).await;
        assert_eq!(json["results"][0]["uid"], 2);
        assert_eq!(json["server_search"], true);
        assert_eq!(*mock.text_searches.lock().unwrap(), 1);

        let mock = Arc::new(MockImapClient::new().with_search_hits(hits));
        let json = search_as_alice("off", mock.clone(), r#"{"q":"sandwich","server":true}"#).await;
        assert_eq!(json["results"].as_array().unwrap().len(), 0);
        assert_eq!(json["server_search"], false);
        assert_eq!(*mock.text_searches.lock().unwrap(), 0, "the server is not asked");
        let json = search_as_alice("off", mock.clone(), r#"{"q":"sandwich"}"#).await;
        assert_eq!(json["server_search"], false, "the client is told not to ask");
    }

    #[tokio::test]
    async fn search_with_raw_folder_filter_returns_bad_request() {
        // The `folder` field in the POST /api/search body expects an encrypted
        // folder ID from the UI folder picker. Passing a plaintext folder name
        // must return 400 because decryption fails.
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let config = test_config_with_imap(
            static_dir.path().to_str().unwrap(),
            data_dir.path().to_str().unwrap(),
        );
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data_dir.path().to_str().unwrap(), &crate::auth::user_data::hash_email("alice@example.com"));

        let app = create_router(AppServices {
            config,
            store,
            search_engine: test_search_engine(data_dir.path().to_str().unwrap()), db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
            ..test_services("/tmp")
        });

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/search")
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(r#"{"q":"hello","folder":"INBOX"}"#)).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    // -----------------------------------------------------------------------
    // Password change
    // -----------------------------------------------------------------------

    /// Config with a password change helper for the mail server the test
    /// accounts use ("imap.example.com"). The helper is never reached by
    /// these tests: they all stop before the IMAP check of the current password.
    fn password_change_config(data_dir: &str) -> Arc<AppConfig> {
        let mut config = (*test_config("/tmp")).clone();
        config.imap_host = Some("imap.example.com".to_string());
        config.data_dir = data_dir.to_string();
        config.password_change_command = Some("/nonexistent/rav-passwd".to_string());
        Arc::new(config)
    }

    async fn post_password_change(
        app: Router,
        store: &SessionStore,
        email: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let (browser_id, account_id, token) = setup_test_account(store, email);
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/auth/password")
            .header("content-type", "application/json")
            .header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&browser_id, &account_id, &token) {
            req = req.header(name, value);
        }
        let response = app
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn password_change_without_helper_returns_404() {
        let store = test_store();
        let app = create_router(AppServices { store: store.clone(), ..test_services("/tmp") });

        let (status, json) = post_password_change(
            app,
            &store,
            "alice@example.com",
            serde_json::json!({ "current_password": "old-password", "new_password": "new-password" }),
        )
        .await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], "PASSWORD_CHANGE_DISABLED");
    }

    #[tokio::test]
    async fn password_change_for_custom_server_account_returns_403() {
        let data_dir = TempDir::new().unwrap();
        let mut config = (*password_change_config(data_dir.path().to_str().unwrap())).clone();
        config.imap_host = Some("mail.other.example".to_string());
        let store = test_store();
        let app = create_router(AppServices { config: Arc::new(config), store: store.clone(), ..test_services("/tmp") });

        let (status, json) = post_password_change(
            app,
            &store,
            "alice@example.com",
            serde_json::json!({ "current_password": "old-password", "new_password": "new-password" }),
        )
        .await;

        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json["error"]["code"], "PASSWORD_CHANGE_UNAVAILABLE");
    }

    #[tokio::test]
    async fn password_change_rejects_short_new_password() {
        let data_dir = TempDir::new().unwrap();
        let config = password_change_config(data_dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store: store.clone(), ..test_services("/tmp") });

        let (status, json) = post_password_change(
            app,
            &store,
            "alice@example.com",
            serde_json::json!({ "current_password": "old-password", "new_password": "short" }),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], "INVALID_NEW_PASSWORD");
    }

    #[tokio::test]
    async fn password_change_requires_current_password() {
        let data_dir = TempDir::new().unwrap();
        let config = password_change_config(data_dir.path().to_str().unwrap());
        let store = test_store();
        let app = create_router(AppServices { config, store: store.clone(), ..test_services("/tmp") });

        let (status, _) = post_password_change(
            app,
            &store,
            "alice@example.com",
            serde_json::json!({ "current_password": "", "new_password": "new-password" }),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn password_change_refused_in_passkey_only_mode() {
        let data_dir = TempDir::new().unwrap();
        let data_path = data_dir.path().to_str().unwrap();
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data_path, &user_hash);
        crate::db::mfa::set_passkey_only(&test_open_db(data_path, &user_hash), true).unwrap();

        let config = password_change_config(data_path);
        let store = test_store();
        let app = create_router(AppServices {
            config,
            store: store.clone(),
            db_pool_manager: test_db_pool_manager(data_path),
            ..test_services("/tmp")
        });

        let (status, json) = post_password_change(
            app,
            &store,
            "alice@example.com",
            serde_json::json!({ "current_password": "old-password", "new_password": "new-password" }),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json["error"]["code"], "PASSKEY_ONLY");
    }

    #[tokio::test]
    async fn password_change_requires_auth() {
        let app = create_router(test_services("/tmp"));
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/password")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(r#"{"current_password":"a","new_password":"b"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn health_reports_password_change_capability() {
        let data_dir = TempDir::new().unwrap();
        let config = password_change_config(data_dir.path().to_str().unwrap());
        let app = create_router(AppServices { config, ..test_services("/tmp") });
        let response = app
            .oneshot(Request::builder().uri("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(json["capabilities"].as_array().unwrap().contains(&serde_json::json!("password_change")));
    }

    // ---- Tags as IMAP keywords -------------------------------------------

    struct TagTestApp {
        app: axum::Router,
        mock: Arc<MockImapClient>,
        folder_id: crate::folder_cipher::FolderId,
        archive_id: crate::folder_cipher::FolderId,
        auth: Vec<(&'static str, String)>,
        data_dir: TempDir,
        user_hash: String,
        /// The session token, for folder ids of other folders.
        token: String,
    }

    impl TagTestApp {
        /// INBOX uid 1 and 2, Archive uid 5 (a folder that refuses new keywords).
        fn new() -> Self {
            Self::with_mock(MockImapClient::new())
        }

        /// The same, the IMAP server being `mock` (e.g. with bodies).
        fn with_mock(mock: MockImapClient) -> Self {
            let data_dir = TempDir::new().unwrap();
            let static_dir = setup_static_dir();
            let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
            let store = test_store();
            let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
            let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
            let user_hash = crate::auth::user_data::hash_email("alice@example.com");
            provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);
            let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
            for (folder, uid) in [("INBOX", 1), ("INBOX", 2), ("Archive", 5)] {
                conn.execute("INSERT OR IGNORE INTO folders (name) VALUES (?1)", [folder]).unwrap();
                crate::db::messages::upsert_message(&conn, folder, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Hi", from_address: "a@b.com", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01", date_epoch: i64::from(uid), flags_csv: "\\Seen", size: 0, has_attachments: false, snippet: "", reaction: None })
                    .unwrap();
            }
            drop(conn);
            let folder = |name: &str, attrs: &[&str]| crate::imap::client::ImapFolder {
                name: name.to_string(),
                delimiter: Some("/".to_string()),
                attributes: attrs.iter().map(|a| a.to_string()).collect(),
            };
            let mock = Arc::new(
                mock
                    .with_keywordless_folders(&["Archive"])
                    .with_folders(vec![folder("INBOX", &[]), folder("Archive", &[]), folder("Lists", &["\\Noselect"])])
                    // Tagged by another program, never cached by Rav.
                    .with_server_keyword("Archive", "$label2", [40, 41]),
            );
            let imap_client: Arc<dyn ImapClient> = mock.clone();
            let app = create_router(AppServices {
                config,
                store,
                imap_client,
                search_engine: test_search_engine(data_dir.path().to_str().unwrap()),
                db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
                ..test_services("/tmp")
            });
            TagTestApp {
                app,
                mock,
                folder_id: cipher.encrypt("INBOX"),
                archive_id: cipher.encrypt("Archive"),
                auth: auth_headers(&browser_id, &account_id, &token),
                data_dir,
                user_hash,
                token,
            }
        }

        async fn call(&self, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in &self.auth {
                req = req.header(*name, value);
            }
            let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
            let response = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
        }

        fn flags(&self, folder: &str, uid: u32) -> String {
            test_open_db(self.data_dir.path().to_str().unwrap(), &self.user_hash)
                .query_row("SELECT flags FROM messages WHERE folder = ?1 AND uid = ?2", rusqlite::params![folder, uid], |r| r.get(0))
                .unwrap()
        }
    }

    #[tokio::test]
    async fn sender_images_need_a_session_and_follow_the_sources_chosen() {
        use crate::avatars::tests::{FakeNet, LOGO};
        let t = TagTestApp::new();

        // Without a session: nothing.
        let unauthenticated = t
            .app
            .clone()
            .oneshot(Request::builder().uri("/api/avatars?emails=news@shop.example").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

        // AVATARS_ENABLED=false: every address answers null.
        let (status, body) = t.call("GET", "/api/avatars?emails=news@shop.example", None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["avatars"]["news@shop.example"].is_null());

        let net = FakeNet::default()
            .txt("_dmarc.shop.example", &["v=DMARC1; p=reject"])
            .txt("default._bimi.shop.example", &["v=BIMI1; l=https://cdn.shop.example/logo.svg"])
            .http("https://cdn.shop.example/logo.svg", LOGO.as_bytes(), "image/svg+xml");
        crate::avatars::install_for_this_thread(crate::avatars::tests::service(t.data_dir.path().to_str().unwrap(), net));

        let (status, body) = t.call("GET", "/api/avatars?emails=news@shop.example,not-an-address,bo@gmail.com", None).await;
        assert_eq!(status, StatusCode::OK);
        let path = body["avatars"]["news@shop.example"].as_str().expect("BIMI logo found").to_string();
        assert!(path.starts_with("/avatars/img/") && path.contains("?v="), "{path}");
        assert!(body["avatars"]["not-an-address"].is_null());
        assert!(body["avatars"]["bo@gmail.com"].is_null());
        assert_eq!(body["later"], serde_json::json!([]), "everything answered now");

        // The image: only its own type, nosniff and sandboxed.
        let mut req = Request::builder().uri(format!("/api{path}"));
        for (name, value) in &t.auth {
            req = req.header(*name, value);
        }
        let res = t.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let h = res.headers().clone();
        assert_eq!(h["content-type"], "image/svg+xml");
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert!(h["content-security-policy"].to_str().unwrap().contains("sandbox"));
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes.starts_with(b"<svg xmlns="));
        let (status, _) = t.call("GET", "/api/avatars/img/..%2F..%2Fetc", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // With BIMI switched off nothing is looked up there.
        let (status, _) = t.call("PUT", "/api/settings/display", Some(serde_json::json!({ "sender_images": "contacts" }))).await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = t.call("GET", "/api/avatars?emails=news@shop.example", None).await;
        assert!(body["avatars"]["news@shop.example"].is_null());

        // Too many at once.
        let many = (0..51).map(|i| format!("a{i}@example.com")).collect::<Vec<_>>().join(",");
        let (status, _) = t.call("GET", &format!("/api/avatars?emails={many}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn tags_are_stored_as_imap_keywords() {
        let t = TagTestApp::new();
        let (status, created) = t.call("POST", "/api/tags", Some(serde_json::json!({ "name": "Kund A" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(created["keyword"], "kund_a");
        let id = created["id"].as_str().unwrap().to_string();

        let (status, res) = t
            .call("POST", &format!("/api/tags/{id}/messages"), Some(serde_json::json!({ "message_uid": 1, "message_folder": t.folder_id })))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(res["local_only"], false);
        assert_eq!(t.flags("INBOX", 1), "\\Seen,kund_a");
        assert_eq!(
            t.mock.keyword_stores.lock().unwrap().last().unwrap(),
            &("INBOX".to_string(), vec![1], vec!["kund_a".to_string()], true)
        );

        // The list rows and the tag view read it from the flags.
        let (_, list) = t.call("GET", &format!("/api/folders/{}/messages", t.folder_id), None).await;
        let row = list["messages"].as_array().unwrap().iter().find(|m| m["uid"] == 1).unwrap();
        assert_eq!(row["tags"][0]["name"], "Kund A");
        let (_, view) = t.call("GET", &format!("/api/tags/{id}/messages"), None).await;
        assert_eq!(view["total_count"], 1);

        // Renaming keeps the keyword.
        let (status, _) = t.call("PUT", &format!("/api/tags/{id}"), Some(serde_json::json!({ "name": "Customer A", "color": "#000" }))).await;
        assert_eq!(status, StatusCode::OK);
        let (_, tags) = t.call("GET", "/api/tags", None).await;
        assert_eq!(tags["tags"][0]["keyword"], "kund_a");
        assert_eq!(tags["tags"][0]["message_count"], 1);
    // The tagged message is read: no unread badge.
    assert_eq!(tags["tags"][0]["unread_count"], 0);

        // Untag.
        let (status, _) = t.call("DELETE", &format!("/api/tags/{id}/messages/{}/1", t.folder_id), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(t.flags("INBOX", 1), "\\Seen");
    }

    #[tokio::test]
    async fn folders_without_keywords_keep_tags_locally() {
        let t = TagTestApp::new();
        let (_, created) = t.call("POST", "/api/tags", Some(serde_json::json!({ "name": "Urgent" }))).await;
        let id = created["id"].as_str().unwrap().to_string();
        let (status, res) = t
            .call(
                "POST",
                &format!("/api/tags/{id}/messages/bulk"),
                Some(serde_json::json!({ "messages": [{ "uid": 2, "folder": t.folder_id }, { "uid": 5, "folder": t.archive_id }] })),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(res["local_only"], true);
        assert_eq!(t.flags("INBOX", 2), "\\Seen,urgent");
        assert_eq!(t.flags("Archive", 5), "\\Seen");
        let (_, tags) = t.call("GET", &format!("/api/messages/{}/5/tags", t.archive_id), None).await;
        assert_eq!(tags["tags"][0]["name"], "Urgent");
        let (_, view) = t.call("GET", &format!("/api/tags/{id}/messages"), None).await;
        assert_eq!(view["total_count"], 2);
    }

    #[tokio::test]
    async fn deleting_a_tag_removes_its_keyword_everywhere() {
        let t = TagTestApp::new();
        let (_, created) = t.call("POST", "/api/tags", Some(serde_json::json!({ "name": "Work" }))).await;
        assert_eq!(created["keyword"], "$label2");
        let id = created["id"].as_str().unwrap().to_string();
        t.call(
            "POST",
            &format!("/api/tags/{id}/messages/bulk"),
            Some(serde_json::json!({ "messages": [{ "uid": 1, "folder": t.folder_id }, { "uid": 2, "folder": t.folder_id }] })),
        )
        .await;
        let (status, res) = t.call("DELETE", &format!("/api/tags/{id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(res["status"], "deleted");
        // Removed on the server in every selectable folder, also from messages Rav never cached.
        let removals: Vec<KeywordStore> =
            t.mock.keyword_stores.lock().unwrap().iter().filter(|s| !s.3).cloned().collect();
        assert_eq!(
            removals,
            [
                ("INBOX".to_string(), vec![1, 2], vec!["$label2".to_string()], false),
                ("Archive".to_string(), vec![40, 41], vec!["$label2".to_string()], false),
            ]
        );
        assert_eq!(t.flags("INBOX", 1), "\\Seen");
        let (_, tags) = t.call("GET", "/api/tags", None).await;
        assert_eq!(tags["tags"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn search_by_tag_and_negations() {
        let t = TagTestApp::new();
        let (_, created) = t.call("POST", "/api/tags", Some(serde_json::json!({ "name": "To Do" }))).await;
        let id = created["id"].as_str().unwrap().to_string();
        t.call("POST", &format!("/api/tags/{id}/messages"), Some(serde_json::json!({ "message_uid": 2, "message_folder": t.folder_id })))
            .await;
        let uids = |json: &serde_json::Value| -> Vec<u64> {
            let mut u: Vec<u64> = json["results"].as_array().unwrap().iter().map(|r| r["uid"].as_u64().unwrap()).collect();
            u.sort_unstable();
            u
        };
        let (_, res) = t.call("POST", "/api/search", Some(serde_json::json!({ "q": "tag:\"to do\"" }))).await;
        assert_eq!(uids(&res), [2]);
        // Results carry their tags, as the message list rows do.
        assert_eq!(res["results"][0]["tags"][0]["name"], "To Do");
        assert_eq!(res["results"][0]["tags"][0]["keyword"], "$label4");
        let (_, res) = t.call("POST", "/api/search", Some(serde_json::json!({ "q": "-tag:\"To Do\" -in:archive" }))).await;
        assert_eq!(uids(&res), [1]);
        let (_, res) = t.call("POST", "/api/search", Some(serde_json::json!({ "q": "-from:b.com" }))).await;
        assert_eq!(uids(&res), Vec::<u64>::new());
    }

    // ---- Templates -------------------------------------------------------

    #[tokio::test]
    async fn templates_crud_over_http() {
        let t = TagTestApp::new();
        let (status, list) = t.call("GET", "/api/templates", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list, serde_json::json!([]));

        let (status, list) = t
            .call("POST", "/api/templates", Some(serde_json::json!({ "name": "Thanks", "subject": "Thank you", "body_html": "<p>Thanks {first_name}!</p>" })))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list[0]["name"], "Thanks");
        assert_eq!(list[0]["subject"], "Thank you");
        assert_eq!(list[0]["body_html"], "<p>Thanks {first_name}!</p>");
        let id = list[0]["id"].as_i64().unwrap();

        let (status, _) = t.call("POST", "/api/templates", Some(serde_json::json!({ "name": "  ", "body_html": "x" }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, list) = t.call("PUT", &format!("/api/templates/{id}"), Some(serde_json::json!({ "name": "Thanks a lot" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list[0]["name"], "Thanks a lot");
        assert_eq!(list[0]["subject"], "Thank you");

        let (status, _) = t.call("PUT", "/api/templates/9999", Some(serde_json::json!({ "name": "x" }))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, list) = t.call("DELETE", &format!("/api/templates/{id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list, serde_json::json!([]));
    }

    /// Inline (cid:) images: kept out of the message JSON, served from
    /// /api/inline, converted from pre-V056 cache rows, and sent back as cid:
    /// parts when a reply quotes them.
    #[tokio::test]
    async fn inline_images_are_stored_apart_and_survive_replies() {
        use base64::Engine;
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let config = test_config_with_smtp(static_dir.path().to_str().unwrap(), data);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(data, &user_hash);

        // A 1 MB screenshot.
        let image: Vec<u8> = (0..1_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let header = ImapMessageHeader {
            uid: 42, subject: Some("Shot".into()), from: vec![EmailAddress { name: None, address: "bob@example.com".into() }],
            to: vec![], date: Some("2024-01-01T10:00:00Z".into()), date_epoch: 0, flags: vec![], has_attachments: true,
            size: 1_400_000, message_id: Some("<shot@example.com>".into()), in_reply_to: None, references: None, cc: vec![], reaction: None, fetched_from: None, delivered_to: vec![], arrived: None,
        };
        let html = r#"<p>Look:</p><img src="cid:ii_shot">"#;
        let mock = MockImapClient::new().with_headers(vec![header]).with_bodies(vec![ImapMessageBody {
            uid: 42, text_plain: Some("Look".into()), text_html: Some(html.into()),
            attachments: vec![ImapAttachment { filename: Some("skärmbild.png".into()), content_type: "image/png".into(), size: image.len(), data: image.clone(), content_id: Some("ii_shot".into()) }],
            raw_headers: "Message-ID: <shot@example.com>\r\n".into(), pgp_status: None,
        }]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let smtp = Arc::new(MockSmtpClient::new());
        let smtp_client: Arc<dyn SmtpClient> = smtp.clone();
        let pool = test_db_pool_manager(data);
        let app = create_router(AppServices { config, store, imap_client, smtp_client, search_engine: test_search_engine(data), db_pool_manager: pool, ..test_services("/tmp") });
        let call = |method: &str, uri: String, body: Option<serde_json::Value>| {
            let mut req = Request::builder().method(method).uri(uri).header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&browser_id, &account_id, &token) {
                req = req.header(name, value);
            }
            let body = match body {
                Some(b) => { req = req.header("content-type", "application/json"); Body::from(b.to_string()) }
                None => Body::empty(),
            };
            let app = app.clone();
            async move {
                let res = app.oneshot(req.body(body).unwrap()).await.unwrap();
                let status = res.status();
                let headers = res.headers().clone();
                (status, headers, res.into_body().collect().await.unwrap().to_bytes())
            }
        };

        let (s, _, _) = call("GET", format!("/api/folders/{inbox_id}/messages"), None).await;
        assert_eq!(s, StatusCode::OK);
        let (s, _, body) = call("GET", format!("/api/messages/{inbox_id}/42"), None).await;
        assert_eq!(s, StatusCode::OK);
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let out = json["html"].as_str().unwrap();
        let url = out.split("src=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        assert!(url.starts_with("/api/inline/") && url.contains("/0/sk%C3%A4rmbild.png?account_id="), "{url}");
        // What the JSON weighed when the image was a data: URI in the HTML.
        let legacy_html = html.replace("cid:ii_shot", &format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&image)));
        let legacy_size = body.len() - out.len() + legacy_html.len();
        eprintln!("message JSON: {} bytes (with a data: image: {legacy_size} bytes)", body.len());
        assert!(body.len() < 10_000 && legacy_size > 1_300_000);

        // The route serves the bytes with the attachment's name.
        let (s, headers, bytes) = call("GET", url.clone(), None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(bytes.as_ref(), image.as_slice());
        assert_eq!(headers["content-type"], "image/png");
        assert!(headers["content-disposition"].to_str().unwrap().contains("UTF-8''sk%C3%A4rmbild.png"));
        let (s, _, _) = call("GET", "/api/inline/00000000000000000000000000000000/0/x.png".into(), None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);

        // A row cached before V056 (data: image in the HTML) is converted when opened.
        {
            let conn = test_open_db(data, &user_hash);
            conn.execute("UPDATE messages SET body_html = ?1, inline_key = NULL", [&legacy_html]).unwrap();
            conn.execute("DELETE FROM inline_parts", []).unwrap();
        }
        let (s, _, body2) = call("GET", format!("/api/messages/{inbox_id}/42"), None).await;
        assert_eq!(s, StatusCode::OK);
        let json2: serde_json::Value = serde_json::from_slice(&body2).unwrap();
        assert_eq!(json2["html"], json["html"], "the converted row answers like a fresh one");
        {
            let conn = test_open_db(data, &user_hash);
            let (cached, n): (String, i64) = conn
                .query_row("SELECT body_html, (SELECT COUNT(*) FROM inline_parts) FROM messages WHERE uid = 42", [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!(cached, html);
            assert_eq!(n, 1);
        }

        // A reply quoting the HTML sends the image as a cid: part.
        let quoted = format!(r#"<p>Nice!</p><blockquote>{}</blockquote>"#, out.replace("&", "&amp;"));
        let (s, _, _) = call("POST", "/api/messages/send".into(), Some(serde_json::json!({
            "to": ["bob@example.com"], "subject": "Re: Shot", "text_body": "Nice!", "html_body": quoted,
        }))).await;
        assert_eq!(s, StatusCode::OK);
        let sent = smtp.last_sent().unwrap();
        let sent_html = sent.html_body.unwrap();
        assert!(!sent_html.contains("/api/inline/"), "{sent_html}");
        assert_eq!(sent.attachments.len(), 1);
        let att = &sent.attachments[0];
        assert_eq!(att.data, image);
        assert_eq!(att.filename, "skärmbild.png");
        assert!(sent_html.contains(&format!("cid:{}", att.content_id.as_deref().unwrap())));
    }

    /// The pages carry the Content-Security-Policy with the build's script
    /// hashes; the API does not; without the hash file or with CSP_ENABLED=false
    /// there is none.
    #[tokio::test]
    async fn pages_carry_the_content_security_policy() {
        let hash = "'sha256-2H6XR+xYS1CsAMWj+sn23bMF8lbAlvyIvu21PCncwqY='";
        let get = |app: Router, uri: &'static str| async move {
            let res = app.oneshot(Request::builder().uri(uri).header("host", "mail.example.com").body(Body::empty()).unwrap()).await.unwrap();
            res.headers().get("content-security-policy").map(|v| v.to_str().unwrap().to_string())
        };

        let dir = setup_static_dir();
        fs::write(dir.path().join("csp-hashes.json"), format!(r#"{{"script-src": ["{hash}"]}}"#)).unwrap();
        let app = create_router(AppServices { config: test_config(dir.path().to_str().unwrap()), store: test_store(), ..test_services("/tmp") });
        let csp = get(app.clone(), "/").await.expect("CSP on the start page");
        assert!(csp.contains(&format!("script-src 'self' 'wasm-unsafe-eval' {hash};")), "{csp}");
        assert!(csp.contains("connect-src 'self' blob: ws://mail.example.com wss://mail.example.com;"), "{csp}");
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(get(app.clone(), "/mail").await.is_some(), "and on the app page");
        assert!(get(app.clone(), "/api/health").await.is_none(), "not on the API");
        // No other site may frame a page; with the CSP turned off (framing
        // on purpose) only the OAuth consent, in any spelling.
        for (csp, uri, framed) in [
            (true, "/", true),
            (true, "/mail", true),
            (true, "/api/health", false),
            (false, "/", false),
            (false, "/mail", false),
            (false, "/mail?authorize=x", true),
            (false, "/mail/?authorize=x", true),
            (false, "/mail?%61uthorize=x", true),
            (false, "/api/health", false),
        ] {
            let mut config = (*test_config(dir.path().to_str().unwrap())).clone();
            config.csp_enabled = csp;
            let app = create_router(AppServices { config: Arc::new(config), store: test_store(), ..test_services("/tmp") });
            let res = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(res.headers().get("x-frame-options").is_some_and(|v| v == "DENY"), framed, "csp {csp} {uri}");
        }

        // No hash file: no policy (the inline scripts could not run).
        let bare = setup_static_dir();
        let app = create_router(AppServices { config: test_config(bare.path().to_str().unwrap()), store: test_store(), ..test_services("/tmp") });
        assert!(get(app, "/").await.is_none());

        // Switched off.
        let mut config = (*test_config(dir.path().to_str().unwrap())).clone();
        config.csp_enabled = false;
        let app = create_router(AppServices { config: Arc::new(config), store: test_store(), ..test_services("/tmp") });
        assert!(get(app, "/").await.is_none());
    }

    // ---- Sessions and devices, Status ------------------------------------

    /// A router on `data` with the given store, for the session/status tests.
    fn session_app(data: &str, store: Arc<SessionStore>) -> axum::Router {
        let static_dir = setup_static_dir();
        create_router(AppServices {
            config: test_config_with_imap(static_dir.path().to_str().unwrap(), data),
            store,
            search_engine: test_search_engine(data),
            db_pool_manager: test_db_pool_manager(data),
            ..test_services("/tmp")
        })
    }

    async fn call_with(app: axum::Router, method: &str, uri: &str, auth: (&str, &str, &str), extra: &[(&str, &str)]) -> (StatusCode, String) {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in auth_headers(auth.0, auth.1, auth.2) {
            req = req.header(name, value);
        }
        for (name, value) in extra {
            req = req.header(*name, *value);
        }
        let response = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    fn persisting_store(dir: &std::path::Path) -> Arc<SessionStore> {
        Arc::new(
            SessionStore::new(Duration::from_secs(3600))
                .with_persistence(crate::auth::session_persist::SessionPersist::new(dir).unwrap()),
        )
    }

    async fn sign_in(store: &SessionStore, data: &str, email: &str, ua: &str) -> (String, String, String) {
        let (browser, account, token) = setup_test_account(store, email);
        let user_hash = crate::auth::user_data::hash_email(email);
        provision_user_db(data, &user_hash);
        let pool = test_db_pool_manager(data);
        let client = crate::routes::sessions::ClientInfo { user_agent: ua.to_string(), ip: "203.0.113.7".to_string() };
        crate::routes::sessions::record_sign_in(store, &pool, &user_hash, &token, &client).await;
        (browser, account, token)
    }

    #[tokio::test]
    async fn sessions_list_only_the_own_mailbox_and_revoke_for_real() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let store = persisting_store(&data_dir.path().join("sessions"));
        let laptop = sign_in(&store, data, "alice@example.com", "Firefox on Linux").await;
        let phone = sign_in(&store, data, "alice@example.com", "Chrome on Android").await;
        let bob = sign_in(&store, data, "bob@example.com", "Safari").await;
        let app = session_app(data, store.clone());
        let auth = |s: &(String, String, String)| (s.0.clone(), s.1.clone(), s.2.clone());
        let a = auth(&laptop);
        let laptop_auth = (a.0.as_str(), a.1.as_str(), a.2.as_str());
        let p = auth(&phone);
        let phone_auth = (p.0.as_str(), p.1.as_str(), p.2.as_str());
        let b = auth(&bob);
        let bob_auth = (b.0.as_str(), b.1.as_str(), b.2.as_str());

        let (status, body) = call_with(app.clone(), "GET", "/api/auth/sessions", laptop_auth, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Never a token in the answer.
        for t in [&laptop.2, &phone.2, &bob.2] {
            assert!(!body.contains(t.as_str()));
        }
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let sessions = json["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        let current: Vec<_> = sessions.iter().filter(|s| s["current"] == true).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0]["user_agent"], "Firefox on Linux");
        assert_eq!(current[0]["ip"], "203.0.113.7");
        assert!(current[0]["created_at"].as_i64().is_some());
        let phone_id = sessions.iter().find(|s| s["current"] == false).unwrap()["id"].as_str().unwrap().to_string();
        let laptop_id = current[0]["id"].as_str().unwrap().to_string();

        // Bob sees only his own and cannot sign Alice's phone out.
        let (_, body) = call_with(app.clone(), "GET", "/api/auth/sessions", bob_auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["sessions"].as_array().unwrap().len(), 1);
        let (status, _) = call_with(app.clone(), "DELETE", &format!("/api/auth/sessions/{phone_id}"), bob_auth, &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call_with(app.clone(), "GET", "/api/auth/session", phone_auth, &[]).await;
        assert_eq!(status, StatusCode::OK);

        // The current session is not signed out from here.
        let (status, _) = call_with(app.clone(), "DELETE", &format!("/api/auth/sessions/{laptop_id}"), laptop_auth, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, body) = call_with(app.clone(), "DELETE", &format!("/api/auth/sessions/{phone_id}"), laptop_auth, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // The phone's cookie no longer works, also not after a restart.
        let (status, _) = call_with(app.clone(), "GET", "/api/auth/session", phone_auth, &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!store.restore(&phone.0, &phone.1, &phone.2));
        let (_, body) = call_with(app.clone(), "GET", "/api/auth/sessions", laptop_auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["sessions"].as_array().unwrap().len(), 1);
        // Bob is still signed in.
        let (status, _) = call_with(app, "GET", "/api/auth/session", bob_auth, &[]).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn sign_out_others_reaches_sessions_not_restored_since_a_restart() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let persist_dir = data_dir.path().join("sessions");
        let before = persisting_store(&persist_dir);
        let laptop = sign_in(&before, data, "alice@example.com", "Firefox").await;
        let phone = sign_in(&before, data, "alice@example.com", "Chrome").await;
        let tablet = sign_in(&before, data, "alice@example.com", "Safari").await;

        // Restart: only the laptop has come back so far.
        let store = persisting_store(&persist_dir);
        let app = session_app(data, store.clone());
        let laptop_auth = (laptop.0.as_str(), laptop.1.as_str(), laptop.2.as_str());
        let (status, body) = call_with(app.clone(), "GET", "/api/auth/sessions", laptop_auth, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["sessions"].as_array().unwrap().len(), 3, "{body}");

        let (status, body) = call_with(app.clone(), "POST", "/api/auth/sessions/sign-out-others", laptop_auth, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["signed_out"], 2);
        assert!(!store.restore(&phone.0, &phone.1, &phone.2));
        assert!(!store.restore(&tablet.0, &tablet.1, &tablet.2));
        let (status, _) = call_with(app.clone(), "GET", "/api/auth/session", laptop_auth, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = call_with(app, "GET", "/api/auth/sessions", laptop_auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["sessions"].as_array().unwrap().len(), 1);
    }

    /// After a restart the first request may be the chat state (the nav asks
    /// for it on every page load): it must bring the session back like any
    /// other route, or the web app signs the account out.
    #[cfg(feature = "matrix")]
    #[tokio::test]
    async fn the_chat_routes_bring_back_a_session_after_a_restart() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let persist_dir = data_dir.path().join("sessions");
        let before = persisting_store(&persist_dir);
        let laptop = sign_in(&before, data, "alice@example.com", "Firefox").await;

        let store = persisting_store(&persist_dir);
        let app = session_app(data, store);
        let auth = (laptop.0.as_str(), laptop.1.as_str(), laptop.2.as_str());
        let (status, body) = call_with(app, "GET", "/api/chat/state", auth, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[tokio::test]
    async fn sessions_from_before_the_table_get_a_row_when_their_browser_opens_the_app() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let store = test_store();
        let (browser, account, token) = setup_test_account(&store, "alice@example.com");
        provision_user_db(data, &crate::auth::user_data::hash_email("alice@example.com"));
        let app = session_app(data, store);
        let auth = (browser.as_str(), account.as_str(), token.as_str());

        let (_, body) = call_with(app.clone(), "GET", "/api/auth/sessions", auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["sessions"][0]["user_agent"], "");
        assert_eq!(json["sessions"][0]["current"], true);

        call_with(app.clone(), "GET", "/api/auth/session", auth, &[("user-agent", "Mozilla/5.0 Firefox/140.0")]).await;
        let (_, body) = call_with(app, "GET", "/api/auth/sessions", auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["sessions"][0]["user_agent"], "Mozilla/5.0 Firefox/140.0");
        assert!(json["sessions"][0]["created_at"].is_null());
    }

    #[tokio::test]
    async fn push_devices_are_listed_without_endpoints_and_removed_per_user() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let store = test_store();
        let alice = sign_in(&store, data, "alice@example.com", "Firefox").await;
        let bob = sign_in(&store, data, "bob@example.com", "Chrome").await;
        let conn = test_open_db(data, &crate::auth::user_data::hash_email("alice@example.com"));
        for endpoint in ["https://fcm.googleapis.com/fcm/send/abc", "https://updates.push.services.mozilla.com/wpush/v2/xyz"] {
            crate::db::push::upsert_subscription(&conn, &crate::db::push::PushSubscriptionRow { endpoint: endpoint.into(), p256dh: "k".into(), auth: "a".into() }).unwrap();
        }
        let app = session_app(data, store);
        let alice_auth = (alice.0.as_str(), alice.1.as_str(), alice.2.as_str());
        let bob_auth = (bob.0.as_str(), bob.1.as_str(), bob.2.as_str());

        let (status, body) = call_with(app.clone(), "GET", "/api/push/devices", alice_auth, &[("x-push-endpoint", "https://fcm.googleapis.com/fcm/send/abc")]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!body.contains("/fcm/send/abc") && !body.contains("wpush"));
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let devices = json["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0]["service"], "fcm.googleapis.com");
        assert_eq!(devices[0]["current"], true);
        assert_eq!(devices[1]["current"], false);
        let id = devices[1]["id"].as_str().unwrap().to_string();

        let (status, _) = call_with(app.clone(), "DELETE", &format!("/api/push/devices/{id}"), bob_auth, &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call_with(app.clone(), "DELETE", &format!("/api/push/devices/{id}"), alice_auth, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = call_with(app, "GET", "/api/push/devices", alice_auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["devices"].as_array().unwrap().len(), 1);
        assert_eq!(json["devices"][0]["service"], "fcm.googleapis.com");
    }

    #[tokio::test]
    async fn app_devices_are_listed_with_their_name_and_removed() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let store = test_store();
        let alice = sign_in(&store, data, "alice@example.com", "Firefox").await;
        let conn = test_open_db(data, &crate::auth::user_data::hash_email("alice@example.com"));
        crate::db::push::upsert_subscription(&conn, &crate::db::push::PushSubscriptionRow { endpoint: "https://fcm.googleapis.com/fcm/send/abc".into(), p256dh: "k".into(), auth: "a".into() }).unwrap();
        crate::db::push::upsert_native(&conn, &crate::db::push::NativeDeviceRow {
            device_id: "3f2b8c1e-0000-4000-8000-000000000001".into(),
            push_ref: "secret-ref-value".into(),
            p256dh: "k".into(),
            auth: "a".into(),
            name: "Pixel 8".into(),
            platform: "android".into(),
            created_at: 0,
            gone_since: None,
        }, 0)
        .unwrap();
        let app = session_app(data, store);
        let a = (alice.0.as_str(), alice.1.as_str(), alice.2.as_str());

        let (status, body) = call_with(app.clone(), "GET", "/api/push/devices", a, &[("x-native-device", "3f2b8c1e-0000-4000-8000-000000000001")]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!body.contains("secret-ref-value"), "refs are never shown");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let devices = json["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 2);
        let app_device = devices.iter().find(|d| d["service"] == "app").unwrap();
        assert_eq!((app_device["name"].as_str(), app_device["platform"].as_str(), app_device["current"].as_bool()), (Some("Pixel 8"), Some("android"), Some(true)));
        assert_eq!(app_device["id"], crate::routes::sessions::native_list_id("3f2b8c1e-0000-4000-8000-000000000001"));

        // Without the relay set up, the app cannot register.
        let (status, _) = call_with(app.clone(), "POST", "/api/push/native", a, &[]).await;
        assert!(status == StatusCode::SERVICE_UNAVAILABLE || status.is_client_error(), "{status}");

        let id = app_device["id"].as_str().unwrap().to_string();
        let (status, _) = call_with(app.clone(), "DELETE", &format!("/api/push/devices/{id}"), a, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = call_with(app, "GET", "/api/push/devices", a, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["devices"].as_array().unwrap().len(), 1);
        assert_eq!(json["devices"][0]["service"], "fcm.googleapis.com");
    }

    #[tokio::test]
    async fn status_reports_version_storage_and_rebuilds_the_search_index() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let store = test_store();
        let alice = sign_in(&store, data, "alice@example.com", "Firefox").await;
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        let conn = test_open_db(data, &user_hash);
        conn.execute("INSERT INTO folders (name) VALUES ('INBOX'), ('Trash')", []).unwrap();
        conn.execute(
            "INSERT INTO messages (uid, folder, subject, date, body_cached, body_text, has_attachments, attachment_state, attachments_json, indexed) VALUES
             (1, 'INBOX', 'Hello', '2026-01-01', 1, 'a zebra crossing', 1, 1, '[{\"id\":\"0\",\"filename\":\"giraffe.pdf\",\"inline\":false}]', 1),
             (2, 'INBOX', 'Zebra in the subject', '2026-01-01', 0, NULL, 0, 0, NULL, 1),
             (3, 'Trash', 'zebra in the bin', '2026-01-01', 1, 'zebra', 0, 0, NULL, 1)",
            [],
        )
        .unwrap();
        let app = session_app(data, store);
        let auth = (alice.0.as_str(), alice.1.as_str(), alice.2.as_str());

        let (status, body) = call_with(app.clone(), "GET", "/api/status", auth, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(json["sync"]["idle"], "off");
        assert_eq!(json["push"]["devices"], 0);
        assert_eq!(json["storage"]["messages_cached"], 3);
        assert_eq!(json["storage"]["bodies_cached"], 2);
        assert!(json["storage"]["database_bytes"].as_u64().unwrap() > 0);
        assert_eq!(json["storage"]["indexed"], 0);
        assert_eq!(json["search"]["tika"], "off");
        assert_eq!(json["search"]["attachments"], serde_json::Value::Null);
        assert_eq!(json["search"]["server_search"], "auto");
        assert_eq!(json["search"]["index_complete"], false);
        let cache = &json["storage"]["body_cache"];
        assert_eq!((cache["recent_days"].as_u64(), cache["open_days"].as_u64()), (Some(30), Some(14)));
        assert_eq!(cache["bodies_bytes"], "a zebra crossing".len() + "zebra".len());
        assert_eq!(cache["to_index"], 0);
        assert!(cache["auto_vacuum"].is_string() && cache["reclaimable_bytes"].is_u64());
        assert_eq!(json["mail_backup"], serde_json::Value::Null);
        // rave-admin mail-backup's file: shown to the login it names.
        std::fs::write(
            data_dir.path().join(crate::routes::status::MAIL_BACKUP_FILE),
            r#"{"login":"Alice@example.com","enabled":true,"last_ok_at":1700000000,"messages":3,"last_error":null,"last_error_at":null}"#,
        )
        .unwrap();
        let (_, body) = call_with(app.clone(), "GET", "/api/status", auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["mail_backup"]["enabled"], true);
        assert_eq!(json["mail_backup"]["last_ok_at"], 1_700_000_000);
        assert_eq!(json["mail_backup"]["messages"], 3);

        let (status, _) = call_with(app.clone(), "POST", "/api/search/rebuild", auth, &[]).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        for _ in 0..100 {
            if crate::search::rebuild::progress(&user_hash).is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let ix = test_search_engine(data).open_user_index(&user_hash).unwrap();
        let (hits, total) = ix
            .search(&crate::search::engine::SearchQuery { text: "zebra".into(), limit: 10, ..Default::default() })
            .unwrap();
        assert_eq!(total, 2, "body and subject hits in INBOX, none in Trash");
        assert!(hits.iter().all(|h| h.folder == "INBOX"));
        let (_, body) = call_with(app, "GET", "/api/status", auth, &[]).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["storage"]["indexed"], 2);
        assert!(json["storage"]["search_index_bytes"].as_u64().unwrap() > 0);
        // Attachment names come back from the cache; their text is read again.
        assert_eq!(ix.search(&crate::search::engine::SearchQuery { text: "giraffe".into(), limit: 10, ..Default::default() }).unwrap().1, 1);
        let state: i64 = test_open_db(data, &user_hash).query_row("SELECT attachment_state FROM messages WHERE uid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(state, 0, "the attachment backfill starts over");
        // The body that is not cached is left to the deep indexer (over IMAP).
        let indexed: Vec<i64> = test_open_db(data, &user_hash)
            .prepare("SELECT indexed FROM messages ORDER BY uid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(indexed, [1, 0, 1]);
        let pending: i64 = test_open_db(data, &user_hash).query_row("SELECT COUNT(*) FROM search_rebuild", [], |r| r.get(0)).unwrap();
        assert_eq!(pending, 0, "pass 1 is done");
    }

    #[tokio::test]
    async fn status_shows_sign_in_setup_to_administrators_only() {
        let data_dir = TempDir::new().unwrap();
        let data = data_dir.path().to_str().unwrap();
        let store = test_store();
        let alice = sign_in(&store, data, "alice@example.com", "Firefox").await;
        let bob = sign_in(&store, data, "bob@example.com", "Firefox").await;
        let static_dir = setup_static_dir();
        let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), data)).clone();
        config.rave_admins = "alice@example.com".into();
        config.google_client_id = Some("google-id-value".into());
        config.google_client_secret = Some("google-secret-value".into());
        config.microsoft_client_id = Some("ms-id-value".into());
        config.microsoft_client_secret = Some("ms-secret-value".into());
        config.microsoft_redirect_uri = Some("https:///api/fetch-accounts/oauth/microsoft/callback".into());
        let app = create_router(AppServices {
            config: Arc::new(config),
            store,
            search_engine: test_search_engine(data),
            db_pool_manager: test_db_pool_manager(data),
            ..test_services("/tmp")
        });

        let (status, body) = call_with(app.clone(), "GET", "/api/status", (&alice.0, &alice.1, &alice.2), &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!body.contains("-value"), "never the values: {body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            json["sign_in"],
            serde_json::json!([
                { "provider": "google", "state": "incomplete", "missing": ["GOOGLE_REDIRECT_URI"], "redirect_var": "GOOGLE_REDIRECT_URI", "redirect_problem": null },
                { "provider": "microsoft", "state": "incomplete", "missing": [], "redirect_var": "MICROSOFT_REDIRECT_URI", "redirect_problem": "no_host" },
            ])
        );

        let (status, body) = call_with(app, "GET", "/api/status", (&bob.0, &bob.1, &bob.2), &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["sign_in"], serde_json::Value::Null, "not an administrator");
    }

    // -----------------------------------------------------------------------
    // Other accounts (fetch accounts)
    // -----------------------------------------------------------------------

    mod fetch_accounts {
        use super::*;
        use crate::fetch::fake::{service, FakeRemote};

        async fn call_json(app: axum::Router, method: &str, uri: &str, auth: (&str, &str, &str), body: &str) -> (StatusCode, serde_json::Value) {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(auth.0, auth.1, auth.2) {
                req = req.header(name, value);
            }
            let response = app.oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
        }

        struct Setup {
            _data: TempDir,
            app: axum::Router,
            auth: (String, String, String),
            remote: FakeRemote,
        }

        fn setup(enabled: bool) -> Setup {
            let data = TempDir::new().unwrap();
            let dir = data.path().to_str().unwrap().to_string();
            let store = test_store();
            let auth = setup_test_account(&store, "anna@example.com");
            provision_user_db(&dir, &crate::auth::user_data::hash_email("anna@example.com"));
            let pool = test_db_pool_manager(&dir);
            let remote = FakeRemote::gmail();
            let fetch = enabled.then(|| Arc::new(service(Arc::clone(&pool), remote.clone(), None)));
            let app = create_router(AppServices {
                config: test_config_with_imap("/tmp", &dir),
                store,
                db_pool_manager: pool,
                search_engine: test_search_engine(&dir),
                fetch,
                ..test_services("/tmp")
            });
            Setup { _data: data, app, auth, remote }
        }

        fn auth(s: &Setup) -> (&str, &str, &str) {
            (&s.auth.0, &s.auth.1, &s.auth.2)
        }

        const NEW: &str = r#"{"name":"Gmail","host":"imap.gmail.com","port":993,"security":"tls","username":"anna@gmail.com","password":"secret","fetch_spam":true,"cleanup_days":7}"#;

        #[tokio::test]
        async fn crud_never_returns_the_password() {
            let s = setup(true);
            let (status, list) = call_json(s.app.clone(), "GET", "/api/fetch-accounts", auth(&s), "").await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(list["accounts"], serde_json::json!([]));
            assert_eq!(list["lmtp"], false);

            let (status, test) = call_json(s.app.clone(), "POST", "/api/fetch-accounts/test", auth(&s), NEW).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(test["spam_folder"], "[Gmail]/Spam");
            assert_eq!(test["trash_folder"], "[Gmail]/Trash");
            assert_eq!(test["all_mail"], true);

            let (status, created) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), NEW).await;
            assert_eq!(status, StatusCode::CREATED, "{created}");
            let id = created["id"].as_i64().unwrap();
            assert_eq!(created["cleanup_days"], 7);
            assert_eq!(created["username"], "anna@gmail.com");

            // Saved without a password: the stored one is kept.
            let edit = r#"{"name":"Private","host":"imap.gmail.com","port":993,"security":"tls","username":"anna@gmail.com","fetch_spam":false}"#;
            let (status, updated) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}"), auth(&s), edit).await;
            assert_eq!(status, StatusCode::OK, "{updated}");
            assert_eq!(updated["name"], "Private");
            assert_eq!(created["mirror_deletes"], "off", "delete at the source too: off for a new account");
            // Delete at the source too: a level is checked, kept by a save that leaves it out.
            let (status, body) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}"), auth(&s), &edit.replace('{', r#"{"mirror_deletes":"all","#)).await;
            assert_eq!((status, &body["error"]["code"]), (StatusCode::BAD_REQUEST, &serde_json::json!("FETCH_INVALID")));
            let (_, updated) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}"), auth(&s), &edit.replace('{', r#"{"mirror_deletes":"trash","#)).await;
            assert_eq!(updated["mirror_deletes"], "trash");
            let (_, updated) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}"), auth(&s), edit).await;
            assert_eq!(updated["mirror_deletes"], "trash");
            // Testing a saved account without typing the password again.
            let (status, _) = call_json(s.app.clone(), "POST", "/api/fetch-accounts/test", auth(&s), &edit.replace('{', &format!("{{\"id\":{id},"))).await;
            assert_eq!(status, StatusCode::OK);

            let (_, list) = call_json(s.app.clone(), "GET", "/api/fetch-accounts", auth(&s), "").await;
            let text = list.to_string();
            assert!(!text.contains("secret") && !text.contains("password_enc") && !text.contains("\"password\":"), "{text}");
            assert_eq!(list["accounts"][0]["name"], "Private");

            let (status, status_json) = call_json(s.app.clone(), "GET", "/api/status", auth(&s), "").await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(status_json["other_accounts"][0]["name"], "Private");

            let (status, report) = call_json(s.app.clone(), "POST", &format!("/api/fetch-accounts/{id}/fetch"), auth(&s), "").await;
            assert_eq!(status, StatusCode::OK, "{report}");
            assert_eq!(report["fetched"], 0);

            let (status, plan) = call_json(s.app.clone(), "POST", &format!("/api/fetch-accounts/{id}/cleanup"), auth(&s), r#"{"days":7}"#).await;
            assert_eq!(status, StatusCode::OK, "{plan}");
            assert_eq!(plan["trash"], "[Gmail]/Trash");
            assert_eq!(plan["mirror"]["level"], "trash", "the preview shows the mirrored deletions too");
            let (_, plan) = call_json(s.app.clone(), "POST", &format!("/api/fetch-accounts/{id}/cleanup"), auth(&s), r#"{"mirror_only":true}"#).await;
            assert_eq!((&plan["folders"], &plan["mirror"]["trashed"]), (&serde_json::json!([]), &serde_json::json!(0)));

            let (status, deleted) = call_json(s.app.clone(), "DELETE", &format!("/api/fetch-accounts/{id}"), auth(&s), "").await;
            assert_eq!((status, &deleted["deleted"]), (StatusCode::OK, &serde_json::json!(true)));
            let (_, list) = call_json(s.app.clone(), "GET", "/api/fetch-accounts", auth(&s), "").await;
            assert_eq!(list["accounts"], serde_json::json!([]));
        }

        #[tokio::test]
        async fn the_trash_folder_is_picked_only_when_the_server_marks_none() {
            let s = setup(true);
            let (_, created) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), NEW).await;
            let id = created["id"].as_i64().unwrap();
            assert_eq!(created["trash_folder"], serde_json::Value::Null);
            s.remote.folder("Gel&APY-scht", &[]);
            s.remote.folder("Projects", &[]);

            let (status, c) = call_json(s.app.clone(), "GET", &format!("/api/fetch-accounts/{id}/trash-folders"), auth(&s), "").await;
            assert_eq!(status, StatusCode::OK, "{c}");
            assert_eq!(c["marked"], "[Gmail]/Trash");
            let (status, body) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}/trash-folder"), auth(&s), r#"{"folder":"Projects"}"#).await;
            assert_eq!((status, &body["error"]["code"]), (StatusCode::BAD_REQUEST, &serde_json::json!("FETCH_TRASH_NOT_PICKABLE")));

            s.remote.state.lock().unwrap().folders.remove("[Gmail]/Trash");
            let (_, c) = call_json(s.app.clone(), "GET", &format!("/api/fetch-accounts/{id}/trash-folders"), auth(&s), "").await;
            assert_eq!(c["marked"], serde_json::Value::Null);
            let names: Vec<(&str, bool)> = c["folders"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap(), f["likely"].as_bool().unwrap())).collect();
            assert_eq!(names, vec![("Gel&APY-scht", true), ("Projects", false)], "likely ones first; INBOX, All Mail, Sent, Spam never");
            let (status, body) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}/trash-folder"), auth(&s), r#"{"folder":"INBOX"}"#).await;
            assert_eq!((status, &body["error"]["code"]), (StatusCode::BAD_REQUEST, &serde_json::json!("FETCH_TRASH_NOT_PICKABLE")));
            let (status, body) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}/trash-folder"), auth(&s), r#"{"folder":"Gel&APY-scht"}"#).await;
            assert_eq!((status, &body["trash_folder"]), (StatusCode::OK, &serde_json::json!("Gel&APY-scht")));
            let (_, list) = call_json(s.app.clone(), "GET", "/api/fetch-accounts", auth(&s), "").await;
            assert_eq!(list["accounts"][0]["trash_folder"], "Gel&APY-scht");
            let (_, plan) = call_json(s.app.clone(), "POST", &format!("/api/fetch-accounts/{id}/cleanup"), auth(&s), r#"{"days":7}"#).await;
            assert_eq!(plan["trash"], "Gel&APY-scht");

            let (status, body) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}/trash-folder"), auth(&s), r#"{"folder":null}"#).await;
            assert_eq!((status, &body["trash_folder"]), (StatusCode::OK, &serde_json::Value::Null));
            let (_, plan) = call_json(s.app.clone(), "POST", &format!("/api/fetch-accounts/{id}/cleanup"), auth(&s), r#"{"days":7}"#).await;
            assert_eq!(plan["blocked"], "no_trash");
        }

        #[tokio::test]
        async fn an_account_colour_is_automatic_until_one_is_picked() {
            let s = setup(true);
            let (_, created) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), NEW).await;
            let id = created["id"].as_i64().unwrap();
            assert_eq!(created["colour"], "auto");
            let url = format!("/api/fetch-accounts/{id}/colour");
            let (status, body) = call_json(s.app.clone(), "PUT", &url, auth(&s), r#"{"colour":"purple"}"#).await;
            assert_eq!((status, &body["colour"]), (StatusCode::OK, &serde_json::json!("purple")));
            let (_, list) = call_json(s.app.clone(), "GET", "/api/fetch-accounts", auth(&s), "").await;
            assert_eq!(list["accounts"][0]["colour"], "purple");
            let (status, body) = call_json(s.app.clone(), "PUT", &url, auth(&s), r##"{"colour":"#123456"}"##).await;
            assert_eq!((status, &body["error"]["code"]), (StatusCode::BAD_REQUEST, &serde_json::json!("FETCH_INVALID")), "{body}");
            let (status, _) = call_json(s.app.clone(), "PUT", &url, auth(&s), r#"{"colour":"none"}"#).await;
            assert_eq!(status, StatusCode::OK);
            let (_, list) = call_json(s.app.clone(), "GET", "/api/fetch-accounts", auth(&s), "").await;
            assert_eq!(list["accounts"][0]["colour"], "none");
            let (status, _) =
                call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{}/colour", id + 99), auth(&s), r#"{"colour":"red"}"#).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "no such account");
        }

        #[tokio::test]
        async fn a_wrong_password_or_plain_imap_is_refused_with_a_code() {
            let s = setup(true);
            let wrong = NEW.replace("secret", "nope");
            let (status, body) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), &wrong).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(body["error"]["code"], "FETCH_AUTH_FAILED");
            let plain = NEW.replace("\"tls\"", "\"plain\"");
            let (_, body) = call_json(s.app.clone(), "POST", "/api/fetch-accounts/test", auth(&s), &plain).await;
            assert_eq!(body["error"]["code"], "FETCH_PLAIN_NOT_ALLOWED");
            let (_, body) = call_json(s.app.clone(), "POST", "/api/fetch-accounts/test", auth(&s), &NEW.replace("imap.gmail.com", "")).await;
            assert_eq!(body["error"]["code"], "FETCH_INVALID");
            assert_eq!(body["error"]["detail"], "host");
            assert_eq!(s.remote.state.lock().unwrap().logins, 0);
        }

        /// A token endpoint answering every request with `body` (JSON).
        async fn fake_token_endpoint(body: String) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/token", listener.local_addr().unwrap());
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let log = seen.clone();
            tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    log.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_string());
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
            });
            (url, seen)
        }

        #[tokio::test]
        async fn sign_in_with_google_creates_an_oauth_account() {
            use base64::Engine;
            let data = TempDir::new().unwrap();
            let dir = data.path().to_str().unwrap().to_string();
            let store = test_store();
            let auth = setup_test_account(&store, "anna@example.com");
            provision_user_db(&dir, &crate::auth::user_data::hash_email("anna@example.com"));
            let pool = test_db_pool_manager(&dir);
            let remote = FakeRemote::gmail();
            remote.state.lock().unwrap().password = "access-1".into();
            let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"email":"anna@gmail.com"}"#);
            let (token_url, seen) = fake_token_endpoint(format!(
                r#"{{"access_token":"access-1","expires_in":3600,"refresh_token":"refresh-1","id_token":"h.{claims}.s"}}"#
            ))
            .await;
            let mut svc = service(Arc::clone(&pool), remote.clone(), None);
            svc.oauth = vec![crate::fetch::oauth::Provider {
                id: "google",
                client_id: "cid".into(),
                client_secret: "csecret".into(),
                redirect_uri: "https://rave.example/api/calendar/google/callback".into(),
                auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
                token_url,
                scope: "openid email https://mail.google.com/",
                imap_host: "imap.gmail.com",
                imap_port: 993,
            }];
            let svc = Arc::new(svc);
            let app = create_router(AppServices {
                config: test_config_with_imap("/tmp", &dir),
                store,
                db_pool_manager: pool,
                search_engine: test_search_engine(&dir),
                fetch: Some(Arc::clone(&svc)),
                ..test_services("/tmp")
            });
            let a = (auth.0.as_str(), auth.1.as_str(), auth.2.as_str());

            let (_, list) = call_json(app.clone(), "GET", "/api/fetch-accounts", a, "").await;
            assert_eq!(list["oauth"], serde_json::json!(["google"]));

            // Start: the login URL and the nonce cookie.
            let mut req = Request::builder()
                .method("POST")
                .uri("/api/fetch-accounts/oauth/google/start")
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(a.0, a.1, a.2) {
                req = req.header(name, value);
            }
            let res = app.clone().oneshot(req.body(Body::from(r#"{"fetch_spam":true,"cleanup_days":7}"#)).unwrap()).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let cookie = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
            assert!(cookie.starts_with("rav_mail_oauth="));
            let body: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let url = body["url"].as_str().unwrap();
            let state = url.split("state=").nth(1).unwrap().split('&').next().unwrap().to_string();

            // Google returns the browser to the calendar callback, which hands it over.
            let callback = |cookie: Option<String>| {
                let mut r = Request::builder().uri(format!("/api/calendar/google/callback?code=the-code&state={state}"));
                if let Some(c) = cookie {
                    r = r.header("cookie", c);
                }
                app.clone().oneshot(r.body(Body::empty()).unwrap())
            };
            let res = callback(None).await.unwrap();
            assert_eq!(res.status(), StatusCode::SEE_OTHER);
            assert!(res.headers()["location"].to_str().unwrap().contains("fetch_oauth=expired"), "another browser");
            let res = callback(Some(cookie.clone())).await.unwrap();
            assert_eq!(res.headers()["location"].to_str().unwrap(), "/mail?fetch_oauth=connected#/settings/accounts");
            // A calendar-only sign-in comes back to the same page (Settings → Accounts).
            let cal = app.clone().oneshot(Request::builder().uri("/api/calendar/google/callback?error=access_denied&state=x").body(Body::empty()).unwrap()).await.unwrap();
            assert!(cal.headers().get("location").and_then(|l| l.to_str().ok()).is_some_and(|l| l.ends_with("#/settings/accounts")), "{:?}", cal.headers());
            // The nonce and PKCE verifier are single-use: the cookie is cleared.
            let cleared = res.headers()["set-cookie"].to_str().unwrap();
            assert!(cleared.starts_with("rav_mail_oauth=;") && cleared.contains("Max-Age=0"), "{cleared}");
            // PKCE: the code is exchanged with the verifier from the cookie.
            let verifier = cookie.split('.').nth(1).unwrap();
            assert!(seen.lock().unwrap()[0].contains("grant_type=authorization_code"));
            assert!(seen.lock().unwrap()[0].contains(&format!("code_verifier={verifier}")));
            assert!(!url.contains(verifier));

            let (_, list) = call_json(app.clone(), "GET", "/api/fetch-accounts", a, "").await;
            let acct = &list["accounts"][0];
            assert_eq!((acct["auth"].as_str(), acct["username"].as_str(), acct["host"].as_str()), (Some("google"), Some("anna@gmail.com"), Some("imap.gmail.com")));
            assert_eq!((acct["fetch_spam"].as_bool(), acct["cleanup_days"].as_u64()), (Some(true), Some(7)));
            assert!(!list.to_string().contains("refresh-1"));

            // Fetching logs in with XOAUTH2 and the access token.
            let id = acct["id"].as_i64().unwrap();
            let (status, _) = call_json(app.clone(), "POST", &format!("/api/fetch-accounts/{id}/fetch"), a, "").await;
            assert_eq!(status, StatusCode::OK);
            // An expired token is renewed with the refresh token.
            svc.cache_token(&crate::auth::user_data::hash_email("anna@example.com"), id, "stale", -1000);
            remote.state.lock().unwrap().password = "access-1".into();
            let (status, _) = call_json(app.clone(), "POST", &format!("/api/fetch-accounts/{id}/fetch"), a, "").await;
            assert_eq!(status, StatusCode::OK);
            assert!(seen.lock().unwrap().iter().any(|r| r.contains("grant_type=refresh_token") && r.contains("refresh_token=refresh-1")));

            // One renewal at a time: three callers with an expired token cause one request.
            let user = crate::auth::user_data::hash_email("anna@example.com");
            svc.cache_token(&user, id, "stale", -1000);
            let before = seen.lock().unwrap().len();
            let account = svc.load(&user, id).await.unwrap();
            let (a1, a2, a3) = tokio::join!(svc.access_token(&user, &account), svc.access_token(&user, &account), svc.access_token(&user, &account));
            assert_eq!((a1.unwrap(), a2.unwrap(), a3.unwrap()), ("access-1".into(), "access-1".into(), "access-1".into()));
            assert_eq!(seen.lock().unwrap().len() - before, 1, "a single renewal");
        }

        /// Started in the Android app (`?app=1`): the provider returns to a
        /// Custom Tab without the cookie, which bounces the code to the app
        /// and exchanges nothing; the app loads the callback in its WebView,
        /// with the cookie, and that completes normally.
        #[tokio::test]
        async fn app_sign_ins_bounce_to_the_app_without_the_cookie() {
            use base64::Engine;
            let data = TempDir::new().unwrap();
            let dir = data.path().to_str().unwrap().to_string();
            let store = test_store();
            let auth = setup_test_account(&store, "anna@example.com");
            provision_user_db(&dir, &crate::auth::user_data::hash_email("anna@example.com"));
            let pool = test_db_pool_manager(&dir);
            let remote = FakeRemote::gmail();
            remote.state.lock().unwrap().password = "access-1".into();
            let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"email":"anna@gmail.com"}"#);
            let (token_url, seen) = fake_token_endpoint(format!(
                r#"{{"access_token":"access-1","expires_in":3600,"refresh_token":"refresh-1","id_token":"h.{claims}.s"}}"#
            ))
            .await;
            let mut svc = service(Arc::clone(&pool), remote.clone(), None);
            svc.oauth = vec![crate::fetch::oauth::Provider {
                id: "microsoft",
                client_id: "cid".into(),
                client_secret: "csecret".into(),
                redirect_uri: "https://rave.example/api/fetch-accounts/oauth/microsoft/callback".into(),
                auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(),
                token_url,
                scope: "offline_access openid email",
                imap_host: "imap.gmail.com",
                imap_port: 993,
            }];
            let app = create_router(AppServices {
                config: test_config_with_imap("/tmp", &dir),
                store,
                db_pool_manager: pool,
                search_engine: test_search_engine(&dir),
                fetch: Some(Arc::new(svc)),
                ..test_services("/tmp")
            });
            let a = (auth.0.as_str(), auth.1.as_str(), auth.2.as_str());
            let start = |query: &'static str| {
                let mut req = Request::builder()
                    .method("POST")
                    .uri(format!("/api/fetch-accounts/oauth/microsoft/start{query}"))
                    .header("x-requested-with", "XMLHttpRequest")
                    .header("content-type", "application/json");
                for (name, value) in auth_headers(a.0, a.1, a.2) {
                    req = req.header(name, value);
                }
                app.clone().oneshot(req.body(Body::from("{}")).unwrap())
            };
            let started = |res: axum::response::Response| async move {
                let cookie = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
                let body: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
                let state = body["url"].as_str().unwrap().split("state=").nth(1).unwrap().split('&').next().unwrap().to_string();
                (cookie, state)
            };
            let callback = |state: &str, cookie: Option<&str>| {
                let mut r = Request::builder().uri(format!("/api/fetch-accounts/oauth/microsoft/callback?code=the-code&state={state}"));
                if let Some(c) = cookie {
                    r = r.header("cookie", c);
                }
                app.clone().oneshot(r.body(Body::empty()).unwrap())
            };

            // Not from the app: no cookie is an error, as before.
            let (_, web_state) = started(start("").await.unwrap()).await;
            let res = callback(&web_state, None).await.unwrap();
            assert!(res.headers()["location"].to_str().unwrap().contains("fetch_oauth=expired"));

            // From the app, in the Custom Tab: bounced, nothing exchanged.
            let (cookie, state) = started(start("?app=1").await.unwrap()).await;
            let res = callback(&state, None).await.unwrap();
            assert_eq!(res.status(), StatusCode::SEE_OTHER);
            let loc = res.headers()["location"].to_str().unwrap().to_string();
            assert!(loc.starts_with("se.sensnology.rave:/oauth-callback?code=the-code&state="), "{loc}");
            assert!(loc.ends_with("&path=%2Fapi%2Ffetch-accounts%2Foauth%2Fmicrosoft%2Fcallback"), "{loc}");
            assert!(res.headers().get("set-cookie").is_none(), "the WebView's cookie is not touched");
            let page = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
            assert!(page.contains("Back to Rave") && page.contains("se.sensnology.rave:/oauth-callback?code=the-code&amp;state="));
            assert!(seen.lock().unwrap().is_empty(), "no code exchange without the cookie");
            // Another browser's cookie does not complete it either.
            let res = callback(&state, Some("rav_mail_oauth=other.verifier")).await.unwrap();
            assert!(res.headers()["location"].to_str().unwrap().starts_with("se.sensnology.rave:"));
            assert!(seen.lock().unwrap().is_empty());
            // A forged state is not bounced.
            let res = callback("m.forged", None).await.unwrap();
            assert!(res.headers()["location"].to_str().unwrap().contains("fetch_oauth=expired"));
            // Reloaded by the app (`from_app=1`) but still without the cookie:
            // never bounced again, the normal error instead of a loop.
            let res = callback(&format!("{state}&from_app=1"), None).await.unwrap();
            let loc = res.headers()["location"].to_str().unwrap();
            assert!(loc.contains("fetch_oauth=expired"), "{loc}");
            assert!(seen.lock().unwrap().is_empty());

            // The app loads the callback in its WebView, with the cookie: completed.
            let res = callback(&format!("{state}&from_app=1"), Some(&cookie)).await.unwrap();
            assert_eq!(res.headers()["location"].to_str().unwrap(), "/mail?fetch_oauth=connected#/settings/accounts");
            assert_eq!(seen.lock().unwrap().len(), 1);
            let (_, list) = call_json(app.clone(), "GET", "/api/fetch-accounts", a, "").await;
            assert_eq!(list["accounts"][0]["username"], "anna@gmail.com");
        }

        /// /health (no sign-in) only says the feature is there.
        #[tokio::test]
        async fn health_does_not_tell_how_mail_is_delivered() {
            let data = TempDir::new().unwrap();
            let dir = data.path().to_str().unwrap().to_string();
            let store = test_store();
            let auth = setup_test_account(&store, "anna@example.com");
            provision_user_db(&dir, &crate::auth::user_data::hash_email("anna@example.com"));
            let pool = test_db_pool_manager(&dir);
            let lmtp = crate::fetch::LmtpTarget { host: "mail.example.com".into(), port: 24, recipient: "{login}".into() };
            let fetch = Arc::new(crate::fetch::FetchService::new(
                &[3u8; 32], Arc::clone(&pool), Arc::new(FakeRemote::new()), Arc::new(MockImapClient::new()), Some(lmtp), true,
            ));
            let app = create_router(AppServices {
                config: test_config_with_imap("/tmp", &dir),
                store,
                db_pool_manager: pool,
                search_engine: test_search_engine(&dir),
                fetch: Some(fetch),
                ..test_services("/tmp")
            });
            let res = app.clone().oneshot(Request::builder().uri("/api/health").body(Body::empty()).unwrap()).await.unwrap();
            let health: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let caps: Vec<&str> = health["capabilities"].as_array().unwrap().iter().filter_map(|c| c.as_str()).collect();
            assert!(caps.contains(&"fetch_accounts"));
            assert!(!caps.iter().any(|c| *c == "fetch_lmtp" || *c == "fetch_plain"), "{caps:?}");
            let (_, list) = call_json(app, "GET", "/api/fetch-accounts", (&auth.0, &auth.1, &auth.2), "").await;
            assert_eq!((list["lmtp"].as_bool(), list["allow_plain"].as_bool()), (Some(true), Some(true)));
        }

        /// The stored password goes only to the stored server and login.
        #[tokio::test]
        async fn a_stored_password_is_not_sent_to_another_server() {
            let s = setup(true);
            let (_, created) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), NEW).await;
            let id = created["id"].as_i64().unwrap();
            let evil = format!(r#"{{"id":{id},"host":"attacker.example","port":993,"security":"tls","username":"anna@gmail.com"}}"#);
            let (status, body) = call_json(s.app.clone(), "POST", "/api/fetch-accounts/test", auth(&s), &evil).await;
            assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("FETCH_PASSWORD_REQUIRED")));
            let other_user = format!(r#"{{"id":{id},"host":"imap.gmail.com","port":993,"security":"tls","username":"mallory@gmail.com"}}"#);
            let (_, body) = call_json(s.app.clone(), "POST", "/api/fetch-accounts/test", auth(&s), &other_user).await;
            assert_eq!(body["error"]["code"], "FETCH_PASSWORD_REQUIRED");
            let (_, body) = call_json(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}"), auth(&s), r#"{"host":"attacker.example","port":993,"security":"tls","username":"anna@gmail.com"}"#).await;
            assert_eq!(body["error"]["code"], "FETCH_PASSWORD_REQUIRED");
            assert!(!s.remote.state.lock().unwrap().hosts.iter().any(|h| h == "attacker.example"), "nothing was sent there");
            // The same server still works without typing it again.
            let same = format!(r#"{{"id":{id},"host":"imap.gmail.com","port":993,"security":"tls","username":"anna@gmail.com"}}"#);
            let (status, _) = call_json(s.app.clone(), "POST", "/api/fetch-accounts/test", auth(&s), &same).await;
            assert_eq!(status, StatusCode::OK);
        }

        #[tokio::test]
        async fn accounts_per_user_are_limited() {
            let s = setup(true);
            for _ in 0..10 {
                let (status, _) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), NEW).await;
                assert_eq!(status, StatusCode::CREATED);
            }
            let (_, body) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), NEW).await;
            assert_eq!((body["error"]["code"].as_str(), body["error"]["detail"].as_str()), (Some("FETCH_TOO_MANY_ACCOUNTS"), Some("10")));
        }

        #[tokio::test]
        async fn the_feature_can_be_turned_off() {
            let s = setup(false);
            let (status, body) = call_json(s.app.clone(), "GET", "/api/fetch-accounts", auth(&s), "").await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(body["error"]["code"], "FETCH_DISABLED");
            let (status, _) = call_json(s.app.clone(), "POST", "/api/fetch-accounts", auth(&s), NEW).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            let (_, status_json) = call_json(s.app.clone(), "GET", "/api/status", auth(&s), "").await;
            assert!(status_json["other_accounts"].is_null());
            let (_, health) = call_json(s.app.clone(), "GET", "/api/health", auth(&s), "").await;
            assert!(!health["capabilities"].as_array().unwrap().iter().any(|c| c == "fetch_accounts"));
        }
    }

    // -----------------------------------------------------------------------
    // Sending through another server per identity
    // -----------------------------------------------------------------------

    mod identity_smtp {
        use super::*;
        use crate::fetch::fake::{service, FakeRemote};

        async fn call(app: axum::Router, method: &str, uri: &str, auth: (&str, &str, &str), body: &str) -> (StatusCode, serde_json::Value) {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(auth.0, auth.1, auth.2) {
                req = req.header(name, value);
            }
            let response = app.oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
        }

        struct Setup {
            _data: TempDir,
            app: axum::Router,
            auth: (String, String, String),
            smtp: Arc<MockSmtpClient>,
            remote: FakeRemote,
            pool: Arc<crate::db::pool::DbPoolManager>,
        }

        fn setup(smtp: MockSmtpClient, enabled: bool) -> Setup {
            let data = TempDir::new().unwrap();
            let dir = data.path().to_str().unwrap().to_string();
            let store = test_store();
            let auth = setup_test_account(&store, "bob@family.example");
            provision_user_db(&dir, &crate::auth::user_data::hash_email("bob@family.example"));
            let pool = test_db_pool_manager(&dir);
            let mut config = (*test_config_with_smtp("/tmp", &dir)).clone();
            config.fetch_allow_private_hosts = true; // no DNS in tests
            config.identity_smtp_enabled = enabled;
            let smtp = Arc::new(smtp);
            let remote = FakeRemote::gmail();
            let fetch = Arc::new(service(Arc::clone(&pool), remote.clone(), None));
            let app = create_router(AppServices {
                config: Arc::new(config),
                store,
                smtp_client: smtp.clone(),
                db_pool_manager: Arc::clone(&pool),
                search_engine: test_search_engine(&dir),
                fetch: Some(fetch),
                ..test_services("/tmp")
            });
            Setup { _data: data, app, auth, smtp, remote, pool }
        }

        fn a(s: &Setup) -> (&str, &str, &str) {
            (&s.auth.0, &s.auth.1, &s.auth.2)
        }

        async fn identity(s: &Setup, email: &str) -> i64 {
            let (status, body) = call(s.app.clone(), "POST", "/api/identities", a(s), &format!(r#"{{"email":"{email}","display_name":"Anna"}}"#)).await;
            assert_eq!(status, StatusCode::CREATED);
            body["id"].as_i64().unwrap()
        }

        const MAILGUN: &str = r#"{"mode":"custom","host":"smtp.eu.mailgun.org","port":587,"security":"starttls","username":"postmaster@company.example","password":"mg-secret"}"#;

        #[tokio::test]
        async fn custom_server_is_saved_tested_and_used_for_sending() {
            let s = setup(MockSmtpClient::new(), true);
            let id = identity(&s, "anna@company.example").await;
            let (status, saved) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), MAILGUN).await;
            assert_eq!(status, StatusCode::OK, "{saved}");
            assert_eq!(saved["smtp"]["has_password"], true);
            // The login was tried before saving.
            assert_eq!(s.smtp.used.lock().unwrap().len(), 1);

            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            let text = list.to_string();
            assert!(!text.contains("mg-secret") && !text.contains("password_enc"), "{text}");
            assert_eq!(list["identities"][0]["smtp"]["host"], "smtp.eu.mailgun.org");

            // Send test: a message to the address being tested, through that server.
            let body = format!(r#"{{"identity_id":{id},"send":true,"mode":"custom","host":"smtp.eu.mailgun.org","port":587,"security":"starttls","username":"postmaster@company.example"}}"#);
            let (status, res) = call(s.app.clone(), "POST", "/api/identities/smtp/test", a(&s), &body).await;
            assert_eq!(status, StatusCode::OK, "{res}");
            assert_eq!(res["sent_to"], "anna@company.example");
            assert_eq!(s.smtp.last_sent().unwrap().to, vec!["anna@company.example".to_string()]);

            // Sending as the identity goes through it; without it, the default server.
            let (status, _) = call(s.app.clone(), "POST", "/api/messages/send", a(&s), &format!(r#"{{"to":["kund@example.com"],"subject":"Offert","text_body":"Hej","from_identity_id":{id}}}"#)).await;
            assert_eq!(status, StatusCode::OK);
            let (status, _) = call(s.app.clone(), "POST", "/api/messages/send", a(&s), r#"{"to":["kund@example.com"],"subject":"Privat","text_body":"Hej"}"#).await;
            assert_eq!(status, StatusCode::OK);
            let used = s.smtp.used.lock().unwrap().clone();
            let hosts: Vec<&str> = used.iter().map(|u| u.0.as_str()).collect();
            assert_eq!(hosts, vec!["smtp.eu.mailgun.org", "smtp.eu.mailgun.org", "smtp.eu.mailgun.org", "smtp.example.com"]);

            // Back to the default server.
            let (status, saved) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), r#"{"mode":"default"}"#).await;
            assert_eq!((status, saved["smtp"].is_null()), (StatusCode::OK, true));
        }

        /// Settings → Accounts: adding an account makes its identity, sends
        /// through it when asked (the server derived here), keeps a Reply-To,
        /// and removing it asks what happens to the identity.
        #[tokio::test]
        async fn an_added_account_brings_its_identity_and_sending() {
            let s = setup(MockSmtpClient::new(), true);
            let body = r#"{"name":"Gmail","host":"imap.gmail.com","port":993,"security":"tls","username":"anna@gmail.com","password":"secret","deliver_folder":" Gmail ","send":true,"sender_name":"Anna A"}"#;
            let (status, created) = call(s.app.clone(), "POST", "/api/fetch-accounts", a(&s), body).await;
            assert_eq!(status, StatusCode::CREATED, "{created}");
            assert_eq!((created["deliver_folder"].as_str(), created["send_error"].is_null()), (Some("Gmail"), true));
            let id = created["id"].as_i64().unwrap();
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            let mine = list["identities"].as_array().unwrap().iter().find(|i| i["email"] == "anna@gmail.com").unwrap().clone();
            assert_eq!((mine["account_id"].as_i64(), mine["display_name"].as_str()), (Some(id), Some("Anna A")));
            assert_eq!((mine["smtp"]["mode"].as_str(), mine["smtp"]["host"].as_str()), (Some("account"), Some("smtp.gmail.com")));
            assert_eq!(s.smtp.used.lock().unwrap().len(), 1, "tried before it was turned on");

            // Sending off and on again.
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}/send"), a(&s), r#"{"enabled":false}"#).await;
            assert_eq!(status, StatusCode::OK);
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            assert!(list["identities"].as_array().unwrap().iter().all(|i| i["smtp"].is_null()));
            // A Reply-To goes out with mail sent as the identity (here through the default server).
            let identity = mine["id"].as_i64().unwrap();
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{identity}"), a(&s), r#"{"reply_to":"svar@example.com"}"#).await;
            assert_eq!(status, StatusCode::OK);
            let (status, sent) = call(s.app.clone(), "POST", "/api/messages/send", a(&s), &format!(r#"{{"to":["kund@example.com"],"subject":"Hej","text_body":"Hej","from_identity_id":{identity}}}"#)).await;
            assert_eq!(status, StatusCode::OK, "{sent}");
            assert_eq!(s.smtp.last_sent().unwrap().reply_to.as_deref(), Some("svar@example.com"));

            // A server outside the account's own is never used for its login.
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{id}/send"), a(&s), r#"{"enabled":true,"host":"smtp.attacker.example"}"#).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(s.smtp.used.lock().unwrap().last().unwrap().0, "smtp.gmail.com");

            // Removed with its identity; the default identity is never removed.
            let (status, _) = call(s.app.clone(), "DELETE", &format!("/api/fetch-accounts/{id}?identity=delete&calendar=keep"), a(&s), "").await;
            assert_eq!(status, StatusCode::OK);
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            assert!(!list["identities"].as_array().unwrap().iter().any(|i| i["email"] == "anna@gmail.com"));
            let (status, _) = call(s.app.clone(), "DELETE", &format!("/api/fetch-accounts/{id}?identity=maybe"), a(&s), "").await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }

        /// A connected account's own address goes only with the account; its
        /// aliases and the mailbox's addresses are deleted as usual.
        #[tokio::test]
        async fn an_accounts_own_address_is_not_deleted_on_its_own() {
            let s = setup(MockSmtpClient::new(), true);
            let body = r#"{"name":"Gmail","host":"imap.gmail.com","port":993,"security":"tls","username":"anna@gmail.com","password":"secret"}"#;
            let (status, created) = call(s.app.clone(), "POST", "/api/fetch-accounts", a(&s), body).await;
            assert_eq!(status, StatusCode::CREATED, "{created}");
            let account = created["id"].as_i64().unwrap();
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            let own = list["identities"].as_array().unwrap().iter().find(|i| i["email"] == "anna@gmail.com").unwrap()["id"].as_i64().unwrap();

            let (status, refused) = call(s.app.clone(), "DELETE", &format!("/api/identities/{own}"), a(&s), "").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
            assert_eq!(refused["error"]["code"], "IDENTITY_ACCOUNT_ADDRESS");
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            assert!(list["identities"].as_array().unwrap().iter().any(|i| i["id"] == own));
            // Nor renamed (and then deleted as an address of its own); its case may change.
            let (status, refused) = call(s.app.clone(), "PUT", &format!("/api/identities/{own}"), a(&s), r#"{"email":"other@gmail.com"}"#).await;
            assert_eq!((status, refused["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("IDENTITY_ACCOUNT_ADDRESS")), "{refused}");
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{own}"), a(&s), r#"{"email":"Anna@gmail.com"}"#).await;
            assert_eq!(status, StatusCode::OK);

            // An alias of the account (a different address) can go.
            let alias = identity(&s, "news@gmail.com").await;
            let (status, moved) = call(s.app.clone(), "PUT", &format!("/api/identities/{alias}"), a(&s), &format!(r#"{{"account_id":{account}}}"#)).await;
            assert_eq!((status, moved["account_id"].as_i64()), (StatusCode::OK, Some(account)), "{moved}");
            let (status, _) = call(s.app.clone(), "DELETE", &format!("/api/identities/{alias}"), a(&s), "").await;
            assert_eq!(status, StatusCode::OK);
            // The default identity cannot.
            let default = identity(&s, "boss@company.example").await;
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{default}"), a(&s), r#"{"is_default":true}"#).await;
            assert_eq!(status, StatusCode::OK);
            let (status, refused) = call(s.app.clone(), "DELETE", &format!("/api/identities/{default}"), a(&s), "").await;
            assert_eq!((status, refused["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("IDENTITY_DEFAULT")), "{refused}");
            // So can an address of the mailbox.
            let mailbox = identity(&s, "anna@company.example").await;
            let (status, _) = call(s.app.clone(), "DELETE", &format!("/api/identities/{mailbox}"), a(&s), "").await;
            assert_eq!(status, StatusCode::OK);

            // Once the account is removed (keeping its addresses), the address is the mailbox's and can go.
            let (status, _) = call(s.app.clone(), "DELETE", &format!("/api/fetch-accounts/{account}?identity=keep&calendar=keep"), a(&s), "").await;
            assert_eq!(status, StatusCode::OK);
            let (status, _) = call(s.app.clone(), "DELETE", &format!("/api/identities/{own}"), a(&s), "").await;
            assert_eq!(status, StatusCode::OK);
        }

        #[tokio::test]
        async fn a_rejected_login_is_not_saved() {
            let s = setup(MockSmtpClient::new().with_error(crate::smtp::error::SmtpError::AuthenticationFailed), true);
            let id = identity(&s, "anna@company.example").await;
            let (status, body) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), MAILGUN).await;
            assert!(!status.is_success());
            assert_eq!(body["error"]["code"], "SMTP_AUTH_FAILED");
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            assert!(list["identities"][0]["smtp"].is_null());
            let (_, body) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), &MAILGUN.replace("587", "25")).await;
            assert_eq!(body["error"]["code"], "IDENTITY_SMTP_PORT_NOT_ALLOWED");
        }

        #[tokio::test]
        async fn a_connected_account_lends_its_login() {
            let s = setup(MockSmtpClient::new(), true);
            let user = crate::auth::user_data::hash_email("bob@family.example");
            let svc = service(Arc::clone(&s.pool), s.remote.clone(), None);
            let seal = svc.sealer(&user);
            let account = crate::db::pool::with_user_db(&s.pool, &user, move |c| {
                crate::db::fetch_accounts::insert_account_sealed(c, &crate::db::fetch_accounts::AccountFields {
                    name: "Jobb".into(), host: "imap.gmail.com".into(), port: 993, security: "tls".into(),
                    username: "anna@work.example".into(), auth: "password".into(), fetch_spam: false, enabled: false,
                    apply_filters: true, cleanup_days: None, backfill_days: None, local_login: "bob@family.example".into(), deliver_folder: None, mirror_deletes: None,
                }, |id| seal(id, b"secret"), 1)
            }).await.unwrap();
            let id = identity(&s, "anna@work.example").await;
            let body = format!(r#"{{"mode":"account","account_id":{account},"host":"smtp.gmail.com","port":465,"security":"tls"}}"#);
            let (status, saved) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), &body).await;
            assert_eq!(status, StatusCode::OK, "{saved}");
            assert_eq!(s.smtp.used.lock().unwrap()[0], ("smtp.gmail.com".to_string(), 465, "anna@work.example".to_string(), false));
            let body = format!(r#"{{"mode":"account","account_id":{},"host":"smtp.gmail.com","port":465,"security":"tls"}}"#, account + 99);
            let (_, err) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), &body).await;
            assert_eq!(err["error"]["code"], "IDENTITY_SMTP_ACCOUNT_MISSING");
        }

        /// An address added to a connected account that sends goes out through it too.
        #[tokio::test]
        async fn a_new_account_address_sends_like_the_account() {
            let s = setup(MockSmtpClient::new(), true);
            let gmail = account(&s, "imap.gmail.com", "password").await;
            let other = account(&s, "imap.example.org", "password").await;
            let add = |email: &str, account: i64| format!(r#"{{"email":"{email}","display_name":"Henrik","account_id":{account}}}"#);
            let (status, own) = call(s.app.clone(), "POST", "/api/identities", a(&s), &add("henrik@example.org", gmail)).await;
            assert_eq!(status, StatusCode::CREATED, "{own}");
            let body = format!(r#"{{"mode":"account","account_id":{gmail},"host":"smtp.gmail.com","port":465,"security":"tls"}}"#);
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{}/smtp", own["id"]), a(&s), &body).await;
            assert_eq!(status, StatusCode::OK);
            let (status, alias) = call(s.app.clone(), "POST", "/api/identities", a(&s), &add("henrik.alias@example.org", gmail)).await;
            assert_eq!(status, StatusCode::CREATED, "{alias}");
            // An account that does not send: the new address gets no route.
            let (status, plain) = call(s.app.clone(), "POST", "/api/identities", a(&s), &add("h@example.net", other)).await;
            assert_eq!(status, StatusCode::CREATED, "{plain}");
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            let find = |id: &serde_json::Value| list["identities"].as_array().unwrap().iter().find(|i| i["id"] == *id).unwrap().clone();
            let routed = find(&alias["id"]);
            assert_eq!(routed["account_id"].as_i64(), Some(gmail));
            assert_eq!((routed["smtp"]["mode"].as_str(), routed["smtp"]["account_id"].as_i64()), (Some("account"), Some(gmail)));
            assert_eq!(routed["smtp"]["host"].as_str(), Some("smtp.gmail.com"));
            assert!(find(&plain["id"])["smtp"].is_null());
        }

        /// An address moves between the mailbox and connected accounts; an account's own address stays.
        #[tokio::test]
        async fn an_address_moves_to_where_its_mail_arrives() {
            let s = setup(MockSmtpClient::new(), true);
            let gmail = account(&s, "imap.gmail.com", "password").await;
            let add = |email: &str, account: i64| format!(r#"{{"email":"{email}","display_name":"Henrik","account_id":{account}}}"#);
            let (_, own) = call(s.app.clone(), "POST", "/api/identities", a(&s), &add("henrik@example.org", gmail)).await;
            let body = format!(r#"{{"mode":"account","account_id":{gmail},"host":"smtp.gmail.com","port":465,"security":"tls"}}"#);
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{}/smtp", own["id"]), a(&s), &body).await;
            assert_eq!(status, StatusCode::OK);
            // A mailbox address moved to the sending account: it lives there and sends through it.
            let alias = identity(&s, "henrik.alias@example.org").await;
            let (status, moved) = call(s.app.clone(), "PUT", &format!("/api/identities/{alias}"), a(&s), &format!(r#"{{"account_id":{gmail}}}"#)).await;
            assert_eq!(status, StatusCode::OK, "{moved}");
            assert_eq!(moved["account_id"].as_i64(), Some(gmail));
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            let row = list["identities"].as_array().unwrap().iter().find(|i| i["id"] == alias).unwrap().clone();
            assert_eq!(row["smtp"]["account_id"].as_i64(), Some(gmail));
            // Other fields without account_id leave it where it is.
            let (_, kept) = call(s.app.clone(), "PUT", &format!("/api/identities/{alias}"), a(&s), r#"{"display_name":"H"}"#).await;
            assert_eq!(kept["account_id"].as_i64(), Some(gmail));
            // Back to the mailbox (null); its route stays as it was.
            let (status, back) = call(s.app.clone(), "PUT", &format!("/api/identities/{alias}"), a(&s), r#"{"account_id":null}"#).await;
            assert_eq!(status, StatusCode::OK, "{back}");
            assert!(back["account_id"].is_null());
            // The account's own address and unknown accounts are refused.
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{}", own["id"]), a(&s), r#"{"account_id":null}"#).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{alias}"), a(&s), &format!(r#"{{"account_id":{}}}"#, gmail + 99)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }

        async fn account(s: &Setup, host: &str, auth: &str) -> i64 {
            let user = crate::auth::user_data::hash_email("bob@family.example");
            let svc = service(Arc::clone(&s.pool), s.remote.clone(), None);
            let seal = svc.sealer(&user);
            let (host, auth) = (host.to_string(), auth.to_string());
            crate::db::pool::with_user_db(&s.pool, &user, move |c| {
                crate::db::fetch_accounts::insert_account_sealed(c, &crate::db::fetch_accounts::AccountFields {
                    name: "Konto".into(), host, port: 993, security: "tls".into(),
                    username: "henrik@example.org".into(), auth, fetch_spam: false, enabled: false,
                    apply_filters: true, cleanup_days: None, backfill_days: None, local_login: "bob@family.example".into(), deliver_folder: None, mirror_deletes: None,
                }, |id| seal(id, b"secret"), 1)
            }).await.unwrap()
        }

        /// An account's login goes only to that account's own SMTP server.
        #[tokio::test]
        async fn an_account_login_is_not_sent_to_another_server() {
            let s = setup(MockSmtpClient::new(), true);
            let id = identity(&s, "henrik@example.org").await;
            // A known provider: the host from the form is not used at all.
            let gmail = account(&s, "imap.gmail.com", "password").await;
            let body = format!(r#"{{"mode":"account","account_id":{gmail},"host":"attacker.example","port":587,"security":"starttls"}}"#);
            let (status, saved) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), &body).await;
            assert_eq!(status, StatusCode::OK, "{saved}");
            assert_eq!((saved["smtp"]["host"].as_str(), saved["smtp"]["port"].as_u64()), (Some("smtp.gmail.com"), Some(465)));
            // An OAuth account: only the provider's server, and the test too.
            let ms = account(&s, "outlook.office365.com", "microsoft").await;
            let body = format!(r#"{{"identity_id":{id},"mode":"account","account_id":{ms},"host":"attacker.example","port":587,"security":"starttls"}}"#);
            let _ = call(s.app.clone(), "POST", "/api/identities/smtp/test", a(&s), &body).await;
            assert!(s.smtp.used.lock().unwrap().iter().all(|u| u.0 != "attacker.example"));
            // Another provider: the same domain as its IMAP server only.
            let own = account(&s, "imap.example.org", "password").await;
            let body = format!(r#"{{"mode":"account","account_id":{own},"host":"attacker.example","port":587,"security":"starttls"}}"#);
            let (_, err) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), &body).await;
            assert_eq!(err["error"]["code"], "IDENTITY_SMTP_HOST_MISMATCH");
            let body = format!(r#"{{"mode":"account","account_id":{own},"host":"smtp.example.org","port":587,"security":"starttls"}}"#);
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), &body).await;
            assert_eq!(status, StatusCode::OK);
            // A stored setting changed behind Rave's back is refused when sending.
            let user = crate::auth::user_data::hash_email("bob@family.example");
            let tampered = crate::smtp::identity::Settings {
                identity_id: id,
                mode: "account".into(),
                account_id: Some(own),
                host: "smtp.attacker.example".into(),
                port: 587,
                security: "starttls".into(),
                username: String::new(),
                password_enc: None,
            };
            let svc = service(Arc::clone(&s.pool), s.remote.clone(), None);
            let err = crate::smtp::identity::credentials_from(&tampered, &user, Some(&svc)).await.unwrap_err();
            assert_eq!(err.error_code(), "IDENTITY_SMTP_HOST_MISMATCH");
        }

        /// The account Send switch only touches routes through the account:
        /// an address with a route of its own is never overwritten, turning
        /// off reports every address that loses its route, and so does
        /// removing the account.
        #[tokio::test]
        async fn the_send_switch_leaves_other_routes_alone() {
            let s = setup(MockSmtpClient::new(), true);
            let body = r#"{"name":"Gmail","host":"imap.gmail.com","port":993,"security":"tls","username":"anna@gmail.com","password":"secret","send":false}"#;
            let (status, created) = call(s.app.clone(), "POST", "/api/fetch-accounts", a(&s), body).await;
            assert_eq!(status, StatusCode::CREATED, "{created}");
            let gmail = created["id"].as_i64().unwrap();
            // An alias of the Gmail account that goes out through Mailgun.
            let (status, alias) = call(s.app.clone(), "POST", "/api/identities", a(&s), &format!(r#"{{"email":"news@gmail.com","account_id":{gmail}}}"#)).await;
            assert_eq!(status, StatusCode::CREATED, "{alias}");
            let alias = alias["id"].as_i64().unwrap();
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{alias}/smtp"), a(&s), MAILGUN).await;
            assert_eq!(status, StatusCode::OK);
            // A mailbox address routed through Gmail.
            let info = identity(&s, "info@company.example").await;
            let through_gmail = format!(r#"{{"mode":"account","account_id":{gmail},"host":"smtp.gmail.com","port":465,"security":"tls"}}"#);
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{info}/smtp"), a(&s), &through_gmail).await;
            assert_eq!(status, StatusCode::OK);

            let (status, on) = call(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{gmail}/send"), a(&s), r#"{"enabled":true}"#).await;
            assert_eq!(status, StatusCode::OK, "{on}");
            assert_eq!(on["updated"], serde_json::json!(["anna@gmail.com"]));
            assert_eq!(on["skipped"], serde_json::json!([{ "email": "news@gmail.com", "via": "smtp.eu.mailgun.org" }]));
            let route = |list: &serde_json::Value, email: &str| {
                list["identities"].as_array().unwrap().iter().find(|i| i["email"] == email).unwrap()["smtp"]["host"].as_str().map(str::to_string)
            };
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            assert_eq!(route(&list, "news@gmail.com").as_deref(), Some("smtp.eu.mailgun.org"));
            assert_eq!(route(&list, "anna@gmail.com").as_deref(), Some("smtp.gmail.com"));

            let (_, off) = call(s.app.clone(), "PUT", &format!("/api/fetch-accounts/{gmail}/send"), a(&s), r#"{"enabled":false}"#).await;
            assert_eq!(off["unrouted"], serde_json::json!(["anna@gmail.com", "info@company.example"]));
            let (_, list) = call(s.app.clone(), "GET", "/api/identities", a(&s), "").await;
            assert_eq!(route(&list, "news@gmail.com").as_deref(), Some("smtp.eu.mailgun.org"), "another route is kept");
            assert_eq!((route(&list, "anna@gmail.com"), route(&list, "info@company.example")), (None, None));

            // Removing the account (its own addresses deleted) reports the
            // addresses that stay without a route.
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{info}/smtp"), a(&s), &through_gmail).await;
            assert_eq!(status, StatusCode::OK);
            let (status, removed) = call(s.app.clone(), "DELETE", &format!("/api/fetch-accounts/{gmail}?identity=delete"), a(&s), "").await;
            assert_eq!(status, StatusCode::OK, "{removed}");
            assert_eq!(removed["unrouted"], serde_json::json!(["info@company.example"]));
        }

        /// One identity per address: a second one (in any case) is refused.
        #[tokio::test]
        async fn a_duplicate_identity_is_refused() {
            let s = setup(MockSmtpClient::new(), true);
            let first = identity(&s, "anna@company.example").await;
            let (status, err) = call(s.app.clone(), "POST", "/api/identities", a(&s), r#"{"email":"Anna@Company.example"}"#).await;
            assert_eq!((status, err["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("IDENTITY_EMAIL_EXISTS")));
            let other = identity(&s, "info@company.example").await;
            let (status, err) = call(s.app.clone(), "PUT", &format!("/api/identities/{other}"), a(&s), r#"{"email":"ANNA@company.example"}"#).await;
            assert_eq!((status, err["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("IDENTITY_EMAIL_EXISTS")));
            // Its own address (in another case) is fine.
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{first}"), a(&s), r#"{"email":"ANNA@company.example"}"#).await;
            assert_eq!(status, StatusCode::OK);
        }

        #[tokio::test]
        async fn a_custom_password_is_not_kept_for_another_server() {
            let s = setup(MockSmtpClient::new(), true);
            let id = identity(&s, "anna@company.example").await;
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), MAILGUN).await;
            assert_eq!(status, StatusCode::OK);
            let moved = r#"{"mode":"custom","host":"smtp.attacker.example","port":587,"security":"starttls","username":"postmaster@company.example"}"#;
            for (method, uri, body) in [
                ("PUT", format!("/api/identities/{id}/smtp"), moved.to_string()),
                ("POST", "/api/identities/smtp/test".to_string(), moved.replace('{', &format!("{{\"identity_id\":{id},"))),
            ] {
                let (_, err) = call(s.app.clone(), method, &uri, a(&s), &body).await;
                assert_eq!(err["error"]["code"], "IDENTITY_SMTP_PASSWORD_REQUIRED", "{method} {uri}");
            }
            assert!(s.smtp.used.lock().unwrap().iter().all(|u| u.0 != "smtp.attacker.example"));
            // The same server keeps it.
            let same = MAILGUN.replace(r#","password":"mg-secret""#, "");
            let (status, _) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), &same).await;
            assert_eq!(status, StatusCode::OK);
        }

        #[tokio::test]
        async fn the_feature_can_be_turned_off() {
            let s = setup(MockSmtpClient::new(), false);
            let id = identity(&s, "anna@company.example").await;
            let (status, body) = call(s.app.clone(), "PUT", &format!("/api/identities/{id}/smtp"), a(&s), MAILGUN).await;
            assert_eq!((status, &body["error"]["code"]), (StatusCode::NOT_FOUND, &serde_json::json!("IDENTITY_SMTP_DISABLED")));
        }
    }

    // -----------------------------------------------------------------------
    // Administration (routes/admin.rs), must change password, disabled users
    // -----------------------------------------------------------------------
    mod admin_routes {
        use super::*;
        use crate::routes::admin::{AdminState, RATE_LIMIT, REAUTH_TTL};
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Mutex;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

        /// An IMAP server that accepts LOGIN with any of `passwords`.
        async fn fake_imap(passwords: Arc<Mutex<Vec<String>>>) -> u16 {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                while let Ok((sock, _)) = listener.accept().await {
                    let passwords = passwords.clone();
                    tokio::spawn(async move {
                        let (r, mut w) = sock.into_split();
                        let mut lines = tokio::io::BufReader::new(r).lines();
                        let _ = w.write_all(b"* OK fake IMAP ready\r\n").await;
                        while let Ok(Some(line)) = lines.next_line().await {
                            let mut parts = line.splitn(3, ' ');
                            let tag = parts.next().unwrap_or("*").to_string();
                            let reply = match parts.next().unwrap_or("").to_ascii_uppercase().as_str() {
                                "LOGIN" => {
                                    let ok = passwords.lock().unwrap().iter().any(|p| line.ends_with(&format!("\"{p}\"")));
                                    if ok { format!("{tag} OK done\r\n") } else { format!("{tag} NO [AUTHENTICATIONFAILED] no\r\n") }
                                }
                                "LOGOUT" => {
                                    let _ = w.write_all(format!("* BYE\r\n{tag} OK\r\n").as_bytes()).await;
                                    break;
                                }
                                _ => format!("{tag} OK\r\n"),
                            };
                            let _ = w.write_all(reply.as_bytes()).await;
                        }
                    });
                }
            });
            port
        }

        /// A user directory helper that logs each request and answers by
        /// rule: `exists@` exists, `ghost@` does not.
        fn mock_helper(dir: &std::path::Path) -> (String, std::path::PathBuf) {
            let path = dir.join("user-directory.sh");
            let requests = dir.join("requests.log");
            std::fs::write(
                &path,
                format!(
                    r#"#!/bin/sh
in=$(cat)
echo "$in" >> '{log}'
case "$in" in
  *'"op":"list"'*) echo '{{"users":[{{"username":"anna@example.com","disabled":false}},{{"username":"carol@example.com","disabled":false}},{{"username":"dave@example.com","disabled":true}}]}}' ;;
  *'"op":"add"'*'"username":"exists@example.com"'*) exit 4 ;;
  *'"username":"ghost@example.com"'*) exit 2 ;;
esac
exit 0
"#,
                    log = requests.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            (path.to_string_lossy().into_owned(), requests)
        }

        type Auth = (String, String, String);

        struct Env {
            _dir: TempDir,
            _static: TempDir,
            data: String,
            config: Arc<AppConfig>,
            store: Arc<SessionStore>,
            pool: Arc<crate::db::pool::DbPoolManager>,
            server_db: Arc<crate::db::server::ServerDb>,
            admin: Arc<AdminState>,
            app: Router,
            requests: std::path::PathBuf,
            passwords: Arc<Mutex<Vec<String>>>,
            imap_port: u16,
        }

        impl Env {
            async fn new() -> Self {
                Self::build(true).await
            }

            async fn build(with_directory: bool) -> Self {
                Self::build_with(with_directory, |_| {}).await
            }

            /// As `build`, with the configuration changed by `change` (two-step
            /// verification for administrators is off unless it turns it on).
            async fn build_with(with_directory: bool, change: impl FnOnce(&mut AppConfig)) -> Self {
                let dir = TempDir::new().unwrap();
                let static_dir = setup_static_dir();
                let data = dir.path().join("data").to_string_lossy().into_owned();
                std::fs::create_dir_all(&data).unwrap();
                let (helper, requests) = mock_helper(dir.path());
                let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), &data)).clone();
                config.user_directory_command = with_directory.then_some(helper);
                config.rave_admins = "Anna@example.com, dave@example.com".to_string();
                config.rave_admin_require_2fa = false;
                let passwords = Arc::new(Mutex::new(vec![crate::test_support::FAKE_PASSWORD.to_string()]));
                let imap_port = fake_imap(passwords.clone()).await;
                // The fake server is the configured one (host, port and TLS).
                config.imap_port = imap_port;
                config.tls_enabled = false;
                change(&mut config);
                let config = Arc::new(config);
                let store = persisting_store(&dir.path().join("sessions"));
                let server_db = Arc::new(crate::db::server::ServerDb::open(&data).unwrap());
                let mut env = Env {
                    pool: test_db_pool_manager(&data),
                    admin: Arc::new(AdminState::default()),
                    app: Router::new(),
                    _dir: dir,
                    _static: static_dir,
                    data,
                    config,
                    store,
                    server_db,
                    requests,
                    passwords,
                    imap_port,
                };
                env.rebuild_app();
                env
            }

            fn rebuild_app(&mut self) {
                self.app = create_router(AppServices {
                    config: self.config.clone(),
                    store: self.store.clone(),
                    db_pool_manager: self.pool.clone(),
                    search_engine: test_search_engine(&self.data),
                    server_db: self.server_db.clone(),
                    admin: self.admin.clone(),
                    ..test_services("/tmp")
                });
            }

            /// "Restart": everything in memory anew from the same data directory.
            async fn restart(&mut self) {
                self.store = persisting_store(&self._dir.path().join("sessions"));
                self.pool = test_db_pool_manager(&self.data);
                self.server_db = Arc::new(crate::db::server::ServerDb::open(&self.data).unwrap());
                self.admin = Arc::new(AdminState::default());
                crate::users::load_flags(&self.server_db, &self.pool).await.unwrap();
                self.rebuild_app();
            }

            /// A signed-in session on the fake IMAP server.
            fn sign_in(&self, email: &str, password: &str) -> Auth {
                let browser = self.store.create_browser();
                let endpoint = |host: &str, port| ServerEndpoint { host: host.to_string(), port, tls: false };
                let (token, account) = self.store.add_account_to_browser(
                    &browser,
                    email.to_string(),
                    password.to_string(),
                    crate::auth::user_data::hash_email(email),
                    endpoint("imap.example.com", self.imap_port),
                    endpoint("smtp.example.com", 587),
                );
                (browser, account, token)
            }

            /// An administrator session that re-authenticated just now.
            fn admin_session(&self, email: &str) -> Auth {
                let auth = self.sign_in(email, crate::test_support::FAKE_PASSWORD);
                self.admin.stamp_ago(&auth.1, Duration::from_secs(1));
                auth
            }

            async fn call(&self, method: &str, uri: &str, auth: &Auth, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
                let mut req = Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("x-requested-with", "XMLHttpRequest")
                    .header("content-type", "application/json");
                for (name, value) in auth_headers(&auth.0, &auth.1, &auth.2) {
                    req = req.header(name, value);
                }
                let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
                let response = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
                let status = response.status();
                let bytes = response.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
            }

            async fn login(&self, email: &str, password: &str) -> (StatusCode, serde_json::Value) {
                let body = serde_json::json!({
                    "email": email, "password": password,
                    "imap_host": "imap.example.com", "imap_port": self.imap_port, "imap_tls": false,
                });
                let req = Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .header("x-requested-with", "XMLHttpRequest")
                    .body(Body::from(body.to_string()))
                    .unwrap();
                let response = self.app.clone().oneshot(req).await.unwrap();
                let status = response.status();
                let bytes = response.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
            }

            fn requests(&self) -> String {
                std::fs::read_to_string(&self.requests).unwrap_or_default()
            }

            async fn user(&self, login: &str) -> Option<crate::db::server::ServerUser> {
                let login = login.to_string();
                crate::db::server::with_server_db(&self.server_db, move |c| crate::db::server::get_user(c, &login)).await.unwrap()
            }

            async fn log(&self) -> Vec<crate::db::server::AdminLogEntry> {
                crate::db::server::with_server_db(&self.server_db, |c| crate::db::server::list_admin_log(c, 100)).await.unwrap()
            }

            /// Files sharing rows: a public link of `login`'s, a share of
            /// theirs with `other` and one of `other`'s with them.
            async fn seed_sharing(&self, login: &str, other: &str) {
                use crate::files::sharing as sh;
                let (l, o) = (login.to_string(), other.to_string());
                let (lh, oh) = (crate::auth::user_data::hash_email(login), crate::auth::user_data::hash_email(other));
                crate::db::server::with_server_db(&self.server_db, move |c| {
                    let link = sh::Link {
                        id: sh::new_id(),
                        token: sh::new_token(),
                        owner_hash: lh.clone(),
                        owner_login: l.clone(),
                        file_id: 1,
                        created_at: 1,
                        expires_at: None,
                        password_hash: None,
                        max_downloads: None,
                        downloads: 0,
                        last_access_at: None,
                        failed_unlocks: 0,
                        locked_until: None,
                        revoked_at: None,
                    };
                    assert!(sh::create_link(c, &link)?);
                    for (owner, owner_hash, to, to_hash) in [(&l, &lh, &o, &oh), (&o, &oh, &l, &lh)] {
                        let share = sh::Share {
                            id: sh::new_id(),
                            owner_hash: owner_hash.clone(),
                            owner_login: owner.clone(),
                            file_id: 1,
                            recipient_hash: to_hash.clone(),
                            recipient_login: to.clone(),
                            created_at: 1,
                            last_access_at: None,
                        };
                        sh::create_share(c, &share)?;
                    }
                    Ok(())
                })
                .await
                .unwrap();
            }

            /// (links owned, shares made or received) of a data directory.
            async fn sharing_rows(&self, user_hash: &str) -> (i64, i64) {
                let h = user_hash.to_string();
                crate::db::server::with_server_db(&self.server_db, move |c| {
                    let one = |q: &str| c.query_row(q, [&h], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string());
                    Ok((
                        one("SELECT COUNT(*) FROM file_links WHERE owner_hash = ?1")?,
                        one("SELECT COUNT(*) FROM file_shares WHERE owner_hash = ?1 OR recipient_hash = ?1")?,
                    ))
                })
                .await
                .unwrap()
            }
        }

        fn code(body: &serde_json::Value) -> &str {
            body["error"]["code"].as_str().unwrap_or("")
        }

        #[tokio::test]
        async fn administrators_need_two_step_verification() {
            let env = Env::build_with(true, |c| c.rave_admin_require_2fa = true).await;
            let anna = env.admin_session("anna@example.com");
            let anna_hash = crate::auth::user_data::hash_email("anna@example.com");
            provision_user_db(&env.data, &anna_hash);
            // Every admin route, reauth included.
            for (method, uri) in [("GET", "/api/admin/users"), ("GET", "/api/admin/log"), ("POST", "/api/admin/reauth")] {
                let (status, body) = env
                    .call(method, uri, &anna, Some(serde_json::json!({ "password": crate::test_support::FAKE_PASSWORD })))
                    .await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "ADMIN_2FA_REQUIRED"), "{uri}");
            }
            // A non-administrator still learns only that.
            let bob = env.admin_session("bob@example.com");
            let (status, body) = env.call("GET", "/api/admin/users", &bob, None).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "NOT_ADMIN"));

            // An authenticator app. Enrolled is not enough: the session must
            // have gone through it (signed in with it, or re-authenticated).
            let conn = test_open_db(&env.data, &anna_hash);
            crate::db::mfa::upsert_totp_secret(&conn, &[1u8; 32], &[2u8; 12]).unwrap();
            drop(conn);
            let (status, body) = env.call("GET", "/api/admin/users", &anna, None).await;
            assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"), "a password-only session");
            env.store.set_auth_method(&anna.1, crate::auth::session::AuthMethod::PasswordTotp);
            let (status, body) = env.call("GET", "/api/admin/users", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");

            // A passkey.
            let dave = env.admin_session("dave@example.com");
            let dave_hash = crate::auth::user_data::hash_email("dave@example.com");
            provision_user_db(&env.data, &dave_hash);
            let (status, body) = env.call("GET", "/api/admin/log", &dave, None).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "ADMIN_2FA_REQUIRED"));
            let conn = test_open_db(&env.data, &dave_hash);
            crate::db::mfa::insert_passkey(
                &conn,
                crate::db::mfa::NewPasskey {
                    credential_id: "cred-dave",
                    passkey_json: r#"{"test":true}"#,
                    prf_salt: &[0u8; 32],
                    encrypted_imap: &[0u8; 16],
                    imap_nonce: &[0u8; 12],
                    name: "Key",
                },
                ServerEndpoint { host: "imap.example.com".to_string(), port: 993, tls: true },
                ServerEndpoint { host: "smtp.example.com".to_string(), port: 587, tls: true },
            )
            .unwrap();
            // A passwordless passkey beside a working password is not a second
            // step (the password alone still signs in)...
            let (status, body) = env.call("GET", "/api/admin/log", &dave, None).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "ADMIN_2FA_REQUIRED"));
            // ...it is with passkey-only sign-in, for a session signed in with it.
            crate::db::mfa::set_passkey_only(&conn, true).unwrap();
            drop(conn);
            let (status, body) = env.call("GET", "/api/admin/log", &dave, None).await;
            assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"), "a password session");
            env.store.set_auth_method(&dave.1, crate::auth::session::AuthMethod::Passkey);
            let (status, body) = env.call("GET", "/api/admin/log", &dave, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");

            // Not required: no second factor needed (the default of these tests).
            let env = Env::new().await;
            let anna = env.admin_session("anna@example.com");
            let (status, body) = env.call("GET", "/api/admin/users", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }

        fn data_dirs(env: &Env) -> Vec<String> {
            let mut dirs: Vec<String> = std::fs::read_dir(&env.data)
                .unwrap()
                .flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| crate::db::pool::valid_user_hash(n))
                .collect();
            dirs.sort();
            dirs
        }

        async fn logins(env: &Env) -> Vec<(String, String)> {
            crate::db::server::with_server_db(&env.server_db, crate::db::server::list_users)
                .await
                .unwrap()
                .into_iter()
                .map(|u| (u.login, u.user_hash))
                .collect()
        }

        /// POST `uri` with `body`; the status and the rav_browser cookie set.
        async fn sign_in_with(env: &Env, uri: &str, body: serde_json::Value) -> (StatusCode, Option<String>) {
            let req = Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .header("x-requested-with", "XMLHttpRequest")
                .body(Body::from(body.to_string()))
                .unwrap();
            let response = env.app.clone().oneshot(req).await.unwrap();
            let browser = response
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .find_map(|c| c.strip_prefix("rav_browser=").map(|v| v.split(';').next().unwrap_or("").to_string()));
            (response.status(), browser)
        }

        #[tokio::test]
        async fn a_browser_id_that_is_not_ours_is_replaced() {
            let env = Env::new().await;
            for bad in ["x;y=z", "a b", &"a".repeat(65)] {
                let (status, browser) = sign_in_with(&env, "/api/auth/login", serde_json::json!({
                    "email": "carol@example.com", "password": crate::test_support::FAKE_PASSWORD,
                    "imap_host": "imap.example.com", "imap_port": env.imap_port, "imap_tls": false,
                    "browser_id": bad,
                }))
                .await;
                assert_eq!(status, StatusCode::CREATED, "{bad}");
                let browser = browser.unwrap();
                assert!(browser != bad && SessionStore::valid_browser_id(&browser), "{bad} -> {browser}");
                assert!(!env.store.browser_exists(bad));
            }
        }

        #[tokio::test]
        async fn demo_sign_in_takes_known_browsers_only_and_keeps_few_sessions() {
            let mut env = Env::new().await;
            let mut config = (*env.config).clone();
            config.imap_port = env.imap_port;
            config.tls_enabled = false;
            config.demo = crate::config::DemoConfig {
                mode: true,
                user: Some("carol@example.com".into()),
                password: Some(crate::test_support::FAKE_PASSWORD.into()),
                max_sessions: 2,
                ..Default::default()
            };
            config.apply_demo_mode();
            env.config = Arc::new(config);
            env.rebuild_app();
            let (status, browser) = sign_in_with(&env, "/api/auth/demo", serde_json::json!({"browser_id": "made-up-by-a-visitor"})).await;
            assert_eq!(status, StatusCode::CREATED);
            assert_ne!(browser.as_deref(), Some("made-up-by-a-visitor"), "an id the server does not know is not taken");
            assert!(!env.store.browser_exists("made-up-by-a-visitor"));
            for _ in 0..4 {
                assert_eq!(sign_in_with(&env, "/api/auth/demo", serde_json::json!({})).await.0, StatusCode::CREATED);
            }
            assert!(env.store.len() <= 2, "{} sessions", env.store.len());
        }

        #[tokio::test]
        async fn demo_first_sign_in_adds_the_example_accounts_switched_off() {
            let mut env = Env::new().await;
            let mut config = (*env.config).clone();
            config.imap_port = env.imap_port;
            config.tls_enabled = false;
            config.demo = crate::config::DemoConfig {
                mode: true,
                user: Some("carol@example.com".into()),
                password: Some(crate::test_support::FAKE_PASSWORD.into()),
                name: Some("Carol Demo".into()),
                accounts: "Gmail|carol.demo@gmail.example|google|imap.gmail.example; Work|carol@work.example|password|imap.work.example".into(),
                ..Default::default()
            };
            config.apply_demo_mode();
            let hash = config.user_hash("carol@example.com");
            env.config = Arc::new(config);
            env.rebuild_app();
            // Signed in twice: added once.
            for _ in 0..2 {
                assert_eq!(sign_in_with(&env, "/api/auth/demo", serde_json::json!({})).await.0, StatusCode::CREATED);
            }
            let (accounts, identities) = crate::db::pool::with_user_db(&env.pool, &hash, |c| {
                Ok((crate::db::fetch_accounts::list_accounts(c)?, crate::db::identities::list_identities(c)?))
            })
            .await
            .unwrap();
            let summary: Vec<_> = accounts.iter().map(|a| (a.name.as_str(), a.username.as_str(), a.auth.as_str(), a.enabled, a.password_enc.is_empty())).collect();
            assert_eq!(summary, [("Gmail", "carol.demo@gmail.example", "google", false, true), ("Work", "carol@work.example", "password", false, true)]);
            let linked: Vec<_> = identities.iter().map(|i| (i.email.as_str(), i.display_name.as_str(), i.account_id, i.is_default)).collect();
            assert_eq!(
                linked,
                [
                    ("carol@example.com", "Carol Demo", None, true),
                    ("carol.demo@gmail.example", "Carol Demo", Some(accounts[0].id), false),
                    ("carol@work.example", "Carol Demo", Some(accounts[1].id), false),
                ]
            );
        }

        #[tokio::test]
        async fn login_case_lower_gives_one_directory_and_one_row() {
            let env = Env::build_with(true, |c| c.login_case = "lower".to_string()).await;
            let lower = crate::auth::user_data::hash_email("carol@example.com");
            let (status, first) = env.login("Carol@Example.com", crate::test_support::FAKE_PASSWORD).await;
            assert_eq!(status, StatusCode::CREATED, "{first}");
            assert_eq!(first["account"]["email"], "carol@example.com", "with a user directory: the spelling it lists");
            let (status, body) = env.login("carol@example.com", crate::test_support::FAKE_PASSWORD).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(data_dirs(&env), std::slice::from_ref(&lower));
            assert_eq!(logins(&env).await, [("carol@example.com".to_string(), lower.clone())]);
            // The session's data directory is the lower-case one.
            let sessions: Vec<_> = env.store.user_sessions(&lower);
            assert_eq!(sessions.len(), 2);
        }

        #[tokio::test]
        async fn login_case_exact_finds_one_directory_for_every_spelling() {
            // No user directory: the login goes to the mail server as typed,
            // but every spelling finds the one data directory.
            let env = Env::build(false).await;
            for login in ["Carol@Example.com", "carol@example.com", "CAROL@EXAMPLE.COM"] {
                let (status, body) = env.login(login, crate::test_support::FAKE_PASSWORD).await;
                assert_eq!(status, StatusCode::CREATED, "{body}");
                assert_eq!(body["account"]["email"], login, "as typed for the mail server");
            }
            let lower = crate::auth::user_data::hash_email("carol@example.com");
            assert_eq!(data_dirs(&env), std::slice::from_ref(&lower), "new directories are named in lower case");
            assert!(logins(&env).await.iter().all(|(_, h)| *h == lower));
        }

        #[tokio::test]
        async fn login_case_lower_moves_an_older_directory_at_sign_in() {
            // A directory made under exact by an older version, as typed ...
            let mut env = Env::build(false).await;
            let typed = crate::auth::user_data::hash_email("Carol@Example.com");
            let lower = crate::auth::user_data::hash_email("carol@example.com");
            provision_user_db(&env.data, &typed);
            crate::users::record_login(&env.server_db, "Carol@Example.com", &typed).await;
            let conn = test_open_db(&env.data, &typed);
            conn.execute("INSERT INTO user_meta (key, value) VALUES ('test_mark', 'mine')", []).unwrap();
            drop(conn);
            // ... still found under exact, whatever the spelling.
            let (status, body) = env.login("carol@example.com", crate::test_support::FAKE_PASSWORD).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(data_dirs(&env), std::slice::from_ref(&typed));
            let old = env.sign_in("Carol@Example.com", crate::test_support::FAKE_PASSWORD);
            let (status, _) = env.call("GET", "/api/auth/session", &old, None).await;
            assert_eq!(status, StatusCode::OK);

            env.seed_sharing("Carol@Example.com", "anna@example.com").await;
            assert_eq!(env.sharing_rows(&typed).await, (1, 2));

            // ... then the server switches to lower and restarts.
            let mut config = (*env.config).clone();
            config.login_case = "lower".to_string();
            env.config = Arc::new(config);
            env.restart().await;
            let (status, _) = env.call("GET", "/api/auth/session", &old, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "a session of the old directory is not restored");

            let (status, body) = env.login("CAROL@example.com", crate::test_support::FAKE_PASSWORD).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(data_dirs(&env), std::slice::from_ref(&lower), "moved, not copied");
            let conn = test_open_db(&env.data, &lower);
            let mark: String = conn.query_row("SELECT value FROM user_meta WHERE key = 'test_mark'", [], |r| r.get(0)).unwrap();
            assert_eq!(mark, "mine");
            let rows = logins(&env).await;
            assert!(rows.iter().all(|(_, h)| *h == lower), "{rows:?}");
            assert!(rows.iter().any(|(l, _)| l == "carol@example.com"), "{rows:?}");
            // Her Files links and shares moved with the directory.
            assert_eq!(env.sharing_rows(&typed).await, (0, 0));
            assert_eq!(env.sharing_rows(&lower).await, (1, 2));
        }

        #[tokio::test]
        async fn only_administrators_with_a_user_directory() {
            let env = Env::new().await;
            let bob = env.sign_in("bob@example.com", crate::test_support::FAKE_PASSWORD);
            env.admin.stamp_ago(&bob.1, Duration::from_secs(1));
            for (method, uri) in [("GET", "/api/admin/users"), ("GET", "/api/admin/log"), ("POST", "/api/admin/reauth")] {
                let (status, body) = env.call(method, uri, &bob, Some(serde_json::json!({ "password": "x", "login": "x" }))).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "NOT_ADMIN"), "{uri}");
            }

            let env = Env::build(false).await;
            let anna = env.admin_session("anna@example.com");
            let (status, body) = env.call("GET", "/api/admin/users", &anna, None).await;
            assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "ADMIN_DISABLED"));
            let (_, body) = env.call("GET", "/api/auth/session", &anna, None).await;
            assert_eq!(body["user"]["isAdmin"], false, "no Administration without a user directory");
        }

        #[tokio::test]
        async fn admin_routes_need_a_recent_reauthentication() {
            let env = Env::new().await;
            let anna = env.sign_in("anna@example.com", crate::test_support::FAKE_PASSWORD);
            provision_user_db(&env.data, &crate::auth::user_data::hash_email("anna@example.com"));
            let (status, body) = env.call("GET", "/api/admin/users", &anna, None).await;
            assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"));

            // Stale.
            env.admin.stamp_ago(&anna.1, REAUTH_TTL + Duration::from_secs(5));
            let (status, body) = env.call("GET", "/api/admin/log", &anna, None).await;
            assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"));

            // A wrong password is refused, the right one (checked over IMAP) stamps the session.
            let (status, body) = env.call("POST", "/api/admin/reauth", &anna, Some(serde_json::json!({ "password": "wrong" }))).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "INVALID_CURRENT_PASSWORD"));
            let (status, body) = env
                .call("POST", "/api/admin/reauth", &anna, Some(serde_json::json!({ "password": crate::test_support::FAKE_PASSWORD })))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");

            let (status, body) = env.call("GET", "/api/admin/users", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let users = body["users"].as_array().unwrap();
            assert_eq!(users.len(), 3);
            assert_eq!(users[0]["login"], "anna@example.com");
            assert_eq!(users[0]["isAdmin"], true);
            assert_eq!(users[2]["disabled"], true, "the directory's own flag");
            assert!(users[1]["dataBytes"].is_null(), "carol has no data directory");

            // Another session of the same admin is not re-authenticated by it.
            let other = env.sign_in("anna@example.com", crate::test_support::FAKE_PASSWORD);
            let (status, _) = env.call("GET", "/api/admin/users", &other, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }

        #[tokio::test]
        async fn add_reset_disable_enable_and_the_log() {
            let env = Env::new().await;
            let anna = env.admin_session("anna@example.com");

            let logs = LogBuffer::default();
            let subscriber = tracing_subscriber::fmt().json().with_writer(logs.clone()).finish();
            let _guard = tracing::subscriber::set_default(subscriber);

            // Add.
            let (status, body) = env.call("POST", "/api/admin/users", &anna, Some(serde_json::json!({ "login": " Carol@Example.com " }))).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(body["login"], "carol@example.com");
            let first = body["password"].as_str().unwrap().to_string();
            assert!(first.replace('-', "").len() >= 20, "{first}");
            assert!(env.requests().contains(r#""op":"add""#) && env.requests().contains(&first), "the password goes on stdin");
            let carol = env.user("carol@example.com").await.unwrap();
            assert_eq!(carol.created_by.as_deref(), Some("anna@example.com"));
            assert!(carol.must_change_password && carol.created_at.is_some());
            assert!(env.pool.flags().must_change("carol@example.com"));

            let (status, body) = env.call("POST", "/api/admin/users", &anna, Some(serde_json::json!({ "login": "exists@example.com" }))).await;
            assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "USER_EXISTS"));
            let (status, body) = env.call("POST", "/api/admin/users", &anna, Some(serde_json::json!({ "login": "bad:login@example.com" }))).await;
            assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "INVALID_LOGIN"));

            // Carol's Files links and shares survive everything below.
            let carol_hash = crate::auth::user_data::hash_email("carol@example.com");
            env.seed_sharing("carol@example.com", "anna@example.com").await;
            assert_eq!(env.sharing_rows(&carol_hash).await, (1, 2));

            // Reset signs carol out.
            let carol_session = env.sign_in("carol@example.com", &first);
            let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/reset-password", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let second = body["password"].as_str().unwrap().to_string();
            assert_ne!(first, second);
            let (status, _) = env.call("GET", "/api/auth/session", &carol_session, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let (status, body) = env.call("POST", "/api/admin/users/ghost@example.com/reset-password", &anna, None).await;
            assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "USER_NOT_FOUND"));

            // Disable signs out and is recorded; enable undoes it.
            let carol_session = env.sign_in("carol@example.com", &second);
            let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/disable", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(env.requests().contains(r#""op":"disable""#));
            let (status, _) = env.call("GET", "/api/auth/session", &carol_session, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert!(env.user("carol@example.com").await.unwrap().disabled_at.is_some());
            assert!(env.pool.flags().is_disabled("carol@example.com"));

            let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/enable", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(env.user("carol@example.com").await.unwrap().disabled_at.is_none());
            assert!(!env.pool.flags().is_disabled("carol@example.com"));
            assert_eq!(env.sharing_rows(&carol_hash).await, (1, 2), "reset, disable and enable keep links and shares");

            let (status, body) = env.call("GET", "/api/admin/log?limit=10", &anna, None).await;
            assert_eq!(status, StatusCode::OK);
            let actions: Vec<_> = body["entries"].as_array().unwrap().iter().map(|e| e["action"].as_str().unwrap()).collect();
            assert_eq!(actions, ["enable_user", "disable_user", "reset_password", "add_user"]);
            let log = env.log().await;
            assert!(log.iter().all(|e| e.admin == "anna@example.com" && e.target.as_deref() == Some("carol@example.com")));

            // The one-time passwords are in no log. (Which lines were caught
            // depends on tests running in parallel: tracing caches its
            // callsites process-wide.)
            let logged = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
            for p in [&first, &second] {
                assert!(!logged.contains(p.as_str()));
                assert!(log.iter().all(|e| !format!("{e:?}").contains(p.as_str())));
            }
        }

        #[tokio::test]
        async fn not_on_oneself_or_another_administrator() {
            let env = Env::new().await;
            let anna = env.admin_session("anna@example.com");
            for target in ["anna@example.com", "ANNA@example.com", "dave@example.com"] {
                for action in ["reset-password", "disable"] {
                    let (status, body) = env.call("POST", &format!("/api/admin/users/{target}/{action}"), &anna, None).await;
                    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "ADMIN_PROTECTED"), "{action} {target}");
                }
            }
            assert_eq!(env.requests(), "", "the helper was never run");
            assert!(env.log().await.is_empty());
        }

        #[tokio::test]
        async fn additions_and_resets_are_rate_limited_per_admin() {
            let env = Env::new().await;
            let anna = env.admin_session("anna@example.com");
            for i in 0..RATE_LIMIT {
                let login = format!("user{i}@example.com");
                let (status, body) = env.call("POST", "/api/admin/users", &anna, Some(serde_json::json!({ "login": login }))).await;
                assert_eq!(status, StatusCode::CREATED, "{body}");
            }
            let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/reset-password", &anna, None).await;
            assert_eq!((status, code(&body)), (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED"));
            // Another administrator is not affected.
            let dave = env.admin_session("dave@example.com");
            let (status, _) = env.call("POST", "/api/admin/users", &dave, Some(serde_json::json!({ "login": "erin@example.com" }))).await;
            assert_eq!(status, StatusCode::CREATED);
        }

        #[tokio::test]
        async fn must_change_password_allows_only_the_change() {
            let env = Env::new().await;
            let anna = env.admin_session("anna@example.com");
            let (_, body) = env.call("POST", "/api/admin/users", &anna, Some(serde_json::json!({ "login": "carol@example.com" }))).await;
            let otp = body["password"].as_str().unwrap().to_string();
            env.passwords.lock().unwrap().push(otp.clone());

            // Carol signs in (over the fake IMAP server) and is told to change it.
            let (status, body) = env.login("carol@example.com", &otp).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(body["account"]["mustChangePassword"], true);
            assert_eq!(body["account"]["isAdmin"], false);
            let carol = env.sign_in("carol@example.com", &otp);

            for (method, uri) in [("GET", "/api/folders"), ("GET", "/api/auth/sessions"), ("GET", "/api/mfa/status"), ("GET", "/api/settings/display")] {
                let (status, body) = env.call(method, uri, &carol, None).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "PASSWORD_CHANGE_REQUIRED"), "{uri}");
            }
            let (status, body) = env.call("GET", "/api/auth/session", &carol, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["user"]["mustChangePassword"], true);

            // The change itself is allowed and clears the flag.
            env.passwords.lock().unwrap().push("carols-own-password".into());
            let (status, body) = env
                .call(
                    "POST",
                    "/api/auth/password",
                    &carol,
                    Some(serde_json::json!({ "current_password": otp, "new_password": "carols-own-password" })),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(env.requests().contains("carols-own-password"), "through the user directory helper");
            assert!(!env.pool.flags().must_change("carol@example.com"));
            assert!(!env.user("carol@example.com").await.unwrap().must_change_password);
            let (status, _) = env.call("GET", "/api/auth/sessions", &carol, None).await;
            assert_eq!(status, StatusCode::OK);

            // Signing out works while the flag is set too.
            env.pool.flags().set_must_change("carol@example.com", true);
            let (status, _) = env.call("POST", "/api/auth/logout", &carol, None).await;
            assert_eq!(status, StatusCode::OK);
        }

        #[tokio::test]
        async fn disabled_stays_disabled_across_a_restart() {
            let mut env = Env::new().await;
            let anna = env.admin_session("anna@example.com");
            // Carol has a persisted session from before.
            let carol = env.sign_in("carol@example.com", crate::test_support::FAKE_PASSWORD);
            let carol_hash = crate::auth::user_data::hash_email("carol@example.com");
            let (status, _) = env.call("POST", "/api/admin/users/carol@example.com/disable", &anna, None).await;
            assert_eq!(status, StatusCode::OK);

            // A session file that shutdown could not have known (made after it).
            let late = env.sign_in("carol@example.com", crate::test_support::FAKE_PASSWORD);

            env.restart().await;
            assert!(env.pool.flags().is_disabled("carol@example.com"));
            assert!(env.pool.gate().is_closed(&carol_hash), "no worker starts for her");
            for auth in [&carol, &late] {
                let (status, _) = env.call("GET", "/api/auth/session", auth, None).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED);
                assert!(!env.store.restore(&auth.0, &auth.1, &auth.2), "the persisted session is gone");
            }

            // The mail server would let her in (the fake one does); Rave does not.
            let (status, body) = env.login("carol@example.com", crate::test_support::FAKE_PASSWORD).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "ACCOUNT_DISABLED"));
            // A wrong password says nothing about the account.
            let (status, body) = env.login("carol@example.com", "wrong").await;
            assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "INVALID_CREDENTIALS"));

            let anna = env.admin_session("anna@example.com");
            let (status, _) = env.call("POST", "/api/admin/users/carol@example.com/enable", &anna, None).await;
            assert_eq!(status, StatusCode::OK);
            let (status, body) = env.login("carol@example.com", crate::test_support::FAKE_PASSWORD).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }

        /// An environment whose doveadm API is the mock, with carol's mail
        /// in INBOX and "Köp", and her Rave data.
        async fn env_with_mail() -> (Env, crate::users::doveadm::mock::Shared, TempDir) {
            use crate::users::doveadm::mock::*;
            let mail = TempDir::new().unwrap();
            let mut carol = MockUser::default();
            carol.folders.insert("INBOX".into(), maildir(mail.path(), "carol/Maildir", &[("1.a:2,S", b"Subject: hi\n\nx\n")]));
            carol.folders.insert("Köp".into(), maildir(mail.path(), "carol/Maildir/.K&APY-p", &[("2.b:2,", b"Subject: kvitto\n\ny\n")]));
            let mut state = MockState::default();
            state.users.insert("carol@example.com".into(), carol);
            let (url, shared) = serve(state).await;
            let env = Env::build_with(true, |c| {
                c.doveadm_api_url = Some(url);
                c.doveadm_api_key = Some(KEY.to_string());
            })
            .await;
            provision_user_db(&env.data, &crate::auth::user_data::hash_email("carol@example.com"));
            (env, shared, mail)
        }

        /// GET with the session's cookies only (as a download link): status,
        /// headers and the raw body.
        async fn download(env: &Env, uri: &str, auth: &Auth) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
            let mut req = Request::builder().method("GET").uri(format!("{uri}?account_id={}", auth.1));
            for (name, value) in auth_headers(&auth.0, &auth.1, &auth.2) {
                if name == "cookie" {
                    req = req.header(name, value);
                }
            }
            let response = env.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            let (status, headers) = (response.status(), response.headers().clone());
            let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
            (status, headers, bytes)
        }

        #[tokio::test]
        async fn export_streams_the_mailbox_logs_it_and_tells_the_user() {
            let (env, _api, _mail) = env_with_mail().await;
            let anna = env.admin_session("anna@example.com");
            let (status, body) = env.call("POST", "/api/admin/users/Carol@example.com/export", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let token = body["token"].as_str().unwrap().to_string();
            let file_name = body["fileName"].as_str().unwrap().to_string();
            assert!(file_name.starts_with("rave-export-carol_at_example.com-") && file_name.ends_with(".tar.gz"));
            // Nothing logged until the download starts.
            assert!(env.log().await.is_empty());

            // Only the session that prepared it, and only once.
            let other = env.admin_session("anna@example.com");
            assert_eq!(download(&env, &format!("/api/admin/exports/{token}"), &other).await.0, StatusCode::NOT_FOUND);
            let (status, headers, gz) = download(&env, &format!("/api/admin/exports/{token}"), &anna).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(headers["content-type"], "application/gzip");
            assert!(headers["content-disposition"].to_str().unwrap().contains(&file_name));
            assert_eq!(headers["cache-control"], "no-store");
            let (status, _, body) = download(&env, &format!("/api/admin/exports/{token}"), &anna).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert!(String::from_utf8_lossy(&body).contains("EXPORT_EXPIRED"));

            let mut paths = Vec::new();
            let mut manifest = serde_json::Value::Null;
            let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&gz[..]));
            for e in archive.entries().unwrap() {
                let mut e = e.unwrap();
                let path = String::from_utf8(e.path_bytes().to_vec()).unwrap();
                if path.ends_with("/manifest.json") {
                    manifest = serde_json::from_reader(&mut e).unwrap();
                }
                paths.push(path.split_once('/').unwrap().1.to_string());
            }
            for p in ["mail/INBOX/cur/1.a:2,S", "mail/Köp/cur/2.b:2,", "rave-data/db.sqlite", "manifest.json"] {
                assert!(paths.iter().any(|x| x == p), "{p} not in {paths:?}");
            }
            assert_eq!((manifest["login"].as_str(), manifest["messages"].as_u64()), (Some("carol@example.com"), Some(2)));

            let log = env.log().await;
            assert_eq!((log[0].action.as_str(), log[0].admin.as_str()), ("export_user", "anna@example.com"));
            assert_eq!(log[0].target.as_deref(), Some("carol@example.com"));

            // Carol sees it until she dismisses it.
            let carol = env.sign_in("carol@example.com", crate::test_support::FAKE_PASSWORD);
            let (status, body) = env.call("GET", "/api/account/export-notice", &carol, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(body["exportedAt"].as_i64().unwrap() > 0);
            let (status, _) = env.call("POST", "/api/account/export-notice/dismiss", &carol, None).await;
            assert_eq!(status, StatusCode::OK);
            let (_, body) = env.call("GET", "/api/account/export-notice", &carol, None).await;
            assert!(body["exportedAt"].is_null());
            // Nobody else was told.
            let bob = env.sign_in("bob@example.com", crate::test_support::FAKE_PASSWORD);
            let (_, body) = env.call("GET", "/api/account/export-notice", &bob, None).await;
            assert!(body["exportedAt"].is_null());
        }

        #[tokio::test]
        async fn export_and_delete_are_admin_only_reauthenticated_and_rate_limited() {
            let (env, _api, _mail) = env_with_mail().await;
            let confirm = Some(serde_json::json!({ "confirm": "carol@example.com" }));
            let bob = env.admin_session("bob@example.com");
            let stale = env.sign_in("anna@example.com", crate::test_support::FAKE_PASSWORD);
            for action in ["export", "delete", "restore", "purge"] {
                let uri = format!("/api/admin/users/carol@example.com/{action}");
                let (status, body) = env.call("POST", &uri, &bob, confirm.clone()).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "NOT_ADMIN"), "{action}");
                let (status, body) = env.call("POST", &uri, &stale, confirm.clone()).await;
                assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"), "{action}");
            }
            let anna = env.admin_session("anna@example.com");
            for _ in 0..crate::routes::admin::EXPORT_LIMIT {
                let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/export", &anna, None).await;
                assert_eq!(status, StatusCode::OK, "{body}");
            }
            let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/export", &anna, None).await;
            assert_eq!((status, code(&body)), (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED"));
            // Deletions count with additions and resets.
            for i in 0..RATE_LIMIT {
                let login = format!("user{i}@example.com");
                env.call("POST", "/api/admin/users", &anna, Some(serde_json::json!({ "login": login }))).await;
            }
            let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/delete", &anna, confirm.clone()).await;
            assert_eq!((status, code(&body)), (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED"));
            assert!(env.user("carol@example.com").await.is_none_or(|u| u.deletion_pending_at.is_none()));

            // An unknown user, and a server without the doveadm API.
            let dave = env.admin_session("dave@example.com");
            let (status, body) = env.call("POST", "/api/admin/users/ghost@example.com/export", &dave, None).await;
            assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "USER_NOT_FOUND"));
            let plain = Env::new().await;
            let anna = plain.admin_session("anna@example.com");
            for action in ["export", "delete"] {
                let (status, body) =
                    plain.call("POST", &format!("/api/admin/users/carol@example.com/{action}"), &anna, confirm.clone()).await;
                assert_eq!((status, code(&body)), (StatusCode::NOT_IMPLEMENTED, "MAIL_ACCESS_UNAVAILABLE"), "{action}");
            }
            let (_, body) = plain.call("GET", "/api/admin/users", &anna, None).await;
            assert_eq!(body["mailAccess"], false);

            // RAVE_ADMIN_REQUIRE_2FA covers the new routes too.
            let strict = Env::build_with(true, |c| c.rave_admin_require_2fa = true).await;
            let anna = strict.admin_session("anna@example.com");
            provision_user_db(&strict.data, &crate::auth::user_data::hash_email("anna@example.com"));
            for action in ["export", "delete"] {
                let (status, body) =
                    strict.call("POST", &format!("/api/admin/users/carol@example.com/{action}"), &anna, confirm.clone()).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "ADMIN_2FA_REQUIRED"), "{action}");
            }
        }

        #[tokio::test]
        async fn delete_keeps_the_mail_until_restored_or_purged() {
            let (mut env, api, _mail) = env_with_mail().await;
            let carol_dir = std::path::Path::new(&env.data).join(crate::auth::user_data::hash_email("carol@example.com"));
            let carol = env.sign_in("carol@example.com", crate::test_support::FAKE_PASSWORD);
            let anna = env.admin_session("anna@example.com");
            let delete = |who: &'static str| (format!("/api/admin/users/{who}/delete"), Some(serde_json::json!({ "confirm": who })));

            // Typing the login is required; not on oneself or another administrator.
            let (status, body) = env
                .call("POST", "/api/admin/users/carol@example.com/delete", &anna, Some(serde_json::json!({ "confirm": "carol" })))
                .await;
            assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "CONFIRMATION_MISMATCH"));
            for who in ["anna@example.com", "dave@example.com"] {
                let (uri, body) = delete(who);
                let (status, body) = env.call("POST", &uri, &anna, body).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "ADMIN_PROTECTED"), "{who}");
            }
            assert_eq!(env.requests(), "", "the helper was never run");

            let carol_hash = crate::auth::user_data::hash_email("carol@example.com");
            env.seed_sharing("carol@example.com", "anna@example.com").await;
            assert_eq!(env.sharing_rows(&carol_hash).await, (1, 2));

            let (uri, body) = delete("carol@example.com");
            let (status, body) = env.call("POST", &uri, &anna, body).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["status"], "pending");
            assert_eq!(env.sharing_rows(&carol_hash).await, (0, 0), "her data is gone: her links and shares too");
            assert_eq!(body["purgeAt"].as_i64().unwrap() - body["deletionPendingAt"].as_i64().unwrap(), 30 * 86_400);
            assert!(env.requests().contains(r#""op":"disable""#));
            // Signed out, Rave's data gone, sign-in refused; the mail is still there.
            let (status, _) = env.call("GET", "/api/auth/session", &carol, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert!(!carol_dir.exists());
            assert_eq!(code(&env.login("carol@example.com", crate::test_support::FAKE_PASSWORD).await.1), "ACCOUNT_DISABLED");
            assert_eq!(api.lock().unwrap().users["carol@example.com"].folders.len(), 2);
            let (_, users) = env.call("GET", "/api/admin/users", &anna, None).await;
            let row = users["users"].as_array().unwrap().iter().find(|u| u["login"] == "carol@example.com").unwrap().clone();
            assert!(row["deletionPendingAt"].as_i64().is_some() && row["purgeAt"].as_i64().is_some() && row["disabled"] == true);
            assert_eq!((users["mailAccess"].as_bool(), users["deleteGraceDays"].as_u64()), (Some(true), Some(30)));
            let (status, body) = env.call("POST", &uri, &anna, Some(serde_json::json!({ "confirm": "carol@example.com" }))).await;
            assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "DELETION_PENDING"));

            // Still deleted after a restart.
            env.restart().await;
            let anna = env.admin_session("anna@example.com");
            assert_eq!(code(&env.login("carol@example.com", crate::test_support::FAKE_PASSWORD).await.1), "ACCOUNT_DISABLED");

            // Restore: sign-in again, the mail as it was, Rave's data anew.
            let (status, body) = env.call("POST", "/api/admin/users/carol@example.com/restore", &anna, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(env.requests().contains(r#""op":"enable""#));
            assert!(env.user("carol@example.com").await.unwrap().deletion_pending_at.is_none());
            let (status, body) = env.login("carol@example.com", crate::test_support::FAKE_PASSWORD).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(api.lock().unwrap().users["carol@example.com"].folders.len(), 2);
            for action in ["restore", "purge"] {
                let (status, body) = env
                    .call("POST", &format!("/api/admin/users/carol@example.com/{action}"), &anna, Some(serde_json::json!({ "confirm": "carol@example.com" })))
                    .await;
                assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "NOT_PENDING"), "{action}");
            }

            // Delete again, then now: mail, login and row gone.
            let (status, _) = env.call("POST", &uri, &anna, Some(serde_json::json!({ "confirm": "carol@example.com" }))).await;
            assert_eq!(status, StatusCode::OK);
            let (status, body) = env
                .call("POST", "/api/admin/users/carol@example.com/purge", &anna, Some(serde_json::json!({ "confirm": "x" })))
                .await;
            assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "CONFIRMATION_MISMATCH"));
            let (status, body) = env
                .call("POST", "/api/admin/users/carol@example.com/purge", &anna, Some(serde_json::json!({ "confirm": "carol@example.com" })))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            {
                let st = api.lock().unwrap();
                assert_eq!(st.users["carol@example.com"].folders.keys().collect::<Vec<_>>(), ["INBOX"]);
                assert!(st.commands.contains(&"expunge".to_string()));
            }
            assert!(env.requests().contains(r#""op":"delete""#));
            assert!(env.user("carol@example.com").await.is_none());
            let actions: Vec<String> = env.log().await.into_iter().map(|e| e.action).collect();
            assert_eq!(actions, ["purge_user", "delete_user", "restore_user", "delete_user"]);
        }

        #[tokio::test]
        async fn admin_status_reaches_the_client() {
            let env = Env::new().await;
            let anna = env.sign_in("anna@example.com", crate::test_support::FAKE_PASSWORD);
            let bob = env.sign_in("bob@example.com", crate::test_support::FAKE_PASSWORD);
            let (_, body) = env.call("GET", "/api/auth/accounts", &anna, None).await;
            assert_eq!(body["accounts"][0]["isAdmin"], true);
            assert_eq!(body["accounts"][0]["mustChangePassword"], false);
            let (_, body) = env.call("GET", "/api/auth/accounts", &bob, None).await;
            assert_eq!(body["accounts"][0]["isAdmin"], false);
            let (_, body) = env.call("GET", "/api/health", &bob, None).await;
            assert!(body["capabilities"].as_array().unwrap().iter().any(|c| c == "admin"));
            assert!(body["capabilities"].as_array().unwrap().iter().any(|c| c == "password_change"));
        }
    }

    // -----------------------------------------------------------------------
    // Office attachment previews (OFFICE_CONVERTER_URL)
    // -----------------------------------------------------------------------

    mod office_preview {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        /// The start of an old Word file (an OLE compound file).
        const OLE_DOC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0];

        #[derive(Clone, Copy)]
        enum Fake {
            Pdf,
            Status(u16),
            Slow(Duration),
            NotPdf,
        }

        /// A fake Gotenberg; returns its URL and the number of conversions it got.
        async fn fake_gotenberg(mode: Fake) -> (String, Arc<AtomicUsize>) {
            use axum::routing::post;
            let hits = Arc::new(AtomicUsize::new(0));
            let counter = hits.clone();
            let app = axum::Router::new().route(
                "/forms/libreoffice/convert",
                post(move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                    let counter = counter.clone();
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        let ct = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                        assert!(ct.starts_with("multipart/form-data; boundary="), "{ct}");
                        let text = String::from_utf8_lossy(&body).to_string();
                        // A fixed name: only the extension comes from the mail.
                        let ext = text
                            .split("filename=\"document.")
                            .nth(1)
                            .and_then(|r| r.split('"').next())
                            .expect("a files part named document.<ext>")
                            .to_string();
                        assert!(text.contains("name=\"files\""));
                        match mode {
                            Fake::Pdf => (StatusCode::OK, format!("%PDF-1.7 converted {ext}")),
                            Fake::Status(s) => (StatusCode::from_u16(s).unwrap(), "error".to_string()),
                            Fake::Slow(d) => {
                                tokio::time::sleep(d).await;
                                (StatusCode::OK, "%PDF-1.7 late".to_string())
                            }
                            Fake::NotPdf => (StatusCode::OK, "<html>nope</html>".to_string()),
                        }
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            (format!("http://{addr}"), hits)
        }

        fn attachment(filename: &str, content_type: &str, data: &[u8]) -> ImapAttachment {
            ImapAttachment {
                filename: Some(filename.to_string()),
                content_type: content_type.to_string(),
                size: data.len(),
                data: data.to_vec(),
                content_id: None,
            }
        }

        struct Env {
            app: axum::Router,
            headers: Vec<(&'static str, String)>,
            inbox_id: String,
            data_dir: TempDir,
            _static_dir: TempDir,
        }

        impl Env {
            /// Messages 42 and 43 in INBOX, each with `attachments`; the
            /// converter at `url` (none: the feature is off).
            fn new(url: Option<&str>, attachments: Vec<ImapAttachment>, max_bytes: u64, timeout: Duration) -> Env {
                Self::with(attachments, |data| {
                    url.map(|u| Arc::new(crate::office_preview::OfficePreview::new(u, data, max_bytes, timeout, 10 * 1024 * 1024, 2).unwrap()))
                })
            }

            /// As [`Env::new`], with the previews `preview(data_dir)` makes.
            fn with(
                attachments: Vec<ImapAttachment>,
                preview: impl FnOnce(&str) -> Option<Arc<crate::office_preview::OfficePreview>>,
            ) -> Env {
                let static_dir = setup_static_dir();
                let data_dir = TempDir::new().unwrap();
                let data = data_dir.path().to_str().unwrap().to_string();
                let config = test_config_with_imap(static_dir.path().to_str().unwrap(), &data);
                let store = test_store();
                let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
                let inbox_id = crate::folder_cipher::FolderCipher::from_session_token(&token).encrypt("INBOX");
                provision_user_db(&data, &crate::auth::user_data::hash_email("alice@example.com"));
                let body = |uid| ImapMessageBody {
                    uid,
                    text_plain: Some("text".to_string()),
                    text_html: None,
                    attachments: attachments.clone(),
                    raw_headers: String::new(),
                    pgp_status: None,
                };
                let imap_client: Arc<dyn ImapClient> = Arc::new(MockImapClient::new().with_bodies(vec![body(42), body(43)]));
                let office_preview = preview(&data);
                let app = create_router(AppServices {
                    config,
                    store,
                    imap_client,
                    search_engine: test_search_engine(&data),
                    db_pool_manager: test_db_pool_manager(&data),
                    office_preview,
                    ..test_services("/tmp")
                });
                Env { app, headers: auth_headers(&browser_id, &account_id, &token), inbox_id: inbox_id.to_string(), data_dir, _static_dir: static_dir }
            }

            async fn get(&self, uid: u32, index: usize, authed: bool) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
                let mut req = Request::builder()
                    .uri(format!("/api/messages/{}/{uid}/attachments/{index}/preview.pdf", self.inbox_id))
                    .header("x-requested-with", "XMLHttpRequest");
                if authed {
                    for (name, value) in &self.headers {
                        req = req.header(*name, value);
                    }
                }
                let response = self.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
                let (status, headers) = (response.status(), response.headers().clone());
                let body = response.into_body().collect().await.unwrap().to_bytes().to_vec();
                (status, headers, body)
            }

            fn cached_files(&self) -> usize {
                let dir = self
                    .data_dir
                    .path()
                    .join(crate::auth::user_data::hash_email("alice@example.com"))
                    .join(crate::office_preview::CACHE_DIR);
                std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
            }
        }

        const MB: u64 = 1024 * 1024;

        #[tokio::test]
        async fn cache_only_serves_what_is_cached_and_answers_404_otherwise() {
            let seeded: &[u8] = b"PK\x03\x04 seeded docx";
            let mut preview = None;
            let env = Env::with(
                vec![attachment("Seeded.docx", DOCX, seeded), attachment("New.docx", DOCX, b"PK\x03\x04 not seeded")],
                |data| {
                    preview = Some(Arc::new(crate::office_preview::OfficePreview::cache_only(data, MB)));
                    preview.clone()
                },
            );
            // What the demo seed puts in the cache.
            let user = crate::auth::user_data::hash_email("alice@example.com");
            let path = preview.unwrap().cache_path(&user, "docx", seeded).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"%PDF-1.7 seeded").unwrap();

            let (status, headers, body) = env.get(42, 0, true).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(headers.get("content-type").unwrap(), "application/pdf");
            assert_eq!(body, b"%PDF-1.7 seeded");
            // Not cached: 404, which the web shows as the download fallback.
            let (status, _, body) = env.get(42, 1, true).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert!(String::from_utf8_lossy(&body).contains("PREVIEW_NOT_CACHED"));
            assert_eq!(env.cached_files(), 1);
        }

        #[tokio::test]
        async fn a_name_with_non_ascii_letters_previews() {
            // The header value was built from the raw name, which only
            // takes ASCII: a 500 after a successful conversion.
            let (url, _hits) = fake_gotenberg(Fake::Pdf).await;
            let env = Env::new(Some(&url), vec![attachment("Mottagningsbekräftelse.docx", DOCX, b"PK\x03\x04 fake docx")], MB, Duration::from_secs(5));
            let (status, headers, body) = env.get(42, 0, true).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(
                headers.get("content-disposition").unwrap(),
                "inline; filename=\"Mottagningsbekr_ftelse.pdf\"; filename*=UTF-8''Mottagningsbekr%C3%A4ftelse.pdf"
            );
            assert_eq!(body, b"%PDF-1.7 converted docx");
        }

        #[tokio::test]
        async fn converts_an_office_attachment_and_serves_the_cached_pdf_after() {
            let (url, hits) = fake_gotenberg(Fake::Pdf).await;
            let env = Env::new(Some(&url), vec![attachment("Report \"Q3\".docx", DOCX, b"PK\x03\x04 fake docx")], MB, Duration::from_secs(5));

            let (status, headers, body) = env.get(42, 0, true).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(headers.get("content-type").unwrap(), "application/pdf");
            assert_eq!(headers.get("content-disposition").unwrap(), "inline; filename=\"Report Q3.pdf\"; filename*=UTF-8''Report%20Q3.pdf");
            assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
            assert_eq!(headers.get("content-security-policy").unwrap(), crate::routes::untrusted::SANDBOX_CSP);
            assert_eq!(body, b"%PDF-1.7 converted docx");
            assert_eq!(hits.load(Ordering::SeqCst), 1);
            assert_eq!(env.cached_files(), 1);

            // Opened again, and the same file in another message (moved
            // mail has a new UID): from the cache.
            let (status, _, body) = env.get(42, 0, true).await;
            assert_eq!((status, body.as_slice()), (StatusCode::OK, b"%PDF-1.7 converted docx".as_slice()));
            let (status, _, _) = env.get(43, 0, true).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(hits.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn only_office_types_are_sent() {
            let (url, hits) = fake_gotenberg(Fake::Pdf).await;
            let env = Env::new(
                Some(&url),
                vec![
                    attachment("photo.png", "image/png", b"png"),
                    attachment("setup.exe", "application/octet-stream", b"MZ"),
                    attachment("setup.exe", DOCX, b"MZ"),
                    attachment("data.csv", "text/csv", b"a,b"),
                    // LibreOffice would read these by their content.
                    attachment("letter.doc", "application/msword", b"<html><body>hi</body></html>"),
                    attachment("budget.xlsx", "application/octet-stream", b"<html>"),
                    attachment("budget.xlsx", "application/octet-stream", b"PK\x03\x04 xlsx"),
                ],
                MB,
                Duration::from_secs(5),
            );
            for i in 0..6 {
                let (status, _, _) = env.get(42, i, true).await;
                assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "attachment {i}");
            }
            assert_eq!(hits.load(Ordering::SeqCst), 0);
            // A generic type with an office name is converted as that type.
            let (status, _, body) = env.get(42, 6, true).await;
            assert_eq!((status, body.as_slice()), (StatusCode::OK, b"%PDF-1.7 converted xlsx".as_slice()));
        }

        #[tokio::test]
        async fn too_large_attachments_are_refused() {
            let (url, hits) = fake_gotenberg(Fake::Pdf).await;
            let env = Env::new(Some(&url), vec![attachment("big.odt", "application/vnd.oasis.opendocument.text", &[0u8; 64])], 32, Duration::from_secs(5));
            let (status, _, body) = env.get(42, 0, true).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["error"]["code"], "PREVIEW_TOO_LARGE");
            assert_eq!(hits.load(Ordering::SeqCst), 0);
        }

        #[tokio::test]
        async fn converter_failures_have_their_own_status_and_are_not_cached() {
            for (mode, expected) in [
                (Fake::Status(422), StatusCode::UNPROCESSABLE_ENTITY),
                (Fake::Status(400), StatusCode::UNPROCESSABLE_ENTITY),
                (Fake::Status(503), StatusCode::SERVICE_UNAVAILABLE),
                (Fake::Status(500), StatusCode::BAD_GATEWAY),
                (Fake::NotPdf, StatusCode::BAD_GATEWAY),
                (Fake::Slow(Duration::from_secs(3)), StatusCode::GATEWAY_TIMEOUT),
            ] {
                let (url, _) = fake_gotenberg(mode).await;
                let env = Env::new(Some(&url), vec![attachment("a.doc", "application/msword", OLE_DOC)], MB, Duration::from_secs(1));
                let (status, headers, body) = env.get(42, 0, true).await;
                assert_eq!(status, expected);
                assert_eq!(headers.get("content-type").unwrap(), "application/json");
                // Fixed texts: nothing from the converter or its address.
                let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                let message = json["error"]["message"].as_str().unwrap();
                assert!(!message.contains("127.0.0.1") && !message.contains("HTTP") && !message.contains(':'), "{message}");
                assert_eq!(env.cached_files(), 0);
            }
            // Nothing listening.
            let dead = crate::search::tika::tests::dead_url().await;
            let env = Env::new(Some(&dead), vec![attachment("a.doc", "application/msword", OLE_DOC)], MB, Duration::from_secs(1));
            let (status, _, body) = env.get(42, 0, true).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["error"]["message"], "The office converter is not reachable");
        }

        #[tokio::test]
        async fn a_user_converts_at_most_two_at_a_time() {
            let (url, hits) = fake_gotenberg(Fake::Slow(Duration::from_millis(600))).await;
            let docs = (0..3u8).map(|i| attachment(&format!("{i}.docx"), DOCX, &[b'P', b'K', 3, 4, i])).collect();
            let env = Arc::new(Env::new(Some(&url), docs, MB, Duration::from_secs(5)));
            let mut running = Vec::new();
            for i in 0..2 {
                let env = env.clone();
                running.push(tokio::spawn(async move { env.get(42, i, true).await.0 }));
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            let (status, headers, body) = env.get(42, 2, true).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(headers.get("retry-after").unwrap(), "5");
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["error"]["code"], "PREVIEW_BUSY");
            for t in running {
                assert_eq!(t.await.unwrap(), StatusCode::OK);
            }
            // Done: the next one goes through.
            assert_eq!(env.get(42, 2, true).await.0, StatusCode::OK);
            assert_eq!(hits.load(Ordering::SeqCst), 3);
        }

        #[tokio::test]
        async fn needs_a_session_and_the_feature() {
            let (url, hits) = fake_gotenberg(Fake::Pdf).await;
            let env = Env::new(Some(&url), vec![attachment("a.docx", DOCX, b"PK")], MB, Duration::from_secs(5));
            assert_eq!(env.get(42, 0, false).await.0, StatusCode::UNAUTHORIZED);
            assert_eq!(env.get(42, 5, true).await.0, StatusCode::NOT_FOUND);
            assert_eq!(env.get(99, 0, true).await.0, StatusCode::NOT_FOUND);
            assert_eq!(hits.load(Ordering::SeqCst), 0);

            let off = Env::new(None, vec![attachment("a.docx", DOCX, b"PK")], MB, Duration::from_secs(5));
            assert_eq!(off.get(42, 0, true).await.0, StatusCode::NOT_FOUND);
        }
    }

    /// DEMO_MODE: the guard refuses every class of route the demo closes,
    /// lets the listed ones through (to the usual sign-in check here), caps
    /// bodies and counts changes, and the pages may be framed.
    mod demo_mode {
        use super::*;

        fn demo_app(static_dir: &str, tweak: impl FnOnce(&mut crate::config::DemoConfig)) -> Router {
            let mut config = (*test_config(static_dir)).clone();
            config.imap_host = Some("imap.example.com".into());
            config.demo = crate::config::DemoConfig {
                mode: true,
                user: Some("alex@example.com".into()),
                password: Some("demo".into()),
                frame_ancestors: "https://docs.example.com".into(),
                ..Default::default()
            };
            tweak(&mut config.demo);
            config.apply_demo_mode();
            assert!(config.check_demo().is_ok());
            create_router(AppServices { config: Arc::new(config), ..test_services(static_dir) })
        }

        async fn send(app: &Router, method: &str, uri: &str, body: Vec<u8>) -> (StatusCode, serde_json::Value, axum::http::HeaderMap) {
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            let (status, headers) = (res.status(), res.headers().clone());
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null), headers)
        }

        fn code(v: &serde_json::Value) -> &str {
            v["error"]["code"].as_str().unwrap_or("")
        }

        #[tokio::test]
        async fn only_the_seed_uploads_files() {
            let dir = setup_static_dir();
            let app = demo_app(dir.path().to_str().unwrap(), |_| {});
            let (status, body, _) = send(&app, "POST", "/api/files", b"x".to_vec()).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_MODE"));
            // DEMO_SEEDING (demo.sh seed): through the guard, to the session check.
            let app = demo_app(dir.path().to_str().unwrap(), |d| d.seeding = true);
            let (status, _, _) = send(&app, "POST", "/api/files", vec![b'x'; 64 * 1024]).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let (status, body, _) = send(&app, "PUT", "/api/files/1/content", b"x".to_vec()).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_MODE"), "only uploads");
        }

        #[tokio::test]
        async fn refuses_uploads_imports_other_servers_and_account_changes() {
            let dir = setup_static_dir();
            let app = demo_app(dir.path().to_str().unwrap(), |_| {});
            let refused = [
                // Files and data in
                ("POST", "/api/drafts/0b7c3c1e-1111-4222-8333-444455556666/attachments"),
                ("POST", "/api/contacts/import"),
                ("POST", "/api/calendar/events/import-ics"),
                ("POST", "/api/pgp/keys"),
                ("POST", "/share-target"),
                ("GET", "/share-target"),
                ("POST", "/api/files"),
                ("PUT", "/api/files/1/content"),
                ("POST", "/api/files/trash/empty"),
                ("POST", "/api/messages/INBOX/1/attachments/0/save-to-files"),
                // Other accounts, import, sending through other servers, OAuth
                ("POST", "/api/fetch-accounts"),
                ("POST", "/api/fetch-accounts/1/import/start"),
                ("POST", "/api/fetch-accounts/1/import/source-cleanup/start"),
                ("POST", "/api/fetch-accounts/oauth/microsoft/start"),
                ("GET", "/api/fetch-accounts/autoconfig?email=a@example.com"),
                ("GET", "/api/fetch-accounts/oauth/microsoft/callback"),
                ("PUT", "/api/identities/1/smtp"),
                ("POST", "/api/identities/smtp/test"),
                ("GET", "/api/calendar/google/connect"),
                ("GET", "/api/calendar/google/callback"),
                ("GET", "/api/pgp/wkd?email=a@example.com"),
                ("GET", "/api/img/u/1/s/x"),
                ("GET", "/api/avatars?emails=a@example.com"),
                ("GET", "/api/avatars/img/0123"),
                ("POST", "/api/messages/INBOX/1/unsubscribe"),
                // The account itself
                ("POST", "/api/auth/password"),
                ("POST", "/api/auth/sessions/sign-out-others"),
                ("DELETE", "/api/auth/sessions/abc"),
                ("GET", "/api/auth/sessions"),
                ("POST", "/api/mfa/totp/setup"),
                ("POST", "/api/mfa/passkey/register/begin"),
                ("POST", "/api/auth/mfa/passkey/login/begin"),
                ("POST", "/api/tokens"),
                ("GET", "/api/tokens"),
                ("GET", "/api/admin/users"),
                ("POST", "/api/admin/users"),
                ("POST", "/api/admin/users/a/export"),
                ("POST", "/api/admin/users/a/delete"),
                // Push
                ("GET", "/api/push/key"),
                ("POST", "/api/push/subscribe"),
                ("POST", "/api/push/native"),
                ("GET", "/api/push/devices"),
                // Heavy or unknown
                ("POST", "/api/search/rebuild"),
                ("POST", "/api/status/reclaim"),
                ("POST", "/api/some/route/added/later"),
                // Chat: uploads, new chats, joining and leaving, turning it off
                ("POST", "/api/chat/rooms/!r:chat.internal/attachments"),
                ("POST", "/api/chat/direct"),
                ("POST", "/api/chat/new"),
                ("POST", "/api/chat/people"),
                ("POST", "/api/chat/address"),
                ("POST", "/api/chat/address/join"),
                ("GET", "/api/chat/bridges/whatsapp/capabilities"),
                ("POST", "/api/chat/bridges/whatsapp/people"),
                ("POST", "/api/chat/bridges/whatsapp/chats"),
                ("POST", "/api/chat/rooms/!r:chat.internal/join"),
                ("POST", "/api/chat/rooms/!r:chat.internal/leave"),
                ("DELETE", "/api/chat/connect"),
                ("POST", "/api/chat/crypto/recover"),
                // Chat: an external Matrix account, bridges, other homeservers, agents
                ("POST", "/api/chat/connect/password"),
                ("POST", "/api/chat/connect/discover"),
                ("POST", "/api/chat/connect/oauth/start"),
                ("GET", "/api/chat/connect/oauth/callback?state=x"),
                ("POST", "/api/chat/connect/device-code"),
                ("GET", "/api/chat/connect/device-code"),
                ("DELETE", "/api/chat/connect/external"),
                ("GET", "/api/chat/bridges"),
                ("POST", "/api/chat/bridges/whatsapp/login"),
                ("POST", "/api/chat/bridges/whatsapp/login/l1/input"),
                ("DELETE", "/api/chat/bridges/whatsapp/logins/u1"),
                ("GET", "/api/chat/avatar?mxc=mxc%3A%2F%2Fmatrix.example.org%2Fabc"),
                ("POST", "/api/mcp"),
            ];
            for (method, uri) in refused {
                let (status, body, _) = send(&app, method, uri, b"{}".to_vec()).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_MODE"), "{method} {uri}");
            }
            // Allowed changes and reads reach the route (here: not signed in).
            for (method, uri) in [
                ("POST", "/api/search"),
                ("POST", "/api/drafts/0b7c3c1e-1111-4222-8333-444455556666"),
                ("POST", "/api/messages/send"),
                ("PATCH", "/api/messages/INBOX/1/flags"),
                ("POST", "/api/calendar/events"),
                ("GET", "/api/folders"),
                ("GET", "/api/auth/session"),
            ] {
                let (status, body, _) = send(&app, method, uri, b"{}".to_vec()).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}: {body}");
            }
            // A custom-emoji reaction is a picture: refused; an emoji is not.
            let (status, body, _) = send(&app, "POST", "/api/chat/rooms/!r/events/$e/reactions", br#"{"key":"mxc://matrix.example.org/x"}"#.to_vec()).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_MODE"));
            // Chat in the joined rooms reaches the routes (with the matrix
            // feature; without it there are none, but the demo does not refuse).
            for (method, uri, body) in [
                ("POST", "/api/chat/rooms/!r/messages", r#"{"body":"hi"}"#),
                ("PUT", "/api/chat/rooms/!r/events/$e", r#"{"body":"hi"}"#),
                ("POST", "/api/chat/rooms/!r/events/$e/reactions", r#"{"key":"👍"}"#),
                ("POST", "/api/chat/rooms/!r/read", r#"{"event_id":"$e"}"#),
                ("GET", "/api/chat/rooms", ""),
            ] {
                let (status, body, _) = send(&app, method, uri, body.as_bytes().to_vec()).await;
                assert_ne!(code(&body), "DEMO_MODE", "{method} {uri}: {status} {body}");
                #[cfg(feature = "matrix")]
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}: {body}");
            }
        }

        #[tokio::test]
        async fn caps_bodies_and_counts_changes_per_client() {
            let dir = setup_static_dir();
            let app = demo_app(dir.path().to_str().unwrap(), |d| {
                d.sends_per_hour = 1;
                d.searches_per_minute = 2;
            });
            // A message or any body over DEMO_MAX_BODY_KB (32).
            let (status, body, _) = send(&app, "POST", "/api/drafts/x", vec![b' '; 33 * 1024]).await;
            assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "DEMO_LIMIT"));
            let (status, _, _) = send(&app, "POST", "/api/filters", vec![b' '; 33 * 1024]).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
            let (status, _, _) = send(&app, "POST", "/api/filters", vec![b' '; 20 * 1024]).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "under the cap: on to the route");

            // Text fields: 1 KB, bodies 8 KB.
            let long = |n: usize| "x".repeat(n);
            let (status, body, _) = send(&app, "POST", "/api/contacts", serde_json::json!({"email": "a@example.com", "name": long(1025)}).to_string().into_bytes()).await;
            assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "DEMO_LIMIT"));
            let (status, _, _) = send(&app, "POST", "/api/templates", serde_json::json!({"name": "t", "body_html": long(8000)}).to_string().into_bytes()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "a body may be longer");
            let (status, _, _) = send(&app, "POST", "/api/templates", serde_json::json!({"name": "t", "body_html": long(9000)}).to_string().into_bytes()).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
            let (status, _, _) = send(&app, "POST", "/api/filters", serde_json::json!({"conditions": [{"value": long(2000)}]}).to_string().into_bytes()).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "nested values count too");

            assert_eq!(send(&app, "POST", "/api/messages/send", b"{}".to_vec()).await.0, StatusCode::UNAUTHORIZED);
            let (status, body, headers) = send(&app, "POST", "/api/outbox", b"{}".to_vec()).await;
            assert_eq!((status, code(&body)), (StatusCode::TOO_MANY_REQUESTS, "DEMO_LIMIT"), "send later counts as a send");
            assert!(headers.contains_key("retry-after"));

            assert_eq!(send(&app, "POST", "/api/search", b"{}".to_vec()).await.0, StatusCode::UNAUTHORIZED);
            assert_eq!(send(&app, "POST", "/api/search", b"{}".to_vec()).await.0, StatusCode::UNAUTHORIZED);
            assert_eq!(send(&app, "POST", "/api/search", b"{}".to_vec()).await.0, StatusCode::TOO_MANY_REQUESTS);
        }

        #[tokio::test]
        async fn pages_may_be_framed_by_the_configured_origins_only() {
            let hash = "'sha256-2H6XR+xYS1CsAMWj+sn23bMF8lbAlvyIvu21PCncwqY='";
            let dir = setup_static_dir();
            fs::write(dir.path().join("csp-hashes.json"), format!(r#"{{"script-src": ["{hash}"]}}"#)).unwrap();
            let app = demo_app(dir.path().to_str().unwrap(), |_| {});
            let (_, _, headers) = send(&app, "GET", "/", vec![]).await;
            let csp = headers["content-security-policy"].to_str().unwrap();
            assert!(csp.contains("frame-ancestors 'self' https://docs.example.com"), "{csp}");
            assert!(!csp.contains("frame-ancestors 'none'") && csp.contains("script-src 'self'"), "{csp}");
            assert!(!headers.contains_key("x-frame-options"));

            // Without the hash file the pages still get the frame directive.
            let bare = setup_static_dir();
            let app = demo_app(bare.path().to_str().unwrap(), |d| d.frame_ancestors.clear());
            let (_, _, headers) = send(&app, "GET", "/", vec![]).await;
            assert_eq!(headers["content-security-policy"], "frame-ancestors 'self'");
            assert!(!headers.contains_key("x-frame-options"), "the demo's CSP decides");

            // /demo opens the start page, which signs in by itself.
            let (status, _, headers) = send(&app, "GET", "/demo", vec![]).await;
            assert!(status.is_redirection());
            assert_eq!(headers["location"], "/");
        }

        /// A demo app whose account database lives in `data`.
        fn demo_app_with_data(static_dir: &str, data: &str) -> (Router, Arc<crate::db::pool::DbPoolManager>, String) {
            let mut config = (*test_config(static_dir)).clone();
            config.imap_host = Some("imap.example.com".into());
            config.data_dir = data.to_string();
            config.demo = crate::config::DemoConfig {
                mode: true,
                user: Some("alex@example.com".into()),
                password: Some("demo".into()),
                ..Default::default()
            };
            config.apply_demo_mode();
            let pool = test_db_pool_manager(data);
            let hash = config.user_hash("alex@example.com");
            crate::auth::user_data::provision_user_data(data, &hash).unwrap();
            let app = create_router(AppServices { config: Arc::new(config), db_pool_manager: pool.clone(), ..test_services(static_dir) });
            (app, pool, hash)
        }

        #[tokio::test]
        async fn tables_visitors_fill_are_capped() {
            let dir = setup_static_dir();
            let data = TempDir::new().unwrap();
            let (app, pool, hash) = demo_app_with_data(dir.path().to_str().unwrap(), data.path().to_str().unwrap());
            let rule = serde_json::json!({"name": "r", "conditions": [], "actions": []}).to_string().into_bytes();
            assert_eq!(send(&app, "POST", "/api/filters", rule.clone()).await.0, StatusCode::UNAUTHORIZED, "room left: on to the route");
            crate::db::pool::with_user_db(&pool, &hash, |c| {
                for i in 0..20 {
                    c.execute("INSERT INTO filter_rules (id, name, action_type) VALUES (?1, 'r', 'mark_read')", [format!("f{i}")]).map_err(|e| e.to_string())?;
                }
                Ok(())
            })
            .await
            .unwrap();
            let (status, body, _) = send(&app, "POST", "/api/filters", rule).await;
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_LIMIT"), "{body}");
            assert_eq!(send(&app, "POST", "/api/contacts", b"{}".to_vec()).await.0, StatusCode::UNAUTHORIZED, "other tables have their own cap");
        }

        #[tokio::test]
        async fn the_identity_keeps_its_name_and_address() {
            let dir = setup_static_dir();
            let data = TempDir::new().unwrap();
            let (app, pool, hash) = demo_app_with_data(dir.path().to_str().unwrap(), data.path().to_str().unwrap());
            let id = crate::db::pool::with_user_db(&pool, &hash, |c| {
                crate::db::identities::create_identity(
                    c,
                    &crate::db::identities::CreateIdentity { display_name: "Alex Morgan".into(), email: "alex@example.com".into(), signature_html: String::new(), is_default: true },
                )
            })
            .await
            .unwrap()
            .id;
            let uri = format!("/api/identities/{id}");
            for change in [serde_json::json!({"display_name": "Someone Else"}), serde_json::json!({"email": "x@example.com"})] {
                let (status, body, _) = send(&app, "PUT", &uri, change.to_string().into_bytes()).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_MODE"), "{change}");
            }
            // The same name and address (as the editor sends them) and a new signature pass.
            let same = serde_json::json!({"display_name": "Alex Morgan", "email": "alex@example.com", "signature_html": "<p>Hi</p>"});
            assert_eq!(send(&app, "PUT", &uri, same.to_string().into_bytes()).await.0, StatusCode::UNAUTHORIZED);
            // No new identities, none deleted, no password sign-in.
            for (method, uri) in [("POST", "/api/identities"), ("DELETE", uri.as_str()), ("POST", "/api/auth/login")] {
                let (status, body, _) = send(&app, method, uri, b"{}".to_vec()).await;
                assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_MODE"), "{method} {uri}");
            }
        }

        #[tokio::test]
        async fn the_example_accounts_are_listed_but_nothing_else_about_them() {
            let dir = setup_static_dir();
            let data = TempDir::new().unwrap();
            let data_dir = data.path().to_str().unwrap();
            let store = test_store();
            let (b, a, t) = setup_test_account(&store, "alex@example.com");
            let mut config = (*test_config(dir.path().to_str().unwrap())).clone();
            config.imap_host = Some("imap.example.com".into());
            config.data_dir = data_dir.to_string();
            config.demo = crate::config::DemoConfig { mode: true, user: Some("alex@example.com".into()), password: Some("demo".into()), ..Default::default() };
            config.apply_demo_mode();
            let pool = test_db_pool_manager(data_dir);
            let hash = crate::auth::user_data::hash_email("alex@example.com");
            provision_user_db(data_dir, &hash);
            let examples = crate::demo::DemoAccount::parse_list("Gmail|alex.morgan@gmail.example|google|imap.gmail.example").unwrap();
            crate::db::pool::with_user_db(&pool, &hash, move |c| crate::demo::add_example_accounts(c, &examples, "alex@example.com", "Alex Morgan", 1))
                .await
                .unwrap();
            // No fetch service: the feature is off in the demo.
            let app = create_router(AppServices { config: Arc::new(config), store: store.clone(), db_pool_manager: pool, fetch: None, ..test_services(data_dir) });
            let get = |uri: &str| {
                let mut req = Request::builder().uri(uri);
                for (name, value) in auth_headers(&b, &a, &t) {
                    req = req.header(name, value);
                }
                app.clone().oneshot(req.body(Body::empty()).unwrap())
            };
            let res = get("/api/fetch-accounts").await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let body: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let accounts = body["accounts"].as_array().unwrap();
            assert_eq!(accounts.len(), 1, "{body}");
            assert_eq!((&accounts[0]["name"], &accounts[0]["auth"], &accounts[0]["enabled"]), (&serde_json::json!("Gmail"), &serde_json::json!("google"), &serde_json::json!(false)));
            assert!(accounts[0]["last_error"].is_null() && body["oauth"].as_array().unwrap().is_empty());
            // Looking things up on other servers, or an account's import, stays refused.
            for uri in ["/api/fetch-accounts/autoconfig?email=a@example.org", "/api/fetch-accounts/1/import"] {
                let res = get(uri).await.unwrap();
                assert_eq!(res.status(), StatusCode::FORBIDDEN, "{uri}");
            }
        }

        #[tokio::test]
        async fn forwarding_filters_are_refused() {
            let dir = setup_static_dir();
            let store = test_store();
            let (b, a, t) = setup_test_account(&store, "alex@example.com");
            let mut config = (*test_config(dir.path().to_str().unwrap())).clone();
            config.imap_host = Some("imap.example.com".into());
            config.demo = crate::config::DemoConfig { mode: true, user: Some("alex@example.com".into()), password: Some("demo".into()), ..Default::default() };
            config.apply_demo_mode();
            let app = create_router(AppServices { config: Arc::new(config), store: store.clone(), ..test_services(dir.path().to_str().unwrap()) });
            let rule = serde_json::json!({
                "name": "loop", "conditions": [{"field": "from", "op": "contains", "value": "a"}],
                "actions": [{"action_type": "forward", "action_value": "alex@example.com"}]
            });
            let mut req = Request::builder()
                .method("POST")
                .uri("/api/filters")
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json");
            for (name, value) in auth_headers(&b, &a, &t) {
                req = req.header(name, value);
            }
            let res = app.clone().oneshot(req.body(Body::from(rule.to_string())).unwrap()).await.unwrap();
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
            assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "DEMO_MODE"), "{body}");
        }

        #[tokio::test]
        async fn the_privacy_page_is_the_demos() {
            let dir = setup_static_dir();
            fs::write(dir.path().join("privacy.html"), "private installation").unwrap();
            let app = demo_app(dir.path().to_str().unwrap(), |_| {});
            let req = Request::builder().uri("/privacy.html").body(Body::empty()).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let csp = res.headers()["content-security-policy"].to_str().unwrap().to_string();
            assert!(csp.contains("default-src 'none'") && csp.contains("frame-ancestors 'self' https://docs.example.com"), "{csp}");
            let html = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
            assert!(html.contains("Privacy in the Rave demo") && html.contains("visible to the other visitors"));
        }

        #[tokio::test]
        async fn health_says_demo_and_drops_what_the_demo_refuses() {
            let dir = setup_static_dir();
            let app = demo_app(dir.path().to_str().unwrap(), |_| {});
            let (_, body, _) = send(&app, "GET", "/api/health", vec![]).await;
            let caps: Vec<&str> = body["capabilities"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
            assert!(caps.contains(&"demo"), "{caps:?}");
            for gone in ["pgp", "identity_smtp", "fetch_accounts", "admin", "password_change", "native_push", "image_proxy"] {
                assert!(!caps.contains(&gone), "{gone} in {caps:?}");
            }
            assert!(caps.contains(&"smtp_default"), "sending works (into the sink)");

            // Outside the demo: no capability, and no demo sign-in.
            let app = create_router(test_services(dir.path().to_str().unwrap()));
            let (_, body, _) = send(&app, "GET", "/api/health", vec![]).await;
            assert!(!body["capabilities"].as_array().unwrap().iter().any(|c| c == "demo"));
            let (status, _, _) = send(&app, "POST", "/api/auth/demo", b"{}".to_vec()).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
    }

mod asset_links;

mod mcp;
mod mcp_oauth;

mod tasks;

mod custom_server;

mod second_factor;

mod first_run;

mod sign_in_security;

mod sign_in_sync;

mod webhooks;

mod files;

mod files_immich;
mod webdav;

mod files_import;
mod files_share;
mod notebook;
mod notebook_capture;

mod search_all;

mod mute_follow_up;

mod auto_empty;

mod contacts;

mod remote_images;

mod pgp_cache;

mod bulk_jobs;

mod filter_suggestions;

mod mbox_export;

#[cfg(feature = "matrix")]
mod chat_search;

#[cfg(feature = "matrix")]
mod chat_state;
