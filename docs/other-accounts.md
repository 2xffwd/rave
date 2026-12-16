# Accounts: other accounts and sending through other servers

One Rave mailbox can stand in for several accounts, like Gmail's *Check mail from other accounts*
and *Send mail as*. Settings → **Accounts** shows them the way Apple's Internet Accounts or
Thunderbird do: one account, several services.

<p align="center">
  <img src="screenshots/desktop-accounts.webp" alt="Settings, Accounts: the addresses, the mailbox card, and two connected accounts below, Gmail and Lumen &amp; Pine" width="80%">
</p>

## What it does

- Fetch from any IMAP account: *Sign in with Google* or *Microsoft* (your own OAuth app), or a password.
- Spam both ways: the source's spam folder is fetched into Junk, and marking junk (or not junk)
  is reported back to the account the message came from.
- Fetched mail goes through your Sieve filters (in the stack, or with `LMTP_HOST`), or into a
  folder per account.
- The inbox per account: under Inbox in the folder list, your mailbox's own address and each
  account that delivers into the inbox, with their unread counts; each opens the inbox showing
  only that account's mail. A message belongs to the account it was sent to: its address or one of
  its identities' in To or Cc (the first that matches, in header order), else in `Delivered-To` /
  `X-Original-To` (Bcc, lists); when the account that fetched it is among them, that one. So mail a
  work address forwards to Gmail counts as the work account's. Without a matching address it is the
  fetching account's, and the rest is your own address's (case-insensitive; Gmail addresses also
  without dots and `+suffix`). *Settings → Reading → Show the inbox by account* switches the
  entries off.
- With those entries switched off, each message in the inbox shows the account it belongs to
  instead (by the same rule): its icon beside the date in the message list, with the account's
  name in the tooltip, and *via* and the account at the right end of the From line in the reading
  pane. So does mail in a folder an account delivers into ("Deliver to folder"), which counts as
  that account's even when no address matches. Mail of your own address, and mail in other
  folders, shows none; only a connected account is ever named (an `X-Rave-Fetched-From` header in
  mail delivered directly is ignored unless it names one).
- A colour per account: where a list mixes mail of several accounts (the inbox showing more than
  one account's mail, or a folder accounts deliver into), each row has a small coloured dot in
  its left margin, so you see at a glance which account the mail came to; the account is named in
  the dot's tooltip and to screen readers. The dot takes no width of its own and is the same in
  the compact, comfortable and phone layouts. A list of one account's mail (its entry under
  Inbox, or a mailbox without connected accounts) shows none. Each account's card has *Colour in
  the inbox* (under *Receive*): *Automatic* (the default: a colour no other account has, the
  same each time), one of eight colours, or no dot; the *Mailbox* card has the same for mail to
  the mailbox's own addresses. *Settings → Reading → Account colours* switches all dots off and
  keeps the colours. The colour is `colour` in `GET /api/fetch-accounts` (`auto`, `none`, or
  `blue`, `green`, `purple`, `teal`, `pink`, `yellow`, `red`, `orange`) and is set with
  `PUT /api/fetch-accounts/{id}/colour` (`{"colour": "teal"}`); the mailbox's is the display
  setting `mailbox_colour`, the switch `account_dots` (`PUT /api/settings/display`).
- Each address sends through its own account's SMTP server, or one you choose.
- Import a whole account once: Gmail's All Mail with labels as tags, or every folder of any
  other IMAP account (you pick the folders; Trash and Junk only when ticked), in the background
  within a daily download limit, with an estimate first, progress on the card, Stop and Resume.
- Optional cleanup at the source after N days, off by default and with a preview first.

## The Accounts page

Settings → My account → **Accounts** is one page:

- **Addresses** (on top): the one place addresses are managed. Every address you send from, with
  ★ for the default and its sender name, where its mail arrives (*Receives in*: the mailbox, a
  connected account, or — when that account's receiving is off), how it goes out (*Sends via*:
  `via Gmail`, `via smtp.mailgun.org (user)`, `via this server`, or a red `cannot send yet`), the
  first words of its signature and its Reply-To. The address opens its form (name, signature,
  Reply-To, *Receives in*, default, and **Delete**, which asks first) and the route its *Send
  through* form, in place. On phones each row takes two lines. **Add address** adds one; its form
  (and an address's) asks where the mail arrives (*Receives in*: the mailbox or a connected
  account), which decides the card that counts it. The default address cannot be deleted (make
  another one the default first), and a connected account's own address stays with the account:
  it has no *Delete*, cannot be changed to another address, and goes when the account is removed.
  The API refuses both too (`DELETE /api/identities/{id}` answers 400 `IDENTITY_DEFAULT` or
  `IDENTITY_ACCOUNT_ADDRESS`).
- **Mailbox** (the first card): the mailbox you sign in to Rave with, with links to Sign-in,
  Security, Filters, Vacation and Server → Status (storage). Its summary counts its addresses and
  aliases (those that belong to no connected account) and how many leave by another route
  (`3 addresses · 3 via Mailgun`); the count is a link to the table on top.
