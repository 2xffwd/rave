use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

#[cfg(test)]
use crate::db::folders::UpsertFolderParams;

// mail_parser is used for RFC2822 date parsing in parse_date_epoch.

/// A cached email message header, mirroring the query-visible columns of the
/// `messages` table.
#[derive(Debug, Clone, Serialize)]
pub struct CachedMessage {
    pub uid: u32,
    pub folder: String,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_header: Option<String>,
    pub subject: String,
    pub from_address: String,
    pub from_name: String,
    pub to_addresses: String,
    pub cc_addresses: String,
    pub date: String,
    pub flags: String,
    pub size: u32,
    pub has_attachments: bool,
    pub snippet: String,
    pub reaction: Option<String>,
    pub date_epoch: i64,
    /// The connected account the message belongs to (`messages.fetched_from`,
    /// see `fetch::source`: by recipient, the fetching account preferred; its
    /// name as `X-Rave-Fetched-From` carries it); `None` for your own
    /// address's mail, when not known yet, or outside the inbox and the
    /// folders accounts deliver into (`fetch::source::SHOWN_SOURCE_SQL`).
    pub fetched_from: Option<String>,
}

// ---------------------------------------------------------------------------
// Helper to map a row to CachedMessage (used in multiple queries)
// ---------------------------------------------------------------------------

fn row_to_cached_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<CachedMessage> {
    let has_attachments_int: i32 = row.get(12)?;
    Ok(CachedMessage {
        uid: row.get(0)?,
        folder: row.get(1)?,
        message_id: row.get(2)?,
        in_reply_to: row.get(3)?,
        references_header: row.get(4)?,
        subject: row.get(5)?,
        from_address: row.get(6)?,
        from_name: row.get(7)?,
        to_addresses: row.get(8)?,
        cc_addresses: row.get(9)?,
        date: row.get(10)?,
        flags: row.get(11)?,
        size: row.get(13)?,
        has_attachments: has_attachments_int != 0,
        snippet: row.get(14)?,
        reaction: row.get(15)?,
        date_epoch: row.get(16)?,
        fetched_from: row.get::<_, Option<String>>(17)?.filter(|s| !s.is_empty()),
    })
}

/// The SELECT column list used by all queries that return `CachedMessage`.
/// The source last, as shown (`fetch::source::SHOWN_SOURCE_SQL`, spelled out
/// for `format!`; a test keeps them the same).
const MSG_SELECT_COLS: &str =
    "uid, folder, message_id, in_reply_to, references_header,
     subject, from_address, from_name, to_addresses, cc_addresses,
     date, flags, has_attachments, size, snippet, reaction, date_epoch,
     CASE WHEN folder = 'INBOX' OR folder IN (SELECT deliver_folder FROM fetch_accounts) THEN fetched_from END";

/// Compute the canonical thread_id for a message.
///
/// Uses the first message-id in the References chain (oldest ancestor per RFC 2822),
/// falling back to In-Reply-To, then the message's own Message-ID.
pub fn compute_thread_id(
    message_id: Option<&str>,
    in_reply_to: Option<&str>,
    references_header: Option<&str>,
) -> Option<String> {
    if let Some(refs) = references_header
        && let Some(first) = refs.split_whitespace().next()
        && !first.is_empty()
    {
        return Some(first.to_string());
    }
    if let Some(irt) = in_reply_to.filter(|s| !s.is_empty()) {
        return Some(irt.to_string());
    }
    message_id.filter(|s| !s.is_empty()).map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Parameters for [`upsert_message`].
pub struct UpsertMessageParams<'a> {
    pub message_id: Option<&'a str>,
    pub in_reply_to: Option<&'a str>,
    pub references_header: Option<&'a str>,
    pub subject: &'a str,
    pub from_address: &'a str,
    pub from_name: &'a str,
    pub to_json: &'a str,
    pub cc_json: &'a str,
    pub date: &'a str,
    pub date_epoch: i64,
    pub flags_csv: &'a str,
    pub size: u32,
    pub has_attachments: bool,
    pub snippet: &'a str,
    pub reaction: Option<&'a str>,
}

/// The longest sender display name kept in the cache (a header can carry
/// one of any length; the list, the search and relay detection need far less).
pub const MAX_FROM_NAME_CHARS: usize = 512;

/// `s` cut to at most `max` characters.
fn cap_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Insert or replace a message header row. A replaced row starts over: no
/// cached body, not indexed (`indexed` defaults to 1 for rows from before
/// V070, so it is set here).
/// The sender's display name is kept to [`MAX_FROM_NAME_CHARS`].
pub fn upsert_message(
    conn: &Connection,
    folder: &str,
    uid: u32,
    p: UpsertMessageParams,
) -> Result<(), String> {
    let thread_id = compute_thread_id(p.message_id, p.in_reply_to, p.references_header);
    let from_name = cap_chars(p.from_name, MAX_FROM_NAME_CHARS);
    conn.execute(
        "INSERT OR REPLACE INTO messages
            (uid, folder, message_id, in_reply_to, references_header,
             subject, from_address, from_name, to_addresses, cc_addresses,
             date, flags, size, has_attachments, snippet, date_epoch, reaction, thread_id, indexed)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, 0)",
        params![
            uid,
            folder,
            p.message_id,
            p.in_reply_to,
            p.references_header,
            p.subject,
            p.from_address,
            from_name,
            p.to_json,
            p.cc_json,
            p.date,
            p.flags_csv,
            p.size,
            p.has_attachments as i32,
            p.snippet,
            p.date_epoch,
            p.reaction,
            thread_id,
        ],
    )
    .map_err(|e| format!("Failed to upsert message: {e}"))?;
    Ok(())
}

/// Delete all messages in a folder (used when UIDVALIDITY changes).
pub fn delete_folder_messages(conn: &Connection, folder: &str) -> Result<usize, String> {
    let deleted = conn
        .execute("DELETE FROM messages WHERE folder = ?1", params![folder])
        .map_err(|e| format!("Failed to delete folder messages: {e}"))?;
    Ok(deleted)
}

/// Return the highest cached UID for a folder, or 0 if no messages are cached.
pub fn max_uid(conn: &Connection, folder: &str) -> Result<u32, String> {
    conn.query_row(
        "SELECT COALESCE(MAX(uid), 0) FROM messages WHERE folder = ?1",
        params![folder],
        |row| row.get(0),
    )
    .map_err(|e| format!("Failed to get max uid: {e}"))
}

/// How far a Date header may lie after the arrival time (or, without one,
/// after now) and still be believed: 24 hours.
pub(crate) const DATE_TOLERANCE_SECS: i64 = 24 * 60 * 60;

/// The time a message is listed, sorted and shown at (`date_epoch`), from
/// its Date header (`header`, Unix seconds, 0 when missing or unparseable)
/// and its arrival time on the server (`arrival`, IMAP INTERNALDATE).
///
/// The Date header is what the sender claims, so spam can date itself weeks
/// ahead and stay at the top of the list. The rule, for every path that
/// stores `date_epoch`:
/// - A header more than [`DATE_TOLERANCE_SECS`] after the arrival gives way
///   to the arrival time.
/// - Otherwise the header is kept: small clock skew, and older mail whose
///   arrival is later than its header (imported, copied or moved mail, where
///   INTERNALDATE is when the copy was made).
/// - No header: the arrival time.
/// - No arrival time known: the header, unless it is more than the tolerance
///   after `now` (then `now`, the time it is first seen); 0 when there is
///   neither.
pub(crate) fn effective_date_epoch(header: i64, arrival: Option<i64>, now: i64) -> i64 {
    match arrival.filter(|a| *a > 0) {
        Some(arrival) if header <= 0 || header > arrival + DATE_TOLERANCE_SECS => arrival,
        Some(_) => header,
        None if header > now + DATE_TOLERANCE_SECS => now,
        None => header.max(0),
    }
}

/// Parse a date string to a Unix epoch timestamp (seconds).
/// Tries ISO 8601 first, then RFC2822. Returns 0 on parse failure.
pub(crate) fn parse_date_epoch(date: &str) -> i64 {
    if date.is_empty() {
        return 0;
    }
    // Try ISO 8601 format first (used in test fixtures and some IMAP servers).
    if let Ok(epoch) = parse_iso8601_to_epoch(date) {
        return epoch;
    }
    // Try mail-parser's RFC2822 date parsing (standard IMAP date format).
    if let Some(dt) = mail_parser::DateTime::parse_rfc822(date) {
        let epoch = datetime_to_epoch(&dt);
        // Sanity check: mail_parser can misparse non-RFC2822 dates.
        if dt.year >= 1970 && dt.month >= 1 && dt.month <= 12 && epoch > 0 {
            return epoch;
        }
    }
    0
}

/// Convert a mail_parser::DateTime to a Unix epoch timestamp.
fn datetime_to_epoch(dt: &mail_parser::DateTime) -> i64 {
    // Days from year 1970 to the start of the given year
    let year = dt.year as i64;
    let mut days: i64 = 0;
    for y in 1970..year {
        days += if is_leap_year(y) { 366 } else { 365 };
    }
    for y in (year..1970).rev() {
        days -= if is_leap_year(y) { 366 } else { 365 };
    }
    // Days from start of year to start of month
    let month_days: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let month = (dt.month as usize).saturating_sub(1).min(11);
    for (m, &d) in month_days.iter().enumerate().take(month) {
        days += d;
        if m == 1 && is_leap_year(year) {
            days += 1;
        }
    }
    days += (dt.day as i64) - 1;

    let secs = days * 86400 + (dt.hour as i64) * 3600 + (dt.minute as i64) * 60 + (dt.second as i64);
    // tz_before_gmt=true means the offset is negative (behind UTC)
    let tz_offset_secs = (dt.tz_hour as i64) * 3600 + (dt.tz_minute as i64) * 60;
    if dt.tz_before_gmt {
        secs + tz_offset_secs
    } else {
        secs - tz_offset_secs
    }
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// Parse ISO 8601 dates like "2024-01-01T10:00:00Z"
fn parse_iso8601_to_epoch(s: &str) -> Result<i64, ()> {
    // Simple parser for YYYY-MM-DDTHH:MM:SSZ
    let s = s.trim();
    if s.len() < 19 {
        return Err(());
    }
    let year: i64 = s[0..4].parse().map_err(|_| ())?;
    let month: u32 = s[5..7].parse().map_err(|_| ())?;
    let day: u32 = s[8..10].parse().map_err(|_| ())?;
    let hour: u32 = s[11..13].parse().map_err(|_| ())?;
    let minute: u32 = s[14..16].parse().map_err(|_| ())?;
    let second: u32 = s[17..19].parse().map_err(|_| ())?;

    let dt = mail_parser::DateTime {
        year: year as u16,
        month: month as u8,
        day: day as u8,
        hour: hour as u8,
        minute: minute as u8,
        second: second as u8,
        tz_before_gmt: false,
        tz_hour: 0,
        tz_minute: 0,
    };
    Ok(datetime_to_epoch(&dt))
}

/// A half-open range of `date_epoch` values, `[after, before)`: the list of
/// one year (archive by year). `DateRange::ALL` is the whole folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateRange {
    pub after: i64,
    pub before: i64,
}

impl DateRange {
    pub const ALL: DateRange = DateRange { after: i64::MIN, before: i64::MAX };

    /// Calendar year `year` in a time zone `tz_offset_min` minutes east of
    /// UTC (the offset in force at New Year), as epoch seconds.
    pub fn year(year: i32, tz_offset_min: i32) -> Option<DateRange> {
        let start = |y: i32| {
            chrono::NaiveDate::from_ymd_opt(y, 1, 1)
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .map(|dt| dt.and_utc().timestamp() - i64::from(tz_offset_min) * 60)
        };
        Some(DateRange { after: start(year)?, before: start(year + 1)? })
    }
}

/// Which of a folder's messages a list shows: a date range (archive by year),
/// one account's mail (`source`, the cached `fetched_from`: an account's
/// header name, or "" for mail that arrived directly) and the quick filters.
/// `ListFilter::default()` is the whole folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListFilter {
    pub range: DateRange,
    pub source: Option<String>,
    pub unread: bool,
    pub flagged: bool,
    pub has_attachments: bool,
}

impl Default for ListFilter {
    fn default() -> Self {
        ListFilter { range: DateRange::ALL, source: None, unread: false, flagged: false, has_attachments: false }
    }
}

impl From<DateRange> for ListFilter {
    fn from(range: DateRange) -> Self {
        ListFilter { range, ..Default::default() }
    }
}

impl ListFilter {
    /// Whether this is the whole folder.
    pub fn is_all(&self) -> bool {
        *self == ListFilter::default()
    }

    /// The conditions after `folder = ?`, starting with " AND ", and their
    /// values in order. Spelled like the partial indexes of V074/V085 so
    /// SQLite can use them.
    fn sql(&self) -> (String, Vec<rusqlite::types::Value>) {
        use rusqlite::types::Value;
        let mut sql = String::new();
        let mut args = Vec::new();
        // No date terms for the whole folder: with them SQLite prefers the
        // date index over the quick filters' partial ones.
        if self.range != DateRange::ALL {
            sql.push_str(" AND date_epoch >= ? AND date_epoch < ?");
            args.extend([Value::from(self.range.after), Value::from(self.range.before)]);
        }
        if let Some(source) = &self.source {
            sql.push_str(" AND fetched_from = ?");
            args.push(Value::from(source.clone()));
        }
        if self.unread {
            sql.push_str(" AND flags NOT LIKE '%\\Seen%'");
        }
        if self.flagged {
            sql.push_str(" AND flags LIKE '%\\Flagged%'");
        }
        if self.has_attachments {
            sql.push_str(" AND has_attachments = 1");
        }
        (sql, args)
    }

    /// `folder` followed by this filter's values: the parameters of a query
    /// that starts `WHERE folder = ?` followed by `sql()`.
    fn args(&self, folder: &str) -> (String, Vec<rusqlite::types::Value>) {
        let (sql, rest) = self.sql();
        let mut args = Vec::with_capacity(rest.len() + 1);
        args.push(rusqlite::types::Value::from(folder.to_string()));
        args.extend(rest);
        (sql, args)
    }
}

/// Return a page of messages for a folder, ordered by date descending (the
/// list with conversation view off). `page` is 0-indexed.
#[cfg(test)]
pub fn get_messages(
    conn: &Connection,
    folder: &str,
    page: u32,
    per_page: u32,
) -> Result<Vec<CachedMessage>, String> {
    get_messages_in(conn, folder, DateRange::ALL, page, per_page)
}

