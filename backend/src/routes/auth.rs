use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use crate::auth::imap_auth::{self, AuthResult};
use crate::auth::password_change;
use crate::auth::session::{AuthMethod, ServerEndpoint, SessionState, SessionStore};
use crate::auth::user_data;
use crate::config::AppConfig;
use crate::db;
use crate::mfa::crypto::MfaCrypto;
use crate::mfa::totp;
use crate::routes::AppServices;
use crate::routes::mfa::PasskeyCheck;
use crate::users::login_case::{self, ResolveError, Resolution, Scope};

pub const BROWSER_COOKIE: &str = "rav_browser";

/// JSON body expected on `POST /api/auth/login`.
#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub remember: bool,
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub imap_tls: Option<bool>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_tls: Option<bool>,
    pub browser_id: Option<String>,
    /// 6-digit TOTP code. Required when TOTP is enrolled for this account
    /// (unless a second-factor passkey answers instead).
    pub totp_code: Option<String>,
    /// A second-factor passkey's answer to the challenge of the
    /// `mfa_required` response (`routes::mfa::SecondFactorAssertion`).
    #[serde(default)]
    pub passkey_assertion: Option<crate::routes::mfa::SecondFactorAssertion>,
}

impl LoginRequest {
    /// Returns true if the request contains any mail server override fields.
    /// Used to reject client-supplied server config when custom servers are disabled.
    fn has_server_config(&self) -> bool {
        self.imap_host.is_some()
            || self.imap_port.is_some()
            || self.imap_tls.is_some()
            || self.smtp_host.is_some()
            || self.smtp_port.is_some()
            || self.smtp_tls.is_some()
    }
}

/// Resolved mail server configuration for a login attempt.
/// Either sourced entirely from app config (locked mode) or merged from
/// request overrides and app config defaults (custom mode).
#[derive(Debug)]
struct EffectiveServerConfig {
    imap_host: String,
    imap_port: u16,
    imap_tls: bool,
    smtp_host: String,
    smtp_port: u16,
    smtp_tls: bool,
}

impl EffectiveServerConfig {
    fn build(request: &LoginRequest, config: &AppConfig) -> Result<Self, (StatusCode, String)> {
        if !config.allow_custom_mail_servers {
            if request.has_server_config() {
                return Err((
                    StatusCode::FORBIDDEN,
                    "Custom mail server configuration is not allowed. \
                     Provide only email and password."
                        .to_string(),
                ));
            }

            let imap_host = config.imap_host.clone().ok_or_else(|| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Server not configured with default IMAP host".to_string(),
                )
            })?;

            let smtp_host = config
                .smtp_host
                .clone()
                .unwrap_or_else(|| imap_host.clone());

            Ok(Self {
                imap_host,
                imap_port: config.imap_port,
                imap_tls: config.tls_enabled,
                smtp_host,
                smtp_port: config.smtp_port,
                smtp_tls: config.tls_enabled,
            })
        } else {
            let imap_host = request
                .imap_host
                .clone()
                .or_else(|| config.imap_host.clone())
                .ok_or_else(|| {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        "IMAP server not configured".to_string(),
                    )
                })?;

            let smtp_host = request
                .smtp_host
                .clone()
                .or_else(|| config.smtp_host.clone())
                .unwrap_or_else(|| imap_host.clone());

            Ok(Self {
                imap_host,
                imap_port: request.imap_port.unwrap_or(config.imap_port),
                imap_tls: request.imap_tls.unwrap_or(config.tls_enabled),
                smtp_host,
                smtp_port: request.smtp_port.unwrap_or(config.smtp_port),
                smtp_tls: request.smtp_tls.unwrap_or(config.tls_enabled),
            })
        }
    }
}

fn browser_cookie(browser_id: &str, max_age_secs: u64, secure: bool) -> String {
    let secure_flag = if secure { " Secure;" } else { "" };
    format!(
        "{}={};{} SameSite=Strict; Path=/; Max-Age={}",
        BROWSER_COOKIE, browser_id, secure_flag, max_age_secs
    )
}

fn account_session_cookie(account_id: &str, token: &str, max_age_secs: u64, secure: bool) -> String {
    let secure_flag = if secure { " Secure;" } else { "" };
    format!(
        "rav_session_{}={};{} HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
        account_id, token, secure_flag, max_age_secs
    )
}

fn clearing_browser_cookie(secure: bool) -> String {
    let secure_flag = if secure { " Secure;" } else { "" };
    format!(
        "{}=;{} HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
        BROWSER_COOKIE, secure_flag
    )
}

fn clearing_account_cookie(account_id: &str, secure: bool) -> String {
    let secure_flag = if secure { " Secure;" } else { "" };
    format!(
        "rav_session_{}=;{} HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
        account_id, secure_flag
    )
}

fn extract_browser_id(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|cookie| {
            for segment in cookie.split(';') {
                let trimmed = segment.trim();
                if let Some(id) = trimmed.strip_prefix("rav_browser=") {
                    let id = id.trim();
                    if SessionStore::valid_browser_id(id) {
                        return Some(id.to_string());
                    }
                }
            }
            None
        })
}

fn extract_session_cookies(headers: &axum::http::HeaderMap) -> Vec<(String, String)> {
    let prefix = "rav_session_";
    let mut sessions = Vec::new();
    
    for cookie in headers.get_all("cookie").iter().filter_map(|v| v.to_str().ok()) {
        for segment in cookie.split(';') {
            let trimmed = segment.trim();
            if let Some(rest) = trimmed.strip_prefix(prefix)
                && let Some(eq_pos) = rest.find('=')
            {
                let account_id = &rest[..eq_pos];
                let token = &rest[eq_pos + 1..];
                if !account_id.is_empty() && !token.is_empty() {
                    sessions.push((account_id.to_string(), token.to_string()));
                }
            }
        }
    }
    sessions
}

