use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use totp_rs::{Algorithm, Secret, TOTP};

use crate::db::mfa as db;

const TOTP_DIGITS: usize = 6;
const TOTP_STEP: u64 = 30;
const TOTP_SKEW: u8 = 1;
/// Wrong codes (or second-factor passkey answers) before the lockout.
pub const MAX_FAILURES: i64 = 5;
/// How long a lockout lasts. A source's is always this long; the account's
/// (wrong codes after the right password) doubles with each one in a row,
/// up to a day (`db::mfa::lock_seconds`).
pub const LOCKOUT_SECONDS: i64 = 900; // 15 minutes

/// Generates a new random TOTP secret and returns its base32 representation.
pub fn generate_secret() -> Result<String, String> {
    let secret = Secret::generate_secret();
    secret
        .to_encoded()
        .to_string()
        .parse::<String>()
        .map_err(|e| format!("Secret encoding failed: {e}"))
}

/// Returns the `otpauth://` URI for QR code display.
pub fn get_url(secret_b32: &str, email: &str, issuer: &str) -> Result<String, String> {
    let secret_bytes = Secret::Encoded(secret_b32.to_string())
        .to_bytes()
        .map_err(|e| format!("Invalid base32 secret: {e}"))?;

    let totp = TOTP::new(
        Algorithm::SHA1,
        TOTP_DIGITS,
        TOTP_SKEW,
        TOTP_STEP,
        secret_bytes,
        Some(issuer.to_string()),
        email.to_string(),
    )
    .map_err(|e| format!("TOTP init failed: {e}"))?;

    Ok(totp.get_url())
}

/// Verifies `code` against `secret_b32` with a ±1 step window.
/// On success, marks the matched step as used (replay prevention) and resets
/// the lockout counter. On failure, increments the lockout counter.
///
/// Returns `Ok(true)` when valid, `Ok(false)` when invalid or replayed.
/// Returns `Err` only for unexpected DB or crypto failures.
pub fn verify_and_record(
    conn: &Connection,
    secret_b32: &str,
    code: &str,
) -> Result<bool, String> {
    let secret_bytes = Secret::Encoded(secret_b32.to_string())
        .to_bytes()
        .map_err(|e| format!("Invalid base32 secret: {e}"))?;

    let totp = TOTP::new(
        Algorithm::SHA1,
        TOTP_DIGITS,
        TOTP_SKEW,
        TOTP_STEP,
        secret_bytes,
        None,
        String::new(),
    )
    .map_err(|e| format!("TOTP init failed: {e}"))?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("Clock error: {e}"))?
        .as_secs();

    let current_step = now / TOTP_STEP;

    // Prune used steps older than 5 minutes before checking.
    db::prune_used_steps(conn, now.saturating_sub(300))?;

    for offset in [-1i64, 0, 1] {
        let check_step = current_step.saturating_add_signed(offset);
        let check_time = check_step * TOTP_STEP;
        let expected = totp.generate(check_time);

        if constant_eq(code.trim(), &expected) {
            if db::is_step_used(conn, check_step)? {
                // Valid code but already consumed - replay attempt.
                return Ok(false);
            }
            db::record_used_step(conn, check_step)?;
            db::reset_lockout(conn)?;
            return Ok(true);
        }
    }

    db::increment_lockout(conn, MAX_FAILURES, LOCKOUT_SECONDS)?;
    Ok(false)
}

fn now() -> Result<i64, String> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| format!("Clock error: {e}"))?.as_secs() as i64)
}

/// Returns `true` if the account is currently locked out (five wrong
/// second factors after a correct password, from anywhere).
pub fn is_locked_out(conn: &Connection) -> Result<bool, String> {
    db::check_lockout(conn, now()?)
}

/// What failures are counted by: an IPv4 address, or the /64 of an IPv6
/// address (one host usually has a whole /64 to pick addresses from).
pub fn source_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => v4.to_string(),
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    }
}

/// Whether sign-in steps for this account are refused from `source`: the
/// account is locked out, or this source is.
pub fn is_locked_out_from(conn: &Connection, source: &str) -> Result<bool, String> {
    Ok(is_locked_out(conn)? || db::check_source_lockout(conn, source, now()?)?)
}