- **Connected accounts**: a card per other account (Gmail, a Google Workspace account,
  Outlook.com, a work account, ...) with its services:
  - **Mail, receive**: Rave fetches new mail from the account into this mailbox, also while no Rave
    window is open, optionally into a folder of its own (*Deliver to folder*). It can clean up old
    mail at the source and teaches the source's spam filter what you mark as spam here.
  - **Mail, send**: the account's login may be used for sending; its own addresses go out
    through the account's SMTP server with the same sign-in.
  - **Addresses**: counted in the card's summary (a link to the table on top, where they are
    edited); the account's own address is made from it when the account is added. Another one
    (an alias at the provider) is added in the table with *Receives in* set to the account, or an
    existing address is moved there; while *Send* is on it goes out through the account like the
    account's own address (unless it has a route of its own), otherwise it gets no route until
    one is chosen.
  - **Calendar**, **Tasks** and **Contacts**: for Google accounts, the account's calendars,
    Google Tasks (*Sync tasks*) and My Contacts (*Sync contacts*), with the same Google sign-in
    (see [Google calendars](calendar.md#google-calendars), [Google Contacts](contacts.md#google-contacts) and [tasks.md](tasks.md)), and, with Files on,
    *Google Drive* to import the account's Drive into Files (see
    [Files](files.md#working-with-files)); for Microsoft
    accounts the calendars. Calendars, task lists and address books of other providers come
    through a calendar & contacts account (CalDAV/CardDAV), a card of its own (see
    [calendar.md](calendar.md#calendar--contacts-accounts-caldavcarddav-nextcloud-icloud-fastmail-radicale)).
- **Outgoing servers**: the SMTP servers addresses send through (Mailgun, SendGrid, Amazon SES or
  any other host), one card per host and login, made from the addresses' *Send through* settings
  (nothing is stored for them: each address keeps its own login). A card lists the addresses that
  use it, as links to their rows in the table.

An address always lives under the account where its mail arrives (`identities.account_id`; the
mailbox when none), whatever it sends through: a Gmail alias that goes out through Mailgun stays on
the Gmail card, with a `via Mailgun` chip, and the card's summary says "1 via Mailgun".

Each card can be folded: its summary line (provider, name and address, *Receiving* / *Sending* /
*Calendar* with their state, a failing fetch in red words, the last fetch, the addresses with ★ and
those leaving by another route) stays. With two cards or fewer all are open; with more they start
closed and each device remembers which were opened. A card opens by itself once for a new problem
(not again for the same one), for a just-added account, when a provider's sign-in comes back, and
for a search result that points into it.

Old links (`#/settings/mailbox`, `#/settings/connected`, `#/settings/identities`,
`#/settings/otherAccounts`) lead to Accounts, `#/settings/account` to Sign-in. Each user manages
their own accounts. Rave does no account administration on the mail server.

### How it is stored

A connected account is a row in `fetch_accounts` (server, login, fetching options; *Receive* is
its `enabled`). Its identities point to it (`identities.account_id`) and so does its Google calendar
connection (`google_accounts.fetch_account_id`); *Send* is the identities' `identity_smtp` row in
`account` mode. V069 linked what existed before: identities that sent through an account or have
its address, and Google calendar connections with an account's address. A Google calendar
connection without a mail account is a card of its own; turning *Receive* on there signs in to
Google for the mail too.

The dot colours are in `user_meta`, no column of their own: `display.account_colours` is a JSON
map from account id to its colour or `none` (an account left out is automatic, worked out in the
browser so it stays clear of the colours picked for the others; removing an account drops its
entry), `display.mailbox_colour` the mailbox's own, and `display.account_dots` the *Account
colours* switch.

## Other accounts

### Adding an account

*Add account*, type the address and press *Continue*. Rave looks the server up in this order, each
with a 5-second limit:

1. Thunderbird's database of providers (`https://autoconfig.thunderbird.net/v1.1/<domain>`). It
   covers the big providers and many smaller ones (One.com, Binero, ...).
2. The domain's own autoconfig file (`https://autoconfig.<domain>/mail/config-v1.1.xml`, then
   `https://<domain>/.well-known/autoconfig/mail/config-v1.1.xml`).
3. DNS SRV records `_imaps._tcp` / `_imap._tcp` (RFC 6186).

If nothing turns up (e.g. Loopia), enter the IMAP server by hand. The domain lookups run on the
server, so they are guarded: https only, no redirects, only public addresses, at most 256 KB.

Then pick the services (receive, send, and for Google the calendar), the account's name and your
sender name, and sign in once: *Sign in with Google / Microsoft* where the server offers it, else
the **password or app password** (tried before the account is saved; a sending login that fails
leaves the account added with *Send* off, and says why). The identity for the address is made (or
an existing one with that address is taken over). Most big providers no longer accept the normal
password for IMAP:

| Provider | Login |
|---|---|
| Gmail / Google Workspace | An [app password](https://myaccount.google.com/apppasswords) (needs [2-Step Verification](https://myaccount.google.com/signinoptions/twosv) on; the normal password is refused), or *Sign in with Google* |
| Outlook.com / Hotmail / Microsoft 365 | Only *Sign in with Microsoft* (OAuth); passwords are refused |
| iCloud | An app-specific password (appleid.apple.com → Sign-In and Security) |
| Yahoo | An app password (Account security → Generate app password) |
| Most hosting companies (One.com, Loopia, Binero, ...) | The mailbox password |

Options:

- **Also fetch its spam folder**: the source's spam folder (`\Junk`, or one named Spam, Junk,
  "Junk Email", ...) is fetched into Junk here.
- **Apply my filters**: with LMTP set up (below), fetched mail runs through your Sieve script like
  any incoming mail. Without LMTP, mail goes straight into Inbox (spam into Junk), and server-side
  filters do not run on it.
- **Existing mail**: *Only new mail* (the default: only mail that arrives from now on is fetched),
  *The last N days* (the inbox's mail of the last N days is fetched once, skipping what this
  mailbox already has, matched by Message-ID; what you want when moving from another fetching
  setup), or *The whole account* (every folder, see [Importing a whole Gmail
  account](#importing-a-whole-gmail-account) and [Importing a whole account from another
  server](#importing-a-whole-account-from-another-server); it is never preselected, and starts only
  after its estimate on the account's card).
- **Clean up at the source, keep N days**: see below. Off by default; 7 days is suggested.
- **Deliver to folder**: fetched mail goes into this folder here (e.g. "Work") instead of the
  Inbox, by IMAP APPEND; the folder is made if it is missing. Spam from the source still goes to
  Junk. With LMTP and *Apply my filters* on, your Sieve script decides where mail goes, like for
  any incoming mail, and the folder is not used; the card says which applies.

These can be changed later on the account's card; the key button there changes the name, server
and password (or signs in to Google / Microsoft again).

### Removing an account

The bin on the card asks what to do with the account's addresses (keep them as addresses of your
mailbox, or delete them; the default identity is always kept) and with its Google calendar (keep
showing it, or disconnect it). It lists the addresses that send through the account and stay, with
*Choose another route* for each: unless one is chosen they lose their route, which means this
server's SMTP, or *cannot send yet* on a server without one (no `SMTP_HOST`). The answer of
`DELETE /api/fetch-accounts/{id}` names them (`unrouted`). Mail already fetched stays in the
mailbox; only the account, its fetch state and its ledger are removed.

The password, or the OAuth refresh token, is stored AES-256-GCM encrypted with a key derived (HKDF)
from `DATA_DIR/fetch_account.key` for this purpose alone, bound to the user and the account, and is
never sent back to the browser. A saved password is only used for the server and login it was
entered for: change the server, port, security or username and it must be typed again.

### How fetching works

- For each fetched folder (INBOX, and the spam folder if chosen), a server task keeps an IMAP IDLE
  connection to the source. It also checks every 5 minutes, in case IDLE misses something or the
  server has no IDLE. Dropped connections are retried with backoff (5 s up to 10 min). A rejected
  login waits 30 minutes, so the provider does not lock the account.
- What has been fetched is kept in a ledger: account, remote folder and UID, Message-ID, size and
  time. The row is written as `pending` before the message is delivered and gets its result after;
  after a crash in between, the next run looks for the message here (Rave's cache, then the mail
  server) and records it as already here instead of delivering it again. The database commits
  durably (`synchronous=FULL`), so a recorded delivery survives a power cut. A message whose Message-ID is already in the ledger is never fetched again. Mail without a
  Message-ID is matched on a hash of Date, From, Subject and size. This also covers a source that
  renumbers its folder (a changed UIDVALIDITY) and the copy that comes back into the source's spam
  folder after you report a message.
- The other server is not trusted. The IMAP library (async-imap, vendored with a small patch, see
  `backend/vendor/async-imap/RAVE-PATCH.md`) refuses an answer that would need more buffer than
  the command allows (4 MiB, or the message limit for a message body) before reserving it, every
  byte is also counted against the command's budget before the library reads it, metadata commands time out after 30 seconds, searches run over UID windows of 50 000 (a server answers a search on one line, which for a folder with hundreds of thousands of matches would be over the limit), and a command that fails or
  is cut short drops the connection (fetching reconnects). At most `FETCH_MAX_PARALLEL_DOWNLOADS`
  message bodies are in memory at once on the whole server.
- Messages over `FETCH_MAX_MESSAGE_MB` (50) are not downloaded. They stay at the source, are
  recorded as too large (not tried again, never cleaned up) and counted under the account as
  not delivered.
- Each message gets a header added at the top, `X-Rave-Fetched-From: <account name>`, which
  filters can use, and right below it `X-Rave-Fetch-Token: <random value>`, kept with the
  account's fetch record. Headers added above the others do not break DKIM. Together they tell
  the [sender check](privacy-security.md#sender-check) that the authentication results below them were
  written by the account's own server (Gmail, Outlook.com, ...) when the mail reached it there; a
  sender who writes the first line into their own mail cannot know the token.
- Settings → Server → Status shows each account's last check, its last error and today's count.
  *Fetch now* runs a fetch at once.
- Without LMTP, fetched mail is stored with your own IMAP login. The server keeps it while you have
  other accounts (with `BACKGROUND_WATCH`, the default), so fetching goes on when no window is
  open. With LMTP, Rave needs no login of yours.

### Delivery: LMTP (recommended) or IMAP APPEND

With `LMTP_HOST` set, Rave hands fetched mail to the mail server over LMTP. A full mailbox (also
Dovecot's `552 5.2.2` with `quota_full_tempfail = no`) is temporary: fetching waits and tries
again. A sender the server will not take (from the message's own Return-Path) is tried once more
as the null sender `<>`. A refused recipient (e.g. `550 5.1.1` for a wrong `LMTP_RECIPIENT`) stops fetching
with an error on the account, and nothing is recorded, so no mail is lost once it is fixed. A
message refused for itself after DATA stays at the source and is listed as not delivered, with the
server's reply. Dovecot then delivers
it exactly like mail that arrived by SMTP: your active Sieve script, quota, `duplicate` checks and
push notifications all apply. Remote spam is still put straight into Junk (with APPEND) whenever
Rave has your login, so your filters do not pull it back into the Inbox.

Without LMTP, Rave uses IMAP APPEND into INBOX (or Junk). It keeps the original arrival time
(INTERNALDATE) and the `\Seen`, `\Flagged` and `\Answered` flags. Rave's own filter rules apply
when they are kept in Rave (no `SIEVE_SCRIPT`). Server-side Sieve scripts do not.

#### Read, starred and answered over LMTP

LMTP has no way to pass flags, so Rave puts them in a header at the top of the message,
`X-Rave-Flags: seen flagged answered` (only those the message has at the source), and a Sieve
script the mail server runs **before** the user's own (`sieve_before`) turns them into flags. The
user's `fileinto` and keep store them, so mail you had already read arrives read, in whatever
folder your filters put it. Rave removes any `X-Rave-Flags` the message already carried before it
adds its own, so a sender cannot have their mail arrive read. The Docker stack and the LXC install
set this up. On your own Dovecot, add:

```
# dovecot.conf (Dovecot 2.4)
sieve_script rave_flags {
  type = before
  driver = file
  path = /etc/dovecot/sieve/rave-flags.sieve
}
```

```
# /etc/dovecot/sieve/rave-flags.sieve
require "imap4flags";
if header :contains "X-Rave-Flags" "seen" { addflag "\\Seen"; }
if header :contains "X-Rave-Flags" "flagged" { addflag "\\Flagged"; }
if header :contains "X-Rave-Flags" "answered" { addflag "\\Answered"; }
```

Compile it once with `sievec /etc/dovecot/sieve/rave-flags.sieve` (Dovecot cannot write the
compiled file next to it while delivering) and reload Dovecot. Notes:

- Without the script, fetched mail delivered over LMTP arrives unread and unstarred (the header
  stays in the message and does nothing else).
- Only Rave should deliver to this LMTP listener, or the server that does must remove
  `X-Rave-Flags` from incoming mail: otherwise a sender could add the header to their own mail.
- A user script that uses `setflag` replaces the flags it was handed; Rave's filter editor writes
  `addflag`, which keeps them.
- Checked with Dovecot 2.4.5: flags added by the before script are kept by the user script's
  `fileinto` (also with its own `addflag`), explicit `keep` and implicit keep, and with no user
  script at all.
- The Proxmox/LXC install and the Docker stack get the script with their updates:
  `rave-admin update` adds it to an existing install's Dovecot configuration (leaving the rest of
  it alone) and `./rave-stack update` brings the stack's new `dovecot/` files and restarts Dovecot.
  Updated another way, the LXC install gets it by running `install.sh` again (it rewrites the
  Dovecot configuration) and the stack with the release's `dovecot/` files and a restart of the
  dovecot container.

#### Dovecot 2.4: an LMTP listener for Rave

```
# conf.d/20-lmtp.conf (or wherever service lmtp is set)
service lmtp {
  unix_listener lmtp {
  }
  # Reachable from Rave only: listen on the address Rave connects to, and
  # allow port 24 from the Rave host alone in the firewall (LMTP has no login).
  inet_listener lmtp {
    listen = 192.0.2.10
    port = 24
  }
}

protocol lmtp {
  mail_plugins {
    sieve = yes
  }
  # LMTP looks the recipient up in the userdb (no password). If people sign in
  # to Rave with user@domain but the userdb knows "user", drop the domain:
  auth_username_format = %{user | username | lower}
}
```

LMTP needs a **userdb** that can look up the recipient. `userdb passwd` (system users), SQL and
LDAP all work. `passdb`-only setups such as PAM alone need a userdb next to them:

```
userdb passwd {
}
```

Firewall example (nftables, Rave on 192.0.2.20):

```
tcp dport 24 ip saddr 192.0.2.20 accept
tcp dport 24 drop
```

In Rave's `.env`:

```
LMTP_HOST=mail.example.com
LMTP_PORT=24
# The recipient Rave gives LMTP; {login} is the user's Rave/IMAP login,
# {local} the part before the @ (e.g. {local}@example.com).
LMTP_RECIPIENT={login}
```

Only the **active** Sieve script runs on delivery (`~/.dovecot.sieve`, set with
`doveadm sieve activate -u USER NAME` or any ManageSieve client). With `SIEVE_SCRIPT=active`, Rave's
filter editor edits that script. If no script is active, Rave creates and activates `rav-filters`
on the first save. With `SIEVE_SCRIPT=<name>`, Rave edits that script and never activates it. So
activate it yourself if delivered mail should be filtered by it.

### Cleanup at the source

With **Clean up at the source** on, mail older than N days is moved to the other account's trash
once a day. To mirror your deletions here on the next run instead, whatever the age, see [Delete
at the source too](#delete-at-the-source-too). The first run is a day after the setting is saved, which leaves time to press
*Preview cleanup*. *Clean up now* runs it at once.

- Rave looks at the source's All Mail folder when it has one (`\All`, Gmail), else INBOX and the
  `\Sent` folder.
- A message is moved only when Rave knows it reached this server and its copy here is accounted
  for:
  - the ledger says Rave delivered it (and its size matches), **and** either the copy is still
    here (same Message-ID, sender, Date and about the same size, in any folder, Trash included)
    or you deleted it here on purpose: deleted for good in Rave (*Delete forever*, emptying the
    Trash, deleting a folder), or it went from the Trash here (emptied or expired by the server or
    another mail program, or by [Empty Trash and Junk automatically](mail.md#reading-and-writing)).
    Rave records those deletions for fetched mail (V071). Mail that went from Junk here (expired
    by that setting, or deleted by another mail program) is not a deliberate deletion: a message
    wrongly taken for spam never takes its original at the source with it. Or, when the
    ledger does not have it,
  - the mailbox here has a copy with the same Message-ID, **and** the same sender, the same Date
    and about the same size. Mail you sent yourself counts only with its copy in Sent here. A
    Message-ID alone proves nothing: anyone who has received your mail can send you a message with
    the same ID, and that must not get your real mail at the source thrown away. Your own mail
    includes every address you send as at the source: anything in its Sent folder needs a copy in
    Sent here, and in Gmail's All Mail the senders of the latest 2,000 messages in its Sent folder
    count as yours.
  Rave checks its own cache of all folders first, then searches the mail server (and reads the
  headers) for folders whose cache is still incomplete.
- Mail that Rave fetched but that was never delivered here (refused by the server here, or too
  large) stays at the source and is listed as "kept: not delivered", with the reason.
- Mail that Rave delivered but whose copy here is gone without a deliberate deletion stays at the
  source and is listed as "kept: missing here": a bug, a restored backup or a wiped cache must not
  cost the copy at the source. Mail without a Message-ID cannot be looked up here, so it always
  stays. Mail deleted outside the Trash by another mail program (Rave's sync sees it vanish) is
  listed as "kept: deleted elsewhere": Rave cannot tell that from a mistake. Delete it in Rave,
  or from the Trash, to let cleanup take the source copy.
- Everything else stays, and the preview lists it as "kept: not on this server". Examples are mail
  you wrote in the provider's web mail, or mail from before you fetched it here.
- Messages go to the folder marked `\Trash`, or to the one you picked as the trash when the
  server marks none (see [the trash folder](#the-trash-folder-at-the-source) below). Mail at the
  source is never expunged outright: an account without a trash folder gets nothing cleaned up,
  and the preview says so. Every run moves at most 2,000 messages; the rest wait for the next run.
  A folder whose UIDVALIDITY changed between the preview and the move is left for the next run.
- **How a message is moved** (also for the deletions mirrored, removing imported mail and spam
  reports below): with `UID MOVE` when the server offers MOVE; else, when it offers UIDPLUS, with
  `UID COPY` to the trash, `\Deleted` on the original and `UID EXPUNGE` of exactly those UIDs. A
  server with neither gets nothing moved: that would need a plain `EXPUNGE`, which also removes
  every other message marked `\Deleted` in the folder (Thunderbird and Outlook leave such
  messages behind when set to mark rather than move). The preview says so. The copy-then-expunge
  way is not atomic: cut off after the copy, the original stays and the next run copies it again
  (a duplicate in the trash, never a loss); cut off after `\Deleted`, the original stays marked
  until the next run expunges it by UID.
- **Gmail**: deleting a message from INBOX over IMAP only removes the Inbox label; the message
  stays in All Mail. So Rave moves it from `[Gmail]/All Mail` to the `\Trash` folder
  (`[Gmail]/Trash`, translated in localised Gmail). That removes all labels, and Gmail deletes the
  message for good after 30 days. Spam and Trash are not part of All Mail and are left alone.
- **Sent copies**: Gmail and Outlook keep a copy of everything sent through them, also when you
  send through them from Rave (below). Rave saves its own copy in Sent here with the same
  Message-ID, so cleanup recognises those copies as present here.

- **Imported mail is never cleaned up.** Mail that *Import the whole account*
  ([Gmail](#importing-a-whole-gmail-account), [other servers](#importing-a-whole-account-from-another-server)) brought (or looked at and found here) is listed as
  "kept: brought by an import": its ledger result `import` is not a delivered one, and the
  copy-here rule leaves out every Message-ID an import has. Removing the archive at Gmail after an
  import is a separate, confirmed action: [Remove imported mail at the
  source](#remove-imported-mail-at-the-source). Mail the ongoing fetch delivered is cleaned up as
  before.

#### The trash folder at the source

Rave only ever moves mail at the source to the folder the server marks as its trash (the IMAP
special use `\Trash`, RFC 6154). Some servers mark none (older Dovecot or Courier setups, many
small hosts): then cleanup, *Delete at the source too* and removing imported mail move nothing,
and the account's card says so. For such an account the card offers *Choose trash folder*:

- Rave lists the account's folders, the likely trash folders first: names such as *Trash*,
  *INBOX.Trash*, *Deleted Items*, *Deleted Messages*, *Bin*, *Papierkorb*, *Corbeille*,
  *Papelera*, *Cestino*, *Prullenbak*, *Papperskorgen*, *Roskakori*, *Papirkurv* and *Lixeira*.
  INBOX and folders the server marks for something else (Sent, Drafts, Junk, Archive, All Mail)
  are never offered.
- You pick one and confirm in Rave's dialog, which says that mail removed at the source will be
  moved to that folder. It is never deleted outright there: it stays in that folder until it is
  emptied at the source (by you, or by the provider's own rules).
- The choice is stored with the account. Every run checks that the folder is still listed at the
  source; when it is gone, nothing is moved and the card says *the folder picked as the trash is
  gone* until you pick another one (or *Forget* the choice). Nothing waiting is lost: mirrored
  deletions wait as they do without a trash.
- When the server marks a folder `\Trash` (also one it starts marking later), that folder is
  used and the choice is not offered.
- Pointing the account at another server or user name forgets the choice, as the folder belongs to
  the old account.

#### Delete at the source too

Cleanup goes by age. To have what you delete here go at the source right away, turn on **Delete
at the source what I delete here** next to *Clean up at the source* (on its own or with cleanup).
It is off for every account until you turn it on, also for accounts added after this version:
deleting at the source is not something to find out about afterwards.

- **What counts**: a fetched message you delete for good here: *Delete forever*, emptying the
  Trash, deleting a folder, or gone from the Trash here (emptied or expired by the server or
  another mail program, or by *Empty Trash and Junk automatically*), with no copy of it left here.
  Mail that went from Junk here, also by that setting, never counts. Only deletions from when you turned it on
  count; mail deleted before stays at the source, as it did. Mail that was already in the Trash
  here when you turned it on stays at the source too, also when the Trash is emptied later: it
  was put there before you chose this (Rave notes those messages when the setting is saved, from
  its cache; when the Trash is not fully loaded yet, every fetched message without a copy outside
  the Trash is noted).
- **Also when I move it to the Trash here** (an extra choice, off by default): a fetched message
  whose every copy here is in the Trash goes too, if it was moved there after you turned this
  choice on; what was in the Trash before stays. Moved back out of the Trash before the next run,
  it stays at the source.
- **When**: on the account's next fetch run, which is at most about 5 minutes away (also *Fetch
  now*), whatever the message's age. At most 200 messages per run; the rest follow in the next
  runs. When the other server fails, Rave tries again after 5 minutes, then waits longer each time
  up to 6 hours; fetching goes on meanwhile.
- **Where it goes**: as with cleanup, to the folder marked `\Trash`, or the one picked as the
  trash (Gmail: moved from All Mail, so every label goes and Gmail deletes it for good after 30
  days), moved as described above. It is never expunged outright: an account without a trash
  folder (none marked, none picked, or the picked one gone), or a server with neither MOVE nor
  UIDPLUS, gets nothing deleted at the source. The account's card says why, and the deletions
  wait (they go once the account has a trash folder).
- **Another server or login**: changing the account's server or user name ends deleting at the
  source for everything fetched before. Those messages belong to the old account; Rave does not
  look for them by Message-ID on the new one.
- **Which message**: only mail this account's ongoing fetch delivered here (the ledger), looked up
  at the source by its Message-ID in All Mail when the account has one, else in the folder it was
  fetched from. The message found must be the same one: the same sender, Date and about the same
  size as the deleted copy (or the copy in the Trash), and the size noted when it was fetched.
  Another message with that Message-ID stays where it is. One message is moved, never more: the
  very one fetched (same folder, UID and UIDVALIDITY as noted then) when it is still there, else
  the only match; when several messages at the source match and none of them is that one (a
  copied Message-ID with the same sender, Date and size), all of them stay and the preview says
  so. Mail without a Message-ID cannot be found again and stays. A message already gone at the
  source needs nothing, which is also how a run after a dropped connection skips a move the
  server made but could not confirm.
- **Imported mail is never deleted this way**, as with cleanup: its ledger rows are left out.
- **Done once**: each message is handled once (moved, already gone, or another message at the
  source). **Restoring it here afterwards does not restore it at the source**: it is in the source's
  trash, where you can restore it yourself (in Gmail within 30 days).
- *Preview deletions at the source* (or *Preview cleanup* with cleanup on) lists what goes on the
  next run and why: deleted for good, or in the Trash; and how many are already gone at the source.

### Importing a whole Gmail account

*The whole account* (when adding a Gmail account, or *Import the whole account…* on a Gmail
account's card) copies everything in the account here once, in the background, next to the
ongoing fetch of new mail.

**What happens**

- Before it starts, the card shows what it would take: the number of messages in All Mail, their
  size (estimated from the latest 500), the days it needs at the daily limit, what Gmail says the
  account uses (that figure includes Drive and Photos), and the free room in your mailbox here
  when it has a quota. Mail and its search index take about twice the mail's size here at first
  (the body cache drops old bodies once they are indexed); the card warns when that is more than
  the free room. Nothing starts until you press *Start import*.
- Rave reads Gmail's **All Mail** (found by its `\All` mark, so the localised name, e.g.
  `[Gmail]/Alla mail`, works), where every message is once whatever its labels. Spam and Trash are
  not in All Mail and are not imported.
- Where it goes: mail with the Inbox label to the **Inbox**, sent mail to **Sent** (mail that is
  both, to the Inbox), everything else to **Archive** (made if missing). Mail Gmail filed under an
  inbox category (Promotions, Social, Updates, Forums) goes to Archive with the category as a tag,
  so the Inbox here does not get years of newsletters. **Drafts** are skipped and counted.
- **Labels become tags** (stored as IMAP keywords, so other mail programs see them too; nested
  labels keep their full name, `Work/Clients`). Tags are made as labels turn up. When the folders
  here take no new keywords (no `\*` in PERMANENTFLAGS) the card says so. Read, starred and
  answered carry over, and so does the original arrival time.
- Every imported message gets three headers at the top: `X-Gmail-Labels:` (its labels, as in
  Google Takeout), `X-GM-MSGID:` and `X-GM-THRID:` (Gmail's message and conversation ids). They
  keep the labels with the message (Dovecot's Maildir keeps only 26 keywords per folder in file
  names) and let tags, folders or threads be rebuilt later without downloading again.
- Written with IMAP APPEND and your own login, not LMTP: your Sieve filters, vacation reply and
  Rave's rules do not run on old mail. Nothing changes in Gmail: All Mail is opened read-only and
  messages are read without marking them read.
- **Quiet**: imported mail is not new mail. There are no notifications or push messages for it,
  no rules, no vacation replies, and old invitations are not taken up as invitations; the mail
  list refreshes at most every 30 seconds while it fills. While the search indexer has a large
  backlog (over 5,000 messages) the import waits for it.
- **Nothing twice**: a message is skipped when Rave already has it: imported before (by Gmail's
  message id, which survives label changes), delivered by the ongoing fetch of any of your
  accounts (Gmail often holds POP copies of a work account), imported from another account, or
  with a matching copy here (same Message-ID, sender, Date and about the same size; your own mail
  must have its copy in Sent). Mail you deleted here on purpose earlier is not imported again.
- Newest first, then once more for mail filed in Gmail while it ran. **Stop** keeps what was
  imported; **Resume** goes on where it stood, also after a restart of the server. *Import again*
  after it is done looks through All Mail once more and imports only what is new.
- A message that cannot be read or stored (one Gmail sends in a form Rave cannot parse, one the
  server here refuses) is tried a few times, then listed as failed with the reason, and the import
  goes on. A message whose labels cannot be read is imported with only Inbox, Sent, Draft and
  Starred known.
- One import at a time per user. It needs your login here, so the server keeps it while the
  import runs (as for fetching without LMTP); signed out everywhere, it waits.

**Time and limits**

- Gmail allows about **2.5 GB of IMAP downloads a day per account**, for all mail programs
  together; more locks the account's IMAP for up to a day (your phone too). Rave counts what it
  downloads from the account (import and ongoing fetch) over the last 24 hours and pauses at
  `FETCH_IMPORT_DAILY_MB` (default 2048 MB), going on when the oldest downloads leave the window.
  A 10 GB account takes about five days. The card shows the progress, why it waits and until when,
  and what was downloaded in the last 24 hours.
- When Gmail limits the account anyway (`[ALERT]`, `[THROTTLED]`, `OVERQUOTA`), the import waits
  an hour, then two, up to twelve. With *Sign in with Google* the session is renewed every 50
  minutes (the access token lasts an hour); a sign-in Google no longer accepts shows *Sign in to
  the account again* on the card.
- Messages over `FETCH_MAX_MESSAGE_MB` are listed as too large and stay in Gmail.
- A mailbox here that runs full stops the import with that reason; *Resume* after making room.

**What is not imported**: chats, drafts, snoozes, the Important marker, label colours (not
available over IMAP), Gmail's filters, inbox categories as such (they become tags on mail in
Archive), and anything changed in Gmail after a message was imported. Other providers are
imported folder by folder: see the next section.

**Summary**: when it is done the card lists what was imported, what was here already, drafts
skipped, mail too large, and failures with the latest reasons.

### Importing a whole account from another server

For every other IMAP server (Outlook / Microsoft 365, Yahoo, iCloud, Fastmail, Proton Mail
Bridge, Dovecot, your hosting provider) *The whole account* imports the account **folder by
folder** ([#97](https://github.com/henrikekblad/rave/issues/97)). It works like the
Gmail import above (background job, Stop and Resume, the daily download budget, quiet import, the
progress and summary on the card, nothing twice); what differs:

- **The folders.** Before it starts, the card lists the account's folders with their number of
  messages and the folder each goes to here, each with a tick box:
  - the inbox goes to the **Inbox**; **Sent**, **Archive**, **Junk** and **Trash** go to the folders
    here with the same use, found by their SPECIAL-USE mark (`\Sent`, `\Archive`, ...) or, on servers
    without it, by a well-known name (`Sent Items`, `Deleted Messages`, `INBOX.Junk`, `Skickat`, ...);
  - every other folder goes to a folder of the **same name** here, made when it is missing, with
    its hierarchy (`Work/Clients`) and its name as it is (`Räkningar`). Servers that keep every
    folder under the inbox (`INBOX.Work`, cPanel and Courier) get their folders at the top here
    (unless the account also has a `Work` at the top: then `INBOX/Work` stays a folder of its own); a
    folder under a special one goes under that one's folder here (`Sent Items/2019` → `Sent/2019`);
  - **Trash and Junk are not ticked** (tick them to bring them in), nor a second folder with such a
    name (`Deleted Messages` beside `Trash`), folders under them (deleted folders live under the
    trash), or a folder that would land in the Trash or Junk here; **Drafts are never imported**
    (they are counted); virtual folders that show mail of the others (`\All`, `\Flagged`) are left
    out.
  - *Put the account's own folders under* (optional, e.g. `Old mail`) puts the folders without a
    special use under one folder here, so they do not mix with folders of the same name that are
    here already. Without it, a folder that is here already gets the imported mail too.

  The estimate (messages, size, days at the daily limit, room here) follows the ticks. The choice
  is kept with the import; a folder made at the source later is imported when it is not Trash or
  Junk.
- **Order**: the inbox first, then Sent, Archive, the other folders, Junk and Trash; each folder
  newest first, then once more for mail filed there while it ran. The inbox's new mail is left to
  the ongoing fetch.
- **Nothing twice**: Rave keeps, per source folder, which messages it looked at (by the folder's
  UIDVALIDITY and the message's UID), with the Message-ID, size and Date as a cross-check. A folder
  the server renumbers (a new UIDVALIDITY) is gone through again, and what was imported before is
  recognised by that cross-check. As for Gmail, a message is also skipped when the ongoing fetch
  or *The last N days* already brought it (mail without a Message-ID too, by its place in the
  inbox), when a matching copy is here, or when you deleted it here on purpose.
- **Labels**: on servers where one message can be in several folders (Fastmail, Proton Mail
  Bridge) it comes into each of its folders here, unless the server says they are one message
  (OBJECTID, RFC 8474): then once, into the first folder.
- **Flags and keywords**: read, starred and answered carry over, and so do the keywords other mail
  programs use as tags (Thunderbird's `$label1`–`$label5`, Apple Mail's and others' own), in
  folders here that take new keywords; the card says when some do not. The original arrival time
  is kept. Each imported message gets `X-Rave-Fetched-From:` and `X-Rave-Import-Id:` headers at the
  top (the second, keyed with a secret of this server per user and account, finds a message here
  again after a crash between storing it and recording it).
- **Read-only at the source**: folders are opened with EXAMINE and messages read with BODY.PEEK;
  nothing is marked read, moved or deleted there. Messages marked deleted there (by a mail program
  that removes them later) are not imported; the summary counts them, and one undeleted there is
  imported by a later run.
- **Limits**: the same `FETCH_IMPORT_DAILY_MB` budget. When the server throttles (Outlook's and
  Yahoo's limits) or has too many connections open for the account (`[LIMIT]`, `[INUSE]`,
  "Too many connections", Dovecot's `mail_max_userip_connections`), the import waits 5 minutes,
  then 10, up to 2 hours. A single message the server answers that way every time (Exchange's
  "Server Unavailable. 15" for a damaged item) is recorded as failed after four such answers in a
  row, and the import goes on.
- **Folders left out**: a folder the server will not open for now (`[UNAVAILABLE]`, `[INUSE]`,
  `[SERVERBUG]`, a connection limit) is waited for and tried again. A folder it refuses for good
  (`[NOPERM]`, `[CANNOT]`, or the same refusal without a reason on three runs in a row), and a
  folder that cannot be made here, is left out; the card then says *Not everything was imported*
  and lists those folders with the reason, also once the import is done. *Import again* tries them
  again. A folder deleted at the source while the import runs is simply passed.

`imapsync` (see the stack's README) remains an alternative for a one-off copy into Rave's mail
server, e.g. for servers Rave cannot log in to with IMAP.

#### Remove imported mail at the source

Once something has been imported, the import section of the card offers **Remove imported mail at
the source…**, to empty the old account step by step. Nothing happens at the source until you
confirm a batch.

- **Preview**: the imported messages, by the folder their copy is in here now (Inbox, Sent,
  Archive, or wherever you filed them since), with how many can go (*verified*) and how many stay.
  Opening and cancelling the preview changes nothing; it reads Rave's own records and does not
  even connect to the account.
- **Verified** means: the import brought the message here (or found it here already), its copy is
  in Rave's cache outside the Trash at about the same size, and it has a Message-ID no other
  imported message of the account has. Everything else **stays** and is counted: not imported
  (failed, too large, drafts, mail you had deleted here before), no copy here any more (deleted,
  in the Trash, or in a folder Rave has not fully loaded yet), no Message-ID (its copy cannot be
  checked), or a Message-ID shared with another imported message.
- **Confirm**: tick the folders, press *Move … to the trash at the source* and confirm in the
  dialog. Only the verified messages of those folders are part of the batch: other folders, mail
  imported later and failed imports are never touched. The confirmation carries the preview's
  token, which stands for the very messages it showed as verified; when they are no longer the
  same (the import went on, mail was filed elsewhere, a copy here went), nothing starts and the
  preview is shown again.
- **Checked again**: right before a message is moved, Rave looks at it at the source once more:
  the folder must not have been renumbered (UIDVALIDITY as at the import), the message at that UID
  must have the same Gmail id (X-GM-MSGID), Message-ID and size, and the copy here must still be
  the same message (sender, Date, about the size; for mail found here rather than imported, your
  own mail must have its copy in Sent). The copy here is looked up on the mail server here right
  then (by Message-ID in the folder Rave's cache has it in), not only in Rave's cache, which can
  be behind. A message that fails a check stays at the source and is
  listed as left there; it can be chosen again in a later batch. A second message at the source
  with a copied Message-ID is never moved: only the very message imported is.
- **Where it goes**: to the account's trash folder (`\Trash`, or the one picked as the trash); in
  Gmail from All Mail, so every label goes, and Gmail empties its trash after 30 days, until then
  you can restore them there. Without a trash folder (none marked, none picked, or the picked one
  gone), or on a server with neither MOVE nor UIDPLUS, nothing is moved and the
  batch stops with the reason (imported mail is never expunged outright, and no other message is
  touched). The copies here always stay.
- **In the background**, 100 messages at a time, with the progress on the card. Each message's
  result is saved right after its move, so a batch cut off by a dropped connection or a restart
  goes on where it stood (after a minute, then waiting longer up to 30 minutes; an hour when Gmail
  limits the account); a move the server made but could not confirm is found gone and not made
  twice. **Stop** ends the batch: what was not moved yet stays at the source. Stop is checked
  again right before each chunk is moved (after waiting for the account's fetch), and a chunk the
  server moved anyway is still recorded. Changing the account's server or user name ends the batch
  too, and its messages are no longer offered.
- One batch per account at a time; it can run while the import goes on.

### Spam, both ways

When a message Rave fetched is moved into Junk here, Rave moves it into the spam folder at the
source. When it is moved out of Junk again (not to Trash), Rave moves it back to the source's
INBOX. The provider's spam filter learns both ways. Rave finds these moves in its cache of the
mailbox, which the sync keeps current whichever mail program made the move (Rave, Thunderbird, a
phone). They are checked every minute.

- Only changes are reported. A message is first seen where delivery put it, so mail that the mail
  server's own filter delivered into Junk is not reported as spam.
- The message is found at the source by Message-ID, in the folder it was fetched from (or last
  moved to), else in All Mail. Mail without a Message-ID is not reported, and neither is anything
  on a server with neither MOVE nor UIDPLUS (see [how a message is moved](#cleanup-at-the-source)).
- The message that the report puts in the source's spam folder is not fetched again: the ledger
  already has its Message-ID.
- Only mail fetched in the last 90 days is reported.

### Sign in with Google / Microsoft (OAuth 2.0)

The buttons appear only for providers the admin has set up. The sign-in uses PKCE (S256); the
code verifier and a nonce stay in an HttpOnly cookie of the browser that started, which is cleared
when the provider sends it back. Token renewals run one at a time per account. IMAP (and SMTP, for *Send through*)
then logs in with SASL XOAUTH2. Rave stores the refresh token encrypted and renews access tokens
when they expire. Outlook.com and Hotmail accept nothing else.

**Half set up?** A provider is offered only when all three of its variables are set and its
redirect URI is https with a host (plain http only to `localhost` / `127.0.0.1`). When only some
are, Rave logs one warning at start naming what is wrong, never the values, e.g. *Sign in with
Google (other accounts' mail and Google calendars) is not offered: missing GOOGLE_REDIRECT_URI* or
*... GOOGLE_REDIRECT_URI has no host (is RAVE_DOMAIN empty?)* (`https:///api/...`, an empty
`RAVE_DOMAIN` in the stack). Administrators see the same under Settings → Status, *Sign in with
Google / Microsoft*: *Offered*, *Not set up* (neither client id nor secret set; a redirect URI alone does not count) or *Not offered* with the
reason.

**Google** reuses the calendar's OAuth client (see [Google calendars](calendar.md#google-calendars)) and
its redirect URI, `https://<your host>/api/calendar/google/callback`. When an account is added with
both mail and calendar, one sign-in asks for both scopes (`https://mail.google.com/` and
`https://www.googleapis.com/auth/calendar`) and the same refresh token serves both (kept once
under each feature's key). Turning the calendar on later for a mail account (or mail for a
calendar account) signs in again with that address filled in. Disconnecting only the calendar
does not revoke the token at Google while the mail still uses it (a revoke ends the whole grant).

1. In Google Cloud Console, enable the **Gmail API** for the project too (IMAP access is granted
   by the `https://mail.google.com/` scope).
2. Add the scope `https://mail.google.com/` to the OAuth consent screen. It is a *restricted*
   scope. Publish the app (*In production*) and accept the "unverified app" warning at sign-in
   (Google may ask for verification above 100 users). Do not leave it in *Testing*: Google lets
   the tokens of a Testing app expire after 7 days, so fetching would stop every week until the
   user signs in again.
3. `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` and `GOOGLE_REDIRECT_URI` as for calendars.
4. To offer importing a Google Drive into Files (with `FILES_ENABLED`): enable the **Google Drive
   API** for the project and add the scope `https://www.googleapis.com/auth/drive.readonly`
   (restricted, read only) to the consent screen. Rave asks for it only when a user starts the
   import (*Approve access at Google*), and the account's card links to the console page that
   enables the API while it is off. See [Google: tasks, contacts and Drive](#google-tasks-contacts-and-drive) and
   [Files](files.md#working-with-files).

#### Google: tasks, contacts and Drive

**Tasks and contacts are asked for only when used.** Connecting an account asks Google for the
calendar only. When a user turns on *Sync tasks* or *Sync contacts* on a Google account's card,
Rave asks Google once more for that scope alone (*Approve access at Google*, an incremental
grant): the calendar access stays as it is, and accounts connected before keep working without
it. An installation set up for calendars alone therefore needs, before its users turn either
switch on: the Tasks API and/or the People API enabled in the same Cloud project, and the
`.../auth/tasks` and/or `.../auth/contacts` scopes added to the consent screen. Until an API is
enabled, the account's card says so in words and links to the console page that enables it.

**Importing a Google Drive** (Files → Import, or *Google Drive* on the account's card, only with
`FILES_ENABLED`) asks the same way for `https://www.googleapis.com/auth/drive.readonly`, read
only: Rave never changes anything in Drive. It needs the **Google Drive API** enabled in the
project and the scope on the consent screen; until the API is enabled the import stops with a
link to the console page that enables it, and Resume goes on. `drive.readonly` is a *restricted*
scope: like Gmail's, Google shows the "unverified app" warning for your own client, which is fine
for your own server (verification with a security assessment is only needed for apps offered
to the public). Users without a Google sign-in can import a Takeout archive instead.

**Microsoft** (Outlook.com, Hotmail, Microsoft 365):

1. In the [Azure portal](https://portal.azure.com) → Microsoft Entra ID → App registrations → *New
   registration*. Supported account types: *Accounts in any organizational directory and personal
   Microsoft accounts*. Redirect URI (Web):
   `https://<your host>/api/fetch-accounts/oauth/microsoft/callback`.
2. Certificates & secrets → *New client secret*. Note its value, which is shown once.
3. API permissions → *Add a permission* → APIs my organization uses → **Office 365 Exchange Online**
   (or Microsoft Graph's delegated `IMAP.AccessAsUser.All` and `SMTP.Send`) → delegated permissions
   `IMAP.AccessAsUser.All` and `SMTP.Send`, plus `offline_access`, `openid` and `email`.
4. For **Outlook calendars** (the Calendar switch on a Microsoft account's card, see
   [calendar.md](calendar.md#outlookcom-and-microsoft-365-calendars)): API permissions → *Add a
   permission* → **Microsoft Graph** → *Delegated permissions* → `Calendars.ReadWrite`. Nothing
   else changes (same app, secret and redirect URI). Rave asks for it only when a user turns
   Calendar on (incremental consent), so users who only want mail never see the calendar
   permission. Work and school tenants that do not let users consent to apps need an
   administrator to *Grant admin consent* for the app once (Entra admin center → Enterprise
   applications → the app → Permissions); until then those users see *Need admin approval* and
   their calendar says access is missing. Their mail keeps working either way.
5. In `.env`:

   ```
   MICROSOFT_CLIENT_ID=<Application (client) ID>
   MICROSOFT_CLIENT_SECRET=<the secret's value>
   MICROSOFT_REDIRECT_URI=https://<your host>/api/fetch-accounts/oauth/microsoft/callback
   # common (default: personal and work accounts), consumers, organizations or a tenant id
   MICROSOFT_TENANT=common
   ```

Microsoft 365 tenants must allow IMAP (and authenticated SMTP, for sending) for the mailbox. If the
sign-in works but IMAP refuses, Rave says so.

With Calendar on, the same refresh token serves both: mail renews it for Outlook's IMAP/SMTP
resource and the calendar for Microsoft Graph (`Calendars.ReadWrite`), one renewal at a time per
account; when Microsoft hands out a new refresh token it is stored for the account only if the
stored one is still the one that was renewed. A refused calendar renewal stops only the calendar.

## Send through (per identity)

On a connected account, *Send* means "this account's login may be used for sending". Turned on,
the account's own addresses that have no route yet (or already go through it) send through the
account; an address with a route of its own (another SMTP server, another account) is never
overwritten, only named (`skipped` in the answer). The SMTP server comes from the provider (OAuth
and known providers) or the address lookup, is checked on the server (`account_smtp`: the
provider's own, or in the same domain as the account's IMAP server), and the login is tried before
it is saved. Turned off, every route through the account goes (its own addresses and any other
address routed through it); the card lists those addresses and asks first, and the answer names
them (`unrouted`).

For any address, the route chip on its row in the Addresses table opens *Send through*,
which picks how mail goes out:

- **This server's mail server (default)**: `SMTP_HOST` with your own login, as before. Only offered
  when the server has one (`smtp_default` in `/api/health`); without it an address with no route
  shows *cannot send yet*.
- **A connected account**: the account's login (app password or OAuth token) on its SMTP server.
  For OAuth accounts and known providers the server decides it (`smtp.gmail.com:465`,
  `smtp.office365.com:587`, ...); for others it is filled in from the same lookup as above and
  must be in the same registrable domain as the account's IMAP server, by the Public Suffix List
  (so `attacker.duckdns.org` is not "the same domain" as `mail.you.duckdns.org`); for an IMAP server
  given as an IP address, only that very address. The login never goes anywhere else. Google, Microsoft, iCloud and Yahoo take the
  same login for SMTP as for IMAP.
- **Another SMTP server**: host, port, SSL/TLS (465) or STARTTLS (587), username and password. Use
  this for relays such as Mailgun. The password is stored AES-256-GCM encrypted with a key derived
  from `DATA_DIR/identity_smtp.key`, bound to the user and identity, is never shown again, and is
  only used for the server and login it was entered for.

*Test login* does an SMTP AUTH; *Send test message* also sends one to your own address. Saving a
changed login tries it first.

Every way of sending uses it: send now, undo send, *Send later* (the outbox worker sends with the
identity's server too), replies and forwards. The From identity decides, and so does the address
when no identity was chosen. Errors are shown like other send errors (wrong login, refused
message, ...).

Rave still saves the sent message in Sent here. Gmail and Outlook also keep a copy in the account's
own Sent folder; cleanup at the source treats those copies as present here (same Message-ID).
Providers may rewrite a From address they do not know: Gmail sends as another address only when
it is set up under *Send mail as*.

Only the ports in `FETCH_SMTP_ALLOWED_PORTS` are used (465, 587 and 2525 by default),
certificates are checked against the system's trusted roots plus `TLS_CA_CERT_PATH` when set, and
servers on private networks are refused unless `FETCH_ALLOW_PRIVATE_HOSTS=true`. Rave
connects to the very address it checked (TLS is still verified for the host name). Known limit: lettre (the SMTP library) checks the length of a
server's reply line only after reading it, so a hostile SMTP server you enter yourself can make
Rave buffer one long line while a message is sent; there is no hook to guard its connection.

**GreenMail (test server)** answers a partial `BODY.PEEK[]<0.N>` fetch with `BODY[]<0>{N}` (no
space before the literal), which the IMAP parser rejects, so fetching message bodies from a
GreenMail test account fails; real servers (Gmail, Outlook, Dovecot, ...) send the space.

## Settings for the admin

| Variable | Default | |
|---|---|---|
| `FETCH_ACCOUNTS_ENABLED` | `true` | Offer fetching from connected accounts. `false` turns the Mail service off on the cards and stops all fetching (Google calendars still work). |
| `FETCH_ALLOWED_PORTS` | `993,143` | IMAP ports other accounts may use. |
| `FETCH_SMTP_ALLOWED_PORTS` | `465,587,2525` | SMTP ports identities may send through (a connected account's or a custom server). |
| `TLS_CA_CERT_PATH` | none | A PEM certificate trusted in addition to the system roots, also for other accounts and their SMTP servers (host names are still checked). For a self-signed server such as Proton Mail Bridge. |
| `FETCH_ALLOW_PRIVATE_HOSTS` | `false` | Allow other accounts and SMTP servers on private / loopback addresses (a server on the LAN). Off, so the feature cannot be used to probe the server's network. |
| `FETCH_ALLOW_PLAIN_IMAP` | `false` | **Testing only**: allow unencrypted IMAP (e.g. a GreenMail test server). Never in production. |
| `FETCH_MAX_MESSAGE_MB` | `50` | Larger messages are not fetched (they stay at the source). |
| `FETCH_MAX_ACCOUNTS` | `10` | Most other accounts per user. |
| `FETCH_MAX_PARALLEL_DOWNLOADS` | `4` | Message bodies fetched at once, server-wide. |
| `FETCH_IMPORT_DAILY_MB` | `2048` | *Import the whole account* (Gmail and other servers): the most downloaded from one account in 24 hours (import and ongoing fetch together). Gmail allows about 2500 MB a day. |
| `LMTP_HOST` | none | Deliver fetched mail over LMTP to this host (recommended; see above). |
| `LMTP_PORT` | `24` | |
| `LMTP_RECIPIENT` | `{login}` | The LMTP recipient: `{login}` (the user's login), `{local}` (before the @). |
| `IDENTITY_SMTP_ENABLED` | `true` | Offer *Send* on connected accounts and *Send through* on addresses. |
| `MICROSOFT_CLIENT_ID`, `MICROSOFT_CLIENT_SECRET`, `MICROSOFT_REDIRECT_URI`, `MICROSOFT_TENANT` | none, `common` | *Sign in with Microsoft*. |
| `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, `GOOGLE_REDIRECT_URI` | none | *Sign in with Google* (shared with calendars). |

### Proton Mail Bridge

[Proton Mail Bridge](https://proton.me/mail/bridge) gives a Proton account local IMAP (port 1143)
and SMTP (port 1025), both STARTTLS with a self-signed certificate. Rave never turns certificate
checks off; trust Bridge's certificate instead:

1. In Bridge: *Settings → Advanced settings → Export TLS certificates*, and put the exported
   certificate (`cert.pem`) where Rave can read it.
2. Set `TLS_CA_CERT_PATH` to that file. It is trusted in addition to the system roots, for the main
   mail server too, and the host name is still checked: connect with a name or address the
   certificate is made out to (`openssl x509 -in cert.pem -noout -ext subjectAltName` shows them;
   Bridge's own certificate is for `127.0.0.1`).
3. `FETCH_ALLOW_PRIVATE_HOSTS=true`, since Bridge is on localhost or the LAN.
4. Add the ports: `FETCH_ALLOWED_PORTS=993,143,1143` and `FETCH_SMTP_ALLOWED_PORTS=465,587,2525,1025`.
5. Add the account with Bridge's address, port 1143, security STARTTLS, and the login and password
   Bridge shows for the account (not the Proton password). For sending, port 1025 with STARTTLS.

Bridge must be reachable from where Rave runs: in a container, `127.0.0.1` is the container
itself, not the host. Since Bridge's certificate is for `127.0.0.1`, the simplest setups are Rave
with host networking on the machine that runs Bridge, or Bridge in a container that shares Rave's
network namespace (Compose `network_mode: "service:rave"`). To reach Bridge by another name or
address, give Bridge a certificate for that name (*Import TLS certificates* in the same Bridge menu)
and point `TLS_CA_CERT_PATH` at it or at the CA that signed it.

## Reply-To

Every identity can have a Reply-To (set in its form in the Addresses table). It is
added to mail sent as that identity on every send path, and to the copy saved in Sent.

## One identity per address, and replies

An address can be added once (case-insensitive): a second identity with the same address is
refused (`IDENTITY_EMAIL_EXISTS`), also when an address is changed to one that exists. Duplicates
made before that are left alone; a send without a chosen identity uses the one with a route of its
own (then the oldest).

A reply is sent from the same identity everywhere (toolbar Reply and Reply all, the R key, the
phone's reply button; `lib/replyIdentity.ts`): the address the mail was sent to (To or Cc), else
that address compared loosely (without a sub-address, `anna+news@` → `anna@`, and Gmail
addresses without dots), else one of the mailbox's own identities on the domain it was sent to,
else the identity of the connected account the message belongs to (the account the inbox shows
it under, worked out from To, Cc, `Delivered-To`, `X-Original-To` and the account that fetched
it, so also mail forwarded in rather than fetched; then the `X-Rave-Fetched-From` header): its
identity the mail was delivered to, else the one with the account's own address, else its first.
Else an identity in `Delivered-To` / `X-Original-To` (Bcc, lists, aliases), else the account
whose mail you are reading (one account's inbox, or the folder it delivers into; the mailbox's
own mail takes the mailbox's identity), else an identity on the same domain, else the default
identity. The domain guesses leave out public providers (gmail.com, outlook.com and the like),
where another address on the same domain says nothing about which of yours it was for.