/// `get_messages` limited to the messages `filter` lets through.
pub fn get_messages_in(
    conn: &Connection,
    folder: &str,
    filter: impl Into<ListFilter>,
    page: u32,
    per_page: u32,
) -> Result<Vec<CachedMessage>, String> {
    let (cond, mut args) = filter.into().args(folder);
    args.push(rusqlite::types::Value::from(i64::from(per_page)));
    args.push(rusqlite::types::Value::from(i64::from(page) * i64::from(per_page)));
    let sql = format!(
        "SELECT {MSG_SELECT_COLS}
         FROM messages
         WHERE folder = ?{cond}
         ORDER BY date_epoch DESC, uid DESC
         LIMIT ? OFFSET ?"
    );

    let mut stmt = conn
        .prepare_cached(&sql)
        .map_err(|e| format!("Failed to prepare get_messages: {e}"))?;

    let rows = stmt
        .query_map(rusqlite::params_from_iter(args), row_to_cached_message)
        .map_err(|e| format!("Failed to query messages: {e}"))?;

    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.map_err(|e| format!("Failed to read message row: {e}"))?);
    }
    Ok(messages)
}

/// Return the total number of cached messages for a folder.
pub fn count_messages(conn: &Connection, folder: &str) -> Result<u32, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE folder = ?1",
        params![folder],
        |row| row.get(0),
    )
    .map_err(|e| format!("Failed to count messages: {e}"))
}

/// The number of cached messages of a folder that `filter` lets through.
pub fn count_messages_in(conn: &Connection, folder: &str, filter: impl Into<ListFilter>) -> Result<u32, String> {
    let (cond, args) = filter.into().args(folder);
    conn.query_row(
        &format!("SELECT COUNT(*) FROM messages WHERE folder = ?{cond}"),
        rusqlite::params_from_iter(args),
        |row| row.get(0),
    )
    .map_err(|e| format!("Failed to count messages: {e}"))
}

/// The UIDs of a folder's cached messages that `filter` lets through,
/// newest first, at most `limit` ("Select all N matching").
pub fn uids_in(conn: &Connection, folder: &str, filter: impl Into<ListFilter>, limit: usize) -> Result<Vec<u32>, String> {
    let (cond, mut args) = filter.into().args(folder);
    args.push(rusqlite::types::Value::from(limit as i64));
    let mut stmt = conn
        .prepare(&format!("SELECT uid FROM messages WHERE folder = ?{cond} ORDER BY date_epoch DESC, uid DESC LIMIT ?"))
        .map_err(|e| format!("Failed to prepare uids_in: {e}"))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args), |row| row.get::<_, u32>(0))
        .map_err(|e| format!("Failed to query messages: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read message row: {e}"))
}

/// Messages and unread messages of one year of a folder (archive by year).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct YearCount {
    pub year: i32,
    pub count: u32,
    pub unread: u32,
}

/// The years a folder's cached messages are dated in, newest first, with the
/// number of messages and unread messages in each; years counted in a time
/// zone `tz_offset_min` minutes east of UTC. Only years with mail.
///
/// Two index-only GROUP BYs: all messages on idx_messages_folder_date_thread,
/// the unread ones on the partial idx_messages_folder_unread_date (V074).
pub fn count_by_year(conn: &Connection, folder: &str, tz_offset_min: i32) -> Result<Vec<YearCount>, String> {
    let offset_secs = i64::from(tz_offset_min) * 60;
    let group = |sql: &str| -> Result<Vec<(i32, u32)>, String> {
        let mut stmt = conn.prepare_cached(sql).map_err(|e| format!("Failed to prepare year counts: {e}"))?;
        let rows = stmt
            .query_map(params![folder, offset_secs], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| format!("Failed to query year counts: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read year count row: {e}"))
    };
    let totals = group(
        "SELECT CAST(strftime('%Y', date_epoch + ?2, 'unixepoch') AS INTEGER) AS y, COUNT(*)
         FROM messages WHERE folder = ?1
         GROUP BY y",
    )?;
    let unread: std::collections::HashMap<i32, u32> = group(
        "SELECT CAST(strftime('%Y', date_epoch + ?2, 'unixepoch') AS INTEGER) AS y, COUNT(*)
         FROM messages WHERE folder = ?1 AND flags NOT LIKE '%\\Seen%'
         GROUP BY y",
    )?
    .into_iter()
    .collect();
    let mut years: Vec<YearCount> = totals
        .into_iter()
        .map(|(year, count)| YearCount { year, count, unread: unread.get(&year).copied().unwrap_or(0) })
        .collect();
    years.sort_by_key(|y| std::cmp::Reverse(y.year));
    Ok(years)
}

/// Store which connected account a message belongs to (`messages.fetched_from`,
/// V085): the account's name as `fetch::source` classifies it (its
/// recipients, else its `X-Rave-Fetched-From` header), "" for direct mail.
/// `None` (headers not fetched) leaves it unknown.
pub fn set_fetched_from(conn: &Connection, folder: &str, uid: u32, fetched_from: Option<&str>) -> Result<(), String> {
    let Some(value) = fetched_from else {
        return Ok(());
    };
    conn.execute(
        "UPDATE messages SET fetched_from = ?1 WHERE folder = ?2 AND uid = ?3",
        params![value, folder, uid],
    )
    .map_err(|e| format!("Failed to set message source: {e}"))?;
    Ok(())
}

/// When a cached message arrived on the server (INTERNALDATE, Unix seconds).
/// Nothing happens without one.
pub fn set_arrived(conn: &Connection, folder: &str, uid: u32, arrived: Option<i64>) -> Result<(), String> {
    let Some(at) = arrived.filter(|a| *a > 0) else {
        return Ok(());
    };
    conn.prepare_cached("UPDATE messages SET arrived_epoch = ?1 WHERE folder = ?2 AND uid = ?3")
        .and_then(|mut stmt| stmt.execute(params![at, folder, uid]))
        .map_err(|e| format!("Failed to set the arrival time: {e}"))?;
    Ok(())
}

/// Unread messages of a folder per source (`fetched_from`), and how many of
/// its messages have no known source yet (cached before V085, still being
/// filled in). Both from indexes: the unread ones from V074's partial index
/// of unread messages (one row lookup each; the inbox's unread mail, not all
/// of it), the unknown ones from idx_messages_folder_unknown_source.
pub fn unread_by_source(conn: &Connection, folder: &str) -> Result<(std::collections::HashMap<String, u32>, u32), String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT fetched_from, COUNT(*) FROM messages INDEXED BY idx_messages_folder_unread_date
             WHERE folder = ?1 AND flags NOT LIKE '%\\Seen%'
             GROUP BY fetched_from",
        )
        .map_err(|e| format!("Failed to prepare source counts: {e}"))?;
    let rows = stmt
        .query_map(params![folder], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, u32>(1)?)))
        .map_err(|e| format!("Failed to query source counts: {e}"))?;
    let mut unread = std::collections::HashMap::new();
    for row in rows {
        let (source, n) = row.map_err(|e| format!("Failed to read source count row: {e}"))?;
        if let Some(source) = source {
            unread.insert(source, n);
        }
    }
    let unknown = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE folder = ?1 AND fetched_from IS NULL",
            params![folder],
            |r| r.get(0),
        )
        .map_err(|e| format!("Failed to count unknown sources: {e}"))?;
    Ok((unread, unknown))
}

/// A message whose source the backfill looks for: its uid, cached raw
/// headers (when the body was opened or indexed) and To/Cc columns.
#[derive(Debug, Clone, PartialEq)]
pub struct UnknownSource {
    pub uid: u32,
    pub raw_headers: Option<String>,
    pub to_json: String,
    pub cc_json: String,
}

/// Up to `limit` messages of `folder` below uid `before` whose source is not
/// known yet, newest first: the source backfill's next batch.
pub fn unknown_source_batch(conn: &Connection, folder: &str, before: u32, limit: u32) -> Result<Vec<UnknownSource>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT uid, raw_headers, to_addresses, cc_addresses FROM messages
             WHERE folder = ?1 AND fetched_from IS NULL AND uid < ?2
             ORDER BY uid DESC LIMIT ?3",
        )
        .map_err(|e| format!("Failed to prepare source backfill: {e}"))?;
    let rows = stmt
        .query_map(params![folder, i64::from(before), limit], |r| {
            Ok(UnknownSource { uid: r.get(0)?, raw_headers: r.get(1)?, to_json: r.get(2)?, cc_json: r.get(3)? })
        })
        .map_err(|e| format!("Failed to query source backfill: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read source backfill row: {e}"))
}

/// Store the sources the backfill found, in one transaction. Only rows still
/// unknown change (a sync may have stored the source meanwhile). Returns how
/// many changed.
pub fn set_fetched_from_batch(conn: &Connection, folder: &str, sources: &[(u32, String)]) -> Result<usize, String> {
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    let mut changed = 0;
    {
        let mut stmt = tx
            .prepare_cached("UPDATE messages SET fetched_from = ?1 WHERE folder = ?2 AND uid = ?3 AND fetched_from IS NULL")
            .map_err(|e| format!("Failed to prepare source update: {e}"))?;
        for (uid, source) in sources {
            changed += stmt
                .execute(params![source, folder, uid])
                .map_err(|e| format!("Failed to set message source: {e}"))?;
        }
    }
    tx.commit().map_err(|e| format!("Failed to commit sources: {e}"))?;
    Ok(changed)
}

/// An account renamed: its cached messages follow (their header keeps the
/// old name; the cache is what the inbox's account entries count).
pub fn rename_fetched_from(conn: &Connection, old: &str, new: &str) -> Result<usize, String> {
    if old == new || old.is_empty() {
        return Ok(0);
    }
    conn.execute("UPDATE messages SET fetched_from = ?1 WHERE fetched_from = ?2", params![new, old])
        .map_err(|e| format!("Failed to rename message source: {e}"))
}

/// A row returned by the threaded list query: the latest message in each thread
/// plus per-thread aggregates.
#[derive(Debug, Clone)]
pub struct ThreadedMessage {
    pub msg: CachedMessage,
    /// Total number of messages in this thread (within the folder).
    pub thread_count: u32,
    /// Number of unread messages in this thread.
    pub unread_count: u32,
}

impl ThreadedMessage {
    /// A message listed on its own (conversation view off).
    pub fn single(msg: CachedMessage) -> Self {
        let unread_count = u32::from(!msg.flags.contains("\\Seen"));
        ThreadedMessage { msg, thread_count: 1, unread_count }
    }
}

/// The key messages are grouped into threads by: the thread_id, or the uid for
/// messages without one (each is its own single-message thread). Spelled
/// exactly as in the V043 indexes so SQLite can use them.
const THREAD_KEY: &str = "COALESCE(thread_id, CAST(uid AS TEXT))";

/// Most IN (...) list entries bound in one statement.
const IN_CHUNK: usize = 500;

/// Return one row per thread for a folder, ordered by the thread's most-recent
/// message date descending. Each row contains the latest message's fields plus
/// thread_count and unread_count aggregates.
///
/// Costs O(page), not O(folder): the folder is walked newest-first on
/// idx_messages_folder_date_thread until `(page + 1) * per_page` distinct
/// threads have been seen (a thread's first message in that walk is its latest
/// one, so first appearances come in thread order), and only the threads on
/// the requested page are then counted and loaded.
pub fn get_threaded_messages(
    conn: &Connection,
    folder: &str,
    page: u32,
    per_page: u32,
) -> Result<Vec<ThreadedMessage>, String> {
    get_threaded_messages_in(conn, folder, DateRange::ALL, page, per_page)
}

/// `get_threaded_messages` limited to the messages `filter` lets through:
/// threads are made of those messages, so a conversation that spans New Year
/// shows in both years with the messages of each, and the Unread filter shows
/// a conversation's unread messages.
pub fn get_threaded_messages_in(
    conn: &Connection,
    folder: &str,
    filter: impl Into<ListFilter>,
    page: u32,
    per_page: u32,
) -> Result<Vec<ThreadedMessage>, String> {
    let (cond, filter_args) = filter.into().args(folder);
    let offset = page as usize * per_page as usize;
    let wanted = offset + per_page as usize;
    if per_page == 0 {
        return Ok(Vec::new());
    }

    // 1. The latest message (uid) and key of each thread, in thread order.
    let mut threads: Vec<(u32, String)> = Vec::new();
    {
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT uid, {THREAD_KEY} FROM messages
                 WHERE folder = ?{cond}
                 ORDER BY date_epoch DESC, uid DESC"
            ))
            .map_err(|e| format!("Failed to prepare get_threaded_messages: {e}"))?;
        let mut rows = stmt
            .query(rusqlite::params_from_iter(filter_args.iter()))
            .map_err(|e| format!("Failed to query threaded messages: {e}"))?;
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        while threads.len() < wanted {
            let Some(row) = rows.next().map_err(|e| format!("Failed to read threaded message row: {e}"))? else {
                break;
            };
            let uid: u32 = row.get(0).map_err(|e| format!("Failed to read threaded message row: {e}"))?;
            let key: String = row.get(1).map_err(|e| format!("Failed to read threaded message row: {e}"))?;
            if seen.insert(key.clone()) {
                threads.push((uid, key));
            }
        }
    }
    if threads.len() <= offset {
        return Ok(Vec::new());
    }
    let threads = &threads[offset..];

    // 2. Message and unread counts of just those threads.
    let mut counts: std::collections::HashMap<String, (u32, u32)> = std::collections::HashMap::new();
    for chunk in threads.chunks(IN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {THREAD_KEY}, COUNT(*),
                        SUM(CASE WHEN flags NOT LIKE '%\\Seen%' THEN 1 ELSE 0 END)
                 FROM messages
                 WHERE folder = ?{cond} AND {THREAD_KEY} IN ({placeholders})
                 GROUP BY {THREAD_KEY}"
            ))
            .map_err(|e| format!("Failed to prepare thread counts: {e}"))?;
        let args = filter_args
            .iter()
            .cloned()
            .chain(chunk.iter().map(|(_, k)| rusqlite::types::Value::from(k.clone())));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| format!("Failed to query thread counts: {e}"))?;
        for row in rows {
            let (key, n, unread) = row.map_err(|e| format!("Failed to read thread count row: {e}"))?;
            counts.insert(key, (n, unread));
        }
    }

    // 3. The latest message of each of those threads.
    let mut msgs: std::collections::HashMap<u32, CachedMessage> = std::collections::HashMap::new();
    for chunk in threads.chunks(IN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {MSG_SELECT_COLS} FROM messages WHERE folder = ? AND uid IN ({placeholders})"
            ))
            .map_err(|e| format!("Failed to prepare thread messages: {e}"))?;
        let args = std::iter::once(rusqlite::types::Value::from(folder.to_string()))
            .chain(chunk.iter().map(|(uid, _)| rusqlite::types::Value::from(i64::from(*uid))));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), row_to_cached_message)
            .map_err(|e| format!("Failed to query thread messages: {e}"))?;
        for row in rows {
            let msg = row.map_err(|e| format!("Failed to read thread message row: {e}"))?;
            msgs.insert(msg.uid, msg);
        }
    }

    Ok(threads
        .iter()
        .filter_map(|(uid, key)| {
            let msg = msgs.remove(uid)?;
            let (thread_count, unread_count) = counts.get(key).copied().unwrap_or((1, 0));
            Some(ThreadedMessage { msg, thread_count, unread_count })
        })
        .collect())
}

