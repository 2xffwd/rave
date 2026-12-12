# Roadmap

What Rave is missing compared with the clients people switch from (Gmail, Fastmail, Outlook,
Proton, Thunderbird, Roundcube, SnappyMail), roughly in the order it would be built. Ideas and
votes are welcome in the [issues](https://github.com/henrikekblad/rave/issues). What has shipped
is in the [changelog](CHANGELOG.md).

## Next

- **Task boards**: tasks as Kanban lanes, also shared through chat (Matrix), so a group (a team,
  a family, the people working on Rave) can keep one board together, and MCP agents can pick up
  and move cards.
- **Merge contacts**: a list of likely duplicates (same address or phone, similar names) to merge
  in one go, also across Google and CardDAV address books.
- **Empty Trash and Junk automatically**: one settings row with a number of days for each (Off, 7,
  14, 30, 60, 90; off unless turned on), a daily job, on any IMAP server; counted from when the
  message was put there where the server knows it (Dovecot's `SAVEDBEFORE`), else from its date.
  A good one to pick up: say so in the [issues](https://github.com/henrikekblad/rave/issues).
- **Home-server app stores**: Rave is in the [TrueNAS SCALE catalog](https://apps.truenas.com/catalog/rave_community/)
  (community train) and approved for Unraid's Community Applications; submitted to the
  CasaOS/ZimaOS app store; umbrelOS has a community app store. Until they are listed, each
  installs by hand from the docs (Synology too, as a Container Manager project).
- **Your own keyboard shortcuts**: change single keys on top of the Gmail, Outlook or Thunderbird
  set.

## Later

- **Discord in chat**, once the new mautrix Discord bridge is out.
- **Outlook / Microsoft 365 mail through Microsoft Graph**, for tenants where IMAP is turned off.
- **Single sign-on (OIDC)** for signing in to Rave.
- **Invitations from CalDAV calendars**: mail invitations and updates to guests for servers that
  do not send them themselves (Radicale, Baïkal), and apply updates and cancellations that arrive
  by mail. (Google and Outlook calendars send them already.)
- **Sender trust**: show DKIM/SPF/DMARC results and warn about look-alike or external senders.
- **Select all matching** a search or folder, not just the loaded rows.
- **Mute thread**, follow-up reminders.
- **Export** a thread as mbox (a single message downloads as `.eml` from ⋯ More, or is forwarded
  as an attachment).
- **Offline reading** beyond the cached recent mail: a chosen folder kept on the device.
- **Large attachments as links**.
- **AI agents (MCP), next steps**: OAuth 2.1 so claude.ai connectors can use Rave's MCP server; a
  filter tool limited to filing and tagging (no forwarding); attachments and HTML in agent drafts;
  events with attendees, and creating events in connected calendars. Webhooks for folders you have
  not opened yet, and without a recent browser sign-in.

## Recently shipped

- **0.13:** chat filters with saved filters and one chip per account, typing indicators, new
  chats and joining rooms by address, linking a chat to a contact, keeping messages others delete
  (opt-in), per-user **webhooks** for new mail and chat messages (with an MCP example in
  `contrib/`), and a round of chat security fixes.
- **0.12:** **chat (beta)**: WhatsApp, Signal, Slack, Telegram, Google Messages and your own Matrix
  account next to your mail, with search, notifications per chat, reactions, threads, replies,
  pictures and voice messages, and chat tools for AI agents (MCP).
- **0.11:** OpenPGP the way other mail programs expect it (RFC 3156, attachments included),
  forward as attachment, attached messages in the preview.
- **0.10:** apps for CasaOS/ZimaOS, umbrelOS, Unraid, TrueNAS SCALE and Synology (an all-in-one
  image with Dovecot), a first-run setup page, expandable conversations in the list and in
  search, download as `.eml`, new subfolders from a folder's menu.

## Maybe

- **Presence** (online, last seen) in chat: no bridge passes it on today.
- Rave as a CalDAV/CardDAV server for phones (today: connect them to the same CalDAV server).
- Tracker statistics, free/busy and shared calendars, accessibility settings
  (font size), more interface languages (11 today; see
  [Translating](docs/translating.md)).
