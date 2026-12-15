//! The OCR's languages when `OCR_LANGS` is not set: English, plus the
//! interface languages this server's users read Rave in, at most `MAX_LANGS`
//! in all (each language costs time on every page). A user on "auto" counts
//! with their browser's language, which Rave learns when they open it
//! (`note_browser_language`, kept in the server database).
//!
//! The list is sticky, so that it does not flap with the devices people use
//! (a Swedish phone and an English laptop): a language joins as soon as one
//! user reads Rave in it, and leaves only when nobody has for `KEEP_FOR`.
//! What is kept, with when each language was last seen, is in the server
//! database, so a restart starts from the same list. A language added reads
//! again, once, the attachments that gave no text (the list is part of
//! `Ocr::key`); one dropped reads nothing again
//! (`super::drops_only_languages`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use dashmap::DashMap;

use super::Ocr;
use crate::db;

/// Languages read at most when they are derived (English included).
pub const MAX_LANGS: usize = 4;

/// How often the derived languages are worked out again.
const UPDATE_EVERY: Duration = Duration::from_secs(10 * 60);

/// Rave's interface languages and their Tesseract codes.
const UI_TO_TESSERACT: &[(&str, &str)] = &[
    ("en", "eng"),
    ("sv", "swe"),
    ("da", "dan"),
    ("de", "deu"),
    ("es", "spa"),
    ("fi", "fin"),
    ("fr", "fra"),
    ("it", "ita"),
    ("nb", "nor"),
    ("nl", "nld"),
    ("pt", "por"),
    ("ru", "rus"),
];

/// The Tesseract code of an interface language (`sv` → `swe`).
pub fn tesseract_code(ui: &str) -> Option<&'static str> {
    UI_TO_TESSERACT.iter().find(|(u, _)| *u == ui).map(|(_, t)| *t)
}

/// The first interface language Rave has among an `Accept-Language`
/// header's, by preference (`sv-SE,sv;q=0.9,en;q=0.8` → `sv`; Norwegian
/// `no`/`nn` count as `nb`).
pub fn from_accept_language(header: &str) -> Option<&'static str> {
    let mut wanted: Vec<(f32, usize, String)> = header
        .split(',')
        .enumerate()
        .filter_map(|(i, part)| {
            let mut bits = part.split(';');
            let tag = bits.next()?.trim().to_ascii_lowercase();
            let q = bits.find_map(|b| b.trim().strip_prefix("q=").and_then(|q| q.parse::<f32>().ok())).unwrap_or(1.0);
            let primary = tag.split(['-', '_']).next()?.to_string();
            (q > 0.0 && !primary.is_empty()).then_some((q, i, primary))
        })
        .collect();
    wanted.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    wanted.into_iter().find_map(|(_, _, p)| {
        let p = if matches!(p.as_str(), "no" | "nn") { "nb".to_string() } else { p };
        UI_TO_TESSERACT.iter().find(|(u, _)| *u == p).map(|(u, _)| *u)
    })
}

/// A language nobody has read Rave in for this long leaves the list.
pub const KEEP_FOR: i64 = 30 * 24 * 3600;

/// Where the kept languages are, in the server database's `server_meta`.
const KEPT_KEY: &str = "ocr_langs_kept";

/// The languages to read: English, then those of `kept` (Tesseract code →
/// when last seen) and `counts` (code → users now) that `available` has, at
/// most `MAX_LANGS` in all. Languages seen now are noted as seen `now`, ones
/// unseen for `KEEP_FOR` are dropped. When more are wanted than fit, the
/// ones in `current` stay (no churn), then the most used. English first, the
/// rest in code order. Returns the list and what to keep.
pub fn choose(
    counts: &HashMap<String, usize>,
    kept: &HashMap<String, i64>,
    current: &str,
    now: i64,
    available: impl Fn(&str) -> bool,
) -> (String, HashMap<String, i64>) {
    let mut kept: HashMap<String, i64> = kept.iter().filter(|(_, seen)| now - **seen < KEEP_FOR).map(|(c, s)| (c.clone(), *s)).collect();
    for (code, n) in counts {
        if *n > 0 {
            kept.insert(code.clone(), now);
        }
    }
    kept.retain(|code, _| code != "eng" && available(code));
    let mut wanted: Vec<&String> = kept.keys().collect();
    let in_current = |c: &str| current.split('+').any(|l| l == c);
    wanted.sort_by(|a, b| {
        in_current(b)
            .cmp(&in_current(a))
            .then(counts.get(*b).unwrap_or(&0).cmp(counts.get(*a).unwrap_or(&0)))
            .then(kept[*b].cmp(&kept[*a]))
            .then(a.cmp(b))
    });
    let mut chosen: Vec<&str> = wanted.into_iter().take(MAX_LANGS - 1).map(String::as_str).collect();
    chosen.sort_unstable();
    let langs = std::iter::once("eng").chain(chosen).collect::<Vec<_>>().join("+");
    (langs, kept)
}