/// Return the number of distinct threads in a folder (for pagination).
pub fn count_threads(conn: &Connection, folder: &str) -> Result<u32, String> {
    count_threads_in(conn, folder, DateRange::ALL)
}

/// The number of distinct threads among the messages of a folder that
/// `filter` lets through.
pub fn count_threads_in(conn: &Connection, folder: &str, filter: impl Into<ListFilter>) -> Result<u32, String> {
    let (cond, args) = filter.into().args(folder);
    conn.query_row(
        &format!(
            "SELECT COUNT(DISTINCT COALESCE(thread_id, CAST(uid AS TEXT)))
             FROM messages WHERE folder = ?{cond}"
        ),
        rusqlite::params_from_iter(args),
        |row| row.get(0),
    )
    .map_err(|e| format!("Failed to count threads: {e}"))
}

/// Update only the flags column for a specific message.
pub fn update_message_flags(
    conn: &Connection,
    folder: &str,
    uid: u32,
    flags_csv: &str,
) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET flags = ?1 WHERE folder = ?2 AND uid = ?3",
        params![flags_csv, folder, uid],
    )
    .map_err(|e| format!("Failed to update message flags: {e}"))?;
    Ok(())
}

/// Parameters for [`cache_message_body`].
#[derive(Default)]
pub struct CacheMessageBodyParams<'a> {
    pub html: Option<&'a str>,
    pub text: Option<&'a str>,
    pub attachments_json: Option<&'a str>,
    pub raw_headers: Option<&'a str>,
    pub email_theme: Option<i32>,
    /// Key of the inline parts (`""`: none). `None` only in old tests: the
    /// body is then treated as pre-V056 and converted when opened.
    pub inline_key: Option<&'a str>,
    /// The inline (cid:) parts the HTML refers to, stored under `inline_key`.
    pub inline_parts: &'a [crate::db::inline_parts::InlinePart],
    /// The message was just opened (Unix seconds): the cache keeps it for
    /// `BODY_CACHE_RECENT_OPEN_DAYS` (see `crate::body_cache`).
    pub opened_at: Option<i64>,
}

/// Cache a message body (HTML and/or plain text) along with attachment
/// metadata (as a JSON string) and the raw RFC-822 headers.
pub fn cache_message_body(
    conn: &Connection,
    folder: &str,
    uid: u32,
    p: CacheMessageBodyParams,
) -> Result<(), String> {
    let snippet = crate::snippet::make_snippet(p.text, p.html);
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    if let Some(key) = p.inline_key {
        crate::db::inline_parts::store(&tx, key, p.inline_parts)?;
    }
    tx.execute(
        "UPDATE messages
         SET body_html = ?1, body_text = ?2, body_cached = 1,
             attachments_json = ?3, raw_headers = ?4, email_theme = ?5, snippet = ?8, inline_key = ?9,
             body_opened_at = MAX(body_opened_at, COALESCE(?10, 0))
         WHERE folder = ?6 AND uid = ?7",
        params![p.html, p.text, p.attachments_json, p.raw_headers, p.email_theme, folder, uid, snippet, p.inline_key, p.opened_at],
    )
    .map_err(|e| format!("Failed to cache message body: {e}"))?;
    tx.commit().map_err(|e| format!("Failed to commit message body: {e}"))
}

/// What the deep indexer keeps of a body the cache policy does not keep (old
/// mail): the list preview and the attachment list. The body itself is only
/// in the search index, and fetched from IMAP when the message is opened.
pub fn record_uncached_body(
    conn: &Connection,
    folder: &str,
    uid: u32,
    text: Option<&str>,
    html: Option<&str>,
    attachments_json: Option<&str>,
) -> Result<(), String> {
    let snippet = crate::snippet::make_snippet(text, html);
    conn.execute(
        "UPDATE messages SET snippet = ?1, attachments_json = ?2 WHERE folder = ?3 AND uid = ?4",
        params![snippet, attachments_json, folder, uid],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to record the message preview: {e}"))
}

/// Cached messages whose date is to be read again from the server (V109),
/// per folder, at most `limit`. Rows whose message is gone are dropped first.
pub fn date_rechecks(conn: &Connection, limit: u32) -> Result<Vec<(String, Vec<u32>)>, String> {
    let err = |e: rusqlite::Error| format!("Failed to read date rechecks: {e}");
    conn.execute(
        "DELETE FROM date_recheck WHERE NOT EXISTS
             (SELECT 1 FROM messages m WHERE m.folder = date_recheck.folder AND m.uid = date_recheck.uid)",
        [],
    )
    .map_err(err)?;
    let mut stmt = conn
        .prepare_cached("SELECT folder, uid FROM date_recheck ORDER BY folder, uid LIMIT ?1")
        .map_err(err)?;
    let rows = stmt.query_map([limit], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))).map_err(err)?;
    let mut out: Vec<(String, Vec<u32>)> = Vec::new();
    for row in rows {
        let (folder, uid) = row.map_err(err)?;
        match out.last_mut() {
            Some((f, uids)) if *f == folder => uids.push(uid),
            _ => out.push((folder, vec![uid])),
        }
    }
    Ok(out)
}

/// Correct the date of cached messages read again from the server: `date`
/// and `date_epoch` only (body, flags and the rest stay), and the deep
/// indexer indexes a corrected one again. Returns the UIDs that changed;
/// their rechecks (`uids`, all of them) are done.
pub fn correct_dates(conn: &Connection, folder: &str, uids: &[u32], dates: &[(u32, &str, i64)]) -> Result<Vec<u32>, String> {
    let err = |e: rusqlite::Error| format!("Failed to correct dates: {e}");
    let tx = crate::db::write_tx(conn).map_err(err)?;
    let mut changed = Vec::new();
    {
        let mut update = tx
            .prepare_cached(
                "UPDATE messages SET date = ?3, date_epoch = ?4, indexed = 0
                 WHERE folder = ?1 AND uid = ?2 AND (date_epoch <> ?4 OR date <> ?3)",
            )
            .map_err(err)?;
        for &(uid, date, epoch) in dates {
            if update.execute(params![folder, uid, date, epoch]).map_err(err)? > 0 {
                changed.push(uid);
            }
        }
        let mut done = tx.prepare_cached("DELETE FROM date_recheck WHERE folder = ?1 AND uid = ?2").map_err(err)?;
        for uid in uids {
            done.execute(params![folder, uid]).map_err(err)?;
        }
    }
    tx.commit().map_err(err)?;
    Ok(changed)
}

/// The search index has these messages (body and attachments): the deep
/// indexer's cursor moves past them.
pub fn mark_indexed(conn: &Connection, messages: &[(String, u32)]) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    {
        let mut stmt = tx
            .prepare_cached("UPDATE messages SET indexed = 1 WHERE folder = ?1 AND uid = ?2")
            .map_err(|e| format!("Failed to prepare mark_indexed: {e}"))?;
        for (folder, uid) in messages {
            stmt.execute(params![folder, uid]).map_err(|e| format!("Failed to mark indexed: {e}"))?;
        }
    }
    tx.commit().map_err(|e| format!("Failed to commit mark_indexed: {e}"))
}

pub fn update_email_theme(
    conn: &Connection,
    folder: &str,
    uid: u32,
    email_theme: i32,
) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET email_theme = ?1 WHERE folder = ?2 AND uid = ?3",
        params![email_theme, folder, uid],
    )
    .map_err(|e| format!("Failed to update email theme: {e}"))?;
    Ok(())
}

/// Forgets every cached theme, so each mail's theme is detected again (by
/// the current classifier) the next time it is opened. Returns how many.
pub fn clear_email_themes(conn: &Connection) -> Result<usize, String> {
    conn.execute("UPDATE messages SET email_theme = NULL WHERE email_theme IS NOT NULL", [])
        .map_err(|e| format!("Failed to clear email themes: {e}"))
}

/// The server database key of [`reclassify_email_themes`]. Bump the version
/// when the classifier (`email_theme::detect_email_theme`) changes enough
/// that mail detected before should be detected again.
pub const EMAIL_THEME_MARKER: &str = "email_theme_v3";

/// Once per [`EMAIL_THEME_MARKER`] (the server database remembers): the
/// cached theme of every user's mail is cleared, so the current classifier
/// detects it again lazily when the mail is next opened. Returns how many
/// themes were cleared, or `None` when it ran before. A user whose database
/// cannot be opened is logged and skipped; the marker is set anyway, as
/// a stale theme only affects dark-mode dimming.
pub async fn reclassify_email_themes(
    server_db: &crate::db::server::ServerDb,
    db_pool_manager: &crate::db::pool::DbPoolManager,
    data_dir: &str,
) -> Result<Option<usize>, String> {
    use crate::db::server;
    if server::with_server_db(server_db, |c| server::meta(c, EMAIL_THEME_MARKER)).await?.is_some() {
        return Ok(None);
    }
    let mut cleared = 0;
    for user in crate::db::pool::users_with_db(data_dir) {
        match crate::db::pool::with_user_db(db_pool_manager, &user, clear_email_themes).await {
            Ok(n) => cleared += n,
            Err(e) => tracing::warn!(error = %e, "Could not clear a user's cached email themes"),
        }
    }
    let now = chrono::Utc::now().timestamp().to_string();
    server::with_server_db(server_db, move |c| server::set_meta(c, EMAIL_THEME_MARKER, &now)).await?;
    Ok(Some(cleared))
}

/// Cached body data including attachment metadata and raw headers.
pub struct CachedBody {
    pub html: Option<String>,
    pub text: Option<String>,
    pub attachments_json: Option<String>,
    pub raw_headers: Option<String>,
    pub email_theme: Option<i32>,
    /// See [`CacheMessageBodyParams::inline_key`]; `None` = cached before V056.
    pub inline_key: Option<String>,
}

/// Fill in the preview of up to `limit` cached messages that have none, walking
/// the table by rowid from `after_rowid`. Returns the last rowid looked at (pass
/// it back next time; unchanged means done) and how many previews were set.
/// Messages with an empty body keep an empty preview and are not revisited.
pub fn backfill_snippets(conn: &Connection, after_rowid: i64, limit: u32) -> Result<(i64, usize), String> {
    let rows: Vec<(i64, Option<String>, Option<String>)> = {
        let mut stmt = conn
            .prepare(
                "SELECT rowid, body_text, body_html FROM messages
                 WHERE rowid > ?1 AND body_cached = 1 AND snippet = ''
                 ORDER BY rowid LIMIT ?2",
            )
            .map_err(|e| format!("Failed to prepare backfill_snippets: {e}"))?;
        stmt.query_map(params![after_rowid, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| format!("Failed to query backfill_snippets: {e}"))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("Failed to read backfill_snippets row: {e}"))?
    };
    let mut last = after_rowid;
    let mut updated = 0;
    for (rowid, text, html) in rows {
        last = rowid;
        let snippet = crate::snippet::make_snippet(text.as_deref(), html.as_deref());
        if !snippet.is_empty() {
            conn.execute("UPDATE messages SET snippet = ?1 WHERE rowid = ?2", params![snippet, rowid])
                .map_err(|e| format!("Failed to set snippet: {e}"))?;
            updated += 1;
        }
    }
    Ok((last, updated))
}

/// The deep indexer could not fetch this body; after three failures it is skipped.
pub fn mark_index_failure(conn: &Connection, folder: &str, uid: u32) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET index_failures = index_failures + 1 WHERE folder = ?1 AND uid = ?2",
        params![folder, uid],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to mark index failure: {e}"))
}

/// A message's plain-text and HTML parts, either possibly missing.
pub type BodyParts = (Option<String>, Option<String>);