/// `POST /api/auth/login`
///
/// Validates the user's credentials against the configured IMAP server.
/// With two-step verification (TOTP, second-factor passkeys or both) the
/// request must also carry `totp_code` or `passkey_assertion`; without one
/// the answer is `{"mfa_required": true, "mfa_type", "mfa_methods",
/// "passkey"?}` (the passkey challenge when one is enrolled), given before
/// IMAP is tried so it does not confirm whether the password is correct.
///
/// The two-step state is read from the data directory the login resolves to
/// (`users::login_case`): the same for every spelling of the login, and one
/// bound to the mail server for a custom server. With a user directory only
/// the logins it lists may sign in (`users::listing`). Any error reading that
/// state refuses the sign-in (503) rather than skipping the second step.
///
/// What the answer before the password tells: whether the login has two-step
/// verification, which kinds, and (with a second-factor passkey) the
/// credential ids in the challenge. A login without it, or unknown, gets no
/// challenge: its answer is the one a wrong password gets.
///
/// On success, creates a session, provisions the user's data directory,
/// and returns session cookies.
/// Outcome of the pre-IMAP two-step gate check in `login`.
enum MfaGate {
    /// No MFA to enforce (unenrolled, or the user directory doesn't exist yet) - proceed with the normal flow.
    Skip,
    PasskeyOnly,
    /// Two-step verification is on and no answer the account can use was sent.
    NeedsFactor { totp: bool, keys: Vec<(String, String)> },
    LockedOut,
    SecretMissing,
    Ready { secret: String, code: String },
    Passkey(crate::routes::mfa::SecondFactorAssertion),
}

/// 503 for a sign-in whose checks could not be made: never let through.
fn sign_in_unavailable() -> Response {
    json_error(StatusCode::SERVICE_UNAVAILABLE, "SERVICE_UNAVAILABLE", "Signing in is not possible right now; try again later")
}

/// Count a failed step against `source` only (see `mfa::totp::record_source_failure`).
async fn count_source_failure(db_pool_manager: &Arc<db::pool::DbPoolManager>, user_hash: &str, source: &str) {
    let source = source.to_string();
    if let Err(e) =
        db::pool::with_user_db(db_pool_manager, user_hash, move |conn| totp::record_source_failure(conn, &source)).await
    {
        tracing::error!(error = %e, "Could not count a failed sign-in step");
    }
}