/// A failed step from `source` (a wrong password or passkey answer to a
/// challenge made for this account, or a wrong code): counted for that
/// source only, so a stranger cannot lock the account's owner out.
pub fn record_source_failure(conn: &Connection, source: &str) -> Result<(), String> {
    db::increment_source_lockout(conn, source, MAX_FAILURES, LOCKOUT_SECONDS)
}

/// Every step passed from `source`: its count and the account's start over.
pub fn record_success(conn: &Connection, source: &str) -> Result<(), String> {
    db::reset_source_lockout(conn, source)?;
    db::reset_lockout(conn)
}

/// The outcome of [`check_code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeCheck {
    Accepted,
    Rejected,
    /// The account or the source is locked out: the code was not compared.
    LockedOut,
}

/// Check a TOTP code from `source` after the right password: the lock is
/// read, the code compared and the outcome counted in one write
/// transaction, so requests sent side by side cannot all be compared
/// before the first failures lock the account (each sees the counts of
/// those before it).
pub fn check_code(conn: &Connection, secret_b32: &str, code: &str, source: &str) -> Result<CodeCheck, String> {
    // Dropped without a commit (an error, or a COMMIT that failed and left
    // the transaction open), it rolls back: the pooled connection is never
    // handed on inside a transaction.
    let tx = crate::db::write_tx(conn).map_err(|e| format!("DB error starting the code check: {e}"))?;
    let outcome = if is_locked_out_from(&tx, source)? {
        CodeCheck::LockedOut
    } else if verify_and_record(&tx, secret_b32, code)? {
        record_success(&tx, source)?;
        CodeCheck::Accepted
    } else {
        record_source_failure(&tx, source)?;
        CodeCheck::Rejected
    };
    tx.commit().map_err(|e| format!("DB error ending the code check: {e}"))?;
    Ok(outcome)
}

