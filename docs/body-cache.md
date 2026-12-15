# Message bodies on the server

Rave keeps a per-user SQLite database next to the mail server. It used to keep the body of every
message it had ever fetched, for showing it and for the search index: most of the database (about
4.5 GB on a 125,000-message mailbox). The mail server is the store of record and usually on the
same network, so Rave now keeps only the bodies that make a difference.

## What is kept

- The bodies of mail from the last `BODY_CACHE_DAYS` days (by its date; 30 by default), so the
  inbox opens at once and still shows when the mail server is out of reach.
- The bodies of mail opened in the last `BODY_CACHE_RECENT_OPEN_DAYS` days (14 by default).
- For every message: the headers, the list preview, the attachment list and the colour scheme.

Every other body is dropped once it is in Rave's search index, a batch at a time every ten
minutes. Opening such a message fetches it from the mail server again (as the first time it was
opened) and keeps it for `BODY_CACHE_RECENT_OPEN_DAYS`. Replies and forwards quote it the same
way. The deep indexer does not store the bodies of old mail at all: it indexes them and keeps
only the preview.

`BODY_CACHE_DAYS=all` keeps every body, as before.

| Variable | Default | Description |
|---|---|---|
| `BODY_CACHE_DAYS` | `30` | Keep the bodies of mail at most this many days old; `all` keeps every body. |
| `BODY_CACHE_RECENT_OPEN_DAYS` | `14` | Also keep the bodies of mail opened in the last this many days. |
| `BODY_CACHE_VACUUM_HOURS` | `2-5` | Hours (server local time, `from-to`) in which the one-time rewrite below may run. |

## The search index

The index has its own cursor (`indexed`, V070): a message is done once its body (and its
attachments' text) is in the index, whether or not the body is still cached.

*Rebuild search index* (Settings → Server → Status) no longer needs the bodies in the cache. It
indexes every message's headers, attachment names and the bodies still cached at once (a minute
or two), then the deep indexer fetches the other bodies from the mail server again, newest first,
a batch per sync, with their attachment text. Both parts resume after a restart. While the first
part runs, the deep indexer and the dropping of bodies wait. With deep indexing off, the second
part does not run: the index then has the bodies still cached.

## Getting the disk space back

SQLite does not shrink its file when data is deleted; the pages stay as free space inside it.

- **New databases** use `auto_vacuum=INCREMENTAL`: after each round of dropped bodies, up to
  256 MB of free pages go back to the disk (`PRAGMA incremental_vacuum`), and the WAL is truncated.
- **Databases from before** need one full `VACUUM` to switch to that mode. It rewrites the whole
  file: it needs free disk space of about **twice the live data** (a temporary copy, then the
  WAL; the temporary copy goes to the temp directory, `TMPDIR`), and saving changes waits until it
  is done (seconds to a few minutes). Rave does it once, by itself, when all of these hold:
  - it is between `BODY_CACHE_VACUUM_HOURS` (02:00–05:00 server time by default);
  - at least a quarter of the file, and at least 64 MB, is free space;
  - the disk (and the temp directory) has the room.

  The log says when it starts and how much it gave back (`Body cache: VACUUM started`,
  `Body cache: disk space reclaimed`), and why it waits (`one-time VACUUM put off`).
- **Settings → Server → Status → Reclaim space** does it now, after showing how much it gives
  back and how much free disk space it needs. It refuses when the disk has no room.

After the switch, every later round gives its space back by itself.

On a 125,000-message mailbox the database goes from about 4.5 GB to well under 1 GB: what stays
is the message headers and previews (a few hundred MB with their indexes) and the bodies of the
last month. To see what the bodies take on your server:

```sql
SELECT COUNT(*), SUM(COALESCE(octet_length(body_html), 0) + COALESCE(octet_length(body_text), 0)
                     + COALESCE(octet_length(raw_headers), 0)) / 1e6 AS mb
FROM messages WHERE body_cached = 1;
```