pub async fn login(
    services: AppServices,
    super::sessions::Client { addr: client_ip, info: client }: super::sessions::Client,
    super::SecureCookies(secure): super::SecureCookies,
    Json(mut body): Json<LoginRequest>,
) -> Response {
    // A browser id that is not one of ours is dropped (a new one is made):
    // it becomes a key in the session store and goes back in Set-Cookie.
    body.browser_id = body.browser_id.filter(|id| SessionStore::valid_browser_id(id));
    let (config, transport, mfa_crypto, db_pool_manager) = (
        services.config.clone(),
        services.transport.clone(),
        services.mfa_crypto.clone(),
        services.db_pool_manager.clone(),
    );
    // The login as typed, without the spaces around it: the one sent to the
    // mail server and keyed by everywhere below.
    body.email = body.email.trim().to_string();
    if body.email.is_empty() || body.password.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            [("content-type", "application/json")],
            serde_json::json!({
                "error": {
                    "code": crate::error::codes::CREDENTIALS_REQUIRED,
                    "message": "Email and password are required",
                    "status": 400
                }
            })
            .to_string(),
        )
            .into_response();
    }

    let server = match EffectiveServerConfig::build(&body, &config) {
        Ok(s) => s,
        Err((status, msg)) => return server_config_error(status, msg),
    };
    if config.login_require_address && !login_case::is_address(&body.email) {
        log_failed_login(client_ip, &body.email, "not_an_address");
        return json_error(StatusCode::BAD_REQUEST, crate::error::codes::LOGIN_NOT_ADDRESS, "Sign in with your full email address");
    }
    let scope = Scope::for_server(&config, &server.imap_host, server.imap_port, server.imap_tls);
    // The password goes to that server: not in the clear to one the
    // operator did not configure, unless allowed.
    if scope != Scope::Configured && !server.imap_tls && !config.custom_servers_allow_plain_imap {
        return server_config_error(
            StatusCode::FORBIDDEN,
            "Only encrypted (TLS) connections can be used to another mail server".to_string(),
        );
    }

    // A user directory names who may sign in, in which spelling, and only
    // on the configured server (custom servers are refused at start with
    // a directory; this holds without that check too).
    if config.user_directory_command.is_some() {
        if scope != Scope::Configured {
            return server_config_error(
                StatusCode::FORBIDDEN,
                "Only the configured mail server can be used on this server".to_string(),
            );
        }
        match crate::users::listing::listed_login(&config, &body.email).await {
            Ok(Some(login)) => body.email = login,
            Ok(None) => {
                log_failed_login(client_ip, &body.email, "not_listed");
                return unauthorized_response();
            }
            Err(e) => {
                tracing::error!(error = %e, "Sign-in refused: the user directory could not be read");
                return sign_in_unavailable();
            }
        }
    }

    // The data directory whose two-step settings apply, before the password
    // is checked. Nothing is created here: a first sign-in's directory is
    // made only after every check passed (no pre-auth disk writes).
    let resolved = match login_case::resolve(&config, &services.server_db, &body.email, scope).await {
        Ok(r) => r,
        Err(ResolveError::Ambiguous(hashes)) => {
            tracing::error!(
                email = %body.email,
                directories = ?hashes,
                "Sign-in refused: several data directories could belong to this login, or the one found lacks the \
                 two-step verification another has. Remove or merge the extra directories under DATA_DIR."
            );
            return json_error(
                StatusCode::CONFLICT,
                crate::error::codes::ACCOUNT_NEEDS_ADMIN,
                "This account cannot sign in until an administrator has looked at it",
            );
        }
        Err(ResolveError::Failed(e)) => {
            tracing::error!(error = %e, "Sign-in refused: the data directory could not be looked up");
            return sign_in_unavailable();
        }
    };
    let user_hash = resolved.hash.clone();
    let source = totp::source_key(client_ip);
    if resolved.exists {
        // Marked deleted by a deletion or move that failed: it is still here.
        db_pool_manager.gate().recover(&user_hash);
    }

    // Check two-step verification before touching IMAP so that the "MFA
    // required" response does not confirm password validity.
    let gate = if resolved.exists {
        let result = db::pool::with_user_db(&db_pool_manager, &user_hash, {
            let mfa_crypto = mfa_crypto.clone();
            let totp_code = body.totp_code.clone();
            let assertion = body.passkey_assertion.clone();
            let source = source.clone();
            move |conn| {
                // Passkey-only accounts cannot log in with a password.
                if db::mfa::get_mfa_settings(conn)?.passkey_only {
                    return Ok(MfaGate::PasskeyOnly);
                }

                let totp_enrolled = db::mfa::is_totp_enrolled(conn)?;
                let keys = db::mfa::list_second_factor_keys_full(conn)?;
                if !totp_enrolled && keys.is_empty() {
                    return Ok(MfaGate::Skip);
                }
                let assertion = assertion.filter(|_| !keys.is_empty());
                let totp_code = totp_code.filter(|_| totp_enrolled);
                if (assertion.is_some() || totp_code.is_some()) && totp::is_locked_out_from(conn, &source)? {
                    return Ok(MfaGate::LockedOut);
                }
                if let Some(assertion) = assertion {
                    return Ok(MfaGate::Passkey(assertion));
                }
                let Some(code) = totp_code else {
                    return Ok(MfaGate::NeedsFactor { totp: totp_enrolled, keys });
                };
                match load_totp_secret(conn, &mfa_crypto) {
                    Some(secret) => Ok(MfaGate::Ready { secret, code }),
                    None => Ok(MfaGate::SecretMissing),
                }
            }
        })
        .await;
        match result {
            Ok(gate) => gate,
            Err(e) => {
                tracing::error!(error = %e, "Sign-in refused: two-step verification could not be read");
                return sign_in_unavailable();
            }
        }
    } else {
        MfaGate::Skip
    };

    match gate {
        MfaGate::PasskeyOnly => {
            log_failed_login(client_ip, &body.email, "passkey_only");
            return unauthorized_response();
        }
        MfaGate::LockedOut => {
            log_failed_login(client_ip, &body.email, "totp_locked_out");
            return unauthorized_response();
        }
        MfaGate::NeedsFactor { totp, keys } => {
            // Tell the client to ask for a second factor and re-submit: the
            // passkey (with its challenge) when one is enrolled, else TOTP.
            let keys = crate::mfa::second_factor::keys_from_rows(&keys);
            let challenge = if keys.is_empty() {
                None
            } else {
                crate::routes::mfa::sign_in_challenge(&services.passkey_service, &user_hash, &keys, &source)
            };
            let mut methods = Vec::new();
            if challenge.is_some() {
                methods.push("passkey");
            }
            if totp {
                methods.push("totp");
            }
            let Some(&first) = methods.first() else {
                // Only passkeys, and they cannot be asked for now (WebAuthn
                // not configured).
                tracing::error!(email = %body.email, "Second-factor passkeys enrolled but no challenge could be made");
                return json_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "SERVICE_UNAVAILABLE",
                    "Two-step verification with a passkey is not available right now",
                );
            };
            let mut answer = serde_json::json!({ "mfa_required": true, "mfa_type": first, "mfa_methods": methods });
            if let Some(challenge) = challenge {
                answer["passkey"] = challenge;
            }
            return (StatusCode::OK, [("content-type", "application/json")], answer.to_string()).into_response();
        }
        MfaGate::SecretMissing => {
            tracing::error!(email = %body.email, "TOTP enrolled but secret missing");
            return internal_error_response();
        }
        MfaGate::Ready { secret, code } => {
            // The password first: the code is only checked (and an
            // account-wide failure counted) once it is right.
            let imap_result = imap_auth::validate_imap_credentials(
                &server.imap_host,
                transport.imap_connect_host_for(&server.imap_host),
                server.imap_port,
                server.imap_tls,
                &body.email,
                &body.password,
                &transport.imap_connector,
            )
            .await;
            match imap_result {
                AuthResult::Success => {}
                // Not the user's fault: not counted.
                AuthResult::ServerUnreachable(e) => return server_unreachable(e),
                AuthResult::InvalidCredentials => {
                    // Anyone can send a wrong password with any code:
                    // counted for this source only.
                    count_source_failure(&db_pool_manager, &user_hash, &source).await;
                    log_failed_login(client_ip, &body.email, "invalid_credentials");
                    return unauthorized_response();
                }
            }

            // The lock is read again with the comparison (`totp::check_code`):
            // requests sent side by side all passed the check above.
            let src = source.clone();
            let verify_result =
                db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| totp::check_code(conn, &secret, &code, &src))
                    .await;

            match verify_result {
                Ok(totp::CodeCheck::Accepted) => {
                    return create_login_session(body, server, &services, &client, &resolved, AuthMethod::PasswordTotp, secure).await;
                }
                Ok(totp::CodeCheck::Rejected) => {
                    log_failed_login(client_ip, &body.email, "invalid_totp");
                    return unauthorized_response();
                }
                Ok(totp::CodeCheck::LockedOut) => {
                    log_failed_login(client_ip, &body.email, "totp_locked_out");
                    return unauthorized_response();
                }
                Err(e) => {
                    tracing::error!(error = %e, "TOTP verification error");
                    return internal_error_response();
                }
            }
        }
        MfaGate::Passkey(assertion) => {
            // The answer first (its challenge is used up whatever follows),
            // then the password; a failure of either gets the same answer.
            // An unknown or expired challenge (or one made for another
            // account) is not a failed answer and is not counted.
            let verified = match crate::routes::mfa::check_second_factor(
                &services.passkey_service,
                &user_hash,
                crate::mfa::second_factor::Purpose::SignIn,
                assertion,
            ) {
                PasskeyCheck::Verified(v) => v,
                PasskeyCheck::Unknown => {
                    log_failed_login(client_ip, &body.email, "unknown_passkey_challenge");
                    return unauthorized_response();
                }
                PasskeyCheck::Rejected => {
                    count_source_failure(&db_pool_manager, &user_hash, &source).await;
                    log_failed_login(client_ip, &body.email, "invalid_passkey");
                    return unauthorized_response();
                }
            };
            let imap_result = imap_auth::validate_imap_credentials(
                &server.imap_host,
                transport.imap_connect_host_for(&server.imap_host),
                server.imap_port,
                server.imap_tls,
                &body.email,
                &body.password,
                &transport.imap_connector,
            )
            .await;
            match imap_result {
                AuthResult::Success => {}
                AuthResult::ServerUnreachable(e) => return server_unreachable(e),
                AuthResult::InvalidCredentials => {
                    count_source_failure(&db_pool_manager, &user_hash, &source).await;
                    log_failed_login(client_ip, &body.email, "invalid_credentials");
                    return unauthorized_response();
                }
            }
            return match crate::routes::mfa::settle_second_factor(&db_pool_manager, &user_hash, verified, &source).await {
                Ok(true) => create_login_session(body, server, &services, &client, &resolved, AuthMethod::PasswordPasskey, secure).await,
                Ok(false) => {
                    log_failed_login(client_ip, &body.email, "invalid_passkey");
                    unauthorized_response()
                }
                Err(e) => {
                    tracing::error!(error = %e, "Second-factor passkey verification error");
                    internal_error_response()
                }
            };
        }
        MfaGate::Skip => {}
    }

    let result = imap_auth::validate_imap_credentials(
        &server.imap_host,
        transport.imap_connect_host_for(&server.imap_host),
        server.imap_port,
        server.imap_tls,
        &body.email,
        &body.password,
        &transport.imap_connector,
    )
    .await;

    match result {
        AuthResult::Success => create_login_session(body, server, &services, &client, &resolved, AuthMethod::Password, secure).await,
        AuthResult::InvalidCredentials => {
            log_failed_login(client_ip, &body.email, "invalid_credentials");
            unauthorized_response()
        }
        AuthResult::ServerUnreachable(e) => server_unreachable(e),
    }
}