/// Constant-time string comparison to prevent timing oracles.
fn constant_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    #[test]
    fn sources_are_addresses_and_ipv6_prefixes() {
        let key = |s: &str| source_key(s.parse().unwrap());
        assert_eq!(key("192.0.2.7"), "192.0.2.7");
        assert_eq!(key("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_eq!(key("2001:db8:1:2:bbbb::9"), key("2001:db8:1:2::1"), "one /64");
        assert_ne!(key("2001:db8:1:3::1"), key("2001:db8:1:2::1"));
        assert_eq!(key("::ffff:192.0.2.7"), "192.0.2.7");
    }

    #[test]
    fn a_source_is_locked_alone_and_an_expired_lock_starts_over() {
        let conn = open_test_db();
        for _ in 0..MAX_FAILURES {
            assert!(!is_locked_out_from(&conn, "192.0.2.1").unwrap());
            record_source_failure(&conn, "192.0.2.1").unwrap();
        }
        assert!(is_locked_out_from(&conn, "192.0.2.1").unwrap());
        assert!(!is_locked_out_from(&conn, "198.51.100.1").unwrap(), "another source is not");
        assert!(!is_locked_out(&conn).unwrap(), "nor the account");
        conn.execute("UPDATE mfa_lockout_sources SET locked_until = unixepoch() - 1", []).unwrap();
        assert!(!is_locked_out_from(&conn, "192.0.2.1").unwrap());
        record_source_failure(&conn, "192.0.2.1").unwrap();
        assert!(!is_locked_out_from(&conn, "192.0.2.1").unwrap(), "the count started over");

        // The account-wide lock, too.
        for _ in 0..MAX_FAILURES {
            db::increment_lockout(&conn, MAX_FAILURES, LOCKOUT_SECONDS).unwrap();
        }
        assert!(is_locked_out(&conn).unwrap());
        conn.execute("UPDATE mfa_lockout SET locked_until = unixepoch() - 1", []).unwrap();
        assert!(!is_locked_out(&conn).unwrap());
        let count: i64 = conn.query_row("SELECT failed_count FROM mfa_lockout", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0, "reset when the lock ran out");
        db::increment_lockout(&conn, MAX_FAILURES, LOCKOUT_SECONDS).unwrap();
        assert!(!is_locked_out(&conn).unwrap());
    }

    /// The account-wide lock (wrong codes after the right password) doubles
    /// with each one in a row, up to a day; a source's lock never grows: the
    /// source may be shared, and anyone there could otherwise lock the
    /// owner out for a day with wrong passwords.
    #[test]
    fn only_the_account_lock_grows() {
        let conn = open_test_db();
        let left = |c: &Connection, sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
        let mut account = Vec::new();
        let mut source = Vec::new();
        for _ in 0..9 {
            for _ in 0..MAX_FAILURES {
                record_source_failure(&conn, "s").unwrap();
                db::increment_lockout(&conn, MAX_FAILURES, LOCKOUT_SECONDS).unwrap();
            }
            source.push(left(&conn, "SELECT locked_until - unixepoch() FROM mfa_lockout_sources WHERE source = 's'"));
            account.push(left(&conn, "SELECT locked_until - unixepoch() FROM mfa_lockout"));
            conn.execute("UPDATE mfa_lockout_sources SET locked_until = unixepoch() - 1", []).unwrap();
            conn.execute("UPDATE mfa_lockout SET locked_until = unixepoch() - 1", []).unwrap();
            assert!(!is_locked_out_from(&conn, "s").unwrap());
        }
        let minutes = |v: &[i64]| v.iter().map(|s| (s + 30) / 60).collect::<Vec<i64>>();
        assert_eq!(minutes(&account), [15, 30, 60, 120, 240, 480, 960, 1440, 1440]);
        assert_eq!(minutes(&source), [15; 9]);
        // A success starts the account's over.
        for _ in 0..MAX_FAILURES {
            db::increment_lockout(&conn, MAX_FAILURES, LOCKOUT_SECONDS).unwrap();
        }
        record_success(&conn, "s").unwrap();
        for _ in 0..MAX_FAILURES {
            db::increment_lockout(&conn, MAX_FAILURES, LOCKOUT_SECONDS).unwrap();
        }
        let left = left(&conn, "SELECT locked_until - unixepoch() FROM mfa_lockout");
        assert!((899..=900).contains(&left), "{left}");
    }

    /// Source rows are pruned when quiet or too many, never while locked.
    #[test]
    fn pruning_keeps_running_locks() {
        let conn = open_test_db();
        for _ in 0..MAX_FAILURES {
            record_source_failure(&conn, "locked").unwrap();
        }
        conn.execute("UPDATE mfa_lockout_sources SET last_failure = unixepoch() - 90000", []).unwrap();
        record_source_failure(&conn, "other").unwrap();
        assert!(is_locked_out_from(&conn, "locked").unwrap(), "a quiet row whose lock still runs is kept");
        conn.execute("UPDATE mfa_lockout_sources SET locked_until = unixepoch() - 1 WHERE source = 'locked'", []).unwrap();
        record_source_failure(&conn, "other").unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM mfa_lockout_sources WHERE source = 'locked'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "pruned once the lock ran out");
    }

    /// A COMMIT that fails (here a deferred foreign key a trigger breaks)
    /// leaves SQLite's transaction open; the connection goes back to the
    /// pool, so it must be rolled back, not handed on inside it.
    #[test]
    fn a_failed_commit_rolls_back() {
        let conn = open_test_db();
        let secret = generate_secret().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TEMP TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE child (p INTEGER REFERENCES parent (id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TEMP TRIGGER break_commit AFTER INSERT ON main.mfa_lockout_sources
             BEGIN INSERT INTO child (p) VALUES (42); END;",
        )
        .unwrap();
        let err = check_code(&conn, &secret, "000000", "192.0.2.1").unwrap_err();
        assert!(err.contains("ending the code check"), "{err}");
        assert!(conn.is_autocommit(), "no transaction left open");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM mfa_lockout_sources", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "rolled back");
        conn.execute_batch("DROP TRIGGER temp.break_commit").unwrap();
        assert_eq!(check_code(&conn, &secret, "000000", "192.0.2.1").unwrap(), CodeCheck::Rejected, "usable again");
    }

    #[test]
    fn totp_replay_second_use_rejected() {
        let conn = open_test_db();
        let secret = generate_secret().unwrap();

        let secret_bytes = Secret::Encoded(secret.clone()).to_bytes().unwrap();
        let totp = TOTP::new(Algorithm::SHA1, TOTP_DIGITS, TOTP_SKEW, TOTP_STEP, secret_bytes, None, String::new()).unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let code = totp.generate(now / TOTP_STEP * TOTP_STEP);

        assert!(verify_and_record(&conn, &secret, &code).unwrap(), "first use must succeed");
        assert!(!verify_and_record(&conn, &secret, &code).unwrap(), "replayed code must be rejected");
    }
}
