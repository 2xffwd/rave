mod client;
mod generator;
pub mod script;

pub use generator::is_sieve_capable;

use std::sync::Arc;

use crate::auth::session::ServerEndpoint;
use crate::config::AppConfig;
use crate::db::filters::FilterRule;

use client::{SieveConn, SieveTarget};
use script::Script;

fn target(config: &AppConfig) -> Option<SieveTarget> {
    Some(SieveTarget {
        host: config.sieve_host.clone()?,
        port: config.sieve_port,
        ca_cert_path: config.tls_ca_cert_path.clone(),
        require_tls: config.tls_enabled,
    })
}

/// The ManageSieve server for a login to `imap`: SIEVE_HOST belongs to the
/// configured mail server, so a login for another server (ALLOW_CUSTOM_MAIL_SERVERS)
/// gets none and its password is never sent there.
fn target_for(config: &AppConfig, imap: &ServerEndpoint) -> Option<SieveTarget> {
    target(config).filter(|_| crate::mail_transport::is_configured_imap(config, imap))
}

/// Whether filters live in a server-side Sieve script (SIEVE_HOST + SIEVE_SCRIPT)
/// instead of Rav's database.
pub fn server_mode(config: &AppConfig) -> bool {
    config.sieve_host.is_some() && config.sieve_script.is_some()
}

/// Whether Rave's own rules (database mode) are handed to the mail server as a
/// Sieve script for this login: rules Sieve can hold then run there, the
/// others ([`is_sieve_capable`]) only in Rave while it is connected.
pub fn pushes_filters(config: &AppConfig, imap: &ServerEndpoint) -> bool {
    !server_mode(config) && target_for(config, imap).is_some()
}

/// Per login: the pushes in the order they were asked for, so an older rule
/// set never overwrites a newer one (each push runs detached), and a hash of
/// the script the server last accepted, so new mail knows whether the server
/// runs the rules Sieve can hold ([`pushed`]).
static PUSH_ORDER: std::sync::LazyLock<dashmap::DashMap<String, Arc<tokio::sync::Mutex<u64>>>> =
    std::sync::LazyLock::new(dashmap::DashMap::new);
static PUSH_TICKETS: std::sync::LazyLock<dashmap::DashMap<String, u64>> = std::sync::LazyLock::new(dashmap::DashMap::new);
static ACCEPTED: std::sync::LazyLock<dashmap::DashMap<String, u64>> = std::sync::LazyLock::new(dashmap::DashMap::new);

fn script_hash(script: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    script.hash(&mut h);
    h.finish()
}

/// A place in line for a push of `email`'s rules taken now: a push with an
/// older ticket that runs after a newer one is skipped.
pub fn push_ticket(email: &str) -> u64 {
    let mut n = PUSH_TICKETS.entry(email.to_lowercase()).or_insert(0);
    *n += 1;
    *n
}

/// Push all rules to ManageSieve if sieve_host is configured (database mode
/// only; in server mode the script itself is edited). `trash` is the
/// account's trash folder (Delete files there). With a `ticket` (see
/// [`push_ticket`]) the push is skipped when a newer one has run. A failure is
/// logged and returned; until a push succeeds, new mail is filtered by Rave
/// with every rule (see [`pushed`]).
pub async fn push_filters(
    config: &AppConfig,
    imap: &ServerEndpoint,
    email: &str,
    password: &str,
    rules: &[FilterRule],
    trash: &str,
    ticket: Option<u64>,
) -> Result<(), String> {
    if server_mode(config) {
        return Ok(());
    }
    let Some(target) = target_for(config, imap) else { return Ok(()) };
    let key = email.to_lowercase();
    let order = PUSH_ORDER.entry(key.clone()).or_default().clone();
    let mut last = order.lock().await;
    if let Some(t) = ticket {
        if t <= *last {
            return Ok(());
        }
        *last = t;
    }
    let script = generator::generate_sieve_script(rules, trash);
    match client::push_script(&target, email, password, "rav-filters", &script).await {
        Ok(()) => {
            ACCEPTED.insert(key, script_hash(&script));
            Ok(())
        }
        Err(e) => {
            ACCEPTED.remove(&key);
            tracing::warn!(error = %e, "ManageSieve push failed - Rave filters new mail with every rule until a push succeeds");
            Err(e)
        }
    }
}