/// Decrypts and returns the plaintext TOTP secret for a user, or `None` if unavailable.
pub(crate) fn load_totp_secret(conn: &rusqlite::Connection, mfa_crypto: &MfaCrypto) -> Option<String> {
    let (enc, nonce) = db::mfa::get_totp_secret(conn).ok()??;
    let plaintext = mfa_crypto.decrypt(&enc, &nonce).ok()?;
    String::from_utf8(plaintext).ok()
}

/// Log a rejected login with the client IP, so tools like fail2ban can ban
/// brute-force sources. `client_ip` must come first after the message: with
/// JSON logging that gives a stable `"message":"Login failed","client_ip":"…"`
/// prefix to match on.
fn log_failed_login(client_ip: IpAddr, email: &str, reason: &str) {
    tracing::warn!(client_ip = %client_ip, email = %email, reason = reason, "Login failed");
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [("content-type", "application/json")],
        serde_json::json!({
            "error": {
                "code": crate::error::codes::INVALID_CREDENTIALS,
                "message": "Invalid credentials",
                "status": 401
            }
        })
        .to_string(),
    )
        .into_response()
}

fn internal_error_response() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [("content-type", "application/json")],
        serde_json::json!({
            "error": {
                "code": "INTERNAL_ERROR",
                "message": "An internal error occurred",
                "status": 500
            }
        })
        .to_string(),
    )
        .into_response()
}

/// The mail server could not be reached to check the password (503).
fn server_unreachable(e: crate::error::ConnectError) -> Response {
    json_error(StatusCode::SERVICE_UNAVAILABLE, e.code(), &e.to_string())
}

fn server_config_error(status: StatusCode, msg: String) -> Response {
    let code = match status {
        StatusCode::FORBIDDEN => "FORBIDDEN",
        StatusCode::SERVICE_UNAVAILABLE => "SERVICE_UNAVAILABLE",
        _ => "ERROR",
    };
    (
        status,
        [("content-type", "application/json")],
        serde_json::json!({
            "error": {
                "code": code,
                "message": msg,
                "status": status.as_u16()
            }
        })
        .to_string(),
    )
        .into_response()
}

/// Creates a session and returns the login response with cookies.
/// Called after all auth factors have been verified. Provisions the user data
/// directory here (not before auth) to avoid pre-auth disk writes.
async fn create_login_session(
    body: LoginRequest,
    server: EffectiveServerConfig,
    services: &AppServices,
    client: &super::sessions::ClientInfo,
    resolved: &Resolution,
    method: AuthMethod,
    secure: bool,
) -> Response {
    let AppServices { store, config, db_pool_manager, server_db, .. } = services;
    // Disabled by an administrator (the server database decides, also when
    // the mail server would let them in). Checked only after the password,
    // so this answer does not tell a guesser that the login exists.
    if db_pool_manager.flags().is_disabled(&body.email) {
        tracing::warn!(email = %body.email, "Login refused: account disabled");
        return json_error(StatusCode::FORBIDDEN, crate::error::codes::ACCOUNT_DISABLED, "This account is disabled");
    }
    // The person's data directory (`users::login_case`), with LOGIN_CASE=lower
    // one found under another spelling moved into place first.
    let ctx = crate::users::shutdown::UserServices::from_app(services);
    let user_hash = match login_case::settle(&ctx, config, &body.email, resolved).await {
        Ok(h) => h,
        Err(e) => {
            tracing::error!(error = %e, "Could not move the user's data directory to the lower-case login");
            return internal_error_response();
        }
    };
    // Shut down by an administrator: signing in opens the user again, but not
    // while their data is being deleted.
    if !db_pool_manager.gate().reopen(&user_hash) {
        return server_config_error(StatusCode::SERVICE_UNAVAILABLE, "This account is being removed".to_string());
    }
    // Chat stopped by a shutdown (or not started at boot) starts again.
    #[cfg(feature = "matrix")]
    if let Some(m) = crate::matrix::global() {
        m.resume(&user_hash);
    }
    if !resolved.exists
        && let Err(e) = login_case::claim_new_dir(server_db, &resolved.scope, &user_hash).await
    {
        tracing::error!(error = %e, "Sign-in refused: the new data directory could not be recorded");
        return sign_in_unavailable();
    }
    if let Err(e) = user_data::provision_user_data(&config.data_dir, &user_hash) {
        tracing::error!(error = %e, "failed to provision user data directory");
        return internal_error_response();
    }

    if let Some(ref browser_id) = body.browser_id {
        let existing_accounts = store.get_browser_accounts(browser_id);
        let duplicate = existing_accounts
            .iter()
            .find(|a| (a.email == body.email || a.user_hash == user_hash) && a.imap_host == server.imap_host);

        if let Some(dup) = duplicate {
            tracing::debug!(
                email = %body.email,
                imap_host = %server.imap_host,
                existing_account_id = %dup.account_id,
                "login: duplicate account detected"
            );
            return (
                StatusCode::CONFLICT,
                [("content-type", "application/json")],
                serde_json::json!({
                    "error": {
                        "code": crate::error::codes::DUPLICATE_ACCOUNT,
                        "message": "This account is already logged in",
                        "status": 409
                    }
                })
                .to_string(),
            )
                .into_response();
        }
    }

    let _ = db::pool::with_user_db(db_pool_manager, &user_hash, {
        let email = body.email.clone();
        // DEMO_MODE: the demo identity's name (visitors cannot change it).
        let display_name = if config.demo.mode { config.demo.name.clone().unwrap_or_default() } else { String::new() };
        // DEMO_MODE: the example connected accounts (DEMO_ACCOUNTS, set while seeding).
        let demo_accounts = if config.demo.mode { crate::demo::DemoAccount::parse_list(&config.demo.accounts).unwrap_or_default() } else { Vec::new() };
        move |conn| {
            match db::identities::has_identities(conn) {
                Ok(false) => {
                    let default_identity = db::identities::CreateIdentity {
                        email: email.clone(),
                        display_name: display_name.clone(),
                        signature_html: String::new(),
                        is_default: true,
                    };
                    if let Err(e) = db::identities::create_identity(conn, &default_identity) {
                        tracing::warn!(error = %e, "Failed to auto-create default identity");
                    }
                    match crate::demo::add_example_accounts(conn, &demo_accounts, &email, &display_name, crate::fetch::now()) {
                        Ok(0) => {}
                        Ok(added) => tracing::info!(added, "Demo: example connected accounts added"),
                        Err(e) => tracing::warn!(error = %e, "Demo: could not add the example connected accounts"),
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "Failed to check for existing identities");
                }
                _ => {}
            }
            Ok(())
        }
    })
    .await;

    const REMEMBER_ME_HOURS: u64 = 30 * 24;
    let session_hours = if body.remember {
        REMEMBER_ME_HOURS
    } else {
        config.session_timeout_hours
    };

    let provided_browser_id = body.browser_id.clone();
    let browser_id = body
        .browser_id
        .unwrap_or_else(|| store.create_browser());
    tracing::debug!(
        email = %body.email,
        provided_browser_id = ?provided_browser_id,
        effective_browser_id = %browser_id,
        "login: creating session"
    );

    // Sync now: mail that came while signed out is in the list the client
    // asks for next (or reaches it as an event), not only at the next 30 s
    // round. Not before a forced password change (nothing syncs until then).
    if !db_pool_manager.flags().must_change(&body.email) {
        let creds = crate::imap::client::ImapCredentials {
            host: server.imap_host.clone(),
            port: server.imap_port,
            tls: server.imap_tls,
            email: body.email.clone(),
            password: body.password.clone(),
        };
        services.sync_worker_manager.ensure_worker(user_hash.clone(), creds).notify_one();
    }

    let (token, account_id) = store.add_account_to_browser(&browser_id, body.email.clone(), body.password, user_hash.clone(), ServerEndpoint { host: server.imap_host.clone(), port: server.imap_port, tls: server.imap_tls }, ServerEndpoint { host: server.smtp_host.clone(), port: server.smtp_port, tls: server.smtp_tls });
    store.set_auth_method(&account_id, method);
    super::sessions::record_sign_in(store, db_pool_manager, &user_hash, &token, client).await;
    login_case::record(server_db, config, &body.email, &resolved.scope, &user_hash).await;

    let max_age = session_hours * 3600;
    let browser_cookie_header = browser_cookie(&browser_id, max_age, secure);
    let session_cookie_header = account_session_cookie(&account_id, &token, max_age, secure);

    let response = (
        StatusCode::CREATED,
        [("content-type", "application/json")],
        serde_json::json!({
            "account": {
                "id": account_id,
                "email": body.email,
                "imapHost": server.imap_host,
                "smtpHost": server.smtp_host,
                "isAdmin": is_admin(config, &body.email, &server.imap_host, server.imap_port, server.imap_tls),
                "mustChangePassword": db_pool_manager.flags().must_change(&body.email),
            }
        })
        .to_string(),
    )
        .into_response();

    let mut response = response;
    let headers = response.headers_mut();
    if let Ok(header_value) = browser_cookie_header.parse() {
        headers.append("set-cookie", header_value);
    }
    if let Ok(header_value) = session_cookie_header.parse() {
        headers.append("set-cookie", header_value);
    }

    response
}

