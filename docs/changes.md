# What Rave adds to Rav

Rave is a fork of [naust-mail/rav](https://github.com/naust-mail/rav) (itself a fork of
[c0h1b4/oxi](https://github.com/c0h1b4/oxi)), used daily against a Dovecot server with a large
(100k+ message) archive. It combines fixes that were waiting upstream with new features.

**Included from others:** the bug fixes from [heraldb](https://github.com/heraldb/rav)'s deployment
branch (search index, sync, sessions, UI and ports of oxi fixes), and two security fixes from
[roniahmadi](https://github.com/roniahmadi/rav) (print XSS, draft path traversal).

**Added in Rave:**

*Server side*

- **First-run setup** ([configuration.md](configuration.md#first-run-setup)): `GET /api/setup`
  tells the sign-in page whether the server has a user directory that lists nobody;
  `POST /api/setup` (`code`, `login`, `password`; CSRF header, rate-limited per address) adds the
  first user through `USER_DIRECTORY_COMMAND` with the setup code printed in the log at start
  (about 99 bits, new on every start, compared in constant time). The user list is read again
  under a lock before the addition, so concurrent requests make one administrator; afterwards
  `DATA_DIR/first-admin.json` closes the page for good (`410 SETUP_CLOSED`). That login is an
  administrator while `RAVE_ADMINS` is empty (`AppConfig::is_admin`); with `RAVE_ADMINS` set only a
  login it names can be made (`SETUP_LOGIN_NOT_ADMIN`). Off in `DEMO_MODE`.
- **`COOKIE_SECURE`** ([configuration.md](configuration.md#cookies-over-http-and-https)): `auto`
  (default), `true`, `false`, in place of `ENVIRONMENT` for the `Secure` flag of every cookie
  (`routes::SecureCookies`): with `auto` any sign of https (an https `WEBAUTHN_RP_ORIGIN`,
  `X-Forwarded-Proto`/`Forwarded: proto=https`, an https `Origin` or `Referer`) makes it `Secure`;
  headers only ever add the flag.
- **Passkeys for two-step verification** ([privacy-security.md](privacy-security.md#two-step-verification-and-passkeys)):
  a second kind of passkey, asked for after the password like TOTP (webauthn-rs `SecurityKey`,
  user verification preferred, no PRF), in its own table `mfa_second_factor_keys` (V092). The
  login answers `mfa_required` with `mfa_methods` (`passkey`, `totp`) and a challenge before the
  password is checked; the login is sent again with `passkey_assertion`. Challenges are bound to
  the account's data directory and to sign-in or re-authentication, used once, valid five
  minutes, and at most five wait per account, purpose and source (that source's oldest
  replaced; a full pool refuses new ones); wrong answers count towards the lockout of their
  source (5 in a row, 15 minutes). Settings → Security lists, names and removes them
  (`/api/mfa/second-factor/*`); a password change keeps them. Administrators' re-authentication
  takes one (`/api/mfa/second-factor/challenge`, `PASSKEY_REQUIRED` without it), they count for
  `RAVE_ADMIN_REQUIRE_2FA` and the users list's two-step column (now `twoStep`), and
  `POST /api/admin/users/{login}/reset-two-step` removes a user's TOTP, passkeys and passkey-only
  mode (logged). Refused in the demo. Passwordless passkeys check
  `getClientCapabilities()["extension:prf"]` before enrolment and explain a `PRF_NOT_SUPPORTED`
  failure.
- **Sign-in and two-step verification hardened** (see the CHANGELOG's Security section):
  the data directory of a login is found without case (`users::login_case`; server database
  rows, identities at start), a spelling whose directory lacks another's second factor is refused
  (`ACCOUNT_NEEDS_ADMIN`), a user directory admits only listed logins; logins on custom mail
  servers get a directory bound to (login, server) (`custom_host_dirs`, server migration V011;
  `server-db bind-host` for older ones) and `ALLOW_CUSTOM_MAIL_SERVERS` defaults to `false`;
  sessions record how they signed in (`AuthMethod`, persisted) and the admin routes want a
  two-step one; passwordless passkeys count as two-step only with passkey-only; failures are
  counted per source (`mfa_lockout_sources`, V093) and per account only after the right
  password; challenges are capped per account and purpose; factor changes need
  `POST /api/mfa/reauth` within ten minutes; reads that fail refuse sign-in (503); *Reset
  two-step* signs the user out and revokes their tokens unless `keepSessions`. After a second
  review: the client's address comes from `X-Forwarded-For` read from the right (`X-Real-IP` only
  with `CLIENT_IP_HEADER`); the lock check, comparison and count of a TOTP code are one write
  transaction (`totp::check_code`, rolled back if the commit fails), and account locks in a row
  double (`lock_count`, V094; a source's lock stays 15 minutes); challenges are capped per
  account, purpose and source, and per source across accounts (20), and fake passwordless ones
  are not stored; the configured server is host, port and TLS together,
  custom directories are bound to all three (server V012), plain IMAP to custom servers needs
  `CUSTOM_SERVERS_ALLOW_PLAIN_IMAP`; `LOGIN_REQUIRE_ADDRESS`; persisted sessions come back only in
  the directory `login_case::resolve` gives them (or a `bind-host` one); tokens of directories
  used with custom servers are revoked once at start (`server_meta`); a re-authentication with a
  second factor steps up a passwordless-passkey session; a failed move or deletion takes its
  deleted mark back (`UserGate::abort_delete`, `recover`); `bind-host` takes `--port`, `--plain`
  and needs `--force` for a directory with a factor or in use; `user-dirs` lists every directory
  of a login, `deluser`/`purge` remove them all, and leftovers are recorded (`orphaned_dirs`) and
  never attributed again; the server database lower-cases logins in Unicode (`rave_lower`).
- **Message bodies are no longer kept for ever** ([body-cache.md](body-cache.md)): the
  database keeps the bodies of the last 30 days' mail and of mail opened in the last 14 days
  (`BODY_CACHE_DAYS`, `BODY_CACHE_RECENT_OPEN_DAYS`); the rest is dropped once it is in the search
  index and fetched from IMAP when opened. The search index has its own cursor (`indexed`, V070)
  instead of "body cached"; a rebuild no longer needs the cached bodies (headers and cached bodies
  at once, the rest fetched again by the deep indexer, resumable). The space comes back to the disk
  with incremental auto_vacuum, after a one-time `VACUUM` at night when the disk has room, or from
  Settings → Status → *Reclaim space*. On a 125k-message mailbox: from about 4.5 GB to well under 1 GB.
- **Durable commits**: the per-user databases use `synchronous=FULL` (was NORMAL, which could lose
  the last commits on a power cut). The fetch ledger and the deletion records decide what cleanup
  trashes at another account, so they must survive. Measured on an NVMe disk: a single-row commit
  went from 0.02 ms to 0.42 ms, a 50-row transaction from 0.4 ms to 1.0 ms.
- **Cleanup at the source does not trust the ledger alone**: a fetched message is trashed at the
  source only while its copy here is still present, or after it was deleted here on purpose
  (deletion records, V071). Mail whose copy is just gone is kept and listed as "missing here"; the
  ledger row is written as `pending` before delivery, so a crash in between leads to a check, not
  to a cleanup decision or a second delivery.
- **Built-in user directory for a Dovecot passwd-file** (`rav-email-server user-directory
  passwd-file <path>`): `list`, `add`, `set_password`, `disable`/`enable` (the extra field
  `nologin`: no login, mail still delivered) and `delete`, as JSON on stdin with the password
  change helper's exit codes, under the same flock as `deploy/stack/rave-stack`. It takes the
  password change input as `set_password`, so the stack's `PASSWORD_CHANGE_COMMAND` points at it
  and Settings → Security → Password works there; the command may carry arguments now.

- **Attachment contents in Rave's own index** ([search.md](search.md)):
  Rave sends PDF/Office/OpenDocument/text attachments to an Apache Tika server (`TIKA_URL`, only
  that URL, no redirects, size and type limits) and indexes the text, with per-message state,
  retries with backoff and a resumable backfill for mail indexed before. Results name the
  attachment that matched; `filename:` searches names. `SERVER_SEARCH=auto` stops asking the IMAP
  server once Rave's index covers the mailbox, so Dovecot can run without FTS.
- **Accounts** ([other-accounts.md](other-accounts.md)): Settings → Accounts is built around
  accounts, like Apple's Internet Accounts: *Your mailbox* (the sign-in mailbox and its addresses,
  each with sender name, signature, Reply-To and *Send through*) and *Connected accounts*, a card
  per account with its services (receive, send, sender identity, Google calendar; CalDAV and
  contacts marked as coming later). Adding one takes the address, finds the servers, lets you pick
  the services and signs in once (one Google sign-in serves mail and calendar). Identities, fetch
  accounts and Google calendar connections are linked (V069); removing an account asks about its
  identity and calendar and never touches mail already here.
- **Other accounts** ([other-accounts.md](other-accounts.md)): fetch mail from other IMAP accounts
  into the mailbox, in the background with IDLE, deduplicated by a ledger of Message-IDs, delivered
  over LMTP (so Sieve, quota and duplicate checks run) or IMAP APPEND. Spam folder fetching and spam
  reporting back to the source both ways, found from the cache so moves in any client count.
  Cleanup at the source moves only mail known to be here into the source's trash (Gmail: All Mail →
  Trash, as Gmail IMAP only drops a label otherwise). Server found by ISPDB/autoconfig/SRV; *Sign in
  with Google / Microsoft* with XOAUTH2. *Deliver to folder* puts an account's mail into a folder of
  its own (APPEND, made when missing; with LMTP and filters Sieve decides).
- **Send through, per identity**: send through a connected account or any SMTP server (relay),
  chosen by the From identity on every send path including the outbox worker.

- **Server-side Sieve as the source of truth** (`SIEVE_SCRIPT`): the filter editor reads and writes
  the Sieve script on the server over ManageSieve, so rules made in Roundcube, Thunderbird or by hand
  show up in Rav and survive. Unchanged rules keep their exact text (an untouched script round-trips
  byte for byte, CRLF included); Roundcube's `# rule:[name]` and `if false #` conventions are used;
  anything the editor cannot show is kept and edited as Sieve text. New "domain contains/is"
  conditions (`address :domain`). ManageSieve now uses STARTTLS.
- **Empty trash / Empty spam**: a button above the trash or spam folder's list, and an entry in
  its folder menu, delete everything in it for good after asking (`POST /api/folders/{folder}/empty`,
  refused for any other folder; mail arriving meanwhile stays). The trash or spam folder is the one
  flagged `\Trash` or `\Junk`, or one named Trash, Spam, Junk (and a few more) when no folder
  has that flag; the server and the web decide alike. The dialog names the folder and its whole
  count; the button is hidden while a year, account or quick filter narrows the list. The server
  marks and expunges `1:<last UID>` (plain `EXPUNGE` when `UID EXPUNGE` is refused). Refused in
  the demo.
- **Junk from the reading pane** uses the server's detected junk folder and reports a missing folder
  or a failed move. The success confirmation appears after the move succeeds.
- **"Always junk from this sender"**: after *Mark as Junk* the confirmation offers to block the
  sender. Blocked senders go into a "Spam senders" Sieve rule that is kept first in the script;
  *Not Junk* takes the sender out again.
- **Privacy image proxy** (`IMAGE_PROXY_ENABLED`): remote images load through the server, so senders
  never see the reader's IP, browser or cookies; tracking pixels are removed; images of new mail are
  prefetched on sync (like Apple Mail Privacy Protection), so opening a message reveals nothing.
  Remote stylesheets and web fonts (e.g. Google Fonts) are dropped, as Gmail does.
- **Android app push** (`NATIVE_PUSH_RELAY`, [android.md](android.md)): devices running the app get
  the Web Push payloads through a push relay and FCM, encrypted for the app's own key and padded to
  one size; OAuth sign-ins started in the app are bounced back to it from the Custom Tab.
- **Web Push** (`PUSH_SUBJECT`): notifications for new mail also while Rav is closed, on the desktop
  and on phones. VAPID keys are generated on first start; payloads are encrypted for the browser
  (RFC 8291), so the push service only carries ciphertext. Pushes cover INBOX (after filtering) and
  the other folders picked under Settings → Notifications; a click opens the message. Spam and
  Trash never notify. Settings → Notifications can send a test notification now or in 1 or 5
  minutes, stamped with its send time, to see how long a sleeping phone takes to show it.
- **Mail is watched without an open window**: for users with push notifications or the vacation
  responder on, the server keeps IMAP IDLE and the sync running after the last Rav window closes, so
  notifications and out-of-office replies do not depend on a browser being open somewhere. The IMAP
  login of the last session is kept encrypted with a server key (`DATA_DIR/background.key`) in the
  user's database so this survives restarts; it is deleted on sign-out or after the session timeout without
  a client. Note that whoever has the whole data directory can decrypt it; `BACKGROUND_WATCH=false`
  turns this off.
- **Message list previews**: the first line of each message, taken when bodies are cached (quoted
  text and signatures left out), and filled in for already cached mail. HTML-only mail is now
  full-text indexed as well.
- **New mail in every folder at once**: when the server offers IMAP NOTIFY (RFC 5465, e.g. Dovecot),
  the IDLE connection also hears about new mail in all other folders, so mail that server-side filters
  file straight into a folder appears within seconds instead of at the next 30-second check. The deep
  indexer yields to waiting new mail.
- **Sessions survive restarts** (`SESSION_PERSIST`): stored encrypted with a key derived from the
  session cookie, which never touches the disk. Database migrations also run when a user's database
  is first opened, so a new one does not wait for the next login.
- **Pages are served `no-cache`** and hashed assets as immutable, and an open app notices a new
  deploy: it reloads in the background (not while a message is being written) or offers *Reload*.
- Server key files (`*.key` in `DATA_DIR`) are created readable by the owner only.
- **Tags are IMAP keywords**: a tag is stored on the server as a keyword, so Thunderbird and other
  clients see the same tags. The keyword is made from the name as Thunderbird does (lowercase,
  characters an IMAP atom can't hold become `_`, non-ASCII as modified UTF-7, `A` appended on a
  collision, at most 50 bytes for Dovecot); Thunderbird's built-in tags map to `$label1`–`$label5`.
  Renaming keeps the keyword; colors stay in Rave. A message has a tag when its cached flags carry
  the keyword, so the sync's flag reconcile (CONDSTORE) keeps tags current both ways. Tagging is a
  `UID STORE +FLAGS`, shown at once in the app; deleting a tag removes its keyword from the cached
  messages that have it, folder by folder. Keywords set elsewhere become tags with a readable name
  (modified UTF-7 decoded, `_` as a space); system and status keywords (`$Forwarded`, `$MDNSent`,
  `$Junk`/`NonJunk` and the like, `$Important`, Apple Mail's flag bits) are not tags. Folders whose
  PERMANENTFLAGS lack `\*` keep tags in Rave only (`message_tags`), with a note in the app; tags given
  before this change are pushed to the server once on the next sync.
- **"Select all N matching"** (`routes::bulk_jobs`, `crate::bulk_jobs`): `POST /api/bulk-jobs/count`
  counts a set (a folder with its list query string, or a search with its operators: the cache and
  Rave's index, as the results list); `POST /api/bulk-jobs` runs one action over it (read, unread,
  star, unstar, archive, move, trash, spam, delete, tag, untag) as a `tag_jobs` row of kind
  `bulk:<action>`. The set is fixed at the start (a whole folder from the server's UID list, a
  filtered list or a search from the cache), kept per folder as an IMAP sequence set with how far
  each got, and worked through in batches of 500 that are harmless to repeat, so a restart resumes
  it. Progress of every job is pushed as `JobProgress` over the WebSocket. A move keeps the
  server's COPYUID per batch (saved before the batch counts as done), and
  `POST /api/tag-jobs/{id}/undo` moves the messages back (once, a move that has ended); the job's
  `undo_count` of `moved` says how many it can. Each step keeps its folder's UIDVALIDITY (and the
  undo's, the destination's), checked by STATUS before every batch and before Undo: a change stops
  the job, or refuses with `BULK_FOLDER_RENUMBERED`. `expected` (the count the user saw, required
  for `delete`) makes the start refuse with `BULK_SET_CHANGED` and the new count as `detail` when
  the set differs; a whole folder is counted by STATUS, as the job takes the server's UID list.
  `delete` needs `confirmed` and refuses (`DELETE_NOT_CONFIRMED`) anything outside the trash
  (`folder_kind::emptiable`, not a leaf name) unless the account has none. At most 100,000 messages; refused in the demo.
  The same resolution serves the mbox export's `{"kind":"matching","set":…}` (at most 50,000).
- **Create filter from a search or a message** ([#88](https://github.com/henrikekblad/rave/issues/88)):
  the set of "Select all N matching" can also be a filter's conditions (`rule`: `conditions`,
  `match_mode`), alone or within a search (`query`): the cached messages the conditions match as
  the filter judges them (`db::filters::cached_matches`; a body condition looks at the snippet, the
  trash and junk are left out), and only what the filter would have seen on arrival
  (`db::filters::FilterScope`): the inbox plus the folder the search names with `in:`, no message
  from the user's own addresses (`db::follow_up::own_addresses`). `as_filter: true` takes a
  search's own results the same way; the action `filter` always does. A condition without a value
  is refused (400). The bulk action `filter` takes the rule's `actions` and
  `filter_name` (the job's title): flags and tags per batch, then the first move or delete (to the
  `\Trash` folder) as a move that can be undone; forwarding is never applied to mail already there
  (only forwarding: 400). `GET /api/filters` says with `sieve_push` whether Rave's own rules are
  handed to ManageSieve for this login. `sieve::is_sieve_capable` now asks that every condition
  and action has a Sieve form and that there is a condition: a regex condition, or no condition,
  had been left out of the generated script while the IDLE path skipped the rule as "in Sieve",
  and the sender-domain conditions are now generated as `address :domain`. Mail search's `cc:` /
  `-cc:` are `PostFilters` on `cc_addresses`. A condition field
  `subject_or_body` (Rave's own path only: either field matches, a negative comparison needs both)
  takes a search's free text. `POST /api/filters` with `first: true` (the web's rules from a search
  or a message) puts the rule first: in the list the lowest priority, in a server-side script at
  the top after the *Spam senders* rule and any spam test on top (`X-Spam-*`, `spamtest`,
  `virustest`; `Script::add_first`); agents' rules always go last. A From "contains" condition
  looks at the display name too (`MessageContext::from_name`; `header :contains "from"` in Sieve),
  is/starts/ends with at the address (`address`). Server-script rules carry `version` (a hash of
  their text): `PUT /api/filters/{id}` (`version`) and `DELETE /api/filters/{id}?version=` refuse a
  rule that changed place with 409 `FILTER_CHANGED`. In server-script mode Delete is written as
  `fileinto` the `\Trash` folder (listed back as Delete), no longer `discard`. ManageSieve push
  (`sieve::push_filters`): folder names in `fileinto` are UTF-8, Delete files into the `\Trash`
  folder, pushes run per login in the order asked, and the IDLE path leaves Sieve-capable rules
  to the server only while the server accepted the script they make (`sieve::pushed`), pushing
  again when new mail comes; a pushed rule's stop now also stops the Rave-only rules after it.
- **Filter suggestions** ([#89](https://github.com/henrikekblad/rave/issues/89),
  `crate::filter_suggest`, migration V145): the user's own moves (`POST /api/messages/move`,
  `/messages/move/bulk`) into a folder that is not a standard one (`tag_jobs::is_special_folder`)
  and tags added (`POST /api/tags/{id}/messages`, `/messages/bulk`) to a message that did not have
  it are counted per sender address, with its domain, and target (folder name or tag id) in
  `filter_learning`: at most 50 times per row, none older than 90 days, once per sender per request.
  Sessions an AI agent acts through (`AccountSession::is_agent`, account id `mcp:…`) are not
  counted; filters, bulk jobs and sync do not go through these handlers. The answer carries
  `filter_suggestion` (`key`, `by_domain`, `sender`, `kind`, `target`, `count`) when ≥ 3 times in
  30 days and ≥ 80 % of the sender's (or, with ≥ 2 senders, the domain's) filings of that kind went
  there, the domain is not webmail (`is_freemail`), no rule moves/tags there with a From condition
  all those senders match (`covered`; the ManageSieve script's rules in `SIEVE_SCRIPT` mode), and
  the key is not dismissed or paused (`filter_suggestion_muted`, 7 days after being shown).
  Messages from the user's own addresses or moved out of Sent or Drafts are not counted, and a
  domain of the user's own addresses is never suggested.
  `GET/PUT /api/filters/suggestions` (`enabled`; off clears the counts),
  `POST /api/filters/suggestions/dismissed` and `/dismissed/remove` (`key`).
- **Global search** ([#116](https://github.com/henrikekblad/rave/issues/116),
  [search.md](search.md)): `GET /api/search/all?q=&limit=` asks each product's own
  search at once (the handlers of `POST /api/search` without the IMAP server, `GET /api/chat/search`,
  `GET /api/files/search`, `GET /api/contacts`, `GET /api/tasks` (plus the comments in
  `task_comments`; items with `list_name`, open before done, title matches first), and a `LIKE` over the title,
  place and description of the own and the shown other calendars' events), each within 800 ms,
  and answers `{query, groups: [{kind, status, total, items}]}` in the order mail, chat, files,
  contacts, calendar, tasks. `status` is `ok`, `off` (Files not enabled, no chat index, a mail-only
  query for chat), `timeout` or `error`; a slow product never holds up the others. Each group's
  items are that product's own search items, `limit` (1–10, default 5) per group. In the app it is
  an overlay (Ctrl/⌘+K, `/`, the rail's search button, the phones' *Search* tab) with the groups,
  *Show all in …* and quick jumps (chats and folders by name; commands are in the command palette,
  which the overlay's *Commands* link opens); mail search no longer shows chat hits.
- **Command palette from any view**: every command of the Ctrl/⌘+P palette works wherever you
  are; one for another product switches to it and acts once it is on screen (`lib/crossView.ts`:
  views offer New/Upload with `useViewActions`, `runViewAction` waits for them). New commands for
  creating things in each product, Files' New and Upload, Settings sections from the settings
  registry, *Mark all mail as read* (asks first) and *Search everything*; each shows its key in
  the shortcut set in use and has keywords in every language plus English.
- **Text inside files** ([search.md](search.md#files)): a Tantivy index per
  user for Files (`DATA_DIR/<user>/tantivy-files/`, `search::files`) with each live file's name
  and the text of its current version, read by `search::extract::Extractor` (Rave's readers, the
  built-in OCR, Tika) under the attachment rules. `files::text` reconciles it with the database
  after every change (the routes' and imports' `FilesChanged`, the hourly maintenance) from the
  file rows and the index's fast fields, so the reading queue lives in the index (no migration)
  and a restart resumes it; at start every user with files is reconciled once (the backfill), and
  one reader for the server works through the queue, a content (SHA-256) read once and its text
  kept while its blob is. `GET /api/files/search` matches free words in the name or text (name
  matches first, then by score), `content:` in the text only, `name:` in the name only, and adds
  `snippet`/`snippet_highlights` to text matches; `GET /api/status` has `search.files_text`
  (`files`, `pending`).

*In the app*

- **Keyboard shortcut sets** ([keyboard-shortcuts.md](keyboard-shortcuts.md)): Gmail (default),
  Outlook or Thunderbird keys, or none (Settings → Reading, saved with the account). Actions are
  defined once (`lib/shortcuts/presets.ts`); a set maps them to keys, including two-key sequences
  (`lib/shortcuts/engine.ts`), and drives both the key handler and the `?` list. Keys for what an
  action bar does run that bar's own code (`lib/shortcuts/handlers.ts`), so a key and its button
  behave the same, Undo included.
- **Unread count on the app icon on Linux**: Chrome ignores web app badges there;
  [`contrib/linux-badge`](../contrib/linux-badge) shows it on the icon in Dash to Panel, Dash to
  Dock, Plank or KDE. It asks Rave with an app token (`--rave`), or counts over IMAP (IDLE) itself.
- **Webhooks** ([webhooks.md](webhooks.md), Settings → Webhooks): per user, at most 5, in the
  user database (`webhooks`, `webhook_events`, `webhook_attempts`, V115). Events
  `message.received` (new inbox mail seen by the IDLE watcher, after the same Sieve and dedupe
  filtering as push; more than 100 at once give one `burst` log row), `chat.message.received`
  (a matrix event handler; filter `notify`, `direct_or_mention` or `all`, accounts `main` and
  `external`) and `webhook.test`. Metadata only. The URL and secret are sealed with `webhook.key`
  (SecretBox, AAD bound to user and hook); the list shows `scheme://host[:port]` only. Each POST
  carries `X-Rave-Signature: sha256=HMAC(secret, "<ts>.<body>")`, `X-Rave-Timestamp`,
  `X-Rave-Delivery` (stable across retries) and, for 24 h after a new secret,
  `X-Rave-Signature-Previous`. A durable queue per hook (one in flight, in order, 8 server-wide)
  retries 408/425/429/5xx and network errors after 30 s … 12 h (±20 %, `Retry-After` up to 1 h);
  410 turns the hook off, other 4xx and 3xx give up after 3 attempts; 10 failures with no success
  in 24 h turn it off with a Web Push notice. Targets go through the calendar fetcher's SSRF policy
  (resolved and pinned per connection, no redirects, `WEBHOOK_ALLOWED_PRIVATE_HOSTS`). Creating,
  a new URL, wider events or options, turning on and a new secret need a recent re-authentication;
  changes are audited with the MCP activity (`webhook_changed`). A password change pauses the
  user's hooks, `shutdown_user` too; a hook can be tied to an agent token and is turned off when it
  is revoked. `WEBHOOKS_ENABLED=false` and `DEMO_MODE` turn it off.
- **App tokens and the badge API** (Settings → Security → App tokens): tokens for the user's own
  programs, `rave_<id>_<secret>` with 32 random bytes of secret, scope `unread:read` only, at most
  10 per user. They live in the server database (`app_tokens`, V010) with the SHA-256 of the secret,
  never the secret; the token is shown once on creation (`Cache-Control: no-store`).
  `GET`/`POST /api/tokens`, `DELETE /api/tokens/{id}` (session). With
  `Authorization: Bearer <token>`: `GET /api/badge` → `{"unread": N}`, and `GET /api/badge/stream`,
  Server-Sent Events (`event: unread`, `data: {"unread": N}`) on connect and whenever the count
  changes, a keep-alive comment every 30 s, ending when the token is revoked or the user is shut
  down. N is counted like the tab title (`lib/unreadBadge.ts` and `unread_badge.rs` share test
  cases). `last_used_at` is noted at most every 5 minutes; more than 20 failed bearer attempts in
  10 minutes from one address are answered 429. Tokens are revoked by their owner and by
  `shutdown_user` (an administrator disabling the user, resetting their password, deleting their
  data); not by the user's own password change, since a token reads only the count and is managed
  on the same page. A badge client counts as a client for the background watch: it keeps the stored
  login and has the mailbox watched while it asked in the last 10 minutes, so the count stays fresh
  without a window; with no stored login (signed out everywhere) the last cached count is served.
- **Installable app**: web app manifest, icons and a service worker, so Chrome and Android install
  Rav as an app with its own window. The unread count is shown in the tab title, on the favicon and,
  where the platform supports it, on the app icon; the window title names the open folder and the
  owner (the default identity's name).
- **Share to Rave on Android** (Web Share Target): the installed app is in the share sheet. A link
  or text starts a new message (the title as subject, the text and link as body); files (pictures,
  video, audio, PDF, Office/OpenDocument, text, archives, `.eml`; at most 10, 25 MB each, 50 MB in
  all) become its attachments. The service worker receives the share (`/share-target`) and keeps
  the files in Cache Storage on the phone, so nothing reaches the server before the person is
  signed in; the share waits through a login and the files are deleted once attached, or after 30
  minutes if never picked up. Without the service worker the server answers `/share-target` itself:
  a link or text still arrives, files are asked for again.
- **Phone layout**: rows with letter avatars and three lines (sender, subject, preview), in either
  density (`messageRowHeight` and the compact row are desktop only); pull down to
  check the folder on the server; the folder tree as a drawer over the list; search behind a button
  in the top bar; a one-line reading header; 44 px touch targets; a tapped message is marked read at
  once. The bottom tab bar only appears when it has more than one tab. The reading header has a
  trash button (with *Undo*); the floating button writes mail in the mail view, creates an event in
  the calendar and is hidden in contacts and settings. The logo goes to the inbox.
- **Mail list rows** (`MessageListItem`, `ConversationSubRow`): compact rows read
  `Subject [tags] — snippet` after the sender, the sender column takes a share of the row
  (`clamp(6rem,22%,12rem)`); in compact and comfortable rows the snippet hides below a 24rem
  subject area (container query), so on a narrow list the subject gets the whole line.
  Unread rows have sender, subject and date in bold in the full text colour; read rows sit on
  `bg-muted` with softer text, in compact and comfortable rows alike. The date column uses
  `formatCompactListDate` (time today, day and month this year, the short date before; it follows
  the date format setting; the full date and time are its tooltip), right-aligned with tabular figures, so it no longer jumps between
  "11:52 PM" and "Dec 16 3:25 AM"; reminder and snooze notes keep their own text. Comfortable rows
  put the star and the unread dot in the left column with the checkbox. Tags sit inline everywhere
  (on phones after the preview, truncated), so `messageRowHeight` no longer takes the tags and a
  tagged row is no taller.
- **Swipe actions** (phones): swipe a message row right or left to act on it. The row follows the
  finger over a coloured strip with the action; past about 40% of the width letting go performs it
  (with a short vibration where the phone supports it), less springs back. Settings → Mobile →
  *Swipe actions* picks each side: nothing, archive, delete, mark as read/unread, star/unstar, move
  to spam or snooze (opens the snooze picker as a sheet). Defaults: right marks read/unread, left
  archives (deletes when the account has no archive folder). Archive, delete and spam take the
  whole conversation of the row in that folder, slide the row out and offer *Undo*. Vertical
  scrolling is not affected (the first 10 px decide the direction), touches at the screen edge are
  left to the back gesture, and with reduced motion the row does not slide. Saved with the account.
  The same works in an open message: *Swipe right (open message)* and *Swipe left (open message)*
  choose between back to the list, previous message, next message and nothing (defaults: right =
  back to the list, left = next message). Previous and next follow the order of the list the message
  was opened from (the folder, with or without conversations, a tag, or the search results), like
  `k`/`j`. The message follows the finger a little with the action named at the side, then slides
  out while the other one comes in; at the end of the list it says so and springs back. Swipes on
  the mail body are caught in its sandboxed frame too; a wide mail that scrolls sideways keeps
  scrolling until it reaches its edge, and two-finger zoom is left alone.
- **Snooze** (*Snooze* in the reading pane, the phone's *More* menu and the selection bar, or `B`):
  *Later today*, *Tomorrow*, *This weekend*, *Next week* or a chosen date and time. The
  conversation moves to a *Snoozed* folder on the server (created on first use, listed after Inbox
  and Drafts, each row showing *until Mon 08:00*); at that time the server moves it back to the
  folder it came from, unread, and sends a push notification, also with no Rave window open and
  after a restart. *Unsnooze* brings it back at once; moving a message out of *Snoozed* by hand
  cancels its snooze. Mail back from snooze does not run filter rules or the vacation responder.
- **Faster triage**: *Trash* and *Archive* move the message at once and *Undo* moves it back; read
  state and flags change in the list immediately. On the desktop, opening a folder shows its newest
  message, marked read after the same short dwell as one you pick.
- **Windows instead of dialogs** on the desktop: compose and the event view/form are movable,
  resizable windows that leave the rest of Rav usable (read another message while writing). Place
  and size are remembered; double-clicking the title bar maximizes. Recipient suggestions can reach
  past the bottom of the compose window.
- **Date format** (Settings → Appearance): the browser's format or ISO (`2026-12-03 14:00`), an account
  setting that all devices follow; every date and time in Rav uses it, including the event form.
  Number formatting follows the selected language and the browser’s region for that language.
- **Reading layout** (Settings → Reading), account settings that all devices follow:
  the reading pane right of the list, below it (a draggable divider, its height remembered per
  device) or off (an opened message takes the list's place, with a back arrow and Escape); the list
  pane button turns it off and back on. *Conversation view* can be turned off to list every message
  on its own row (`threads=false` on the list endpoint). *Mark as read* when opened, after 2/5/10
  seconds, or never; moving on before then leaves the message unread. Phones keep their own
  layout.
- **Translations** (use-intl, ICU MessageFormat): one messages file per language
  (`frontend/src/messages/en.json` and `sv.json`), with typed keys and a test that every language has
  exactly English's keys, valid messages and the same placeholders. Swedish so far covers the app
  shell, the message list, the reader, the folder tree, Settings, compose, search (search operators stay English:
  they are syntax), contacts and the login page.
  Server errors carry a stable `code` (`backend/src/error.rs`, `error::codes`) and optionally a
  `detail` beside the English `message`; the frontend shows known codes from `errors.server` and
  the server's message for others. Login failures now answer `INVALID_CREDENTIALS` and
  `CREDENTIALS_REQUIRED`, and connection failures `SERVER_UNREACHABLE`, `SERVER_TIMEOUT`,
  `SERVER_CONNECTION_REFUSED`, `SERVER_TLS_FAILED` or `SERVER_BAD_RESPONSE`, where they answered
  `UNAUTHORIZED`, `BAD_REQUEST` and `SERVER_UNREACHABLE` before. The language is a setting of the
  account (`display_preferences.language`: `auto`, `en`, `sv`; V062 moves the old `en` default to
  `auto`), remembered on the device so a reload starts in it; *Automatic* follows the browser. Only the
  shown language's messages are loaded. Dates and numbers follow the language and the date format
  setting. How to translate more, or add a language: [translating.md](translating.md).
- **Settings layout**: a sidebar with grouped tabs and a search field (on phones a list of tabs, each
  opening as a page with a back arrow; `#/settings` is that list, `#/settings/<tab>` a tab):
  - *General*: **Appearance** (theme, colours, density, animations, date format), **Reading**
    (reading pane, conversation view, mark as read), **Composing** (compose format, inserted images,
    undo send), **Mobile** (swipe actions in the list and in an open message, bottom navigation tabs
    and the compose button), **Search** (search indexing), **Notifications**.
  - *Mail*: **Identities** (sender identities and their signatures), **Templates**, **Filters**,
    **Vacation**.
  - *Calendar*: **Calendars**.
  - *Account*: **Account** (accounts, sign-out, keyboard shortcuts), **Security** (password,
    authenticator app, passkeys, sessions, push devices and app tokens), **PGP keys** (when enabled), **Status**.

  The old *Display* tab was split over the General tabs; `#/settings/display` opens Appearance.
  *Reset to defaults* resets the settings of the open tab. The search matches labels, descriptions
  and other words for a setting (`lib/settingsRegistry.ts` lists them with the row each one scrolls
  to); `/` or Ctrl+K focuses it while Settings are open.
- **Sessions and devices** (Settings → Security): every session of the mailbox with its browser,
  address, sign-in time and last activity, the current one marked. Another session, or all others,
  can be signed out: it is removed from the session store and its persisted file, so its cookie stops
  working at once and cannot be restored after a restart; an open WebSocket of it closes within 30 s.
  The per-user `sessions` table (V061) describes sessions under an opaque id (a hash of the token;
  tokens never leave the server), so sessions persisted on disk whose browser has not come back since
  a restart are listed and can be signed out too. Push subscriptions are listed (by push service) and
  can be removed. `GET /api/auth/sessions`, `DELETE /api/auth/sessions/{id}`,
  `POST /api/auth/sessions/sign-out-others`, `GET`/`DELETE /api/push/devices`.
- **Status** (Settings → Security & status): the IDLE connection's state (or its last error), the last
  successful sync, the background watch, push devices and when a push was last sent (since the server
  started); mailbox usage, the size of the user's database and search index on the server; *Rebuild
  search index* (clears the user's index and indexes the cached headers and bodies again,
  `POST /api/search/rebuild`); *Clear local cache* (the IndexedDB query cache and the service worker's
  caches, then a reload; push keeps working); the server and web app versions and a link to the
  GitHub releases. `GET /api/status`.
- **The view is in the URL**: a reload keeps the open folder, message, search or settings tab, and the
  browser's Back/Forward move between views.
- **Templates** (canned replies): the Templates button in the compose toolbar lists them and inserts
  the picked one at the cursor, filling the subject if it is still empty; *Save as template…* keeps
  the current text (without the signature) and subject under a name. Settings → Templates lists,
  renames, edits (same editor) and deletes them. `{name}`/`{first_name}` are replaced with the first
  To recipient's display name when there is one. Stored per user on the server (`/api/templates`).
- **Saved searches**: the bookmark in the search field saves the search; saved searches are listed
  under the folders (click runs it, double-click renames, × removes) and kept on the server.
- **Search by tag and negated operators**: `tag:name` (`tag:"to do"`, by name or keyword) and
  `-tag:name`; `-from:`, `-to:`, `-subject:`, `-in:`, `-has:attachment`, `-has:invite`,
  `-is:read`/`unread`/`starred` exclude (`-after:`/`-before:` swap). They filter Rave's cache in the
  query and the full-text index and server hits afterwards, so every stage agrees.
- **Emoji button** in the editor: search in English or Swedish, recently used ones, a tab per group;
  the emoji data loads only when the picker is opened.
- **Recipient suggestions by recency**: people you last wrote to first (then those you last heard
  from), or A–Z; the choice is remembered per device.
- **Recent searches**: the last ten searches (run with Enter or used to open a result) are kept on
  the server, so every device lists them under the search field. Arrow keys and Enter pick one; ×
  or Delete forgets one, and *Clear recent searches* forgets them all. Search results show a star
  that can be toggled, like the message list.
- **Saved images keep their names**: "Save image as" on an embedded (`cid:`) image offers the
  attachment's filename, and on a remote image the name from its original URL, instead of
  "download". Embedded images are served from the cached body for display; replies and forwards
  still carry them inline.
- **Images in messages**: large images (from the image button, paste or drag and drop) ask for a
  size (Small / Medium / Large / Original, with the real file sizes) and are shrunk in the browser,
  which also drops location and camera data; the choice can be remembered. A selected image gets
  25 / 50 / 100 % width buttons. Pasted images are sent as inline attachments, not data URIs.
- **Conversations as a tree**: the thread shows replies under what they answer, including your own
  replies from Sent (marked *You*); it stays open while you move between its messages.
- **Unsubscribe**: mail with a `List-Unsubscribe` header gets an *Unsubscribe* button next to the
  sender (desktop and phone). After a confirmation the server sends the RFC 8058 one-click POST
  (re-read from the stored message, LAN and loopback targets refused, no redirects followed), or else
  the unsubscribe mail to the list's `mailto:` address from the default identity; a list with only a
  web page opens it in a new tab. Not shown in Junk or Trash.
- **Settings → Sign-in** (once *Account*) holds the signed-in mailboxes, signing in to another and
  *Sign out* (the keyboard shortcuts are under Reading);
  the account switcher only appears with more than one account, and the side rail is reduced to the
  views, theme and Settings.
- **Send later**: the arrow next to *Send* offers Tomorrow 08:00, Monday 08:00, In 1 hour or a
  chosen date and time (the browser's local time). The message is saved as a draft and waits in the
  Outbox, which shows its send time and offers *Send now*, *Cancel* (back to Drafts, to edit there)
  and *Discard*. The server sends it on time with no Rave window open and after a restart (the
  background watch keeps the login while scheduled mail waits; with `BACKGROUND_WATCH=false`, or
  after signing out, it goes at the next sign-in). The Sent copy is made at the actual send time.
- **Attachment reminder**: *Send* and *Send later* ask "You mentioned an attachment but none is
  added. Send anyway?" when the text you wrote (not the quote or the signature) mentions one, in
  English, Swedish or German (attach, enclosed, bifogad, bilaga, Anhang, angehängt, …).
- **Expandable conversation rows** (conversation view, not in tag lists): a row's count badge
  lists the conversation's messages under it (`ConversationSubRow`), newest first like the list,
  across folders with a folder chip; a click opens one as the thread view does (switching folder).
  The open message's conversation expands by itself when its row stands for the message (no row
  of its own); rules in `stores/useConversationRowsStore.ts`. The list publishes its lines there
  for `j`/`k`, which step through an expanded conversation's messages in the folder. Threads
  come from `GET /api/messages/{folder}/{uid}/thread` (cache only: no IMAP, no `\Seen`, no
  body-cache "opened" time), so expanding marks nothing read. Sub-rows are not bulk-selectable,
  draggable or swipeable.
- **Selected conversation rows act on the whole conversation**: `useBulkActions` resolves the
  selected rows with `POST /api/messages/{folder}/conversations` (`uids`, the list's `list` query
  string) before delete, archive, move, junk, read/unread and snooze. The server
  groups as the list does (`db::messages::conversation_uids_in`, `thread_id` within the folder and
  the list's filters) and returns the rows' UIDs gone from the cache as `missing`, which the web
  app counts as skipped and answers by loading the list again. Star, tags and mute keep the row's
  message. `POST /api/messages/move/bulk` also reports as `failed_uids` the UIDs the cache still
  had but the server's `COPYUID` left out (gone on the server), dropping their rows.
  The mbox export of selected conversation rows sends them as `{"kind":"threads","messages":[…]}`:
  the server takes each row's conversation across folders (`thread_members`, as the reading
  pane's `thread` export), each message once, so a conversation's replies in Sent come along.
- **mbox export links in the Android app**: the download link (`GET /api/export/mbox/{token}`)
  can be followed up to three times within its minute: the app's WebView requests it, drops the
  response on seeing a download, and the app fetches the link again to save it in Downloads.
- **Conversations in search results**: when the open message is not a hit (a jump in the thread
  view), `SearchResults` lists its conversation under the hit last open (`cameFrom`; else the
  conversation's newest hit, by thread membership: the open message's `thread` matched against
  the hits' folder and uid), with `ConversationSubRow` lines; the non-hits are subdued (muted,
  titled "not a search hit"). The thread is the reading pane's `useMessage` (no extra request,
  nothing marked read); the last one is kept while the next message of it loads. Opening a hit
  folds it away, as in the folder list. `setActiveFolder` leaves the search alone, so the
  results and `?q=` stay. The lines are published as `searchOrder` in
  `useConversationRowsStore` for `j`/`k`. No hand expansion: search hits have no `thread_count`.

*Calendars*

- **Meeting invitations**: an invitation (`text/calendar`, iMIP) shows as a card above the message with
  *Accept / Maybe / Decline*; the answer goes to the organizer as a `METHOD:REPLY` from the invited
  identity, so Google Calendar, Outlook and Apple Calendar record it.
  Google Calendar's own Yes/No/Maybe buttons inside such a mail (which only lead to Google) are hidden.
- **Google calendars** (`GOOGLE_*`): connect one or more Google accounts under Settings → Accounts → Connected accounts and
  pick which calendars to show. Events are synced incrementally (sync tokens, recurring events
  expanded) and shown next to Rav's own; a meeting seen through two accounts is shown once. New
  events can be created in any writable Google calendar, and Google events edited or deleted (guests
  get Google's invitations). The event detail shows how to join (Meet, phone numbers with PIN), the
  guests and their answers, attachments, links to Google Calendar and to the invitation mail, and
  *Yes / Maybe / No* for your own answer. Refresh tokens are stored encrypted. Rav only calls
  Google, so it needs no public address.
- **Reminders as push notifications**: Google events' popup reminders (or the calendar's default)
  arrive as notifications with a calendar icon, also while Rav is open; declined meetings and all-day
  events are skipped. Google calendars are kept in sync every ten minutes for this.
- **Calendar view**: the week can start on Monday, ISO week numbers can be shown, and event colours
  are tinted for readable titles. The chosen view (month/week/day) is remembered per device;
  double-clicking an event opens it for editing; on phones the month fits the screen (two events per
  day plus "+N more").
- **Swiping the calendar** (phones and tablets): the previous and next month, three days or day are
  rendered beside the current one and follow the finger, events included, so you see where you are
  going. Letting go past 28% of the width or after a quick flick pages; otherwise it springs back.
  Same rules as the mail swipes: the first 10 px decide between paging and scrolling the time grid,
  touches at the screen edges, two fingers and a zoomed page are left alone, and the phone buzzes
  when the threshold is crossed. The arrows and Today slide the same track; animations off or
  reduced motion switch without sliding. The neighbours' events are fetched once (not polled), and
  the time grids beside each other scroll together, so 08:00 stays 08:00 after paging. Desktops
  with a mouse keep the old slide.

*Speed*

- The thread list reads one page, not the whole folder (30-110 ms → under 1 ms per page on a
  127k-message cache); reading a message no longer reloads the list, folders and message.
- Search shows Rave's own hits at once and adds the mail server's afterwards; old searches are
  cancelled while typing; the search index stays open.
- Responses are compressed (gzip/Brotli); calendar, contacts, settings and the composer load on
  first use; the next message is fetched ahead; image-proxy URLs stay the same all day so the
  browser caches the images.
- **Instant start**: folders, the open list and recently read mail are kept in IndexedDB per
  account and shown at once on the next start (then refreshed); the app no longer waits for the
  account check before asking for folders; the service worker keeps the app shell (build files
  from its cache, pages network-first), so the installed app opens without the network. Messages
  are fetched when the pointer rests on a row. The saved mail is removed on sign-out.
- SQLite tuned (WAL with synchronous=NORMAL, larger cache, mmap) and synced headers written in
  one transaction; a folder with cached mail opens from the cache and is checked in the
  background.

*Fixes*

- Indexing fetched bodies with `BODY[]` and so marked every indexed message read on the server; it
  uses `BODY.PEEK[]` now.
- The deep indexer cached raw attachment data (gigabytes on a large archive) and left `cid:` images
  unresolved, so inline images and the attachment list were missing; it now caches what opening a
  message does, and such cache rows are refetched.
- Images shown in the body are not listed again as attachments, and embedded images no longer count
  towards the length at which a message is clipped.
- Opening a message in a long thread took seconds on a large cache: the thread lookup scanned
  `references_header` with `LIKE '%id%'` once per message id; it now uses the indexed `thread_id`.
- The folder list recounted unread mail and built thread previews for every folder on each request
  (about 2 s on a 127k-message cache); previews are only sent on the first load and the counts use an
  index.
- Adaptive dark-mode emails took the first background in their dark CSS for the whole message (a
  Google Calendar invitation turned light blue); only page or wrapper rules count now.
- **Security** (from a code review): mail HTML shown in the app itself (the reply quote, the
  signature preview) is sanitized with DOMPurify, and recipient suggestions are escaped; both let a
  crafted mail or sender name run script in Rav. The WebSocket requires the account's HttpOnly
  session cookie. ManageSieve refuses to log in without STARTTLS when `TLS_ENABLED`. Connecting a
  Google account is bound to the browser that started it. With the image proxy on, the mail view
  loads no remote image directly.
- Saving a draft wrote the new copy only after deleting the old one, so a failed save lost the
  draft while showing "saved".
- Signing out removes that browser's push subscription; signing out on one device no longer stops
  the background watch for the others; a stored login the server rejects is dropped instead of
  retried every minute (fail2ban).
- Search index writes no longer get lost when two happen at once; bodies that cannot be fetched
  are skipped after three tries; the indexer only yields to real new mail. Server search keeps
  partial hits and pauses itself on servers without full-text indexes.
- Junk and trash folders are recognised by their special-use flags and by name in several
  languages (`INBOX.Junk`, `Junk E-mail`, `Papperskorg`), in one place.
- `LINK_PROXY_ENABLED` works (links pointed at a route that did not exist), and Rav works under a
  `BASE_PATH` (service worker, manifest and icons assumed `/`).
- A reply or forward started with `<p><br></p>`, which the editor kept as a hard break: two empty
  lines above the signature, and the reply was sent as `<p>text<br></p>`. It starts with one empty
  paragraph now.
- Drafts: reopening a draft right after closing shows the latest edit, the Drafts list updates at
  once and opens the new copy, and images removed from the text are not sent as attachments.
  *Discard* removes every copy of the draft on the server (found by its Message-ID), also when the
  stored UID was lost, and saving clears old copies left behind.
- Full-text indexing no longer stalls behind trash/spam and runs on a time budget (hours instead of
  days for a large archive).
- New mail in folders other than the open one shows up in its list; a reload no longer flashes
  "No messages" or a load error.
- vCard import of grouped properties (`ITEM1.EMAIL`, as written by Thunderbird and Apple Contacts);
  non-ASCII folder names (IMAP modified UTF-7) shown decoded; Message-ID in the sender's domain;
  dark native controls and thin scrollbars; collapsed folders are remembered.

Rave keeps Rav's internal names (cookies, storage keys, the `rav-email-server` binary) so an
existing Rav installation upgrades without signing anyone out.