/// Whether the mail server runs these rules for `email`: the script Rave last
/// pushed (and the server accepted) is the one they make now. When not, Rave
/// must run the rules Sieve could hold itself.
pub fn pushed(email: &str, rules: &[FilterRule], trash: &str) -> bool {
    ACCEPTED
        .get(&email.to_lowercase())
        .is_some_and(|h| *h == script_hash(&generator::generate_sieve_script(rules, trash)))
}

#[cfg(test)]
pub(crate) fn note_accepted(email: &str, rules: &[FilterRule], trash: &str) {
    ACCEPTED.insert(email.to_lowercase(), script_hash(&generator::generate_sieve_script(rules, trash)));
}

/// One edit of a user's script at a time. Each edit reads the script,
/// changes it and writes it back; two at once (a filter saved while Mark as
/// Junk adds a sender) would otherwise lose one of the changes.
static EDIT_LOCKS: std::sync::LazyLock<dashmap::DashMap<String, Arc<tokio::sync::Mutex<()>>>> =
    std::sync::LazyLock::new(dashmap::DashMap::new);

/// An open server-side script: edit it with `script`, then `save`. The user's
/// edit lock is held until it is saved, closed or dropped.
pub struct ServerScript {
    _editing: tokio::sync::OwnedMutexGuard<()>,
    conn: SieveConn,
    name: String,
    /// The script did not exist (or none was active): create and activate it on save.
    activate: bool,
    pub script: Script,
}

impl ServerScript {
    /// Read the configured script. SIEVE_SCRIPT is a script name, or "active" for
    /// whichever script is active (falling back to "rav-filters" when none is).
    pub async fn open(config: &AppConfig, imap: &ServerEndpoint, email: &str, password: &str) -> Result<Self, String> {
        target(config).ok_or("ManageSieve is not configured")?;
        let target = target_for(config, imap).ok_or("ManageSieve is only available for the configured mail server")?;
        let wanted = config.sieve_script.clone().ok_or("SIEVE_SCRIPT is not set")?;
        let lock = EDIT_LOCKS.entry(email.to_lowercase()).or_default().clone();
        let editing = lock.lock_owned().await;
        let mut conn = SieveConn::connect(&target, email, password).await?;
        let scripts = conn.list_scripts().await?;
        let follow_active = wanted.eq_ignore_ascii_case("active");
        let name = if follow_active {
            scripts.iter().find(|(_, active)| *active).map(|(n, _)| n.clone()).unwrap_or_else(|| "rav-filters".to_string())
        } else {
            wanted
        };
        let exists = scripts.iter().any(|(n, _)| *n == name);
        let text = if exists { conn.get_script(&name).await? } else { String::new() };
        // Activate only a script Rav creates. A named existing script is left as it
        // is: it may be run another way (e.g. sieve-filter on a file) on purpose.
        let activate = !exists && (follow_active || !scripts.iter().any(|(_, active)| *active));
        Ok(Self { _editing: editing, conn, name, activate, script: Script::parse(&text) })
    }

    /// Write the script back. The server validates it; a rejection is returned as-is.
    pub async fn save(mut self) -> Result<(), String> {
        let text = self.script.to_text();
        self.conn.put_script(&self.name, &text).await?;
        if self.activate {
            self.conn.set_active(&self.name).await?;
        }
        self.conn.logout().await;
        Ok(())
    }

    pub async fn close(self) {
        self.conn.logout().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managesieve_is_only_for_logins_to_the_configured_server() {
        let config: AppConfig = figment::Figment::new()
            .merge(("imap_host", "imap.example.com"))
            .merge(("sieve_host", "imap.example.com"))
            .extract()
            .unwrap();
        let ep = |host: &str, port: u16| ServerEndpoint { host: host.into(), port, tls: true };
        assert!(target_for(&config, &ep("imap.example.com", 993)).is_some());
        assert!(target_for(&config, &ep("imap.own.example", 993)).is_none());
        assert!(target_for(&config, &ep("imap.example.com", 143)).is_none());
    }
}
