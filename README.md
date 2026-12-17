<div align="center">

# Rave

**All your email and chats in one place, on your own server.**

[![CI](https://github.com/henrikekblad/rave/actions/workflows/ci.yml/badge.svg)](https://github.com/henrikekblad/rave/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Docker](https://img.shields.io/badge/docker-ghcr.io%2Fhenrikekblad%2Frave-blue)](https://github.com/henrikekblad/rave/pkgs/container/rave)

**[▶ Try the live demo](https://demo.rave.sensnology.se)** · [Website and docs](https://rave.sensnology.se) · [Install](deploy/stack/README.md) · [Proxmox](docs/proxmox.md) · [Features](docs/features.md) · [Changelog](CHANGELOG.md)

</div>

<p align="center">
  <img src="docs/screenshots/desktop-inbox.webp" alt="Rave on the desktop in the dark theme: the Inbox expanded into its accounts, quick filters (Unread, Starred, Attachments) above the message list, and an open message" width="100%">
</p>

Rave is blazingly fast self-hosted webmail: it fetches mail from all your accounts into a mailbox
on your own server, sends through each of them, and searches the whole archive as you type, like
Gmail, in milliseconds. Your calendars, contacts and tasks sit next to the mail, and with chat on,
so do WhatsApp, Signal, Slack, Telegram and Matrix. A self-hosted replacement for Gmail's *Check
mail from other accounts* and *Send mail as*, which Google removes in January 2027. No mail server
to expose: no MX record, no port 25.

**Try it first:** [demo.rave.sensnology.se](https://demo.rave.sensnology.se) is a live Rave with a made-up
mailbox of 2,000 messages, nothing to sign up for. It resets every hour.

<p align="center">
  <img src="docs/screenshots/phone-list.webp" alt="Message list on a phone in the dark theme" width="22%">
  &nbsp;
  <img src="docs/screenshots/desktop-calendar-week.webp" alt="Calendar week view in the dark theme" width="73%">
</p>

**Status:** 0.x, MIT licensed, a fork of [Rav](https://github.com/naust-mail/rav). Used daily by its
author on a 125,000-message archive; expect configuration changes between minor versions.

## Features

- **Instant search over everything:** results as you type across all folders, from Rave's own
  index (about 40 ms per search), including words inside PDF and Office attachments.
- **Every address, one inbox:** fetch from Gmail, Outlook.com and any IMAP account; each address
  sends through its own account's SMTP server; spam reports go back to the source.
- **Account import:** a whole account once, from Gmail (All Mail, labels as tags) or any IMAP
  server (every folder), or just the inbox's last N days.
- **Calendar:** Rave's own, Google and Outlook calendars two-way, CalDAV servers, ICS
  subscriptions, recurring events and invitations ([calendar](docs/calendar.md)).
- **Contacts and tasks:** contacts synced both ways with CardDAV servers (iCloud, Fastmail,
  Nextcloud...) and Google Contacts; tasks of Rave's own, from CalDAV servers and Google Tasks,
  and *Make task* from an email ([tasks](docs/tasks.md)).
- **Files:** your own files and folders next to the mail, with versions, every mail attachment
  and chat file in one place, *Save to Files* from mail and chat, and Google Drive or Takeout
  import; optional in-browser editors for Word, Excel, PowerPoint, PDF and pictures (beta)
  ([Files](docs/files.md)).
- **Feels familiar:** keyboard shortcuts as in Gmail, Outlook or Thunderbird
  ([list](docs/keyboard-shortcuts.md)), the inbox split per account, quick filters, sender
  images (BIMI logos, Gravatar, site icons, fetched by your server), 12 languages.
- **AI agents (MCP):** Claude and other MCP clients can search, read, draft replies and organise
  mail with the permissions you give each token; sending is off unless you allow it
  ([how it works](docs/mcp.md)).
- **Phone and desktop:** an installable PWA with push notifications, and an
  [Android app on Google Play](https://play.google.com/store/apps/details?id=se.sensnology.rave)
  ([which does what](docs/apps.md)).
- **A Docker stack:** Rave and a preconfigured Dovecot in one Compose file, or Rave
  alone in front of the IMAP server you already have.
- **Private:** remote images through a proxy, tracking pixels dropped, PGP, passkeys and TOTP;
  connected accounts' passwords stored encrypted.

<p align="center">
  <img src="docs/screenshots/files-phone.webp" alt="Files on a phone in the dark theme: recent files as a grid of thumbnails, a Photoshop poster, a scanned letter, a photographed receipt and Word and Excel pages" width="22%">
  &nbsp;
  <img src="docs/screenshots/files-desktop.webp" alt="Files on the desktop in the dark theme: the folder tree with Mail attachments and Chat files below it, and recent files as a grid of thumbnails of pictures, a PSD, PDFs and Word and Excel pages" width="73%">
</p>

<p align="center">
  <img src="docs/screenshots/global-search-desktop.webp" alt="Search everything (Ctrl+K) for Harbor, opened over Files: hits grouped under Mail, Chat and Files, the selected Word file showing the matching text from inside it" width="100%">
</p>

The full list, benchmarks and a comparison with Roundcube: [docs/features.md](docs/features.md).

## Chat

<p align="center">
  <img src="docs/screenshots/chat-desktop.webp" alt="Rave's chat on the desktop in the dark theme: the chat list with People, Groups and network filters, and an open group chat with reactions, a thread reply and the composer's formatting bar" width="100%">
</p>

Rave can also hold your chats, next to the mail and in the same app:

- **One list for every network:** WhatsApp, Signal, Telegram, Slack, Google Messages (SMS),
  Messenger, Instagram, LinkedIn, Bluesky and X through bridges the stack runs on your server, and
  your own Matrix account with end-to-end encryption. Filters for people, groups and each network.
- **Search across chats and mail:** every message, also in encrypted chats, and the text of files
  posted in them, from the same kind of index as mail search.
- **Like Slack:** reactions, threads, replies, edits, forwarding (also as mail), saved messages,
  *Remind me* as a task, a formatting bar, voice messages, and pictures that open large and zoom.
- **Notifications your way:** per chat (all, mentions, off), muted for a while, or off for a whole
  network or account; one unread count for mail and chat.
- **Your messages are yours:** what you write on your phone shows as you, with your own name and
  picture on each network.

Chat is in the published images and stays off until the administrator sets it up. The networks
need an internal Matrix homeserver with the bridges: the Docker stack's `chat` profile, or
`rave-admin chat enable` on the Proxmox LXC / Debian install; on every other install users can
connect their own Matrix account when `MATRIX_EXTERNAL=on`. The
[chat guide](docs/chat.md) covers turning it on, signing in to each network, what each one
supports, what the server can see and the known limits.

## Notes

A notebook next to the mail (beta), inspired by Trilium: a tree of notes at any depth, tabs, a
jump box, Mermaid diagrams and tables, day notes with the day's agenda beside them, templates,
mail saved as a note, and an import of your Trilium export. More in [Notes](docs/notes.md).

<p align="center">
  <img src="docs/screenshots/notes-phone.webp" alt="Notes on a phone in the dark theme: the Launch plan note with its tag, the formatting bar, a Mermaid flowchart and a checklist, and the path bar showing the note is in two places, above the bottom bar with Mail, Notes, Calendar, Tasks and Files" width="22%">
  &nbsp;
  <img src="docs/screenshots/notes-desktop.webp" alt="Notes on the desktop in the dark theme: the tree with projects, meeting notes and the journal of day notes, three tabs, and today's day note with a checklist, a Mermaid flowchart and a table; beside it the day notes calendar and the day's agenda" width="73%">
</p>

## Quick start

On a machine with Docker and the compose plugin and about 1 GB of free memory:

```bash
git clone https://github.com/henrikekblad/rave.git
cd rave/deploy/stack
cp .env.example .env && $EDITOR .env  # at least RAVE_DOMAIN=mail.example.com
docker compose up -d
./rave-stack adduser you@example.com
```

Then open `http://127.0.0.1:3001`. HTTPS, users, connecting accounts, backups and moving in from
Gmail: the [stack guide](deploy/stack/README.md). Rave alone in front of your own IMAP server:
[docs/getting-started.md](docs/getting-started.md#rave-alone-in-front-of-your-imap-server).

## Documentation

Also on the web at **[rave.sensnology.se/docs](https://rave.sensnology.se/docs/)**.

- [Install the stack](deploy/stack/README.md) · [Getting started and running it](docs/getting-started.md) · [Proxmox LXC / Debian without Docker](docs/proxmox.md) · [CasaOS and ZimaOS](docs/casaos.md) · [umbrelOS](docs/umbrel.md) · [Unraid](docs/unraid.md) · [TrueNAS SCALE](docs/truenas.md) · [Synology DSM](docs/synology.md)
- [Overview](docs/features.md) · [Mail](docs/mail.md) · [Search](docs/search.md) · [Contacts](docs/contacts.md) · [Tasks and boards](docs/tasks.md) · [Privacy and security](docs/privacy-security.md) · [Keyboard shortcuts](docs/keyboard-shortcuts.md) · [Configuration](docs/configuration.md)
- [Browser, PWA and Android app](docs/apps.md) · [Android app and push](docs/android.md)
- [Accounts and sending](docs/other-accounts.md) · [Calendar](docs/calendar.md) · [Chat](docs/chat.md) · [Files](docs/files.md) · [Notes](docs/notes.md) · [Document editors](deploy/office/README.md)
- [Reverse proxy](docs/reverse-proxy.md) · [Existing mail server](docs/mail-server.md) · [Virtualmin with Podman](docs/virtualmin.md)
- [Search, attachments and OCR](docs/search.md) · [Message bodies on the server](docs/body-cache.md)
- [AI agents (MCP)](docs/mcp.md) · [Webhooks](docs/webhooks.md) · [Unread badge API](docs/badge-api.md) · [Translating](docs/translating.md) · [Development](docs/development.md) · [Architecture](docs/architecture.md)
- [Changelog](CHANGELOG.md) · [What Rave adds to Rav](docs/changes.md) · [Roadmap](https://rave.sensnology.se/roadmap)

## Support Rave

- **Ask, discuss or share your setup.** [Discussions](https://github.com/henrikekblad/rave/discussions) is for
  questions, ideas and how you run Rave. Planning a larger pull request? A short post there first saves time.
- **Report a problem.** [Open an issue](https://github.com/henrikekblad/rave/issues/new/choose).
  Leave out mail content and addresses; describe what you did and what you expected. Reports from
  setups other than the ones Rave is tested on (other mail servers, proxies, distributions) help most.
- **Suggest a feature.** [Open a feature request](https://github.com/henrikekblad/rave/issues/new?template=feature.yml);
  the [roadmap](https://rave.sensnology.se/roadmap) shows what is planned already.
- **Tell someone who needs it.** If Rave works for you, a word to a friend or in a forum where people
  are looking for a way off Gmail's "Check mail from other accounts" (gone in January 2027) is the
  best way for it to find its next testers.
- **Contribute.** Pull requests are welcome, for code as well as [translations](docs/translating.md); see
  [Development](docs/development.md).
- ⭐ **Star the repository.** Stars help other people leaving Gmail find Rave.
- 💖 **Sponsor.** [GitHub Sponsors](https://github.com/sponsors/henrikekblad) takes a one-time or monthly
  contribution towards development, support and running the push relay the Android app uses.

Rave sends nothing about your installation anywhere. See the [privacy policy](https://rave.sensnology.se/privacy)
for the Android app and the push relay.

## License

[MIT](LICENSE). Rave started as a fork of [Rav](https://github.com/naust-mail/rav) (itself a fork
of [oxi](https://github.com/c0h1b4/oxi)); the name is short for *Rav Extension*.

<sub>Screenshots use a demo mailbox with made-up people, mail and chats. Gmail and Google are trademarks
of Google LLC; Outlook and Microsoft are trademarks of Microsoft Corporation. Rave is not
affiliated with either.</sub>