/// The cached plain-text and HTML parts of a message (`None` when its body
/// is not cached).
pub fn cached_body_parts(conn: &Connection, folder: &str, uid: u32) -> Result<Option<BodyParts>, String> {
    conn.query_row(
        "SELECT body_text, body_html FROM messages WHERE folder = ?1 AND uid = ?2 AND body_cached = 1",
        params![folder, uid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(|e| format!("Failed to get cached body: {e}"))
}

/// Return the cached body if `body_cached = 1`, otherwise `None`.
pub fn get_cached_body(
    conn: &Connection,
    folder: &str,
    uid: u32,
) -> Result<Option<CachedBody>, String> {
    let result = conn.query_row(
        "SELECT body_cached, body_html, body_text, attachments_json, raw_headers, email_theme, inline_key
         FROM messages
         WHERE folder = ?1 AND uid = ?2",
        params![folder, uid],
        |row| {
            let cached: i32 = row.get(0)?;
            if cached == 1 {
                Ok(Some(CachedBody {
                    html: row.get(1)?,
                    text: row.get(2)?,
                    attachments_json: row.get(3)?,
                    raw_headers: row.get(4)?,
                    email_theme: row.get(5)?,
                    inline_key: row.get(6)?,
                }))
            } else {
                Ok(None)
            }
        },
    );

    match result {
        Ok(body) => Ok(body),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to get cached body: {e}")),
    }
}

/// Return a single message by folder and UID, or None if not found.
pub fn get_single_message(conn: &Connection, folder: &str, uid: u32) -> Result<Option<CachedMessage>, String> {
    let sql = format!(
        "SELECT {MSG_SELECT_COLS}
         FROM messages
         WHERE folder = ?1 AND uid = ?2"
    );

    let result = conn.query_row(&sql, params![folder, uid], |row| {
        row_to_cached_message(row)
    });

    match result {
        Ok(msg) => Ok(Some(msg)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to get single message: {e}")),
    }
}

/// Find the folder and UID for a message by its Message-ID header value.
/// Returns `None` if not in the local cache.
pub fn find_by_message_id(conn: &Connection, message_id: &str) -> Result<Option<(String, u32)>, String> {
    let result = conn.query_row(
        "SELECT folder, uid FROM messages WHERE message_id = ?1 LIMIT 1",
        params![message_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?)),
    );
    match result {
        Ok(pair) => Ok(Some(pair)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to find message by id: {e}")),
    }
}

/// Return the subset of `uids` that have a cached row in `folder`.
///
/// Used by bulk message operations to tell the caller which requested UIDs
/// didn't correspond to an actual message (already deleted elsewhere, stale
/// client state, a bad ID), instead of silently doing nothing for them.
pub fn filter_existing_uids(
    conn: &Connection,
    folder: &str,
    uids: &[u32],
) -> Result<std::collections::HashSet<u32>, String> {
    if uids.is_empty() {
        return Ok(std::collections::HashSet::new());
    }

    let placeholders: Vec<String> = (2..=uids.len() + 1).map(|i| format!("?{i}")).collect();
    let sql = format!(
        "SELECT uid FROM messages WHERE folder = ?1 AND uid IN ({})",
        placeholders.join(", ")
    );

    let mut stmt = conn.prepare(&sql).map_err(|e| format!("prepare error: {e}"))?;
    let mut params: Vec<&dyn rusqlite::types::ToSql> = vec![&folder];
    params.extend(uids.iter().map(|u| u as &dyn rusqlite::types::ToSql));

    let rows = stmt
        .query_map(params.as_slice(), |row| row.get::<_, u32>(0))
        .map_err(|e| format!("Failed to query existing uids: {e}"))?;

    let mut found = std::collections::HashSet::with_capacity(uids.len());
    for row in rows {
        found.insert(row.map_err(|e| format!("Failed to read uid row: {e}"))?);
    }
    Ok(found)
}

/// The messages of the conversations that `uids` stand for in a folder's list
/// with conversations on: every message in `folder` that `filter` lets
/// through and is in the same thread as one of `uids` (grouped as
/// `get_threaded_messages_in` groups them), oldest first, with `uids`
/// themselves always among them. Returns those and the UIDs of `uids` not in
/// the cache (sorted).
pub fn conversation_uids_in(
    conn: &Connection,
    folder: &str,
    filter: impl Into<ListFilter>,
    uids: &[u32],
) -> Result<(Vec<u32>, Vec<u32>), String> {
    use std::collections::HashSet;
    let mut keys: Vec<String> = Vec::new();
    let mut found: HashSet<u32> = HashSet::new();
    for chunk in uids.chunks(IN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn
            .prepare(&format!("SELECT uid, {THREAD_KEY} FROM messages WHERE folder = ? AND uid IN ({placeholders})"))
            .map_err(|e| format!("Failed to prepare conversation keys: {e}"))?;
        let args = std::iter::once(rusqlite::types::Value::from(folder.to_string()))
            .chain(chunk.iter().map(|uid| rusqlite::types::Value::from(i64::from(*uid))));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("Failed to query conversation keys: {e}"))?;
        for row in rows {
            let (uid, key) = row.map_err(|e| format!("Failed to read conversation key: {e}"))?;
            found.insert(uid);
            keys.push(key);
        }
    }
    keys.sort_unstable();
    keys.dedup();

    let (cond, filter_args) = filter.into().args(folder);
    let mut members: Vec<(i64, u32)> = Vec::new();
    for chunk in keys.chunks(IN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT date_epoch, uid FROM messages WHERE folder = ?{cond} AND {THREAD_KEY} IN ({placeholders})"
            ))
            .map_err(|e| format!("Failed to prepare conversation members: {e}"))?;
        let args = filter_args.iter().cloned().chain(chunk.iter().map(|k| rusqlite::types::Value::from(k.clone())));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or(0), r.get::<_, u32>(1)?)))
            .map_err(|e| format!("Failed to query conversation members: {e}"))?;
        for row in rows {
            members.push(row.map_err(|e| format!("Failed to read conversation member: {e}"))?);
        }
    }
    members.sort_unstable();
    let mut out: Vec<u32> = members.into_iter().map(|(_, uid)| uid).collect();
    // The rows themselves, also when the filter no longer lets them through
    // (read since the Unread list was loaded).
    let mut listed: HashSet<u32> = out.iter().copied().collect();
    for uid in uids {
        if found.contains(uid) && listed.insert(*uid) {
            out.push(*uid);
        }
    }
    let mut missing: Vec<u32> = uids.iter().copied().filter(|u| !found.contains(u)).collect();
    missing.sort_unstable();
    missing.dedup();
    Ok((out, missing))
}

/// Delete a single message by folder and UID.
pub fn delete_message(conn: &Connection, folder: &str, uid: u32) -> Result<(), String> {
    conn.execute(
        "DELETE FROM messages WHERE folder = ?1 AND uid = ?2",
        params![folder, uid],
    )
    .map_err(|e| format!("Failed to delete message: {e}"))?;
    Ok(())
}

/// Return `(folder, uid)` pairs for messages the search index does not have
/// the body of yet (`indexed = 0`, whether or not a body is cached),
/// ordered by date_epoch DESC (most recent first), limited to `limit`, skipping
/// the first `offset` (messages that already failed in this run).
/// Used by the deep-index background task to know which bodies to fetch.
///
/// Folders the search index excludes (junk and trash, see
/// [`crate::folder_kind`]) are left out here: the indexer never caches
/// their bodies, so returning them would keep the same rows at the head of the
/// queue forever and stall indexing of everything older.
pub fn get_unindexed_messages(conn: &Connection, limit: u32, offset: u32) -> Result<Vec<(String, u32)>, String> {
    let sql = format!(
        "SELECT folder, uid FROM messages
         WHERE indexed = 0 AND index_failures < 3 AND {}
         ORDER BY date_epoch DESC
         LIMIT ?1 OFFSET ?2",
        crate::folder_kind::sql_not_excluded(conn, "folder")
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare get_unindexed_messages: {e}"))?;

    let rows = stmt
        .query_map(params![limit, offset], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })
        .map_err(|e| format!("Failed to query unindexed messages: {e}"))?;

    let mut result = Vec::new();
    for row in rows {
        result.push(row.map_err(|e| format!("Failed to read unindexed row: {e}"))?);
    }
    Ok(result)
}

/// Return all (uid, flags_csv) pairs for a folder, for reconciliation.
/// Fetch all cached messages with uid > min_uid in a folder.
/// Used by the IDLE pipeline to find newly arrived messages for processing.
pub fn get_messages_after_uid(
    conn: &Connection,
    folder: &str,
    min_uid: u32,
) -> Result<Vec<CachedMessage>, String> {
    let sql = format!(
        "SELECT {MSG_SELECT_COLS} FROM messages WHERE folder = ?1 AND uid > ?2 ORDER BY uid ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("prepare error: {e}"))?;
    let rows = stmt
        .query_map(rusqlite::params![folder, min_uid], row_to_cached_message)
        .map_err(|e| format!("query error: {e}"))?;
    let mut msgs = Vec::new();
    for row in rows {
        msgs.push(row.map_err(|e| format!("row error: {e}"))?);
    }
    Ok(msgs)
}

pub fn list_messages_in_folder(conn: &Connection, folder: &str) -> Result<Vec<CachedMessage>, String> {
    let sql = format!(
        "SELECT {MSG_SELECT_COLS} FROM messages WHERE folder = ?1 ORDER BY uid ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("prepare error: {e}"))?;
    let rows = stmt
        .query_map(rusqlite::params![folder], row_to_cached_message)
        .map_err(|e| format!("query error: {e}"))?;
    let mut msgs = Vec::new();
    for row in rows {
        msgs.push(row.map_err(|e| format!("row error: {e}"))?);
    }
    Ok(msgs)
}

pub fn get_all_uids_and_flags(conn: &Connection, folder: &str) -> Result<Vec<(u32, String)>, String> {
    let mut stmt = conn
        .prepare("SELECT uid, flags FROM messages WHERE folder = ?1")
        .map_err(|e| format!("Failed to prepare get_all_uids_and_flags: {e}"))?;
    let rows = stmt
        .query_map(params![folder], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("Failed to query uids and flags: {e}"))?;

    let mut result = Vec::new();
    for row in rows {
        result.push(row.map_err(|e| format!("Failed to read uid/flags row: {e}"))?);
    }
    Ok(result)
}

/// Find messages related to the given `target_message_id` for threading.
///
/// Returns messages where:
/// - `message_id` equals `target_message_id`, OR
/// - `in_reply_to` equals `target_message_id`, OR
/// - `references_header` contains `target_message_id`
pub fn get_thread_messages(
    conn: &Connection,
    target_message_id: &str,
) -> Result<Vec<CachedMessage>, String> {
    // Every column here is indexed. Messages whose References name the target
    // are found through thread_id (the first id in References, see
    // compute_thread_id): a `references_header LIKE '%id%'` scan read the whole
    // table, about half a second per id on a 100k-message cache, and
    // get_full_thread runs one query per id in the thread.
    let sql = format!(
        "SELECT {MSG_SELECT_COLS}
         FROM messages
         WHERE message_id = ?1
            OR in_reply_to = ?1
            OR thread_id = ?1
         ORDER BY date_epoch ASC"
    );

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare get_thread_messages: {e}"))?;

    let rows = stmt
        .query_map(params![target_message_id], |row| {
            row_to_cached_message(row)
        })
        .map_err(|e| format!("Failed to query thread messages: {e}"))?;

    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.map_err(|e| format!("Failed to read thread message row: {e}"))?);
    }
    Ok(messages)
}

/// Build a complete email thread by transitively walking the References chain.
///
/// Starting from `message_id` and the optional space-separated `references` string,
/// this function repeatedly queries related messages (via `get_thread_messages`) and
/// collects every message_id, in_reply_to, and references_header ID it encounters.
/// The process repeats until no new IDs are discovered (transitive closure).
///
/// The result is deduplicated by `(folder, uid)` and sorted by `date_epoch` ascending.
pub fn get_full_thread(
    conn: &Connection,
    message_id: &str,
    references: Option<&str>,
) -> Result<Vec<CachedMessage>, String> {
    use std::collections::HashSet;

    // Step 1: Seed the set of known message IDs.
    let mut known_ids: HashSet<String> = HashSet::new();
    known_ids.insert(message_id.to_string());
    if let Some(refs) = references {
        for id in refs.split_whitespace() {
            if !id.is_empty() {
                known_ids.insert(id.to_string());
            }
        }
    }

    // Step 2-4: Iteratively query until no new IDs are found.
    let mut processed_ids: HashSet<String> = HashSet::new();
    let mut all_messages: Vec<CachedMessage> = Vec::new();

    loop {
        // Find IDs we haven't queried yet.
        let to_query: Vec<String> = known_ids
            .difference(&processed_ids)
            .cloned()
            .collect();

        if to_query.is_empty() {
            break;
        }

        for id in &to_query {
            processed_ids.insert(id.clone());

            let found = get_thread_messages(conn, id)?;
            for msg in found {
                // Extract IDs from each found message and add to known set.
                if let Some(ref mid) = msg.message_id
                    && !mid.is_empty()
                {
                    known_ids.insert(mid.clone());
                }
                if let Some(ref irt) = msg.in_reply_to
                    && !irt.is_empty()
                {
                    known_ids.insert(irt.clone());
                }
                if let Some(ref refs) = msg.references_header {
                    for r in refs.split_whitespace() {
                        if !r.is_empty() {
                            known_ids.insert(r.to_string());
                        }
                    }
                }
                all_messages.push(msg);
            }
        }
    }

    // Step 5: Deduplicate by (folder, uid) pair.
    let mut seen: HashSet<(String, u32)> = HashSet::new();
    all_messages.retain(|msg| seen.insert((msg.folder.clone(), msg.uid)));

    // Step 6: Sort by date_epoch ascending.
    all_messages.sort_by_key(|msg| msg.date_epoch);

    Ok(all_messages)
}

/// Filter criteria for [`search_messages_sqlite`].
#[derive(Default)]
pub struct SearchFilters<'a> {
    pub folder: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    /// `subject:` - text the subject must contain.
    pub subject: Option<&'a str>,
    pub date_from: Option<i64>,
    pub date_to: Option<i64>,
    /// Filters every search stage applies, also as a post-filter on the
    /// full-text index and IMAP server hits.
    pub post: PostFilters,
}

/// Filters on cached message state that every search stage applies: the
/// SQLite stage in its query, the full-text index and the IMAP server search
/// as a post-filter on their hits via [`message_matches`]. This is where tag
/// filters and negated operators (`-from:`, `-tag:`, ...) live.
#[derive(Debug, Clone, Default)]
pub struct PostFilters {
    pub has_attachment: Option<bool>,
    /// Meeting invitations (a calendar part in the cached message).
    pub has_invite: Option<bool>,
    pub is_read: Option<bool>,
    pub is_flagged: Option<bool>,
    /// Tags the message must have (all of them).
    pub tags: Vec<crate::db::tags::TagRef>,
    /// Tags the message must not have.
    pub not_tags: Vec<crate::db::tags::TagRef>,
    /// `-from:` - sender address or name must not contain any of these.
    pub not_from: Vec<String>,
    /// `-to:` - recipients must not contain any of these.
    pub not_to: Vec<String>,
    /// `cc:` - the Cc addresses must contain each of these.
    pub cc: Vec<String>,
    /// `-cc:` - the Cc addresses must not contain any of these.
    pub not_cc: Vec<String>,
    /// `-subject:` - subject must not contain any of these.
    pub not_subject: Vec<String>,
    /// `-in:` - folders (case-insensitive) to leave out.
    pub not_folders: Vec<String>,
}

/// `%text%` for LIKE ... ESCAPE '\', with the user's `%`, `_` and `\` literal.
fn like_contains(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}

impl PostFilters {
    pub fn is_empty(&self) -> bool {
        self.has_attachment.is_none()
            && self.has_invite.is_none()
            && self.is_read.is_none()
            && self.is_flagged.is_none()
            && self.tags.is_empty()
            && self.not_tags.is_empty()
            && self.not_from.is_empty()
            && self.not_to.is_empty()
            && self.cc.is_empty()
            && self.not_cc.is_empty()
            && self.not_subject.is_empty()
            && self.not_folders.is_empty()
    }

    /// SQL conditions on table `messages`; parameters are appended to
    /// `params` and numbered after the ones already there.
    fn conditions(&self, params: &mut Vec<Box<dyn rusqlite::types::ToSql>>) -> Vec<String> {
        let mut conditions = Vec::new();
        let push = |params: &mut Vec<Box<dyn rusqlite::types::ToSql>>, value: Box<dyn rusqlite::types::ToSql>| {
            params.push(value);
            params.len()
        };
        if let Some(ha) = self.has_attachment {
            let i = push(params, Box::new(ha as i32));
            conditions.push(format!("has_attachments = ?{i}"));
        }
        match self.has_invite {
            Some(true) => conditions.push("is_invite = 1".to_string()),
            Some(false) => conditions.push("is_invite = 0".to_string()),
            None => {}
        }
        if let Some(read) = self.is_read {
            conditions.push(format!("instr(flags, '\\Seen') {} 0", if read { ">" } else { "=" }));
        }
        if let Some(flagged) = self.is_flagged {
            conditions.push(format!("instr(flags, '\\Flagged') {} 0", if flagged { ">" } else { "=" }));
        }
        for (tags, negate) in [(&self.tags, false), (&self.not_tags, true)] {
            for tag in tags {
                let kw = push(params, Box::new(crate::db::tags::keyword_needle(&tag.keyword)));
                let id = push(params, Box::new(tag.id.clone()));
                let cond = crate::db::tags::has_tag_sql(kw, id);
                conditions.push(if negate { format!("NOT {cond}") } else { cond });
            }
        }
        for f in &self.not_from {
            let i = push(params, Box::new(like_contains(f)));
            conditions.push(format!(
                "NOT (COALESCE(from_address, '') LIKE ?{i} ESCAPE '\\' OR COALESCE(from_name, '') LIKE ?{i} ESCAPE '\\')"
            ));
        }
        for t in &self.not_to {
            let i = push(params, Box::new(like_contains(t)));
            conditions.push(format!(
                "NOT (COALESCE(to_addresses, '') LIKE ?{i} ESCAPE '\\' OR COALESCE(cc_addresses, '') LIKE ?{i} ESCAPE '\\')"
            ));
        }
        for (values, negate) in [(&self.cc, false), (&self.not_cc, true)] {
            for c in values {
                let i = push(params, Box::new(like_contains(c)));
                conditions.push(format!("COALESCE(cc_addresses, '') {}LIKE ?{i} ESCAPE '\\'", if negate { "NOT " } else { "" }));
            }
        }
        for t in &self.not_subject {
            let i = push(params, Box::new(like_contains(t)));
            conditions.push(format!("COALESCE(subject, '') NOT LIKE ?{i} ESCAPE '\\'"));
        }
        for f in &self.not_folders {
            let i = push(params, Box::new(f.to_lowercase()));
            conditions.push(format!("lower(folder) <> ?{i}"));
        }
        conditions
    }
}

