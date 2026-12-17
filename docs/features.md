# Overview

<p align="center">
  <img src="screenshots/desktop-inbox.webp" alt="Rave on the desktop in the dark theme: the Inbox expanded into its accounts, quick filters (Unread, Starred, Attachments) above the message list, and an open message" width="100%">
</p>

<sub>Screenshots are from the [public demo](https://demo.rave.sensnology.se): a made-up mailbox
with made-up people, reset every hour.</sub>

## Why Rave

Many people use Gmail as the one place for all their mail: it fetches the work address and the old
ISP account, and *Send mail as* answers from the right address. According to
[Gmail Help](https://support.google.com/mail/answer/17101213) (as of December 2026), Gmail on the
web removes POP fetching from other accounts, Gmailify and *Send mail as* through other providers
in January 2027. Google's suggested replacements are the Gmail mobile app, each provider's own
app, or a mail client that connects to every account over IMAP and SMTP. Rave is such a mail
client, in the browser and on your own server:

- **One inbox for every address.** Rave fetches your Gmail, Outlook.com and work accounts into a
  mailbox you own and replies through the account each message belongs to.
- **Search as you type** over the whole archive, including words inside attachments.
- **An app on phone and desktop** with push notifications for new mail.

Already run a mail server (Dovecot, mailcow, Mailu)? Rave also works on its own in front of it,
in place of Roundcube or SnappyMail. It is not a mail platform: it connects to the server you have.

## What it does

A short tour; each part has a page of its own with the details.

### Connected accounts

Rave fetches mail from your other accounts (Gmail, Outlook.com, a work account, any IMAP server)
into the mailbox you own, keeps an inbox per account, reports spam back to the source and sends
each address through its own account's server, or one you choose. A whole account can be imported
once. More in [Accounts](other-accounts.md).

<p align="center">
  <img src="screenshots/desktop-accounts.webp" alt="Settings, Accounts: the addresses, the mailbox card, and two connected accounts, Gmail and Lumen &amp; Pine" width="100%">
</p>

### Mail

Conversations as a tree or one row per conversation, a compose window you can move, attachment
and PDF previews, quick filters, selecting thousands of messages at once, mute and follow-up
reminders, tags that other mail programs see, and filters and a vacation reply that run on the
server. More in [Mail](mail.md).

### Search

Ctrl+K searches mail, chats, files, contacts, events and tasks at once, as you type, with the
words inside attachments, scans and photos. More in [Search](search.md), and below: [how fast is
search?](#how-fast-is-search)

### Calendar

Rave's own calendar next to your Google, Outlook and CalDAV calendars and the calendars you
subscribe to, with invitations in mail and reminders as notifications. More in
[Calendar](calendar.md).

### Contacts

One address book of your own contacts, CardDAV address books and Google Contacts, both ways, with
vCard and CSV import and export, filters, and duplicates found and merged. More in
[Contacts](contacts.md).

### Tasks

Lists of Rave's own, CalDAV task lists and Google Tasks; any list as a Kanban board, and boards
shared with other people over chat. More in [Tasks and boards](tasks.md).

### Files

Your own files next to the mail, when the administrator turns Files on: folders, versions, a
trash, the same tags as mail, search inside documents, every mail attachment and chat file in one
place, an import from Google Drive, and editors for Word, Excel, PowerPoint, PDF and pictures
(beta). More in [Files](files.md), and [editing](files.md#editing-beta).

### Notes

A notebook next to the mail (beta), inspired by Trilium: a tree of Markdown notes at any depth
where one note can be in several places, tabs, a jump box (Ctrl+J), a slash menu, tables, code
blocks and Mermaid diagrams, links between notes with backlinks, the same tags as mail, templates,
a journal of day notes with the day's agenda beside them, revisions, a trash, attachments (also
from Files and Immich), search, mail saved as a note, an import of your Trilium export and AI
agents that read and write notes you have not hidden from them. More in [Notes](notes.md).

### Chat

WhatsApp, Signal, Telegram, Slack and other networks, and your own Matrix account, next to your
mail, with one search, one unread count and one set of notifications. More in [Chat](chat.md).

<p align="center">
  <img src="screenshots/chat-desktop.webp" alt="Rave's chat on the desktop in the dark theme: the chat list with People, Groups and network filters, and an open group chat with reactions, a thread reply and the composer's formatting bar" width="73%">
  <img src="screenshots/chat-phone.webp" alt="The chat list on a phone in the dark theme: chats from several networks with their icons, unread counts and the latest message of each" width="22%">
</p>

### Phone and desktop

An app to install on the desktop and on Android, push notifications with no window open, a phone
layout with swipe actions and a bottom tab bar, and [keyboard shortcuts](keyboard-shortcuts.md)
in the Gmail, Outlook or Thunderbird set. More in [Browser, PWA and Android app](apps.md).

### Privacy and security

Remote images through Rave's proxy, a sender check on every message, passkeys and two-step
verification, and connected accounts' passwords stored encrypted. More in [Privacy and
security](privacy-security.md).

### Agents, webhooks and languages

- AI agents: Claude Desktop, Claude Code and other MCP clients can search your mail, read
  threads, write drafts for you to review, organise mail, use the calendar, tasks and contacts, and
  read your vacation reply, filters and tags, and make filters that file and tag mail, with a token
  whose permissions you choose and an activity log ([MCP](mcp.md)).
- Webhooks: tell Home Assistant, n8n or your own script when new mail or a chat message arrives
  (signed, retried and never with the content; the receiver reads the message through MCP), or
  when a task or board card is added, changed, done or deleted
  ([webhooks](webhooks.md), example in [contrib/webhook-mcp-mail](../contrib/webhook-mcp-mail/)).
- 12 languages: English, Swedish, Danish, German, Spanish, Finnish, French, Italian, Norwegian
  (bokmål), Dutch, Brazilian Portuguese and Russian. Automatic follows the browser, or choose one under
  Settings → Appearance ([translations welcome](translating.md)).

## How fast is search?

A search request takes **about 40 ms** on the server, measured on a mailbox of 82,000 messages
(median of 7 runs per query, warm cache, from the request to the JSON with the matching headers).
The search engine alone, on a 124,634-message archive with bodies and attachment text indexed
(169 MB index):

| Query | Median (30 runs, warm) |
|---|---|
| One word | 0.04–0.1 ms |
| Two words | 0.1 ms |
| A phrase | 1.2 ms |
| A very common word (49,036 hits, 39 % of all mail) | 0.3 ms |

Both return the top 50 results and the total count. Measured December 2026 on an AMD Ryzen AI 9
HX PRO 370 with mail and index on ZFS (spinning disks, data in RAM cache). The first indexing of
a large mailbox fetches every message over IMAP and takes a while; progress is shown under
Settings → Server → Status.

## Compared with Roundcube

As of Roundcube 1.6 (December 2026); plugins can add more.

| | Rave | Roundcube |
|---|---|---|
| Search | as you type, Rave's own index | on Enter, the IMAP server's search |
| Words inside attachments | yes | if the mail server's full-text search indexes them |
| Fetch mail from other accounts | yes | not in core |
| Send through other providers' SMTP | yes, per address | not in core (third-party plugins) |
| Push notifications with no window open | yes | not in core |
| Installable app | yes | not in core |
| Contacts from CardDAV and Google, both ways | yes | not in core (third-party plugins) |
| Tasks (own, CalDAV, Google Tasks) | yes | not in core (third-party plugins) |

More: [what Rave adds to Rav](changes.md) · [roadmap](https://rave.sensnology.se/roadmap) · [changelog](../CHANGELOG.md)
