//! Takeout archives: paths that would leave the import folder, zip bomb
//! limits, Takeout's layout, a whole archive into Files, and a second copy
//! of it bringing nothing twice.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

use super::db;
use super::takeout::{clean_path, directory_of, scan};
use super::*;
use crate::files::db as fdb;

const USER: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

fn zip_of(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data, method) in entries {
        if name.ends_with('/') {
            w.add_directory(*name, SimpleFileOptions::default()).unwrap();
            continue;
        }
        let opts = SimpleFileOptions::default()
            .compression_method(*method)
            .last_modified_time(zip::DateTime::from_date_and_time(2025, 6, 7, 8, 9, 10).unwrap());
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Bytes that do not compress.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

#[test]
fn paths_stay_inside_the_import_folder() {
    let ok = |p: &str| clean_path(p).unwrap().unwrap();
    assert_eq!(ok("Takeout/Drive/Work/a.docx"), ["Work", "a.docx"]);
    assert_eq!(ok("Takeout/Google Drive/b.txt"), ["b.txt"]);
    assert_eq!(ok("Takeout/Mail/All mail.mbox"), ["Mail", "All mail.mbox"]);
    assert_eq!(ok("Other/./x.txt"), ["Other", "x.txt"]);
    assert_eq!(ok("Takeout\\Drive\\win\\c.txt"), ["win", "c.txt"]);
    // Names through Files' rules.
    assert_eq!(ok("Takeout/Drive/a:b?.txt"), ["a_b_.txt"]);
    assert_eq!(ok("Takeout/Drive/CON.txt"), ["_CON.txt"]);
    for bad in ["../evil.txt", "Takeout/Drive/../../evil", "/etc/passwd", "C:/Windows/x", "c:\\x", "a/\0/b", "..\\..\\x"] {
        assert_eq!(clean_path(bad), Err(()), "{bad:?}");
    }
    let deep = (0..40).map(|_| "d").collect::<Vec<_>>().join("/");
    assert_eq!(clean_path(&deep), Err(()));
    assert_eq!(clean_path("Takeout/archive_browser.html"), Ok(None));
    assert_eq!(clean_path("Takeout/Drive/"), Ok(None));
}

#[test]
fn the_directory_is_read_before_the_zip_reader_allocates() {
    let z = zip_of(&[("a.txt", b"x", CompressionMethod::Stored), ("b.txt", b"y", CompressionMethod::Deflated)]);
    let (n, size) = directory_of(&mut Cursor::new(&z)).unwrap();
    assert_eq!(n, 2);
    assert!(size > 0 && size < 200);
    assert!(directory_of(&mut Cursor::new(b"not a zip at all".to_vec())).is_err());
    // A Zip64 end record that claims more entries than allowed is refused
    // before the zip reader reads the directory.
    let eocd = z.len() - 22;
    let mut forged = z[..eocd].to_vec();
    let rec = forged.len() as u64;
    forged.extend_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
    forged.extend_from_slice(&44u64.to_le_bytes());
    forged.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    forged.extend_from_slice(&(takeout::MAX_ENTRIES + 1).to_le_bytes());
    forged.extend_from_slice(&(takeout::MAX_ENTRIES + 1).to_le_bytes());
    forged.extend_from_slice(&size.to_le_bytes());
    forged.extend_from_slice(&(eocd as u64 - size).to_le_bytes());
    forged.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07, 0, 0, 0, 0]);
    forged.extend_from_slice(&rec.to_le_bytes());
    forged.extend_from_slice(&1u32.to_le_bytes());
    let mut end = z[eocd..].to_vec();
    end[10..12].copy_from_slice(&0xFFFFu16.to_le_bytes());
    forged.extend_from_slice(&end);
    assert_eq!(directory_of(&mut Cursor::new(&forged)).unwrap().0, takeout::MAX_ENTRIES + 1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("z64.zip");
    std::fs::write(&path, &forged).unwrap();
    assert_eq!(scan(&path).unwrap_err().code, codes::BAD_ARCHIVE);
}