fn meta_key(user_hash: &str) -> String {
    format!("ui_language:{user_hash}")
}

/// What was last stored per user, so a page load writes only on a change.
static NOTED: LazyLock<DashMap<String, &'static str>> = LazyLock::new(DashMap::new);

/// A user on "auto" opened Rave with this browser language (an interface
/// language code): remember it for the OCR's languages.
pub async fn note_browser_language(server_db: &db::server::ServerDb, user_hash: &str, ui: &'static str) {
    if NOTED.get(user_hash).is_some_and(|v| *v == ui) {
        return;
    }
    let key = meta_key(user_hash);
    let stored = db::server::with_server_db(server_db, move |c| {
        if db::server::meta(c, &key)?.as_deref() != Some(ui) {
            db::server::set_meta(c, &key, ui)?;
        }
        Ok(())
    })
    .await;
    match stored {
        Ok(()) => {
            NOTED.insert(user_hash.to_string(), ui);
        }
        Err(e) => tracing::debug!(error = %e, "Recording the browser language failed"),
    }
}

/// How many users read Rave in each language (Tesseract codes): users who
/// can sign in and have a database here, with their chosen interface
/// language, or on "auto" the browser's last seen.
pub async fn count_users(server_db: &db::server::ServerDb, pool: &db::pool::DbPoolManager, data_dir: &str) -> HashMap<String, usize> {
    let users = db::server::with_server_db(server_db, |c| {
        let users = db::server::list_users(c)?;
        let mut out = Vec::new();
        for u in users.into_iter().filter(|u| u.disabled_at.is_none() && u.deletion_pending_at.is_none()) {
            let browser = db::server::meta(c, &meta_key(&u.user_hash))?;
            out.push((u.user_hash, browser));
        }
        Ok(out)
    })
    .await
    .unwrap_or_default();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (hash, browser) in users {
        if !std::path::Path::new(data_dir).join(&hash).join("db.sqlite").is_file() {
            continue;
        }
        let chosen = db::pool::with_user_db(pool, &hash, |c| Ok(db::display_preferences::get_preferences(c)?.language)).await.unwrap_or_default();
        let ui = if chosen == "auto" || chosen.is_empty() { browser.unwrap_or_default() } else { chosen };
        if let Some(code) = tesseract_code(&ui) {
            *counts.entry(code.to_string()).or_default() += 1;
        }
    }
    counts
}