/// `GET /api/auth/session`
///
/// Returns the current user's session information. Requires authentication
/// (the `auth_guard` middleware injects `SessionState` into extensions).
pub async fn get_session(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(outbox_worker_manager): Extension<Arc<crate::realtime::outbox_worker::OutboxWorkerManager>>,
    Extension(store): Extension<Arc<SessionStore>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    super::ClientIp(client_ip): super::ClientIp,
    headers: axum::http::HeaderMap,
) -> Response {
    // Keeps Settings → Security → Sessions up to date (address, browser).
    let client = super::sessions::ClientInfo::new(&headers, client_ip);
    super::sessions::record_seen(&store, &db_pool_manager, &session, &headers, &client).await;

    // The frontend calls this right after establishing auth, so it's a
    // reliable point to resume any outbox entries left scheduled from
    // before a server restart (credentials are never persisted, so a
    // restarted worker needs a live session to pick them back up).
    if !db_pool_manager.flags().must_change(&session.email) {
        outbox_worker_manager
            .ensure_worker(crate::routes::send::SendCredentials::for_session(&session))
            .notify_one();
    }

    let must_change = db_pool_manager.flags().must_change(&session.email);
    (
        StatusCode::OK,
        [("content-type", "application/json")],
        serde_json::json!({ "user": {
            "email": session.email,
            "isAdmin": is_admin(&config, &session.email, &session.imap_host, session.imap_port, session.imap_tls),
            "mustChangePassword": must_change,
        } })
        .to_string(),
    )
        .into_response()
}

/// Whether the client should offer Administration to this account: named in
/// RAVE_ADMINS on a server with a user directory, and signed in to the
/// configured mail server. Display only; the admin routes check again on
/// every request.
pub(crate) fn is_admin(config: &AppConfig, login: &str, imap_host: &str, imap_port: u16, imap_tls: bool) -> bool {
    config.user_directory_command.is_some() && config.is_configured_server(imap_host, imap_port, imap_tls) && config.is_admin(login)
}