/// Whether a cached message passes `filters` (for hits from the full-text
/// index or the IMAP server, which can't apply them themselves).
pub fn message_matches(conn: &Connection, folder: &str, uid: u32, filters: &PostFilters) -> Result<bool, String> {
    if filters.is_empty() {
        return Ok(true);
    }
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(folder.to_string()), Box::new(uid)];
    let conditions = filters.conditions(&mut params);
    let sql = format!(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE folder = ?1 AND uid = ?2 AND {})",
        conditions.join(" AND ")
    );
    conn.query_row(&sql, rusqlite::params_from_iter(params.iter().map(|p| p.as_ref())), |row| row.get(0))
        .map_err(|e| format!("Failed to check search filters: {e}"))
}

/// Search the SQLite message cache using LIKE for text matches across
/// subject, from_name, from_address, and to_addresses.
/// This provides comprehensive results independent of the tantivy index state.
pub fn search_messages_sqlite(
    conn: &Connection,
    text: &str,
    filters: SearchFilters,
    limit: usize,
) -> Result<Vec<CachedMessage>, String> {
    let SearchFilters { folder, from, to, subject, date_from, date_to, post } = filters;
    let mut conditions = Vec::new();
    let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let mut idx = 1u32;

    // Exclude Trash/Spam/Junk from search results (same as tantivy).
    conditions.push(crate::folder_kind::sql_not_excluded(conn, "folder"));

    if !text.is_empty() {
        let pattern = format!("%{text}%");
        conditions.push(format!(
            "(subject LIKE ?{idx} OR from_name LIKE ?{idx} OR from_address LIKE ?{idx} OR to_addresses LIKE ?{idx})"
        ));
        param_values.push(Box::new(pattern));
        idx += 1;
    }

    if let Some(s) = subject {
        conditions.push(format!("subject LIKE ?{idx} ESCAPE '\\'"));
        param_values.push(Box::new(like_contains(s)));
        idx += 1;
    }

    if let Some(f) = folder {
        conditions.push(format!("folder = ?{idx}"));
        param_values.push(Box::new(f.to_string()));
        idx += 1;
    }

    if let Some(f) = from {
        if f.contains('@') {
            conditions.push(format!("from_address = ?{idx}"));
        } else {
            conditions.push(format!("from_name LIKE ?{idx}"));
        }
        let val = if f.contains('@') { f.to_string() } else { format!("%{f}%") };
        param_values.push(Box::new(val));
        idx += 1;
    }

    if let Some(t) = to {
        conditions.push(format!("to_addresses LIKE ?{idx}"));
        param_values.push(Box::new(format!("%{t}%")));
        idx += 1;
    }

    if let Some(df) = date_from {
        conditions.push(format!("date_epoch >= ?{idx}"));
        param_values.push(Box::new(df));
        idx += 1;
    }

    if let Some(dt) = date_to {
        conditions.push(format!("date_epoch <= ?{idx}"));
        param_values.push(Box::new(dt));
        idx += 1;
    }

    let _ = idx; // numbering continues from param_values.len() below
    conditions.extend(post.conditions(&mut param_values));

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };

    let sql = format!(
        "SELECT {MSG_SELECT_COLS}
         FROM messages
         {where_clause}
         ORDER BY date_epoch DESC
         LIMIT ?{}", param_values.len() + 1
    );

    param_values.push(Box::new(limit as i64));

    let params_refs: Vec<&dyn rusqlite::types::ToSql> = param_values.iter().map(|b| b.as_ref()).collect();

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare search query: {e}"))?;

    let rows = stmt
        .query_map(rusqlite::params_from_iter(params_refs), |row| {
            row_to_cached_message(row)
        })
        .map_err(|e| format!("Failed to execute search query: {e}"))?;

    let mut results = Vec::new();
    for row in rows {
        results.push(row.map_err(|e| format!("Failed to read search row: {e}"))?);
    }
    Ok(results)
}

/// A cached message as the search index needs it (see `crate::search::rebuild`).
pub struct IndexRow {
    pub rowid: i64,
    pub uid: u32,
    pub folder: String,
    pub subject: String,
    pub from_address: String,
    pub from_name: String,
    pub to_addresses: String,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub date_epoch: i64,
    pub has_attachments: bool,
    /// Attachment metadata of the cached body (JSON list with `filename`).
    pub attachments_json: Option<String>,
    /// The body is cached (`body_text` / `body_html`); otherwise it is fetched.
    pub body_cached: bool,
}

impl IndexRow {
    /// Names of the attachments in `attachments_json` (not the images the
    /// HTML shows inline).
    pub fn attachment_names(&self) -> Vec<String> {
        #[derive(serde::Deserialize)]
        struct Meta {
            filename: Option<String>,
            #[serde(default)]
            inline: bool,
        }
        self.attachments_json
            .as_deref()
            .and_then(|j| serde_json::from_str::<Vec<Meta>>(j).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|m| !m.inline)
            .filter_map(|m| m.filename.filter(|f| !f.trim().is_empty()))
            .collect()
    }
}

const INDEX_ROW_COLUMNS: &str = "rowid, uid, folder, subject, from_address, from_name, to_addresses, body_text, body_html,
                date_epoch, has_attachments, attachments_json, body_cached";

fn index_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<IndexRow> {
    Ok(IndexRow {
        rowid: r.get(0)?,
        uid: r.get(1)?,
        folder: r.get(2)?,
        subject: r.get(3)?,
        from_address: r.get(4)?,
        from_name: r.get(5)?,
        to_addresses: r.get(6)?,
        body_text: r.get(7)?,
        body_html: r.get(8)?,
        date_epoch: r.get(9)?,
        has_attachments: r.get::<_, i64>(10)? != 0,
        attachments_json: r.get(11)?,
        body_cached: r.get::<_, i64>(12)? != 0,
    })
}