#[test]
fn zip_bombs_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let check = |name: &str, bytes: Vec<u8>| {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        scan(&path)
    };
    // One entry that unpacks to over 1000 times its size.
    let zeros = vec![0u8; 8 * 1024 * 1024];
    let e = check("one.zip", zip_of(&[("Takeout/Drive/zeros.bin", &zeros, CompressionMethod::Deflated)])).unwrap_err();
    assert_eq!((e.code, e.kind), (codes::BAD_ARCHIVE, FailKind::Fatal));
    // Many entries under the per-entry ratio that together unpack to far more than the archive.
    let mb = vec![0u8; 1024 * 1024];
    let names: Vec<String> = (0..6).map(|i| format!("Takeout/Drive/z{i}.bin")).collect();
    let many: Vec<(&str, &[u8], CompressionMethod)> = names.iter().map(|n| (n.as_str(), mb.as_slice(), CompressionMethod::Deflated)).collect();
    assert_eq!(check("many.zip", zip_of(&many)).unwrap_err().code, codes::BAD_ARCHIVE);
    // Not a zip; a missing archive.
    assert_eq!(check("not.zip", b"hello".to_vec()).unwrap_err().code, codes::BAD_ARCHIVE);
    assert_eq!(scan(&dir.path().join("gone.zip")).unwrap_err().code, codes::NO_ARCHIVE);
    // Ordinary content passes, unsafe entries are listed as such.
    let fine = check(
        "fine.zip",
        zip_of(&[("Takeout/Drive/a.txt", b"hello", CompressionMethod::Deflated), ("../evil.txt", b"x", CompressionMethod::Stored), ("Takeout/Drive/Empty/", b"", CompressionMethod::Stored)]),
    )
    .unwrap();
    assert_eq!(fine.items.len(), 2);
    assert_eq!(fine.skipped, [("../evil.txt".to_string(), "unsafe_path")]);
}

struct Fx {
    _tmp: tempfile::TempDir,
    env: Env,
}

fn fixture() -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let mut config: AppConfig = figment::Figment::new().extract().unwrap();
    config.data_dir = dir.clone();
    config.files_enabled = true;
    config.files_max_upload_mb = 1;
    let env = Env {
        config: Arc::new(config),
        pools: Arc::new(crate::db::pool::DbPoolManager::new(dir.clone(), 2, Duration::from_secs(600), 10)),
        server_db: Arc::new(crate::db::server::ServerDb::open(&dir).unwrap()),
        events: Arc::new(EventBus::new()),
        google: None,
        drive_api: String::new(),
        http: reqwest::Client::new(),
    };
    Fx { _tmp: tmp, env }
}

impl Fx {
    async fn q<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static) -> T {
        crate::db::pool::with_user_db(&self.env.pools, USER, f).await.unwrap()
    }

    /// A job for this archive, as the upload makes it.
    async fn job(&self, bytes: &[u8]) -> i64 {
        let now = now();
        let id = self.q(move |c| db::create_takeout(c, "takeout-001.zip", "Google Drive (imported 2026-12-14)", now)).await.unwrap();
        let path = takeout::archive_path(&self.env, USER, id).unwrap();
        let body = futures::stream::iter(vec![Ok::<_, std::io::Error>(axum::body::Bytes::from(bytes.to_vec()))]);
        let size = takeout::receive(&path, body, 1 << 30).await.unwrap();
        assert_eq!(size, bytes.len() as u64);
        id
    }

    async fn run(&self, id: i64) -> Outcome {
        run_once(&self.env, USER, id, &mut RunState::default(), &AtomicBool::new(false)).await
    }

    async fn paths(&self) -> BTreeMap<String, fdb::FileRow> {
        let rows = self.q(|c| fdb::all(c).map_err(|e| format!("{e:?}"))).await;
        let by_id: std::collections::HashMap<i64, fdb::FileRow> = rows.iter().map(|r| (r.id, r.clone())).collect();
        rows.into_iter()
            .map(|r| {
                let mut parts = vec![r.name.clone()];
                let mut up = r.parent_id;
                while let Some(p) = up.and_then(|id| by_id.get(&id)) {
                    parts.push(p.name.clone());
                    up = p.parent_id;
                }
                parts.reverse();
                (parts.join("/"), r)
            })
            .collect()
    }

    async fn view(&self, id: i64) -> FilesImportView {
        self.q(move |c| view(c, &db::job(c, id)?.unwrap())).await
    }
}