pub async fn list_accounts(
    Extension(store): Extension<Arc<SessionStore>>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    super::SecureCookies(secure): super::SecureCookies,
    headers: axum::http::HeaderMap,
) -> Response {

    let browser_id = extract_browser_id(&headers);

    let Some(browser_id) = browser_id else {
        tracing::debug!("list_accounts: no browser_id cookie found");
        return (
            StatusCode::OK,
            [("content-type", "application/json")],
            serde_json::json!({ "accounts": [], "browserSessionExpired": true }).to_string(),
        )
            .into_response();
    };

    let browser_exists = store.browser_exists(&browser_id);
    if !browser_exists {
        tracing::debug!(browser_id = %browser_id, "list_accounts: browser_id not found on server");
        let clear_browser = clearing_browser_cookie(secure);
        return (
            StatusCode::OK,
            [
                ("content-type", "application/json"),
                ("set-cookie", &clear_browser),
            ],
            serde_json::json!({ "accounts": [], "browserSessionExpired": true }).to_string(),
        )
            .into_response();
    }

    let session_cookies = extract_session_cookies(&headers);
    let session_map: std::collections::HashMap<String, String> = session_cookies.into_iter().collect();
    
    let browser_accounts = store.get_browser_accounts(&browser_id);
    let browser_account_ids: Vec<String> = browser_accounts
        .iter()
        .map(|s| s.account_id.clone())
        .collect();
    
    let mut valid_accounts: Vec<serde_json::Value> = Vec::new();
    let mut clear_cookies: Vec<String> = Vec::new();
    
    for session in &browser_accounts {
        if let Some(token) = session_map.get(&session.account_id) {
            if let Some(valid_session) = store.get(token) {
                valid_accounts.push(serde_json::json!({
                    "id": valid_session.account_id,
                    "email": valid_session.email,
                    "imapHost": valid_session.imap_host,
                    "smtpHost": valid_session.smtp_host,
                    "isAdmin": is_admin(&config, &valid_session.email, &valid_session.imap_host, valid_session.imap_port, valid_session.imap_tls),
                    "mustChangePassword": db_pool_manager.flags().must_change(&valid_session.email),
                }));
            } else {
                store.remove_account(&session.account_id);
                clear_cookies.push(clearing_account_cookie(&session.account_id, secure));
            }
        } else {
            store.remove_account(&session.account_id);
        }
    }
    
    for account_id in session_map.keys() {
        if !browser_account_ids.contains(account_id) {
            clear_cookies.push(clearing_account_cookie(account_id, secure));
        }
    }

    if valid_accounts.is_empty() {
        tracing::debug!(
            browser_id = %browser_id,
            "list_accounts: no valid accounts found"
        );
        let clear_browser = clearing_browser_cookie(secure);
        let body = serde_json::json!({ "accounts": [], "browserSessionExpired": true }).to_string();
        
        let mut response = axum::response::Response::new(axum::body::Body::from(body));
        *response.status_mut() = StatusCode::OK;
        response.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        response.headers_mut().append(
            axum::http::header::SET_COOKIE,
            axum::http::HeaderValue::from_str(&clear_browser).unwrap(),
        );
        for cookie in clear_cookies {
            response.headers_mut().append(
                axum::http::header::SET_COOKIE,
                axum::http::HeaderValue::from_str(&cookie).unwrap(),
            );
        }
        return response;
    }

    tracing::debug!(
        browser_id = %browser_id,
        account_count = valid_accounts.len(),
        accounts = ?valid_accounts.iter().filter_map(|a| a.get("email").and_then(|e| e.as_str())).collect::<Vec<_>>(),
        "list_accounts: returning valid accounts"
    );

    let body = serde_json::json!({ "accounts": valid_accounts }).to_string();
    let mut response = axum::response::Response::new(axum::body::Body::from(body));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    for cookie in clear_cookies {
        response.headers_mut().append(
            axum::http::header::SET_COOKIE,
            axum::http::HeaderValue::from_str(&cookie).unwrap(),
        );
    }
    response
}

pub async fn remove_account(
    Extension(store): Extension<Arc<SessionStore>>,
    Path(account_id): Path<String>,
    super::SecureCookies(secure): super::SecureCookies,
    headers: axum::http::HeaderMap,
) -> Response {
    let browser_id = extract_browser_id(&headers);

    let Some(browser_id) = browser_id else {
        return (
            StatusCode::UNAUTHORIZED,
            [("content-type", "application/json")],
            serde_json::json!({
                "error": {
                    "code": "UNAUTHORIZED",
                    "message": "No browser session",
                    "status": 401
                }
            })
            .to_string(),
        )
            .into_response();
    };

    let browser_accounts = store.get_browser_accounts(&browser_id);
    let account_belongs_to_browser = browser_accounts
        .iter()
        .any(|s| s.account_id == account_id);

    if !account_belongs_to_browser {
        return (
            StatusCode::FORBIDDEN,
            [("content-type", "application/json")],
            serde_json::json!({
                "error": {
                    "code": "FORBIDDEN",
                    "message": "Account does not belong to this browser session",
                    "status": 403
                }
            })
            .to_string(),
        )
            .into_response();
    }

    let removed_user = browser_accounts.iter().find(|s| s.account_id == account_id).map(|s| s.user_hash.clone());
    store.remove_account(&account_id);
    // The background login goes with the last session of the mailbox; signing
    // out on one device must not stop notifications on the others.
    if let Some(user_hash) = removed_user {
        drop_push(&store, &user_hash, &headers).await;
        if !store.has_user_sessions(&user_hash) {
            if let Some(watch) = crate::realtime::background::global() {
                watch.forget(&user_hash).await;
            }
            if let Some(fetch) = crate::fetch::global() {
                fetch.forget_session(&user_hash);
            }
        }
    }

    let cookie = clearing_account_cookie(&account_id, secure);

    (
        StatusCode::OK,
        [
            ("content-type", "application/json"),
            ("set-cookie", &cookie),
        ],
        serde_json::json!({ "status": "logged_out" }).to_string(),
    )
        .into_response()
}

/// The push subscription of the signing-out browser (sent by the client), so
/// it stops getting notifications for the accounts that sign out.
fn push_endpoint(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get("x-push-endpoint")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.starts_with("https://") && v.len() < 2048)
        .map(str::to_string)
}

/// The app device signing out (sent by the page inside the Android app).
fn native_device(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get("x-native-device")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty() && v.len() <= 64)
        .map(str::to_string)
}

/// Stop push to this browser (or app device) for a mailbox that signed out
/// here, and to every device once no session of the mailbox is left.
async fn drop_push(store: &SessionStore, user_hash: &str, headers: &axum::http::HeaderMap) {
    let Some(push) = crate::web_push::global() else { return };
    if !store.has_user_sessions(user_hash) {
        push.unsubscribe_all(user_hash).await;
        return;
    }
    if let Some(endpoint) = push_endpoint(headers) {
        let _ = push.unsubscribe(user_hash, &endpoint).await;
    }
    if let Some(device) = native_device(headers) {
        let _ = push.unregister_native(user_hash, &device).await;
    }
}

/// `POST /api/auth/logout`
///
/// Removes the current session from the store and clears the session cookie.
/// Requires authentication.
pub async fn logout(
    Extension(store): Extension<Arc<SessionStore>>,
    super::SecureCookies(secure): super::SecureCookies,
    headers: axum::http::HeaderMap,
) -> Response {
    let browser_id = extract_browser_id(&headers);

    let mut cookies_to_clear: Vec<String> = Vec::new();

    if let Some(ref browser_id) = browser_id {
        let accounts = store.get_browser_accounts(browser_id);
        for account in &accounts {
            cookies_to_clear.push(clearing_account_cookie(&account.account_id, secure));
        }
        store.remove_browser(browser_id);
        for account in &accounts {
            drop_push(&store, &account.user_hash, &headers).await;
        }
        // Forget the background login only for mailboxes no other device is signed in to.
        for account in &accounts {
            if !store.has_user_sessions(&account.user_hash) {
                if let Some(watch) = crate::realtime::background::global() {
                    watch.forget(&account.user_hash).await;
                }
                if let Some(fetch) = crate::fetch::global() {
                    fetch.forget_session(&account.user_hash);
                }
            }
        }
    }

    cookies_to_clear.push(clearing_browser_cookie(secure));

    let response = (
        StatusCode::OK,
        [("content-type", "application/json")],
        serde_json::json!({ "status": "logged_out" }).to_string(),
    )
        .into_response();

    let mut response = response;
    let headers = response.headers_mut();
    for cookie in cookies_to_clear {
        if let Ok(header_value) = cookie.parse() {
            headers.append("set-cookie", header_value);
        }
    }

    response
}