/// Work the languages out now (unless `OCR_LANGS` set them).
pub async fn update(ocr: &Ocr, server_db: &db::server::ServerDb, pool: &db::pool::DbPoolManager, data_dir: &str) {
    if ocr.explicit_langs {
        return;
    }
    let counts = count_users(server_db, pool, data_dir).await;
    let stored = db::server::with_server_db(server_db, |c| db::server::meta(c, KEPT_KEY)).await;
    let kept: HashMap<String, i64> = match stored {
        Ok(v) => v.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
        Err(e) => {
            // Without what was kept, the list could only shrink: leave it.
            return tracing::debug!(error = %e, "Reading the kept OCR languages failed");
        }
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (langs, keep) = choose(&counts, &kept, &ocr.langs(), now, |code| ocr.has_language(code));
    if keep != kept {
        let json = serde_json::to_string(&keep).unwrap_or_default();
        if let Err(e) = db::server::with_server_db(server_db, move |c| db::server::set_meta(c, KEPT_KEY, &json)).await {
            tracing::debug!(error = %e, "Recording the kept OCR languages failed");
        }
    }
    if ocr.set_langs(&langs) {
        tracing::info!(langs = %langs, "Built-in OCR languages (from the users' interface languages; OCR_LANGS sets them)");
    }
}

/// `update` now, then every `UPDATE_EVERY` in the background.
pub async fn start(ocr: Arc<Ocr>, server_db: Arc<db::server::ServerDb>, pool: Arc<db::pool::DbPoolManager>, data_dir: String) {
    if ocr.explicit_langs {
        return;
    }
    update(&ocr, &server_db, &pool, &data_dir).await;
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(UPDATE_EVERY).await;
            update(&ocr, &server_db, &pool, &data_dir).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_language() {
        assert_eq!(from_accept_language("sv-SE,sv;q=0.9,en-US;q=0.8,en;q=0.7"), Some("sv"));
        assert_eq!(from_accept_language("ja,de;q=0.5,fr;q=0.8"), Some("fr"), "by weight, unknown ones skipped");
        assert_eq!(from_accept_language("nn-NO, en;q=0.1"), Some("nb"));
        assert_eq!(from_accept_language("pt-BR"), Some("pt"));
        assert_eq!(from_accept_language("zh-CN, ja"), None);
        assert_eq!(from_accept_language("de;q=0, en"), Some("en"));
        assert_eq!(from_accept_language(""), None);
    }

    fn counts(pairs: &[(&str, usize)]) -> HashMap<String, usize> {
        pairs.iter().map(|(c, n)| (c.to_string(), *n)).collect()
    }

    #[test]
    fn english_first_then_the_users_languages_within_the_cap() {
        let all = |_: &str| true;
        let pick = |c: &[(&str, usize)]| choose(&counts(c), &HashMap::new(), "eng", 1000, all).0;
        assert_eq!(pick(&[]), "eng");
        assert_eq!(pick(&[("swe", 3), ("eng", 9)]), "eng+swe");
        assert_eq!(pick(&[("swe", 3), ("deu", 5), ("fin", 1), ("nor", 3), ("dan", 2)]), "eng+deu+nor+swe", "the most used, ties in code order");
        assert_eq!(choose(&counts(&[("swe", 3), ("deu", 5)]), &HashMap::new(), "eng", 0, |c| c != "deu").0, "eng+swe", "only languages with data");
        assert_eq!(tesseract_code("nb"), Some("nor"));
        assert_eq!(tesseract_code("auto"), None);
    }

    #[test]
    fn the_list_does_not_flap() {
        let all = |_: &str| true;
        // One user, a Swedish phone and an English laptop taking turns.
        let (langs, kept) = choose(&counts(&[("swe", 1)]), &HashMap::new(), "eng", 1000, all);
        assert_eq!(langs, "eng+swe");
        let (langs, kept) = choose(&counts(&[("eng", 1)]), &kept, &langs, 2000, all);
        assert_eq!(langs, "eng+swe", "kept while the laptop is the last seen");
        // Gone only after a month without anyone reading Rave in Swedish.
        let (langs, kept) = choose(&counts(&[("eng", 1)]), &kept, &langs, 1000 + KEEP_FOR - 1, all);
        assert_eq!(langs, "eng+swe");
        let (langs, kept) = choose(&counts(&[("eng", 1)]), &kept, &langs, 1000 + KEEP_FOR, all);
        assert_eq!((langs.as_str(), kept.len()), ("eng", 0));
        // A full list keeps what it has before a newcomer gets in.
        let (langs, kept) = choose(&counts(&[("swe", 1), ("deu", 1), ("fin", 1)]), &HashMap::new(), "eng", 0, all);
        assert_eq!(langs, "eng+deu+fin+swe");
        let (langs, _) = choose(&counts(&[("swe", 1), ("deu", 1), ("fin", 1), ("dan", 5)]), &kept, &langs, 10, all);
        assert_eq!(langs, "eng+deu+fin+swe", "no churn");
    }

    #[tokio::test]
    async fn users_count_with_their_choice_or_their_browser() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_str().unwrap().to_string();
        let server_db = db::server::ServerDb::open_in_memory();
        let pool = db::pool::DbPoolManager::new(data_dir.clone(), 2, Duration::from_secs(60), 10);
        for (login, hash) in [("alice@example.com", "aa"), ("bob@example.com", "bb"), ("carol@example.com", "cc"), ("dave@example.com", "dd")] {
            db::server::with_server_db(&server_db, move |c| db::server::record_login(c, login, hash, 1)).await.unwrap();
            crate::auth::user_data::provision_user_data(&data_dir, hash).unwrap();
        }
        // alice chose Swedish; bob is on "auto" with a German browser; carol
        // on "auto" never seen; dave chose Swedish but is disabled.
        let set = |hash: &'static str, lang: &'static str| {
            let pool = &pool;
            async move {
                db::pool::with_user_db(pool, hash, move |c| {
                    db::display_preferences::update_preferences(c, &serde_json::from_value(serde_json::json!({ "language": lang })).unwrap()).map(|_| ())
                })
                .await
                .unwrap()
            }
        };
        set("aa", "sv").await;
        set("bb", "auto").await;
        set("cc", "auto").await;
        set("dd", "sv").await;
        db::server::with_server_db(&server_db, |c| db::server::set_disabled(c, "dave@example.com", "dd", Some(5))).await.unwrap();
        note_browser_language(&server_db, "bb", "de").await;
        let counts = count_users(&server_db, &pool, &data_dir).await;
        assert_eq!(counts, HashMap::from([("swe".to_string(), 1), ("deu".to_string(), 1)]));
    }
}