/// The next `limit` cached messages after `after_rowid`, skipping folders
/// that are not searched (junk, trash).
pub fn index_rows_after(conn: &Connection, after_rowid: i64, limit: u32) -> Result<Vec<IndexRow>, String> {
    let sql = format!(
        "SELECT {INDEX_ROW_COLUMNS}
         FROM messages WHERE rowid > ?1 AND {} ORDER BY rowid LIMIT ?2",
        crate::folder_kind::sql_not_excluded(conn, "folder")
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare index_rows_after: {e}"))?;
    stmt.query_map(params![after_rowid, limit], index_row)
        .and_then(|rows| rows.collect())
        .map_err(|e| format!("Failed to read messages for indexing: {e}"))
}

/// One cached message as the search index needs it.
pub fn index_row_of(conn: &Connection, folder: &str, uid: u32) -> Result<Option<IndexRow>, String> {
    conn.query_row(&format!("SELECT {INDEX_ROW_COLUMNS} FROM messages WHERE folder = ?1 AND uid = ?2"), params![folder, uid], index_row)
        .optional()
        .map_err(|e| format!("Failed to read the message for indexing: {e}"))
}

/// Messages in the cache, and how many of them have their body cached.
pub fn cache_counts(conn: &Connection) -> Result<(u64, u64), String> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(body_cached), 0) FROM messages",
        [],
        |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
    )
    .map_err(|e| format!("Failed to count messages: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::folders::upsert_folder;
    use crate::db::pool::open_test_db;

    #[test]
    fn a_huge_sender_name_is_kept_short() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        let name = format!("Å{}", " x".repeat(50_000));
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: &name, to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })
            .unwrap();
        let kept: String = conn.query_row("SELECT from_name FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(kept.chars().count(), MAX_FROM_NAME_CHARS);
        assert!(kept.starts_with("Å x x"));
    }

    /// Helper: insert a folder so that the foreign key constraint is satisfied.
    fn ensure_folder(conn: &Connection, name: &str) {
        upsert_folder(conn, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 }).unwrap();
    }

    /// Helper: insert a sample message.
    fn insert_sample(conn: &Connection, folder: &str, uid: u32, date: &str) {
        upsert_message(conn, folder, uid, UpsertMessageParams { message_id: Some(&format!("<msg-{uid}@example.com>")), in_reply_to: None, references_header: None, subject: &format!("Subject {uid}"), from_address: "alice@example.com", from_name: "Alice", to_json: "[]", cc_json: "[]", date, date_epoch: parse_date_epoch(date), flags_csv: "\\Seen", size: 1024, has_attachments: false, snippet: "snippet", reaction: None })
        .unwrap();
    }

    fn insert_search_sample(conn: &Connection, folder: &str, uid: u32, from: &str, subject: &str, flags: &str) {
        // Not ensure_folder: replacing the folder row would cascade to its messages.
        conn.execute("INSERT OR IGNORE INTO folders (name) VALUES (?1)", params![folder]).unwrap();
        upsert_message(conn, folder, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject, from_address: from, from_name: "", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: i64::from(uid), flags_csv: flags, size: 1, has_attachments: false, snippet: "", reaction: None })
            .unwrap();
    }

    fn search_uids(conn: &Connection, post: PostFilters) -> Vec<u32> {
        let mut uids: Vec<u32> = search_messages_sqlite(conn, "", SearchFilters { post: post.clone(), ..Default::default() }, 100)
            .unwrap()
            .into_iter()
            .map(|m| m.uid)
            .collect();
        uids.sort_unstable();
        // The post-filter for index and server hits must agree with the query.
        for (folder, uid) in [("INBOX", 1), ("INBOX", 2), ("Archive", 3), ("INBOX", 4)] {
            assert_eq!(message_matches(conn, folder, uid, &post).unwrap(), uids.contains(&uid), "{folder}/{uid} {post:?}");
        }
        uids
    }

    fn tag(keyword: &str) -> crate::db::tags::TagRef {
        crate::db::tags::TagRef { id: String::new(), keyword: keyword.to_string() }
    }

    /// Helper: a message at `epoch`, read or unread, optionally a reply to `<parent@example.com>`.
    fn insert_at(conn: &Connection, folder: &str, uid: u32, epoch: i64, seen: bool, reply: bool) {
        let mid = format!("<y{uid}@example.com>");
        let mid = if uid == 1 { "<parent@example.com>".to_string() } else { mid };
        upsert_message(conn, folder, uid, UpsertMessageParams { message_id: Some(&mid), in_reply_to: reply.then_some("<parent@example.com>"), references_header: reply.then_some("<parent@example.com>"), subject: "Year", from_address: "alice@example.com", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: if seen { "\\Seen" } else { "" }, size: 1, has_attachments: false, snippet: "", reaction: None })
            .unwrap();
    }

    /// 2025-01-01T00:00:00Z
    const NEW_YEAR_2025: i64 = 1_735_689_600;

    #[test]
    fn year_range_follows_the_time_zone() {
        let r = DateRange::year(2025, 0).unwrap();
        assert_eq!(r, DateRange { after: NEW_YEAR_2025, before: 1_767_225_600 });
        // UTC+1: New Year comes an hour earlier in UTC.
        let r = DateRange::year(2025, 60).unwrap();
        assert_eq!(r.after, NEW_YEAR_2025 - 3600);
        // UTC-5.
        assert_eq!(DateRange::year(2025, -300).unwrap().after, NEW_YEAR_2025 + 5 * 3600);
    }

    #[test]
    fn count_by_year_groups_in_the_users_time_zone() {
        let conn = open_test_db();
        ensure_folder(&conn, "Archive");
        ensure_folder(&conn, "INBOX");
        // 23:30 UTC on New Year's Eve: still 2024 in UTC, already 2025 in UTC+1.
        insert_at(&conn, "Archive", 1, NEW_YEAR_2025 - 1800, true, false);
        // 00:30 UTC on New Year's Day: 2025 in UTC and UTC+1, 2024 in UTC-5.
        insert_at(&conn, "Archive", 2, NEW_YEAR_2025 + 1800, false, false);
        insert_at(&conn, "Archive", 3, NEW_YEAR_2025 + 200 * 86_400, true, false);
        // 2023, unread.
        insert_at(&conn, "Archive", 4, NEW_YEAR_2025 - 400 * 86_400, false, false);
        // Another folder is not counted.
        insert_at(&conn, "INBOX", 5, NEW_YEAR_2025, false, false);

        let y = |year, count, unread| YearCount { year, count, unread };
        assert_eq!(count_by_year(&conn, "Archive", 0).unwrap(), vec![y(2025, 2, 1), y(2024, 1, 0), y(2023, 1, 1)]);
        assert_eq!(count_by_year(&conn, "Archive", 60).unwrap(), vec![y(2025, 3, 1), y(2023, 1, 1)]);
        assert_eq!(count_by_year(&conn, "Archive", -300).unwrap(), vec![y(2025, 1, 0), y(2024, 2, 1), y(2023, 1, 1)]);
        assert!(count_by_year(&conn, "Empty", 0).unwrap().is_empty());

        // The year's list holds exactly what the year's count says.
        for tz in [0, 60, -300] {
            for yc in count_by_year(&conn, "Archive", tz).unwrap() {
                let range = DateRange::year(yc.year, tz).unwrap();
                assert_eq!(count_messages_in(&conn, "Archive", range).unwrap(), yc.count, "{yc:?} tz {tz}");
                assert_eq!(get_messages_in(&conn, "Archive", range, 0, 100).unwrap().len() as u32, yc.count);
            }
        }
    }

    #[test]
    fn year_counts_use_index_only_scans() {
        let conn = open_test_db();
        let plan = |sql: &str| -> Vec<String> {
            conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(params!["Archive", 3600], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        let all = plan("SELECT CAST(strftime('%Y', date_epoch + ?2, 'unixepoch') AS INTEGER) AS y, COUNT(*) FROM messages WHERE folder = ?1 GROUP BY y");
        assert!(all.iter().any(|p| p.contains("COVERING INDEX")), "{all:?}");
        let unread = plan("SELECT CAST(strftime('%Y', date_epoch + ?2, 'unixepoch') AS INTEGER) AS y, COUNT(*) FROM messages WHERE folder = ?1 AND flags NOT LIKE '%\\Seen%' GROUP BY y");
        assert!(unread.iter().any(|p| p.contains("idx_messages_folder_unread_date")), "{unread:?}");
    }

    #[test]
    fn year_list_pages_through_one_year_only() {
        let conn = open_test_db();
        ensure_folder(&conn, "Archive");
        // 120 messages in 2025 (one a day), 30 in 2024, 10 in 2026.
        for i in 0..120u32 {
            insert_at(&conn, "Archive", 1000 + i, NEW_YEAR_2025 + i64::from(i) * 86_400, true, false);
        }
        for i in 0..30u32 {
            insert_at(&conn, "Archive", 2000 + i, NEW_YEAR_2025 - 86_400 * (1 + i64::from(i)), true, false);
        }
        for i in 0..10u32 {
            insert_at(&conn, "Archive", 3000 + i, 1_767_225_600 + i64::from(i) * 86_400, true, false);
        }
        let year = DateRange::year(2025, 0).unwrap();
        assert_eq!(count_threads_in(&conn, "Archive", year).unwrap(), 120);
        assert_eq!(count_threads(&conn, "Archive").unwrap(), 160);
        let mut seen = Vec::new();
        for page in 0..3 {
            let rows = get_threaded_messages_in(&conn, "Archive", year, page, 50).unwrap();
            assert_eq!(rows.len(), [50, 50, 20][page as usize], "page {page}");
            seen.extend(rows.iter().map(|t| t.msg.uid));
            let flat = get_messages_in(&conn, "Archive", year, page, 50).unwrap();
            assert_eq!(flat.iter().map(|m| m.uid).collect::<Vec<_>>(), rows.iter().map(|t| t.msg.uid).collect::<Vec<_>>());
        }
        // Newest first, every message of the year once, none of another year.
        let expected: Vec<u32> = (0..120u32).rev().map(|i| 1000 + i).collect();
        assert_eq!(seen, expected);
        assert!(get_threaded_messages_in(&conn, "Archive", year, 3, 50).unwrap().is_empty());
    }

    #[test]
    fn year_threads_count_only_the_years_messages() {
        let conn = open_test_db();
        ensure_folder(&conn, "Archive");
        // A conversation across New Year: started in 2024, answered twice in 2025.
        insert_at(&conn, "Archive", 1, NEW_YEAR_2025 - 86_400, true, false);
        insert_at(&conn, "Archive", 2, NEW_YEAR_2025 + 86_400, false, true);
        insert_at(&conn, "Archive", 3, NEW_YEAR_2025 + 2 * 86_400, true, true);
        let all = get_threaded_messages(&conn, "Archive", 0, 10).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].thread_count, 3);

        let y2025 = get_threaded_messages_in(&conn, "Archive", DateRange::year(2025, 0).unwrap(), 0, 10).unwrap();
        assert_eq!((y2025[0].msg.uid, y2025[0].thread_count, y2025[0].unread_count), (3, 2, 1));
        let y2024 = get_threaded_messages_in(&conn, "Archive", DateRange::year(2024, 0).unwrap(), 0, 10).unwrap();
        assert_eq!((y2024[0].msg.uid, y2024[0].thread_count, y2024[0].unread_count), (1, 1, 0));
    }

    /// A message of the conversation started by `<root>`, or one of its own.
    fn insert_conv(conn: &Connection, folder: &str, uid: u32, epoch: i64, root: Option<&str>, seen: bool) {
        let mid = format!("<c{uid}@example.com>");
        upsert_message(conn, folder, uid, UpsertMessageParams { message_id: Some(&mid), in_reply_to: root, references_header: root, subject: "Alert", from_address: "alice@example.com", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: if seen { "\\Seen" } else { "" }, size: 1, has_attachments: false, snippet: "", reaction: None })
            .unwrap();
    }

    #[test]
    fn conversation_uids_take_every_message_of_the_rows_conversations_in_the_folder() {
        let conn = open_test_db();
        ensure_folder(&conn, "Homelab");
        ensure_folder(&conn, "Trash");
        // Two conversations of alerts (11 + 3 messages), between mail of its own.
        for uid in 1..=11 {
            insert_conv(&conn, "Homelab", uid, 1000 + i64::from(uid), Some("<warn@example.com>"), true);
        }
        for uid in 12..=14 {
            insert_conv(&conn, "Homelab", uid, 2000 + i64::from(uid), Some("<crit@example.com>"), uid != 14);
        }
        insert_conv(&conn, "Homelab", 20, 500, None, true);
        insert_conv(&conn, "Homelab", 21, 3000, None, true);
        // Earlier messages of the conversation already in the trash stay out.
        insert_conv(&conn, "Trash", 11, 900, Some("<warn@example.com>"), true);

        let rows = get_threaded_messages(&conn, "Homelab", 0, 10).unwrap();
        let heads: Vec<(u32, u32)> = rows.iter().map(|t| (t.msg.uid, t.thread_count)).collect();
        assert_eq!(heads, vec![(21, 1), (14, 3), (11, 11), (20, 1)]);

        // The two conversation rows: all 14 of their messages, oldest first.
        let (uids, missing) = conversation_uids_in(&conn, "Homelab", DateRange::ALL, &[14, 11]).unwrap();
        assert_eq!(uids, (1..=14).collect::<Vec<_>>());
        assert!(missing.is_empty());

        // A row of its own is just that message; a UID not in the cache is reported.
        let (uids, missing) = conversation_uids_in(&conn, "Homelab", DateRange::ALL, &[21, 99]).unwrap();
        assert_eq!((uids, missing), (vec![21], vec![99]));

        // With the Unread filter the row stands for the unread messages only,
        // and the row itself always counts.
        let unread = ListFilter { unread: true, ..Default::default() };
        let (uids, _) = conversation_uids_in(&conn, "Homelab", unread.clone(), &[14]).unwrap();
        assert_eq!(uids, vec![14]);
        let (uids, _) = conversation_uids_in(&conn, "Homelab", unread, &[11]).unwrap();
        assert_eq!(uids, vec![11]);
    }

    /// A message with a source (None: not known yet), flags and an attachment.
    fn insert_src(conn: &Connection, uid: u32, epoch: i64, source: Option<&str>, flags: &str, attach: bool) {
        let mid = format!("<s{uid}@example.com>");
        upsert_message(conn, "INBOX", uid, UpsertMessageParams { message_id: Some(&mid), in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: flags, size: 1, has_attachments: attach, snippet: "", reaction: None })
            .unwrap();
        set_fetched_from(conn, "INBOX", uid, source).unwrap();
    }

    #[test]
    fn quick_filters_and_sources_page_and_count_together() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        // 60 messages: every 2nd unread, every 3rd starred, every 5th with an
        // attachment; uids 1..=30 from "Work", 31..=50 direct, 51..=60 unknown.
        for uid in 1..=60u32 {
            let mut flags = Vec::new();
            if uid % 2 == 1 {
                flags.push("\\Seen");
            }
            if uid % 3 == 0 {
                flags.push("\\Flagged");
            }
            let source = match uid {
                1..=30 => Some("Work"),
                31..=50 => Some(""),
                _ => None,
            };
            insert_src(&conn, uid, i64::from(uid) * 100, source, &flags.join(","), uid % 5 == 0);
        }
        let expect = |f: &dyn Fn(u32) -> bool| -> Vec<u32> { (1..=60u32).rev().filter(|u| f(*u)).collect() };
        let cases: Vec<(ListFilter, Vec<u32>)> = vec![
            (ListFilter { unread: true, ..Default::default() }, expect(&|u| u % 2 == 0)),
            (ListFilter { flagged: true, ..Default::default() }, expect(&|u| u % 3 == 0)),
            (ListFilter { has_attachments: true, ..Default::default() }, expect(&|u| u % 5 == 0)),
            (ListFilter { unread: true, flagged: true, ..Default::default() }, expect(&|u| u % 6 == 0)),
            (ListFilter { source: Some("Work".into()), ..Default::default() }, expect(&|u| u <= 30)),
            (ListFilter { source: Some(String::new()), unread: true, ..Default::default() }, expect(&|u| (31..=50).contains(&u) && u % 2 == 0)),
            (ListFilter { source: Some("Other".into()), ..Default::default() }, vec![]),
            (ListFilter { range: DateRange { after: 1000, before: 2000 }, has_attachments: true, ..Default::default() }, vec![15, 10]),
        ];
        for (filter, uids) in cases {
            assert_eq!(count_messages_in(&conn, "INBOX", filter.clone()).unwrap() as usize, uids.len(), "{filter:?}");
            assert_eq!(count_threads_in(&conn, "INBOX", filter.clone()).unwrap() as usize, uids.len(), "{filter:?}");
            // Pages of 4, threaded and flat, give the same uids in order.
            let mut threaded = Vec::new();
            let mut flat = Vec::new();
            for page in 0..=(uids.len() as u32 / 4) {
                threaded.extend(get_threaded_messages_in(&conn, "INBOX", filter.clone(), page, 4).unwrap().iter().map(|t| t.msg.uid));
                flat.extend(get_messages_in(&conn, "INBOX", filter.clone(), page, 4).unwrap().iter().map(|m| m.uid));
            }
            assert_eq!(threaded, uids, "{filter:?}");
            assert_eq!(flat, uids, "{filter:?}");
        }
        assert!(ListFilter::default().is_all());
        assert!(!ListFilter { unread: true, ..Default::default() }.is_all());

        // Unread per source; the unknown ones are counted apart.
        let (unread, unknown) = unread_by_source(&conn, "INBOX").unwrap();
        assert_eq!(unread.get("Work"), Some(&15));
        assert_eq!(unread.get(""), Some(&10));
        assert_eq!(unread.len(), 2);
        assert_eq!(unknown, 10);

        // A renamed account takes its mail along.
        assert_eq!(rename_fetched_from(&conn, "Work", "Job").unwrap(), 30);
        assert_eq!(count_messages_in(&conn, "INBOX", ListFilter { source: Some("Job".into()), ..Default::default() }).unwrap(), 30);
        assert_eq!(rename_fetched_from(&conn, "", "Job").unwrap(), 0);
    }

    #[test]
    fn the_source_is_shown_in_the_inbox_and_the_folders_accounts_deliver_into() {
        assert!(MSG_SELECT_COLS.ends_with(crate::fetch::source::SHOWN_SOURCE_SQL), "the select spells out SHOWN_SOURCE_SQL");
        let conn = open_test_db();
        conn.execute_batch(
            "INSERT INTO fetch_accounts (id, name, host, username, auth, password_enc, created_at, updated_at, deliver_folder)
                 VALUES (1, 'Company', 'imap.example.com', 'me@company.example', 'password', x'00', 0, 0, 'Company');",
        )
        .unwrap();
        for (folder, source) in [("INBOX", "Work"), ("Company", "Company"), ("Archive", "Work")] {
            ensure_folder(&conn, folder);
            upsert_message(&conn, folder, 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "a@example.com", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })
                .unwrap();
            set_fetched_from(&conn, folder, 1, Some(source)).unwrap();
        }
        let shown = |folder: &str| get_single_message(&conn, folder, 1).unwrap().unwrap().fetched_from;
        assert_eq!(shown("INBOX").as_deref(), Some("Work"));
        assert_eq!(shown("Company").as_deref(), Some("Company"));
        assert_eq!(shown("Archive"), None, "moved out of the inbox: not shown");
        assert_eq!(get_messages_in(&conn, "Archive", ListFilter::default(), 0, 10).unwrap()[0].fetched_from, None);
    }

    #[test]
    fn source_backfill_batches_go_newest_first_and_keep_known_sources() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        for uid in 1..=7u32 {
            insert_src(&conn, uid, i64::from(uid), if uid == 4 { Some("Known") } else { None }, "", false);
        }
        conn.execute("UPDATE messages SET raw_headers = 'X-Rave-Fetched-From: Gmail' WHERE uid = 6", []).unwrap();
        let batch = unknown_source_batch(&conn, "INBOX", u32::MAX, 3).unwrap();
        let short: Vec<(u32, Option<String>)> = batch.iter().map(|m| (m.uid, m.raw_headers.clone())).collect();
        assert_eq!(short, vec![(7, None), (6, Some("X-Rave-Fetched-From: Gmail".to_string())), (5, None)]);
        assert_eq!(unknown_source_batch(&conn, "INBOX", 5, 10).unwrap().iter().map(|m| m.uid).collect::<Vec<_>>(), vec![3, 2, 1]);
        // Only unknown rows change.
        let n = set_fetched_from_batch(&conn, "INBOX", &[(7, "Gmail".into()), (4, "Other".into()), (5, String::new())]).unwrap();
        assert_eq!(n, 2);
        let (unread, unknown) = unread_by_source(&conn, "INBOX").unwrap();
        assert_eq!((unread.get("Gmail"), unread.get("Known"), unread.get(""), unknown), (Some(&1), Some(&1), Some(&1), 4));
        // `None` (headers not fetched) leaves a source alone.
        set_fetched_from(&conn, "INBOX", 7, None).unwrap();
        assert_eq!(unread_by_source(&conn, "INBOX").unwrap().0.get("Gmail"), Some(&1));
    }

    #[test]
    fn source_and_filter_queries_use_their_indexes() {
        let conn = open_test_db();
        let plan = |sql: &str| -> Vec<String> {
            conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(params!["INBOX"], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        let unread = plan("SELECT fetched_from, COUNT(*) FROM messages INDEXED BY idx_messages_folder_unread_date WHERE folder = ?1 AND flags NOT LIKE '%\\Seen%' GROUP BY fetched_from");
        assert!(unread.iter().any(|p| p.contains("idx_messages_folder_unread_date")), "{unread:?}");
        // Starred and Attachments walk their partial indexes newest first
        // (Unread walks the folder by date: on a page it stops early).
        for (term, index) in [
            ("flags LIKE '%\\Flagged%'", "idx_messages_folder_flagged_date"),
            ("has_attachments = 1", "idx_messages_folder_attachments_date"),
        ] {
            let p = plan(&format!("SELECT uid FROM messages WHERE folder = ?1 AND {term} ORDER BY date_epoch DESC, uid DESC"));
            assert!(p.iter().any(|p| p.contains(index)), "{term}: {p:?}");
        }
        let unknown = plan("SELECT COUNT(*) FROM messages WHERE folder = ?1 AND fetched_from IS NULL");
        assert!(unknown.iter().any(|p| p.contains("idx_messages_folder_unknown_source")), "{unknown:?}");
        let batch = plan("SELECT uid, raw_headers, to_addresses, cc_addresses FROM messages WHERE folder = ?1 AND fetched_from IS NULL AND uid < 99 ORDER BY uid DESC LIMIT 5");
        assert!(batch.iter().any(|p| p.contains("idx_messages_folder_unknown_source")), "{batch:?}");
        assert!(!batch.iter().any(|p| p.contains("TEMP B-TREE")), "{batch:?}");
        let source = plan("SELECT uid FROM messages WHERE folder = ?1 AND fetched_from = '' ORDER BY date_epoch DESC");
        assert!(source.iter().any(|p| p.contains("idx_messages_folder_source_date")), "{source:?}");
        assert!(!source.iter().any(|p| p.contains("TEMP B-TREE")), "{source:?}");
        // Resetting direct mail and an account's rows (V087, account
        // changes) finds them on the same partial index.
        let reset = plan("UPDATE messages SET fetched_from = NULL WHERE folder = ?1 AND fetched_from = 'Work'");
        assert!(reset.iter().any(|p| p.contains("idx_messages_folder_source_date")), "{reset:?}");
    }

    #[test]
    fn unindexed_query_uses_its_partial_index() {
        // A scan of the whole table per sync cost hundreds of MB on a big mailbox (V063).
        let conn = open_test_db();
        let sql = format!(
            "EXPLAIN QUERY PLAN SELECT folder, uid FROM messages
             WHERE indexed = 0 AND index_failures < 3 AND {}
             ORDER BY date_epoch DESC LIMIT 50 OFFSET 0",
            crate::folder_kind::sql_not_excluded(&conn, "folder")
        );
        let plan: Vec<String> = conn
            .prepare(&sql)
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(plan.iter().any(|p| p.contains("idx_messages_unindexed")), "{plan:?}");
        assert!(!plan.iter().any(|p| p.contains("TEMP B-TREE")), "{plan:?}");
    }

    #[test]
    fn search_post_filters_tags_and_negations() {
        let conn = open_test_db();
        insert_search_sample(&conn, "INBOX", 1, "alice@example.com", "Weekly digest", "\\Seen,$label2");
        insert_search_sample(&conn, "INBOX", 2, "newsletter@news.com", "Hello", "network,$label22");
        insert_search_sample(&conn, "Archive", 3, "carol@example.com", "100% done_ok", "\\Flagged,work_stuff");
        insert_search_sample(&conn, "INBOX", 4, "dave@example.com", "Plans", "\\Seen $LABEL2");

        assert_eq!(search_uids(&conn, PostFilters::default()), [1, 2, 3, 4]);
        // Whole keywords only: `work` is in neither `network` nor `work_stuff`,
        // and `$label2` is not `$label22`.
        assert_eq!(search_uids(&conn, PostFilters { tags: vec![tag("$label2")], ..Default::default() }), [1, 4]);
        assert_eq!(search_uids(&conn, PostFilters { tags: vec![tag("work")], ..Default::default() }), Vec::<u32>::new());
        assert_eq!(search_uids(&conn, PostFilters { tags: vec![tag("$label22")], ..Default::default() }), [2]);
        assert_eq!(search_uids(&conn, PostFilters { not_tags: vec![tag("$label2")], ..Default::default() }), [2, 3]);
        assert_eq!(
            search_uids(&conn, PostFilters { tags: vec![tag("$label2")], not_tags: vec![tag("$label22")], ..Default::default() }),
            [1, 4]
        );

        assert_eq!(search_uids(&conn, PostFilters { not_from: vec!["newsletter@".into()], ..Default::default() }), [1, 3, 4]);
        conn.execute("UPDATE messages SET cc_addresses = 'bob@example.com' WHERE uid IN (2, 3)", []).unwrap();
        conn.execute("UPDATE messages SET to_addresses = 'bob@example.com' WHERE uid = 4", []).unwrap();
        assert_eq!(search_uids(&conn, PostFilters { cc: vec!["BOB@".into()], ..Default::default() }), [2, 3], "Cc only, not To");
        assert_eq!(search_uids(&conn, PostFilters { not_cc: vec!["bob@".into()], ..Default::default() }), [1, 4]);
        assert_eq!(search_uids(&conn, PostFilters { not_subject: vec!["DIGEST".into()], ..Default::default() }), [2, 3, 4]);
        // LIKE wildcards in the value are literal.
        assert_eq!(search_uids(&conn, PostFilters { not_subject: vec!["0% d".into()], ..Default::default() }), [1, 2, 4]);
        assert_eq!(search_uids(&conn, PostFilters { not_subject: vec!["y_d".into()], ..Default::default() }), [1, 2, 3, 4]);
        assert_eq!(search_uids(&conn, PostFilters { not_folders: vec!["archive".into()], ..Default::default() }), [1, 2, 4]);
        assert_eq!(search_uids(&conn, PostFilters { is_read: Some(false), ..Default::default() }), [2, 3]);
        assert_eq!(search_uids(&conn, PostFilters { is_flagged: Some(false), ..Default::default() }), [1, 2, 4]);
        assert_eq!(search_uids(&conn, PostFilters { has_invite: Some(false), ..Default::default() }), [1, 2, 3, 4]);
    }

    #[test]
    fn search_local_tags_match_too() {
        let conn = open_test_db();
        insert_search_sample(&conn, "INBOX", 1, "a@x", "One", "");
        insert_search_sample(&conn, "INBOX", 2, "b@x", "Two", "");
        crate::db::tags::create_tag(&conn, "t1", "Urgent", "#000").unwrap();
        crate::db::tags::add_tag_to_message(&conn, "t1", 2, "INBOX").unwrap();
        let urgent = crate::db::tags::TagRef { id: "t1".into(), keyword: "urgent".into() };
        let only = |post: PostFilters| -> Vec<u32> {
            search_messages_sqlite(&conn, "", SearchFilters { post, ..Default::default() }, 10)
                .unwrap()
                .into_iter()
                .map(|m| m.uid)
                .collect()
        };
        assert_eq!(only(PostFilters { tags: vec![urgent.clone()], ..Default::default() }), [2]);
        assert_eq!(only(PostFilters { not_tags: vec![urgent], ..Default::default() }), [1]);
    }

    #[test]
    fn search_subject_operator_filters_in_sqlite() {
        let conn = open_test_db();
        insert_search_sample(&conn, "INBOX", 1, "a@x", "Meeting notes", "");
        insert_search_sample(&conn, "INBOX", 2, "b@x", "Lunch", "");
        let hits = search_messages_sqlite(&conn, "", SearchFilters { subject: Some("meeting"), ..Default::default() }, 10).unwrap();
        assert_eq!(hits.iter().map(|m| m.uid).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn unindexed_skips_excluded_folders_and_honours_offset() {
        let conn = open_test_db();
        for f in ["INBOX", "Spam", "Trash", "Archive/Junk", "Archive"] {
            ensure_folder(&conn, f);
        }
        // The excluded folders hold the newest mail, which used to block the queue.
        insert_sample(&conn, "Spam", 1, "2024-01-09T10:00:00Z");
        insert_sample(&conn, "Trash", 1, "2024-01-08T10:00:00Z");
        insert_sample(&conn, "Archive/Junk", 1, "2024-01-07T10:00:00Z");
        insert_sample(&conn, "INBOX", 1, "2024-01-03T10:00:00Z");
        insert_sample(&conn, "Archive", 1, "2024-01-02T10:00:00Z");

        let all = get_unindexed_messages(&conn, 10, 0).unwrap();
        assert_eq!(all, vec![("INBOX".to_string(), 1), ("Archive".to_string(), 1)]);

        let after_one_failure = get_unindexed_messages(&conn, 10, 1).unwrap();
        assert_eq!(after_one_failure, vec![("Archive".to_string(), 1)]);
    }

    #[test]
    fn effective_date_prefers_arrival_over_a_far_future_header() {
        const H: i64 = 3600;
        let arrival = parse_date_epoch("2026-12-09T10:00:00Z");
        let now = arrival + 10 * 60;
        // Dated 16 days after it arrived: listed at the arrival.
        assert_eq!(effective_date_epoch(parse_date_epoch("2026-12-25T10:00:00Z"), Some(arrival), now), arrival);
        // Just over / at the tolerance.
        assert_eq!(effective_date_epoch(arrival + 24 * H + 1, Some(arrival), now), arrival);
        assert_eq!(effective_date_epoch(arrival + 24 * H, Some(arrival), now), arrival + 24 * H);
        // Clock skew of 2 hours: the header.
        assert_eq!(effective_date_epoch(arrival + 2 * H, Some(arrival), now), arrival + 2 * H);
        // Older than the arrival (imported or moved mail): the header.
        let old = parse_date_epoch("2019-05-01T08:00:00Z");
        assert_eq!(effective_date_epoch(old, Some(arrival), now), old);
        // No header: the arrival.
        assert_eq!(effective_date_epoch(0, Some(arrival), now), arrival);
        // No arrival: a far-future header is clamped to now, a believable one kept.
        assert_eq!(effective_date_epoch(arrival + 30 * 24 * H, None, now), now);
        assert_eq!(effective_date_epoch(now + 2 * H, None, now), now + 2 * H);
        assert_eq!(effective_date_epoch(old, None, now), old);
        assert_eq!(effective_date_epoch(0, None, now), 0);
    }

    #[test]
    fn test_parse_date_epoch() {
        let e1 = parse_date_epoch("2024-01-01T10:00:00Z");
        let e2 = parse_date_epoch("2024-01-02T10:00:00Z");
        let e3 = parse_date_epoch("2024-01-03T10:00:00Z");
        assert!(e1 > 0, "epoch for date 1 should be > 0, got {e1}");
        assert!(e2 > e1, "date 2 ({e2}) should be after date 1 ({e1})");
        assert!(e3 > e2, "date 3 ({e3}) should be after date 2 ({e2})");

        // RFC2822 format.
        let e4 = parse_date_epoch("Mon, 1 Jan 2024 10:00:00 +0000");
        assert!(e4 > 0, "epoch for rfc2822 date should be > 0, got {e4}");
        assert_eq!(e1, e4, "ISO and RFC2822 should produce same epoch");

        // Empty returns 0.
        assert_eq!(parse_date_epoch(""), 0);
    }

    #[test]
    fn test_upsert_and_get_messages() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        insert_sample(&conn, "INBOX", 1, "2024-01-01T10:00:00Z");
        insert_sample(&conn, "INBOX", 2, "2024-01-02T10:00:00Z");
        insert_sample(&conn, "INBOX", 3, "2024-01-03T10:00:00Z");

        let msgs = get_messages(&conn, "INBOX", 0, 10).unwrap();
        assert_eq!(msgs.len(), 3);

        // Should be date DESC: uid 3, 2, 1.
        assert_eq!(msgs[0].uid, 3);
        assert_eq!(msgs[1].uid, 2);
        assert_eq!(msgs[2].uid, 1);

        // date_epoch must be populated on the retrieved struct.
        assert_eq!(msgs[2].date_epoch, parse_date_epoch("2024-01-01T10:00:00Z"));
        assert_eq!(msgs[1].date_epoch, parse_date_epoch("2024-01-02T10:00:00Z"));
        assert_eq!(msgs[0].date_epoch, parse_date_epoch("2024-01-03T10:00:00Z"));
    }

    #[test]
    fn test_upsert_stores_caller_provided_date_epoch() {
        // upsert_message must store the epoch it is given, not re-derive it from
        // the date string. This is the contract that lets the IMAP layer inject an
        // INTERNALDATE fallback without the DB layer overwriting it.
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        let sentinel_epoch: i64 = 9_999_999_999;
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<x@ex>"), in_reply_to: None, references_header: None, subject: "Test", from_address: "a@ex", from_name: "A", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: sentinel_epoch, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();

        let msgs = get_messages(&conn, "INBOX", 0, 10).unwrap();
        assert_eq!(msgs[0].date_epoch, sentinel_epoch);
    }

    #[test]
    fn test_threaded_messages_same_epoch_uid_tiebreaker() {
        // When two threads share the same thread_latest_epoch the outer ORDER BY
        // must fall back to uid DESC so results are stable across fetches.
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        let epoch: i64 = 1_700_000_000;
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<a@ex>"), in_reply_to: None, references_header: None, subject: "First", from_address: "a@ex", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        upsert_message(&conn, "INBOX", 2, UpsertMessageParams { message_id: Some("<b@ex>"), in_reply_to: None, references_header: None, subject: "Second", from_address: "b@ex", from_name: "B", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();

        let threads = get_threaded_messages(&conn, "INBOX", 0, 10).unwrap();
        assert_eq!(threads.len(), 2);
        // Higher uid (more recently delivered) must sort first.
        assert_eq!(threads[0].msg.uid, 2);
        assert_eq!(threads[1].msg.uid, 1);
    }

    /// The window-function query `get_threaded_messages` used before V043. It
    /// read every message of the folder; kept here as the reference the
    /// page-at-a-time walk must agree with.
    fn threaded_reference(conn: &Connection, folder: &str, page: u32, per_page: u32) -> Vec<(u32, u32, u32)> {
        let sql = "SELECT uid, thread_count, unread_count FROM (
               SELECT uid, date_epoch,
                      COUNT(*) OVER (PARTITION BY COALESCE(thread_id, CAST(uid AS TEXT))) AS thread_count,
                      SUM(CASE WHEN flags NOT LIKE '%\\Seen%' THEN 1 ELSE 0 END)
                        OVER (PARTITION BY COALESCE(thread_id, CAST(uid AS TEXT))) AS unread_count,
                      ROW_NUMBER() OVER (
                        PARTITION BY COALESCE(thread_id, CAST(uid AS TEXT))
                        ORDER BY date_epoch DESC, uid DESC
                      ) AS rn,
                      MAX(date_epoch) OVER (PARTITION BY COALESCE(thread_id, CAST(uid AS TEXT))) AS thread_latest_epoch
               FROM messages
               WHERE folder = ?1
             )
             WHERE rn = 1
             ORDER BY thread_latest_epoch DESC, uid DESC
             LIMIT ?2 OFFSET ?3";
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map(params![folder, per_page, page * per_page], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn threaded_messages_match_the_window_function_query() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        ensure_folder(&conn, "Other");

        // Deterministic pseudo-random fixture: threads whose messages are far
        // apart in time (so they span pages), messages without any id (no
        // thread_id: their own thread), replies whose root is not in the
        // folder, many equal dates, mixed read state, and a second folder
        // sharing thread ids.
        let mut seed: u64 = 42;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let mut epoch: i64 = 1_700_000_000;
        for uid in 1..=300u32 {
            if next(3) != 0 {
                epoch += next(5) as i64 * 60; // 1 in 5 steps keeps the same date
            }
            let own_id = format!("<m{uid}@ex>");
            let root = format!("<root{}@ex>", next(25));
            let (message_id, references): (Option<&str>, Option<&str>) = match next(10) {
                0 | 1 => (None, None),
                2..=5 => (Some(&own_id), Some(&root)),
                _ => (Some(&own_id), None),
            };
            let flags = if next(4) == 0 { "" } else { "\\Seen" };
            let folder = if next(8) == 0 { "Other" } else { "INBOX" };
            upsert_message(&conn, folder, uid, UpsertMessageParams { message_id, in_reply_to: None, references_header: references, subject: "s", from_address: "a@ex", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: flags, size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
        }

        for folder in ["INBOX", "Other", "Missing"] {
            for per_page in [1u32, 7, 50, 1000] {
                for page in 0..(300 / per_page + 2).min(60) {
                    let got: Vec<(u32, u32, u32)> = get_threaded_messages(&conn, folder, page, per_page)
                        .unwrap()
                        .iter()
                        .map(|t| (t.msg.uid, t.thread_count, t.unread_count))
                        .collect();
                    assert_eq!(got, threaded_reference(&conn, folder, page, per_page), "{folder} page {page} per_page {per_page}");
                }
            }
        }
        let inbox = get_threaded_messages(&conn, "INBOX", 0, 1000).unwrap();
        assert!(inbox.iter().any(|t| t.thread_count > 3), "fixture should have long threads");
        assert_eq!(count_threads(&conn, "INBOX").unwrap() as usize, inbox.len());
    }
    #[test]
    fn test_pagination_no_overlap() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        for uid in 1..=5 {
            insert_sample(&conn, "INBOX", uid, &format!("2024-01-{:02}T10:00:00Z", uid));
        }

        let page0 = get_messages(&conn, "INBOX", 0, 2).unwrap();
        let page1 = get_messages(&conn, "INBOX", 1, 2).unwrap();
        let page2 = get_messages(&conn, "INBOX", 2, 2).unwrap();

        assert_eq!(page0.len(), 2);
        assert_eq!(page1.len(), 2);
        assert_eq!(page2.len(), 1);

        // Verify no UIDs overlap between pages.
        let uids0: Vec<u32> = page0.iter().map(|m| m.uid).collect();
        let uids1: Vec<u32> = page1.iter().map(|m| m.uid).collect();
        let uids2: Vec<u32> = page2.iter().map(|m| m.uid).collect();

        for uid in &uids0 {
            assert!(!uids1.contains(uid));
            assert!(!uids2.contains(uid));
        }
        for uid in &uids1 {
            assert!(!uids2.contains(uid));
        }
    }

    #[test]
    fn test_count_messages() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        assert_eq!(count_messages(&conn, "INBOX").unwrap(), 0);

        insert_sample(&conn, "INBOX", 1, "2024-01-01T10:00:00Z");
        insert_sample(&conn, "INBOX", 2, "2024-01-02T10:00:00Z");

        assert_eq!(count_messages(&conn, "INBOX").unwrap(), 2);
    }

    #[test]
    fn test_update_message_flags() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        insert_sample(&conn, "INBOX", 1, "2024-01-01T10:00:00Z");

        update_message_flags(&conn, "INBOX", 1, "\\Seen,\\Flagged").unwrap();

        let msgs = get_messages(&conn, "INBOX", 0, 10).unwrap();
        assert_eq!(msgs[0].flags, "\\Seen,\\Flagged");
    }

    #[test]
    fn test_cache_and_get_body_initially_none() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        insert_sample(&conn, "INBOX", 1, "2024-01-01T10:00:00Z");

        // Body should not be cached yet.
        let body = get_cached_body(&conn, "INBOX", 1).unwrap();
        assert!(body.is_none());
    }

    #[test]
    fn test_cache_and_get_body_after_caching() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        insert_sample(&conn, "INBOX", 1, "2024-01-01T10:00:00Z");

        cache_message_body(&conn, "INBOX", 1, CacheMessageBodyParams { html: Some("<h1>Hello</h1>"), text: Some("Hello"), attachments_json: Some(r#"[{"id":"0","filename":"test.pdf","content_type":"application/pdf","size":1024,"content_id":null}]"#), raw_headers: Some("From: alice@example.com"), email_theme: Some(0), ..Default::default() })
            .unwrap();

        let body = get_cached_body(&conn, "INBOX", 1).unwrap();
        assert!(body.is_some());
        let cached = body.unwrap();
        assert_eq!(cached.html.unwrap(), "<h1>Hello</h1>");
        assert_eq!(cached.text.unwrap(), "Hello");
        assert!(cached.attachments_json.unwrap().contains("test.pdf"));
        assert_eq!(cached.raw_headers.unwrap(), "From: alice@example.com");
        assert_eq!(cached.email_theme, Some(0));
    }

    #[test]
    fn test_update_email_theme() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        insert_sample(&conn, "INBOX", 1, "2024-01-01T10:00:00Z");

        update_email_theme(&conn, "INBOX", 1, 2).unwrap();

        let body = get_cached_body(&conn, "INBOX", 1).unwrap();
        assert!(body.is_none());

        cache_message_body(&conn, "INBOX", 1, CacheMessageBodyParams { html: Some("<h1>Test</h1>"), text: Some("Test"), attachments_json: None, raw_headers: None, email_theme: Some(0), ..Default::default() }).unwrap();

        update_email_theme(&conn, "INBOX", 1, 1).unwrap();

        let cached = get_cached_body(&conn, "INBOX", 1).unwrap().unwrap();
        assert_eq!(cached.email_theme, Some(1));
    }

    #[tokio::test]
    async fn reclassify_email_themes_clears_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        let pool = crate::db::pool::DbPoolManager::new(dir.clone(), 2, std::time::Duration::from_secs(60), 10);
        let server_db = crate::db::server::ServerDb::open_in_memory();
        for user in ["ab12", "cd34"] {
            crate::auth::user_data::provision_user_data(&dir, user).unwrap();
            crate::db::pool::with_user_db(&pool, user, |c| {
                ensure_folder(c, "INBOX");
                for uid in 1..=3 {
                    insert_sample(c, "INBOX", uid, "2024-01-01T10:00:00Z");
                }
                cache_message_body(c, "INBOX", 1, CacheMessageBodyParams { html: Some("<p>a</p>"), email_theme: Some(1), ..Default::default() })?;
                cache_message_body(c, "INBOX", 2, CacheMessageBodyParams { html: Some("<p>b</p>"), email_theme: Some(0), ..Default::default() })?;
                cache_message_body(c, "INBOX", 3, CacheMessageBodyParams { html: Some("<p>c</p>"), ..Default::default() })?;
                Ok(())
            })
            .await
            .unwrap();
        }

        assert_eq!(reclassify_email_themes(&server_db, &pool, &dir).await.unwrap(), Some(4));
        for user in ["ab12", "cd34"] {
            let left: i64 = crate::db::pool::with_user_db(&pool, user, |c| {
                c.query_row("SELECT COUNT(*) FROM messages WHERE email_theme IS NOT NULL", [], |r| r.get(0)).map_err(|e| e.to_string())
            })
            .await
            .unwrap();
            assert_eq!(left, 0);
        }

        // Once: a theme detected afterwards stays.
        crate::db::pool::with_user_db(&pool, "ab12", |c| update_email_theme(c, "INBOX", 1, 0)).await.unwrap();
        assert_eq!(reclassify_email_themes(&server_db, &pool, &dir).await.unwrap(), None);
        let theme = crate::db::pool::with_user_db(&pool, "ab12", |c| Ok(get_cached_body(c, "INBOX", 1)?.unwrap().email_theme)).await.unwrap();
        assert_eq!(theme, Some(0));
    }

    #[test]
    fn test_delete_message() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        insert_sample(&conn, "INBOX", 1, "2024-01-01T10:00:00Z");
        insert_sample(&conn, "INBOX", 2, "2024-01-02T10:00:00Z");

        delete_message(&conn, "INBOX", 1).unwrap();

        let msgs = get_messages(&conn, "INBOX", 0, 10).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].uid, 2);
    }

    #[test]
    fn test_get_thread_messages_by_message_id() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        // Original message.
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<thread-1@example.com>"), in_reply_to: None, references_header: None, subject: "Hello", from_address: "alice@example.com", from_name: "Alice", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: 0, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();

        // Reply referencing original via in_reply_to.
        upsert_message(&conn, "INBOX", 2, UpsertMessageParams { message_id: Some("<reply-1@example.com>"), in_reply_to: Some("<thread-1@example.com>"), references_header: None, subject: "Re: Hello", from_address: "bob@example.com", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "2024-01-02T10:00:00Z", date_epoch: 0, flags_csv: "", size: 200, has_attachments: false, snippet: "", reaction: None }).unwrap();

        let thread = get_thread_messages(&conn, "<thread-1@example.com>").unwrap();
        assert_eq!(thread.len(), 2);
        // ASC order: uid 1 first, uid 2 second.
        assert_eq!(thread[0].uid, 1);
        assert_eq!(thread[1].uid, 2);
    }

    #[test]
    fn test_get_thread_messages_by_references_header() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        // Original message.
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<orig@example.com>"), in_reply_to: None, references_header: None, subject: "Hello", from_address: "alice@example.com", from_name: "Alice", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: 0, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();

        // A message that references the original only via references_header.
        upsert_message(&conn, "INBOX", 3, UpsertMessageParams { message_id: Some("<deep-reply@example.com>"), in_reply_to: Some("<mid@example.com>"), references_header: Some("<orig@example.com> <mid@example.com>"), subject: "Re: Re: Hello", from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-03T10:00:00Z", date_epoch: 0, flags_csv: "", size: 300, has_attachments: false, snippet: "", reaction: None }).unwrap();

        let thread = get_thread_messages(&conn, "<orig@example.com>").unwrap();
        assert_eq!(thread.len(), 2);
        assert_eq!(thread[0].uid, 1); // matched by message_id
        assert_eq!(thread[1].uid, 3); // matched by references_header LIKE
    }

    #[test]
    fn test_get_full_thread_walks_references_chain() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        // Message 1: original
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<a@ex>"), in_reply_to: None, references_header: None, subject: "Hello", from_address: "alice@ex", from_name: "Alice", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: parse_date_epoch("2024-01-01T10:00:00Z"), flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        // Message 2: reply to 1
        upsert_message(&conn, "INBOX", 2, UpsertMessageParams { message_id: Some("<b@ex>"), in_reply_to: Some("<a@ex>"), references_header: Some("<a@ex>"), subject: "Re: Hello", from_address: "bob@ex", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "2024-01-02T10:00:00Z", date_epoch: parse_date_epoch("2024-01-02T10:00:00Z"), flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        // Message 3: reply to 2, references both
        upsert_message(&conn, "INBOX", 3, UpsertMessageParams { message_id: Some("<c@ex>"), in_reply_to: Some("<b@ex>"), references_header: Some("<a@ex> <b@ex>"), subject: "Re: Re: Hello", from_address: "carol@ex", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-03T10:00:00Z", date_epoch: parse_date_epoch("2024-01-03T10:00:00Z"), flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();

        // Starting from message 2, should find the entire thread (1, 2, 3).
        let thread = get_full_thread(&conn, "<b@ex>", Some("<a@ex>")).unwrap();
        assert_eq!(thread.len(), 3);
        assert_eq!(thread[0].uid, 1);
        assert_eq!(thread[1].uid, 2);
        assert_eq!(thread[2].uid, 3);
    }

    #[test]
    fn test_get_full_thread_from_leaf_message() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<root@ex>"), in_reply_to: None, references_header: None, subject: "Start", from_address: "alice@ex", from_name: "Alice", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: 0, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        upsert_message(&conn, "INBOX", 2, UpsertMessageParams { message_id: Some("<mid@ex>"), in_reply_to: Some("<root@ex>"), references_header: Some("<root@ex>"), subject: "Re: Start", from_address: "bob@ex", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "2024-01-02T10:00:00Z", date_epoch: 0, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        upsert_message(&conn, "INBOX", 3, UpsertMessageParams { message_id: Some("<leaf@ex>"), in_reply_to: Some("<mid@ex>"), references_header: Some("<root@ex> <mid@ex>"), subject: "Re: Re: Start", from_address: "carol@ex", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-03T10:00:00Z", date_epoch: 0, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();

        // Starting from the leaf message, should still find entire thread.
        let thread = get_full_thread(&conn, "<leaf@ex>", Some("<root@ex> <mid@ex>")).unwrap();
        assert_eq!(thread.len(), 3);
    }

    #[test]
    fn test_get_full_thread_single_message() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");

        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<solo@ex>"), in_reply_to: None, references_header: None, subject: "Solo", from_address: "alice@ex", from_name: "Alice", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: 0, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();

        let thread = get_full_thread(&conn, "<solo@ex>", None).unwrap();
        assert_eq!(thread.len(), 1);
        assert_eq!(thread[0].uid, 1);
    }

    #[test]
    fn test_get_messages_same_epoch_uid_tiebreaker() {
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        let epoch: i64 = 1_700_000_000;
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<a@ex>"), in_reply_to: None, references_header: None, subject: "First", from_address: "a@ex", from_name: "A", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        upsert_message(&conn, "INBOX", 2, UpsertMessageParams { message_id: Some("<b@ex>"), in_reply_to: None, references_header: None, subject: "Second", from_address: "b@ex", from_name: "B", to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        let msgs = get_messages(&conn, "INBOX", 0, 10).unwrap();
        assert_eq!(msgs[0].uid, 2);
        assert_eq!(msgs[1].uid, 1);
    }

    #[test]
    fn test_get_full_thread_uses_stored_epoch_not_date_string() {
        // Simulates a message whose Date header was unparseable but INTERNALDATE
        // provided a valid epoch. The stored date_epoch must drive sort order.
        let conn = open_test_db();
        ensure_folder(&conn, "INBOX");
        let good_epoch = parse_date_epoch("2024-06-01T00:00:00Z");
        upsert_message(&conn, "INBOX", 1, UpsertMessageParams { message_id: Some("<root@ex>"), in_reply_to: None, references_header: None, subject: "Root", from_address: "a@ex", from_name: "A", to_json: "[]", cc_json: "[]", date: "INVALID DATE", date_epoch: good_epoch, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        upsert_message(&conn, "INBOX", 2, UpsertMessageParams { message_id: Some("<reply@ex>"), in_reply_to: Some("<root@ex>"), references_header: Some("<root@ex>"), subject: "Reply", from_address: "b@ex", from_name: "B", to_json: "[]", cc_json: "[]", date: "INVALID DATE", date_epoch: good_epoch + 3600, flags_csv: "", size: 100, has_attachments: false, snippet: "", reaction: None }).unwrap();
        let thread = get_full_thread(&conn, "<reply@ex>", Some("<root@ex>")).unwrap();
        assert_eq!(thread.len(), 2);
        assert_eq!(thread[0].uid, 1); // root first (lower epoch)
        assert_eq!(thread[1].uid, 2); // reply second
    }
}