/// JSON body expected on `POST /api/auth/password`.
#[derive(Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

pub(crate) fn json_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        [("content-type", "application/json")],
        serde_json::json!({
            "error": {
                "code": code,
                "message": message,
                "status": status.as_u16()
            }
        })
        .to_string(),
    )
        .into_response()
}

/// How often, and how far apart, the new password is tried over IMAP after
/// the helper reports success. The mail server may cache the old credentials
/// for a short while (e.g. Dovecot's auth cache).
const VERIFY_ATTEMPTS: u32 = 3;
const VERIFY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// Try `password` for the session's mailbox with an IMAP login.
pub(crate) async fn verify_password(
    session: &SessionState,
    transport: &crate::mail_transport::MailTransport,
    password: &str,
) -> AuthResult {
    imap_auth::validate_imap_credentials(
        &session.imap_host,
        transport.imap_connect_host_for(&session.imap_host),
        session.imap_port,
        session.imap_tls,
        &session.email,
        password,
        &transport.imap_connector,
    )
    .await
}

/// `POST /api/auth/password`
///
/// Changes the mailbox password through the configured
/// `PASSWORD_CHANGE_COMMAND`. Requires the current password, verified over
/// IMAP. On success the current session and the user's background workers
/// continue with the new password, other sessions of the same mailbox are
/// signed out, and passkeys (which wrap the old password) are removed.
pub async fn change_password(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Json(body): Json<ChangePasswordRequest>,
) -> Response {
    let AppServices {
        config,
        transport,
        store,
        idle_manager,
        sync_worker_manager,
        outbox_worker_manager,
        db_pool_manager,
        server_db,
        ..
    } = services;

    let Some(command) = config.password_helper() else {
        return json_error(
            StatusCode::NOT_FOUND,
            "PASSWORD_CHANGE_DISABLED",
            "Changing the password is not enabled on this server",
        );
    };

    // The helper manages the configured mail server's accounts only, not
    // those of custom servers users may have signed in to.
    if config.imap_host.as_deref() != Some(session.imap_host.as_str()) {
        return json_error(
            StatusCode::FORBIDDEN,
            "PASSWORD_CHANGE_UNAVAILABLE",
            "The password of this account cannot be changed here",
        );
    }

    if body.current_password.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "BAD_REQUEST", "The current password is required");
    }

    if let Err(msg) = password_change::validate_new_password(
        &body.current_password,
        &body.new_password,
        config.password_min_length,
    ) {
        return json_error(StatusCode::BAD_REQUEST, "INVALID_NEW_PASSWORD", &msg);
    }

    // Passkey-only accounts would be locked out: their passkeys wrap the old
    // password and are removed below, and password login is disabled.
    let passkey_only = match db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        Ok(db::mfa::get_mfa_settings(conn)?.passkey_only)
    })
    .await
    {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "password change: could not read the passkey settings");
            return internal_error_response();
        }
    };
    if passkey_only {
        return json_error(
            StatusCode::CONFLICT,
            "PASSKEY_ONLY",
            "Turn off passkey-only sign-in before changing your password",
        );
    }

    match verify_password(&session, &transport, &body.current_password).await {
        AuthResult::Success => {}
        AuthResult::InvalidCredentials => {
            tracing::warn!(email = %session.email, "password change: current password incorrect");
            return json_error(
                StatusCode::FORBIDDEN,
                "INVALID_CURRENT_PASSWORD",
                "The current password is incorrect",
            );
        }
        AuthResult::ServerUnreachable(e) => {
            return json_error(StatusCode::SERVICE_UNAVAILABLE, e.code(), &e.to_string());
        }
    }

    let timeout = std::time::Duration::from_secs(config.password_change_timeout_secs);
    match password_change::run_helper(command, &session.email, &body.new_password, timeout).await {
        Ok(()) => {}
        Err(password_change::ChangeError::Rejected) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "PASSWORD_REJECTED",
                "The mail server did not accept the new password",
            );
        }
        Err(e) => {
            tracing::error!(email = %session.email, error = ?e, "password change helper failed");
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "PASSWORD_CHANGE_FAILED",
                "The password could not be changed. Try again later or contact your administrator.",
            );
        }
    }

    let mut verified = false;
    for attempt in 1..=VERIFY_ATTEMPTS {
        if matches!(verify_password(&session, &transport, &body.new_password).await, AuthResult::Success) {
            verified = true;
            break;
        }
        if attempt < VERIFY_ATTEMPTS {
            tokio::time::sleep(VERIFY_DELAY).await;
        }
    }
    if !verified {
        tracing::warn!(email = %session.email, "password change: helper succeeded but IMAP does not accept the new password yet");
    }

    // The helper reported success, so the old password is (or soon will be)
    // invalid: move everything that logs in on the user's behalf over.
    let signed_out = store.rotate_password(&session.account_id, &session.user_hash, &body.new_password);
    // Also those only on disk (SESSION_PERSIST) whose browser has not come
    // back since a restart.
    let keep = store
        .user_sessions(&session.user_hash)
        .into_iter()
        .find(|s| s.account_id == session.account_id)
        .map(|s| s.id);
    let signed_out = signed_out
        + super::sessions::sign_out_others(&store, &db_pool_manager, &session.user_hash, keep.as_deref())
            .await
            .unwrap_or(0);
    sync_worker_manager.update_password(&session.user_hash, &body.new_password);
    if let Some(watch) = crate::realtime::background::global() {
        watch.update_password(&session.user_hash, &body.new_password).await;
    }
    outbox_worker_manager.update_password(&session.user_hash, &body.new_password);
    // MCP tokens read mail and WebDAV app passwords read and change files:
    // a new password cuts AI agents and mounted drives off too (badge
    // tokens, which only read the unread count, stay; see routes::app_tokens).
    let hash = session.user_hash.clone();
    match db::server::with_server_db(&server_db, move |c| db::app_tokens::revoke_user_mcp(c, &hash)).await {
        Ok(ids) if !ids.is_empty() => tracing::info!(tokens = ids.len(), "Password changed: agent tokens and app passwords revoked"),
        Ok(_) => {}
        Err(e) => tracing::error!(error = %e, "Password changed: could not revoke MCP tokens"),
    }
    // Webhooks announce the mailbox's mail: paused until turned on again (with re-authentication).
    if let Some(hooks) = crate::webhooks::global() {
        hooks.pause_all(&session.user_hash, crate::webhooks::reasons::PASSWORD_CHANGED).await;
    }
    idle_manager
        .restart_with_credentials(
            &session.user_hash,
            crate::imap::client::ImapCredentials {
                host: session.imap_host.clone(),
                port: session.imap_port,
                tls: session.imap_tls,
                email: session.email.clone(),
                password: body.new_password.clone(),
            },
            transport.clone(),
            sync_worker_manager.clone(),
        )
        .await;

    // A password chosen after an administrator set one: the rest of the app opens.
    if db_pool_manager.flags().must_change(&session.email) {
        let login = session.email.clone();
        if let Err(e) = db::server::with_server_db(&server_db, move |c| db::server::clear_must_change(c, &login)).await {
            tracing::error!(error = %e, "password change: could not clear must_change_password");
        }
        db_pool_manager.flags().set_must_change(&session.email, false);
    }

    let passkeys_removed = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        db::mfa::delete_all_passkeys(conn)
    })
    .await
    .unwrap_or_else(|e| {
        tracing::error!(email = %session.email, error = %e, "password change: failed to remove passkeys");
        0
    });

    tracing::info!(
        email = %session.email,
        verified,
        other_sessions_signed_out = signed_out,
        passkeys_removed,
        "password changed"
    );

    (
        StatusCode::OK,
        [("content-type", "application/json")],
        serde_json::json!({
            "status": "changed",
            "verified": verified,
            "passkeysRemoved": passkeys_removed,
            "otherSessionsSignedOut": signed_out,
        })
        .to_string(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;

    #[derive(Serialize)]
    struct UserResponse {
        user: UserInfo,
    }

    #[derive(Serialize)]
    struct UserInfo {
        email: String,
    }

    #[derive(Serialize)]
    struct LogoutResponse {
        status: &'static str,
    }

    fn locked_config(imap_host: Option<&str>) -> AppConfig {
        let mut f = figment::Figment::new()
            .merge(("allow_custom_mail_servers", false))
            .merge(("imap_port", 143u16))
            .merge(("smtp_port", 587u16))
            .merge(("tls_enabled", false));
        if let Some(h) = imap_host {
            f = f.merge(("imap_host", h));
        }
        f.extract().unwrap()
    }

    fn custom_config(imap_host: Option<&str>) -> AppConfig {
        let mut f = figment::Figment::new()
            .merge(("allow_custom_mail_servers", true))
            .merge(("imap_port", 993u16))
            .merge(("smtp_port", 587u16))
            .merge(("tls_enabled", true));
        if let Some(h) = imap_host {
            f = f.merge(("imap_host", h));
        }
        f.extract().unwrap()
    }

    fn login_request(overrides: Option<(&str, u16, bool)>) -> LoginRequest {
        LoginRequest {
            email: "user@example.com".to_string(),
            password: crate::test_support::FAKE_PASSWORD.to_string(),
            remember: false,
            imap_host: overrides.map(|(h, _, _)| h.to_string()),
            imap_port: overrides.map(|(_, p, _)| p),
            imap_tls: overrides.map(|(_, _, t)| t),
            smtp_host: overrides.map(|(h, _, _)| h.to_string()),
            smtp_port: overrides.map(|(_, p, _)| p),
            smtp_tls: overrides.map(|(_, _, t)| t),
            browser_id: None,
            totp_code: None,
            passkey_assertion: None,
        }
    }

    #[test]
    fn locked_mode_rejects_override_fields() {
        let config = locked_config(Some("127.0.0.1"));
        let req = login_request(Some(("evil.com", 993, true)));
        let err = EffectiveServerConfig::build(&req, &config).unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn locked_mode_uses_server_config() {
        let config = locked_config(Some("127.0.0.1"));
        let req = login_request(None);
        let server = EffectiveServerConfig::build(&req, &config).unwrap();
        assert_eq!(server.imap_host, "127.0.0.1");
        assert_eq!(server.imap_port, 143);
        assert!(!server.imap_tls);
        assert_eq!(server.smtp_host, "127.0.0.1");
        assert_eq!(server.smtp_port, 587);
        assert!(!server.smtp_tls);
    }

    #[test]
    fn locked_mode_missing_imap_host_returns_503() {
        let config = locked_config(None);
        let req = login_request(None);
        let err = EffectiveServerConfig::build(&req, &config).unwrap_err();
        assert_eq!(err.0, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn custom_mode_request_override_wins() {
        let config = custom_config(Some("default.example.com"));
        let req = login_request(Some(("override.example.com", 143, false)));
        let server = EffectiveServerConfig::build(&req, &config).unwrap();
        assert_eq!(server.imap_host, "override.example.com");
        assert_eq!(server.imap_port, 143);
        assert!(!server.imap_tls);
    }

    #[test]
    fn custom_mode_falls_back_to_config() {
        let config = custom_config(Some("default.example.com"));
        let req = login_request(None);
        let server = EffectiveServerConfig::build(&req, &config).unwrap();
        assert_eq!(server.imap_host, "default.example.com");
        assert_eq!(server.imap_port, 993);
        assert!(server.imap_tls);
    }

    #[test]
    fn smtp_host_falls_back_to_imap_host() {
        // When no smtp_host is set anywhere, it should mirror imap_host.
        let config: AppConfig = figment::Figment::new()
            .merge(("allow_custom_mail_servers", false))
            .merge(("imap_host", "mail.example.com"))
            // smtp_host intentionally absent
            .extract()
            .unwrap();
        let req = login_request(None);
        let server = EffectiveServerConfig::build(&req, &config).unwrap();
        assert_eq!(server.smtp_host, "mail.example.com");
    }

    #[test]
    fn user_response_serialization() {
        let resp = UserResponse {
            user: UserInfo {
                email: "test@example.com".to_string(),
            },
        };
        let json = serde_json::to_value(&resp).unwrap();
        assert_eq!(json["user"]["email"], "test@example.com");
    }

    #[test]
    fn logout_response_serialization() {
        let resp = LogoutResponse {
            status: "logged_out",
        };
        let json = serde_json::to_value(&resp).unwrap();
        assert_eq!(json["status"], "logged_out");
    }
}