const TOP: &str = "Google Drive (imported 2026-12-14)";

fn archive() -> Vec<u8> {
    zip_of(&[
        ("Takeout/archive_browser.html", b"<html>", CompressionMethod::Deflated),
        ("Takeout/Drive/Work/Plan.docx", b"PK docx bytes", CompressionMethod::Deflated),
        ("Takeout/Drive/notes.txt", b"notes", CompressionMethod::Stored),
        ("Takeout/Drive/Empty/", b"", CompressionMethod::Stored),
        ("Takeout/Drive/big.bin", &noise(1024 * 1024 + 10, 7), CompressionMethod::Stored),
        ("../escape.txt", b"no", CompressionMethod::Stored),
        ("Takeout/Drive/a<b>.txt", b"odd name", CompressionMethod::Deflated),
    ])
}

#[tokio::test]
async fn an_archive_lands_under_one_folder_and_goes_when_done() {
    let fx = fixture();
    let id = fx.job(&archive()).await;
    let path = takeout::archive_path(&fx.env, USER, id).unwrap();
    assert_eq!(fx.run(id).await, Outcome::Done);
    let tree = fx.paths().await;
    let keys: Vec<&String> = tree.keys().collect();
    for want in ["Work/Plan.docx", "notes.txt", "Empty", "a_b_.txt"] {
        assert!(tree.contains_key(&format!("{TOP}/{want}")), "{want} missing in {keys:?}");
    }
    assert!(!keys.iter().any(|k| k.contains("escape") || k.contains("archive_browser") || k.contains("big.bin")), "{keys:?}");
    let plan = &tree[&format!("{TOP}/Work/Plan.docx")];
    assert_eq!(plan.mime, "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
    assert_eq!(plan.modified_at, chrono::NaiveDate::from_ymd_opt(2025, 6, 7).unwrap().and_hms_opt(8, 9, 10).unwrap().and_utc().timestamp());
    assert_eq!(tree[&format!("{TOP}/Work")].source, "import");
    assert!(!path.exists(), "the archive is removed once done");
    let v = fx.view(id).await;
    assert_eq!((v.state.as_str(), v.counts.done, v.counts.skipped), ("done", 3, 2));
    let reasons: Vec<(&str, i64)> = v.reasons.iter().map(|(k, n)| (k.as_str(), *n)).collect();
    assert_eq!(reasons, [("too_large", 1), ("unsafe_path", 1)]);
    // Usage counts (crate::internal_stats): the three files and their size.
    let stats = fx.env.pools.stats();
    assert_eq!(stats.pending(USER, crate::internal_stats::Key::FilesImported), 3);
    assert!(stats.pending(USER, crate::internal_stats::Key::FilesImportedBytes) > 0);

    // The same archive again (another part of the day): nothing twice.
    let again = fx.job(&archive()).await;
    assert_eq!(fx.run(again).await, Outcome::Done);
    let tree2 = fx.paths().await;
    assert_eq!(tree2.len(), tree.len(), "{:?}", tree2.keys());
    assert_eq!(fx.view(again).await.reasons.get("already_imported"), Some(&3));
}

#[tokio::test]
async fn a_broken_archive_stops_with_its_error_and_is_removed() {
    let fx = fixture();
    let id = fx.job(b"this is not a zip").await;
    assert!(matches!(fx.run(id).await, Outcome::Failed(_)));
    let v = fx.view(id).await;
    assert_eq!((v.state.as_str(), v.error_code.as_deref()), ("error", Some(codes::BAD_ARCHIVE)));
    assert!(!takeout::archive_path(&fx.env, USER, id).unwrap().exists());
}

#[tokio::test]
async fn stop_and_resume_go_on_where_it_stood() {
    let fx = fixture();
    let id = fx.job(&archive()).await;
    let now = now();
    fx.q(move |c| db::stop(c, id, now)).await;
    assert_eq!(fx.run(id).await, Outcome::Stopped);
    assert!(takeout::archive_path(&fx.env, USER, id).unwrap().exists(), "kept while stopped");
    assert!(fx.q(move |c| db::resume(c, id, now)).await);
    assert_eq!(fx.run(id).await, Outcome::Done);
    assert_eq!(fx.view(id).await.counts.done, 3);
}

#[tokio::test]
async fn an_upload_over_the_limit_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("import").join("1.zip");
    let body = futures::stream::iter(vec![Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![0u8; 100]))]);
    assert!(matches!(takeout::receive(&path, body, 50).await, Err(takeout::UploadError::TooLarge)));
    assert!(!path.exists());
    assert_eq!(std::fs::read_dir(dir.path().join("import")).unwrap().count(), 0);
}

