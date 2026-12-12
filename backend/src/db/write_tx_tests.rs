//! Two connections to one user database, as the pool hands them out: a
//! transaction that reads before it writes, while the other connection
//! writes, fails at once when it is deferred and waits when it is
//! [`write_tx`]. The per-area tests run the real functions through
//! [`while_writing`] (calendar and fetch next to their own tests).

use std::thread;
use std::time::Duration;

use rusqlite::{params, Connection};
use tempfile::TempDir;

use super::{write_atomic, write_tx};

/// A provisioned user database and two connections to it (WAL, the busy
/// timeout rusqlite sets, 5 s).
pub(crate) struct Pair {
    _dir: TempDir,
    pub a: Connection,
    pub b: Connection,
}

pub(crate) fn pair() -> Pair {
    let dir = tempfile::tempdir().unwrap();
    crate::auth::user_data::provision_user_data(dir.path().to_str().unwrap(), "abc").unwrap();
    let path = dir.path().join("abc").join("db.sqlite");
    let open = || {
        let c = Connection::open(&path).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;").unwrap();
        c
    };
    let (a, b) = (open(), open());
    Pair { _dir: dir, a, b }
}

/// Run `f` on `b` while `a` holds the write lock (with a write of its own),
/// committed 200 ms later. Gives back what `f` returned, and `b`.
pub(crate) fn while_writing<T: Send + 'static>(
    a: &Connection,
    b: Connection,
    f: impl FnOnce(&Connection) -> T + Send + 'static,
) -> (T, Connection) {
    let tx = write_tx(a).unwrap();
    tx.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES ('write_tx_test', 'a')", []).unwrap();
    let other = thread::spawn(move || {
        let out = f(&b);
        (out, b)
    });
    thread::sleep(Duration::from_millis(200));
    tx.commit().unwrap();
    other.join().unwrap()
}

fn read_then_write(tx: &rusqlite::Transaction<'_>) -> Result<(), String> {
    let n: i64 = tx.query_row("SELECT COUNT(*) FROM user_meta", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    tx.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES ('write_tx_b', ?1)", params![n.to_string()])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[test]
fn a_deferred_read_then_write_fails_while_another_connection_writes() {
    let p = pair();
    let (r, _) = while_writing(&p.a, p.b, |b| {
        let tx = b.unchecked_transaction().map_err(|e| e.to_string())?;
        read_then_write(&tx)?;
        tx.commit().map_err(|e| e.to_string())
    });
    let e = r.unwrap_err();
    assert!(e.contains("database is locked"), "{e}");
}

#[test]
fn a_write_tx_waits_for_the_other_write() {
    let p = pair();
    let (r, b) = while_writing(&p.a, p.b, |b| {
        let tx = write_tx(b).map_err(|e| e.to_string())?;
        read_then_write(&tx)?;
        tx.commit().map_err(|e| e.to_string())
    });
    r.unwrap();
    // It read after the other write: its count takes that row in.
    let v: String = b.query_row("SELECT value FROM user_meta WHERE key = 'write_tx_b'", [], |r| r.get(0)).unwrap();
    let others: i64 = b.query_row("SELECT COUNT(*) FROM user_meta WHERE key <> 'write_tx_b'", [], |r| r.get(0)).unwrap();
    assert_eq!(v, others.to_string());
}

#[test]
fn a_deferred_snapshot_older_than_a_commit_cannot_write() {
    // No lock held when it writes, but the other connection committed after
    // its read: SQLITE_BUSY_SNAPSHOT, which the busy timeout does not wait out.
    let p = pair();
    let tx = p.b.unchecked_transaction().unwrap();
    let _: i64 = tx.query_row("SELECT COUNT(*) FROM user_meta", [], |r| r.get(0)).unwrap();
    p.a.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES ('write_tx_test', 'a')", []).unwrap();
    let e = tx.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES ('write_tx_b', 'b')", []).unwrap_err();
    assert!(e.to_string().contains("database is locked"), "{e}");
}

#[test]
fn write_atomic_joins_an_open_transaction() {
    let p = pair();
    let insert = |c: &Connection| c.execute("INSERT INTO user_meta (key, value) VALUES ('inner', '1')", []).map(|_| ()).map_err(|e| e.to_string());
    let count = |c: &Connection| -> i64 { c.query_row("SELECT COUNT(*) FROM user_meta WHERE key = 'inner'", [], |r| r.get(0)).unwrap() };
    let tx = write_tx(&p.a).unwrap();
    write_atomic(&tx, insert).unwrap();
    drop(tx);
    assert_eq!(count(&p.a), 0, "rolled back with the outer transaction");
    let r: Result<(), String> = write_atomic(&p.a, |c| {
        insert(c)?;
        Err("stop".into())
    });
    assert!(r.is_err());
    assert_eq!(count(&p.a), 0, "its own transaction rolled back");
    assert!(p.a.is_autocommit());
    write_atomic(&p.a, insert).unwrap();
    assert_eq!(count(&p.b), 1);
}

// ---------------------------------------------------------------------------
// Per area: the real functions, run while another connection writes.
// ---------------------------------------------------------------------------

#[test]
fn mail_a_tag_removed_while_another_connection_writes() {
    let p = pair();
    crate::db::tags::create_tag(&p.a, "t1", "Work", "blue").unwrap();
    let (r, b) = while_writing(&p.a, p.b, |b| crate::db::tags::start_tag_removal(b, "t1"));
    assert!(r.unwrap().is_some());
    assert!(crate::db::tags::get_tag(&b, "t1").unwrap().is_none());
}

#[test]
fn mail_a_vacation_reply_recorded_while_another_connection_writes() {
    let p = pair();
    let (r, b) = while_writing(&p.a, p.b, |b| crate::db::vacation::should_reply_and_record(b, "anna@example.com", 24));
    assert!(r.unwrap());
    assert!(!crate::db::vacation::should_reply_and_record(&b, "anna@example.com", 24).unwrap());
}

#[test]
fn contacts_a_chat_link_made_while_another_connection_writes() {
    let p = pair();
    let c = crate::db::contacts::Contact { id: "c1".into(), email: "anna@example.com".into(), name: "Anna".into(), ..Default::default() };
    crate::db::contacts::upsert_contact(&p.a, &c).unwrap();
    let (r, b) = while_writing(&p.a, p.b, |b| crate::contacts::chat_suggest::link(b, "@anna:example.org", "c1", "Anna", None, 10));
    r.unwrap();
    let linked: String =
        b.query_row("SELECT contact_id FROM chat_contact_links WHERE user_id = '@anna:example.org'", [], |r| r.get(0)).unwrap();
    assert_eq!(linked, "c1");
}

#[test]
fn contacts_a_chat_link_undone_while_another_connection_writes() {
    let p = pair();
    let c = crate::db::contacts::Contact { id: "c1".into(), email: "anna@example.com".into(), name: "Anna".into(), ..Default::default() };
    crate::db::contacts::upsert_contact(&p.a, &c).unwrap();
    let id = crate::contacts::chat_suggest::link(&p.a, "@anna:example.org", "c1", "Anna", None, 10).unwrap();
    let (r, b) = while_writing(&p.a, p.b, move |b| crate::contacts::chat_suggest::undo(b, id, 20));
    r.unwrap();
    let n: i64 = b.query_row("SELECT COUNT(*) FROM chat_contact_links", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}