#[tokio::test]
async fn kept_archives_are_swept() {
    let fx = fixture();
    let dir = fx.env.import_dir(USER).unwrap();
    let exists = |id: i64| takeout::archive_path(&fx.env, USER, id).unwrap().exists();
    // A stopped import keeps its archive for Resume, for a while.
    let stopped = fx.job(&archive()).await;
    let now = now();
    fx.q(move |c| db::stop(c, stopped, now)).await;
    // An archive no job has, and a fresh and a stale upload left behind.
    std::fs::write(dir.join("999.zip"), b"orphan").unwrap();
    std::fs::write(dir.join("998.zip.part"), b"uploading").unwrap();
    let stale = dir.join("997.zip.part");
    std::fs::write(&stale, b"broken off").unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&stale).unwrap().set_modified(old).unwrap();
    assert_eq!(takeout::sweep(&fx.env, USER, takeout::Keep::Recent, now).await.unwrap(), 2);
    assert!(exists(stopped) && dir.join("998.zip.part").exists());
    assert!(!dir.join("999.zip").exists() && !stale.exists());
    // ... until it is too old,
    assert_eq!(takeout::sweep(&fx.env, USER, takeout::Keep::Recent, now + takeout::KEEP_STOPPED - 1).await.unwrap(), 0);
    assert_eq!(takeout::sweep(&fx.env, USER, takeout::Keep::Recent, now + takeout::KEEP_STOPPED + 1).await.unwrap(), 1);
    assert!(!exists(stopped));
    let v = fx.view(stopped).await;
    assert_eq!(v.state, "stopped", "the job and what it brought stay");
    // ... or another archive comes: only one is kept outside the quota.
    let failed = fx.job(&archive()).await;
    fx.q(move |c| db::set_state(c, failed, db::state::ERROR, now)).await;
    let running = fx.job(&archive()).await;
    assert_eq!(takeout::sweep(&fx.env, USER, takeout::Keep::Running, now).await.unwrap(), 1);
    assert!(!exists(failed) && exists(running));
    // Resuming without the archive says so.
    fx.q(move |c| db::stop(c, running, now)).await;
    assert!(fx.q(move |c| db::resume(c, failed, now)).await);
    assert!(matches!(fx.run(failed).await, Outcome::Failed(_)));
    assert_eq!(fx.view(failed).await.error_code.as_deref(), Some(codes::NO_ARCHIVE));
}
