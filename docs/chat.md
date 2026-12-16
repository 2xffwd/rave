# Chat

Rave can show your chats next to your mail: WhatsApp, Signal, Slack, Telegram and other networks,
and your own Matrix account, in one list with one search, one unread count and one set of
notifications. A few networks have a [known issue](#known-issues) and are marked *Beta* in
Settings → Chat; the [known limits](#known-limits) apply to all of them.

<p align="center">
  <img src="screenshots/chat-desktop.webp" alt="Rave's chat on the desktop in the dark theme: the chat list with People, Groups and network filters on the left, and an open group chat with reactions, a thread reply and the composer's formatting bar on the right" width="73%">
  <img src="screenshots/chat-phone.webp" alt="The chat list on a phone in the dark theme: chats from several networks with their icons, unread counts and the latest message of each" width="22%">
</p>

<sub>Screenshots use made-up people and chats.</sub>

## How it works

Chat in Rave is a [Matrix](https://matrix.org) client that runs on your Rave server. Each user can
have two kinds of chat account:

- **The internal account.** The stack's optional `chat` profile (`rave-admin chat enable` on
  the LXC install, `RAVE_CHAT=on` in the all-in-one image) runs a small Matrix homeserver
  ([Continuwuity](https://continuwuity.org)) that only Rave and the bridges can reach, and
  [mautrix](https://docs.mau.fi/bridges/) bridges for the networks you choose. Rave creates each
  user's account on it when they turn chat on, and the user signs in to WhatsApp, Signal, Slack
  and the rest from Settings → Chat. The bridges turn each conversation into a Matrix room.
- **Your own Matrix account** on matrix.org or another homeserver, connected in Settings → Chat →
  Your Matrix account. This works without the internal homeserver, on every kind of install, when the
  administrator has turned it on (`MATRIX_EXTERNAL=on`); Rave only needs a way out to that
  homeserver.

Rooms of both show in one chat list. Rave's server keeps the sessions and encryption keys, so the
browser and the apps get finished messages, push notifications work with every window closed,
and search covers encrypted chats too. The other side of that is in
[Privacy and security](#privacy-and-security).

## What you can do

**The chat list**

- Filters for **People**, **Groups**, each network your chats come from, and **Saved** messages;
  a field that filters by name and by the operators below, and searches the messages themselves
  ([Search](#search)). A network you have more than one account on (two WhatsApp numbers, two
  Slack workspaces) gets a second row with one filter per account when you pick it.
- **Filters in the field**, combined freely (**?** beside the field lists them; a click puts one
  in the field):

  | Filter | Keeps |
  |---|---|
  | `network:whatsapp` (`net:`) | chats on that network (`matrix` for chats not bridged) |
  | `account:work` | chats in one of your accounts: part of its name or number as Settings shows it, or `external` for your own Matrix account |
  | `is:unread`, `is:read` | chats with or without unread messages |
  | `is:group`, `is:dm` | group chats, chats with one person |
  | `is:muted`, `is:snoozed` | chats whose notifications are off (or muted for a while), only those muted for a while |
  | `is:lowpriority` | low-priority chats |
  | `in:"Family"` | a chat by name; with words, the message search looks only there |
  | `-is:muted`, `-network:slack` | `-` in front leaves out what the filter keeps |

  The same filter twice means either (`network:whatsapp network:signal`); different ones all have
  to hold. Other words filter by the chat's name as before.
- **Saved filters**: the bookmark button in the field saves what is shown (the chip and what is
  typed) as a chip of its own after *Saved*; a click runs it, a second click shows all again.
  Double-click, right-click or long press a saved filter to rename it, change it or delete it.
  They are kept on the server per user, apart from mail's saved searches.
- Each chat shows its picture (from the network, else the person's), its network's icon, the
  latest message and its unread count. Unnamed group chats are named after the people in them.
- The **Chat icon** in the left rail (the bottom bar on a phone) counts the unread messages of
  the chats that notify you. From mail or another view a tap shows the chat list with no chat
  open (on a phone, the list), so nothing is read until you open a chat. Once you are in chat,
  with unread chats a tap opens the one that has waited longest, and further taps work through
  the rest; with none left it goes back to mail (on a phone, to the list). Its menu (right-click
  or long press) has **Mark all chats as read**. The tab title and the app icon show mail and
  chat as one number.
- The divider between the list and the open chat can be dragged; the width is remembered.

**Starting chats**

The ☰ above the chat list (the **+** beside *Chat* on a wide screen) has two entries:

- **New chat**: choose where (Matrix, or one of your network accounts, such as WhatsApp with
  your number), then find the people. Matrix searches the homeserver's user directory (people you
  share a room with), finds someone on your own server by their whole user name (`bo` for
  `@bo:example.org`), and takes a full Matrix ID (`@name:example.org`). On a network, Rave uses what the bridge
  offers: a search by name (Slack, Telegram), your contacts (WhatsApp, Signal), and a phone number,
  email address or user name typed in full. One person opens your chat with them (the existing one
  if you have it); two or more start a group, with a name where the network wants one. A network
  that cannot start groups or chats from outside its own app says so.
- **Join by address**: a room's address (`#room:example.org`), its ID (`!id:example.org`), or a
  matrix.to link. Rave shows the room's name, topic and member count first, then joins it on
  **Join** (or accepts an invitation you already have); a room you are already in just opens.
  Rooms that take invited people only say so. A shared task board's address leads to Tasks
  instead: the board opens there (an invitation to it is accepted as a board first).
  The internal homeserver is not connected to other Matrix servers, so an address on another
  server needs [your own Matrix account](#your-own-matrix-account); with both, you can choose
  which account joins.

**Reading**

- Pictures, videos, audio and files in the timeline. A picture opens large: pinch or use the mouse
  wheel to zoom, drag to pan, double tap or click to switch between fit and actual size. Files
  download under their own name; photos that arrive without one (WhatsApp, Telegram) get a name
  with an extension, the way WhatsApp's app names them.
- Link previews that the bridges send (Slack unfurls, WhatsApp and Signal previews) show as cards.
  Rave never fetches the links itself.
- Cards from Slack apps (GitLab, Jira, ...) keep their table of fields and footer, without their
  colour.
- Messages from bots and webhooks show with the bot's own name and picture. Calls the networks
  report show as call lines (missed ones in red), with "answer in the app on your phone": calls
  are not bridged. Polls and contact cards show as cards (**Add to contacts** saves a contact
  card in Rave's contacts); system notices (disappearing messages, changed security codes, pins)
  as small centred lines.
- **Message status** appears beside your outgoing messages. A clock means sending, a red
  warning means sending failed, and one tick means sent. Two grey ticks mean delivered and two
  blue ticks mean read. In groups, a faint second tick means delivered to (grey) or read by
  (blue) some, not all. Hover over the ticks for counts when available.
  Rave only shows everyone when it knows the recipient list. Networks and bridges vary in
  what they report, and read receipts may be disabled. An absent check does not imply failure.
  The bundled Signal bridge passes on delivery confirmations for direct chats only.
  In Signal groups a message can go straight from sent to read.
- **Message layout** (Settings → Chat): bubbles (your own messages on the right, as on a phone),
  compact (everyone on the left under their name, as in Slack), or automatic: bubbles for
  WhatsApp, Signal, SMS and Telegram, compact for Slack and Matrix.

**Writing**

- A Slack-like composer. **Aa** opens the formatting bar (bold, italic, strikethrough, code, code
  block, link, lists, quote); `*bold*`, `_italic_`, `~strike~` and `` `code` `` work as you type,
  and selecting text shows a small formatting bar over it. What a network cannot show (WhatsApp
  has no links or quotes) is greyed out.
- **+** for the camera, photos and videos, recording an audio or video clip, and uploading files;
  drop or paste files into the chat too. Files wait in the composer until you send. Uploads are up
  to 50 MB each, less where the network takes less.
- **From Files and From Immich.** With [Files](files.md) on, **+** also offers **From Files**: pick
  one or more files of any type (up to 50 MB each) and they are sent as the files themselves,
  the same way as files from your computer, with the same limits and messages for what a network
  does not take. With an [Immich](files.md#immich) server connected whose key may download,
  **From Immich** picks photos, sent as Immich's preview (about 1440 px JPEG), never the
  original. Videos cannot be sent from Immich yet: save one to Files first and send it from
  there. In a thread's composer the files go into the thread.
- **Voice messages** from the microphone button, sent as voice notes.
- **@-mentions** of anyone in the chat, and emoji.
- **Typed or pasted mentions.** A name written as `@Name` without picking it from the list (a
  message drafted elsewhere and pasted, say) becomes a mention when you send, if it names exactly
  one person in the chat: their whole display name however written (`@anna berg`; the longest
  name wins, so `@Anna Berg` beats `@Anna`), else a word that is the first word of one person's
  name or their Matrix ID's local part (`@anna`), or a full Matrix ID (`@anna:example.com`). It
  is the same mention as picking them: the text becomes `@Anna Berg`, the sent message shows the
  pill and bridges pass it on as a mention. Names that fit two people or yourself, names nobody
  has, `@` inside a word (`anna@example.com`), in code or in a web address stay as typed; bridge
  bots and you are never mentioned. When in doubt the text stays too: `@Bob` with both Bob and
  Bob Lind in the chat, `@Bob Lindq…` that may go on to someone else's name, a name glued to
  more letters, a match only through styled or look-alike letters while someone else's name
  matches as written, and `@all`, `@here` or `@room`. In big chats whose member list Rave only
  has in part, a first name alone is never enough (the whole name or Matrix ID is). It works in
  threads and edits too.
- **Share to chat**: sharing to Rave from Android's share sheet, the app or the installed web app
  asks *New mail* or *Send in chat…*; the chosen chat opens with the text and files in its
  composer.

**Acting on a message** (hover on a computer, long press on a phone)

- **Reactions** as chips under the message; a click adds or takes back yours.
- **Reply**, or **Reply in thread** in a panel beside the chat (a plain reply where the network has
  no threads). Drag the panel's left edge to make it wider or narrower.
- **Quote** part of a message: select text inside one message and a small *Quote* button appears
  over it (under it on a phone, where the phone's own selection menu sits above). It, or `q`,
  starts a reply to that message with the text as a quote (`> ` lines) in the composer, the
  cursor below it; in the thread panel the quote goes into the thread's composer. In chats
  without replies the quote is added on its own. The quote is sent as a block quote where the
  network takes formatting.
- **Edit** your own message in place (↑ in the empty composer edits your last one) and **delete**
  it for everyone, where the network allows it and within its time limits.
- **Forward** to another chat or as a new mail.
- **Save** it (the Saved filter lists saved messages), **mark the chat unread**, copy the text or a
  link to the message.
- **Remind me** in 20 minutes, 1 hour, 3 hours, tomorrow, next week or at a time you choose: a
  task in [Tasks](tasks.md) with a reminder and a link back to the message. *Make task* makes
  one without a reminder.
- **View source** shows the message as the chat server has it.

Keyboard shortcuts for these are in [Keyboard shortcuts](keyboard-shortcuts.md#chat).

**People in a chat**

- **A sender's picture** opens their **profile** beside the chat (over it on a phone), as in
  Element: picture, name, their **Matrix ID** with a copy button, the network they are on (for a
  Matrix user also their server), and for someone on a bridged network what the bridge says they
  are there, such as their phone number, when it says so (bridges that put it in the person's
  profile, or for this server's bridges the network's contact list). On your own Matrix account
  that is shown only for someone named with the bridge's prefix and marked by the bridge, since
  anyone on that server could write such fields into their own profile. It also shows the linked
  contact (a click opens its card in Contacts, with **Send mail**, **Change contact…** and
  **Unlink contact**), or **Link to contact…**; and **Send message** (the chat with them, as a
  click on a mention: an existing one opens, else Rave asks before starting one) and **Mention**.
  A thread panel that was open stays as it was behind the profile. Esc or ✕ closes it; drag its
  left edge to make it wider or narrower (it shares the thread panel's width).
- **A sender's name** puts an @-mention of them into the composer where the cursor is (in the
  thread's composer for a name in a thread), as picking them after **@** does.
- **Right-click or press and hold** a sender's picture or name: **View profile**, **Open chat
  with…**, **Copy Matrix ID**, and **Link to contact…** (below).

**Typing**: "Anna is typing…" shows above the composer, and *typing…* in the chat list, while
someone in the chat is writing, on the networks whose bridge passes it on (WhatsApp, Signal and
Telegram among them) and on Matrix. The others see the same when you type; Settings → Chat →
*Show when I'm typing* turns that off.

**Your own messages** appear as yours. When you write on your phone, the bridge posts the
message as your Matrix account (double puppeting), not as a stranger with your phone number, and
in a bridged chat Rave shows your name and picture on that network.

## Remove a conversation from Rave

Right-click a chat in the list, long-press it on a phone, or open its ⋮ menu. Choose
**Remove conversation from Rave** and confirm. This clears its history from your chat list,
search, saved and kept messages, and identifiable private reminders. New messages bring the
conversation back with its earlier history hidden, even when a message arrives late with an older
timestamp. Other participants and the original service keep their copies. Copies may also remain in
the Rave server's Matrix event cache, on Matrix servers, or in backups.

When you remove a bridged account in **Settings → Chat**, **Disconnect and keep history**
is selected by default. Choose **Disconnect and remove history** to review the conversations
to remove. Only private conversations matched to this account start checked. Select shared
conversations and those marked **Unknown account** individually (a group on your only account
on that network shows that account instead). Removing history affects only your Rave view.
Other participants keep their copies, and the original service is unchanged. Copies can remain
on Matrix servers and in backups.

Removing history does not stop the network from sending it again. If you reconnect the account
later and the bridge made new rooms for it (a bridge set up with `cleanup_on_logout` deletes its
rooms when you disconnect), the history the network backfills arrives fresh in those rooms and
shows in Rave; when the bridge reuses the old rooms, only new messages show.

Rave disconnects the account before removing history. If disconnection fails, Rave leaves
the history alone (unless the account is gone from the bridge anyway, as when its answer came too
late). If some conversations remain, choose **Try again** or select them later
in **Manage chat history** without reconnecting the bridge.

Rave finds where the removal ends by reading the conversation back from its newest message. After
a long time away (Rave stopped, the account disconnected) that can take a while in a busy
conversation; the messages that arrived meanwhile show when it is done, without notifications
(`history_scans` in `GET /api/chat/search/status` counts conversations still being read). It reads
at most 50,000 events back; if the end of the removal is not reached by then, what it read is
shown and anything older stays hidden, and the server log says so. Messages a bridge sends again
after the removal (a re-backfill) count as new.

In Settings → Chat → **Manage chat history**, you can select several conversations, including
bridged conversations still known to Rave after an account is disconnected. Conversations
with no reliable account match are listed under **Unknown account**. If the Matrix account itself
is disconnected or Rave cannot verify the room’s current position, the conversation stays selected
for retry. Reconnect the account and try again.

## Remove messages from Rave

Open a message menu (long press on mobile) and choose **Select messages**. For a kept message,
use **Select messages** beside it. Tick the messages you want to remove in this conversation,
check the count, then choose **Remove from Rave** and confirm. Cancel to leave everything unchanged.

Removal is permanent in your Rave history, including search, saved and kept messages. Private local
reminders are removed too. Rave asks about older or edited linked tasks. Shared and synced tasks stay.
New messages still arrive. Other people and the original service keep their copies, and copies may
remain on Matrix servers or in backups. Deleting for everyone is a separate action.

## Search

The search field over the chat list finds messages in every chat of all your chat accounts:
muted and low-priority chats, encrypted chats, and the text of files posted in them (PDF, Office
and other documents, read as mail attachments are; images only with
[OCR](search.md#built-in-ocr)). A hit shows the chat, who wrote it, when, and the text around the
match; a click opens the chat at that message. Global search (Ctrl+K, see
[Search](search.md)) lists chat hits with mail, files and the rest; mail search finds
mail only. `from:`, `after:`, `before:` and `filename:` work as in mail search, and
`has:` finds messages by kind: `has:file`, `has:image`, `has:video`, `has:audio`, `has:media`
(pictures and videos) or `has:attachment` (any of them); `-has:attachment` leaves them out. A
search operator alone searches too (`from:anna`). The list filters above narrow the search as well:
`network:` searches only that network and `in:` only that chat.

Chat search has its own index next to the mail index. New messages are added as they arrive, and
older history is read in the background, newest chats first; Settings → Chat shows how far it has
come. Edited messages are found by their new text, deleted ones no longer (unless you keep them,
below).

### Messages others delete

When someone deletes a message for everyone, or a disappearing-message timer runs out, the bridge
deletes it in Matrix too, and the homeserver drops its text. Settings → Chat → **Keep messages
others delete** (off unless you turn it on, for every network at once) keeps Rave's own copy
instead:

- The message stays in the chat, greyed, with *Deleted by the sender* or *Disappeared* and when.
  Search still finds it, marked. Agents using the [MCP server](mcp.md) get it with `deleted` set.
- What is kept is the copy in the chat search index (the text, who and when), so it only works
  for messages Rave saw before they were deleted, and only from when the setting is on. For
  pictures and files Rave notes where the file is when it arrives; whether it can still be
  opened depends on the homeserver keeping the file after the message is gone.
- Your own deletions, and messages you sent, are never kept. Leaving or deleting a chat, or
  disconnecting a chat account, removes its kept messages with the rest.
- Turning it off stops keeping new ones. *Delete kept messages now* removes those kept so far.

Others deleted these messages on purpose. As with the rest of your chats, whoever runs this server
can read what is kept.

## Notifications

- Settings → Chat → Notifications turns chat notifications on or off, per network, and per
  account on a network (two WhatsApp numbers, two Slack workspaces). They go to the same devices
  as mail notifications: the browser, the installed web app and the Android app.
- Each chat notifies for **all messages**, **mentions and replies only** or **nothing**: from its
  menu in the chat list (right-click, long press or ⋮) or the bell in its header. The level is
  kept in your Matrix push rules, so other Matrix apps follow it.
- **Mute for a while**: 1 hour, 8 hours, until tomorrow 08:00 or a week. The chat goes back by
  itself, also across server restarts. Settings → Chat lists the muted chats with *Unmute*.
- Muted chats keep their own unread number in the list, greyed, but leave the Chat icon's count.
  A chat set to mentions counts and notifies only for mentions of you and replies to your messages.
- No notification for your own messages (also those you send from your phone), edits, or the chat
  you have open in front of you.

## Turning chat on

Chat is in the published Rave images; until an administrator sets it up, users see none of it.
There are two parts, and a server can have either or both:

- **The internal homeserver and bridges** (WhatsApp, Signal, Slack and the other networks): the
  [Docker stack](../deploy/stack/README.md#chat)'s `chat` profile, `rave-admin chat
  enable` on the [Proxmox LXC / Debian install](../deploy/lxc/README.md#chat), or
  `RAVE_CHAT=on` in the [all-in-one image](../deploy/aio/README.md#chat) (Unraid, TrueNAS,
  Synology), below. CasaOS and Umbrel have no bridges.
- **Users' own Matrix accounts**: `MATRIX_EXTERNAL=on` in the server's settings, on any install.
  The templates for new installs set it; a server set up before chat came has it off until the
  line is added (then restart Rave). See [Your own Matrix account](#your-own-matrix-account).

An administrator sets these up once; each user then turns chat on for themselves.

If you built your own chat image earlier and set `RAVE_IMAGE=rave-local:chat` in `.env`, remove
that line, so updates pull the published image again.

### The chat profile (internal homeserver and bridges)

In `deploy/stack/.env`:

```bash
COMPOSE_PROFILES=chat              # with the stack's Caddy: COMPOSE_PROFILES=caddy,chat
MATRIX_MODE=internal
```

then `docker compose up -d`. This starts the homeserver and the WhatsApp and Signal bridges. For
other networks, list every bridge you want in `CHAT_BRIDGES` and start each one's profile
together with `chat`:

```bash
CHAT_BRIDGES=whatsapp,signal,telegram,slack
COMPOSE_PROFILES=chat,${CHAT_BRIDGES}
```

The Docker and LXC startup script enables `matrix.message_status_events` when the bridges
start. Restart the bridges after updating to receive status events for new messages.
Older messages may have no status.

The bridges: `whatsapp`, `signal`, `telegram`, `gmessages` (Google Messages: SMS and RCS through
your Android phone), `slack`, `facebook` (Messenger), `instagram`, `linkedin`, `bluesky` and
`twitter` (X). Discord is not included yet. `CHAT_BRIDGES=none` (with `COMPOSE_PROFILES=chat`)
runs the homeserver without bridges: chat between Rave users only, as in the
[public demo](../deploy/demo/README.md#chat).

**Telegram** only lets registered apps in. Sign in at [my.telegram.org](https://my.telegram.org),
open *API development tools*, create an app (any name; the platform does not matter) and put its
id and hash in `.env`:

```bash
TELEGRAM_API_ID=1234567
TELEGRAM_API_HASH=0123456789abcdef0123456789abcdef
```

Without them the Telegram bridge is left out. The id and hash identify the app (the bridge), not
a Telegram account: one pair serves every user on the server and every account they sign in with.
To use a second Telegram account, add it under Settings → Chat → Telegram like the first.

**Adding a bridge later**: add it to `CHAT_BRIDGES` (and so to `COMPOSE_PROFILES`) and run
`docker compose up -d`. That restarts Rave, which reads the list of bridges when it starts. The
other bridges keep their tokens and their users' sign-ins. Users see the networks this server has
not set up under Settings → Chat → *More networks*, with what the administrator has to do.

**Turning chat off**: `./rave-stack chat off` takes both lines out of `.env` (the `chat` and
bridge profiles from `COMPOSE_PROFILES`, `MATRIX_MODE=internal`), stops and removes the homeserver
and bridges and restarts Rave; `./rave-stack chat on` turns it on again with the same accounts,
chats and network sign-ins, which stay in the volumes. Editing `.env` and running
`docker compose up -d` is not enough on its own: compose leaves the containers of a profile that
is off running (`--remove-orphans` does not remove them either), so remove them with
`docker compose rm --stop --force` as the stack guide shows, or let `./rave-stack update` do it.

The [stack guide](../deploy/stack/README.md#chat) has the details: the services, the
volumes, memory use, media limits and turning chat off by hand.

### On the LXC install (Proxmox, Debian without Docker)

```bash
rave-admin chat enable                          # WhatsApp and Signal
rave-admin chat enable whatsapp,signal,slack    # the bridges you want
```

It installs the homeserver and the chosen bridges from their release binaries (the same versions
as the stack's) as systemd services on localhost, sets them up as the stack's `chat` profile does,
adds `MATRIX_MODE=internal` and `CHAT_BRIDGES` to `/etc/rave/rave.env` and restarts Rave. The
bridges are the same as above; Telegram's `TELEGRAM_API_ID` and `TELEGRAM_API_HASH` go in
`rave.env` before `chat enable telegram`. Run it again with another list to add or take out a
bridge, or without one after changing the settings below in `rave.env`. `rave-admin chat disable`
turns it off and keeps the data. A new container can get it at once: `RAVE_CHAT=1` (or a list of
bridges) for `proxmox-rave.sh` or `install.sh`. Details, files and memory use are in the
[LXC guide](../deploy/lxc/README.md#chat).

### In the all-in-one image (Unraid, TrueNAS, Synology, `docker run`)

Set `RAVE_CHAT=on` in the container's settings (Unraid: the *Chat* field; Synology, `docker run`
and compose: `.env`, from [.env.example](../deploy/aio/.env.example)) and recreate it. The
homeserver and the bridges in `CHAT_BRIDGES` (default `whatsapp,signal`) start inside the
container, set up as the stack's `chat` profile does, with their data in `/data/chat`. The
default image has the WhatsApp, Signal, Telegram and Google Messages bridges; the `full` image
(`rave-aio:full`) has every bridge above. Telegram's `TELEGRAM_API_ID` and `TELEGRAM_API_HASH` go
in the settings too. Change `CHAT_BRIDGES` to add or take out a bridge; `RAVE_CHAT=off` turns it
off and keeps the data. Memory use and the details are in the
[image's README](../deploy/aio/README.md#chat).

### Each user

Settings → Chat → **Turn on chat**. Rave creates the user's account on the internal homeserver;
the page then shows it ("Chat is on as …"). Turning chat off signs Rave out of chat; turning it
on again brings back the same account and its chats. This is the user's own switch: the
homeserver and bridges keep running for everyone else, and only the administrator turns those
off (above).

When the administrator turns the server's chat off, users who had it on see "Chat is off on this
server" under Settings → Chat, and the chat view goes away (their own Matrix account, if they
connected one and `MATRIX_EXTERNAL=on`, keeps working). Rave keeps their account and chats and
does not try to reach the homeserver; when chat is on again, everything comes back as it was.

## Signing in to a network

Settings → Chat → Networks lists the networks this server has bridges for, with **Add account**.
You can add more than one account on a network. What the sign-in looks like depends on the
network:

| Network | How you sign in |
|---|---|
| WhatsApp | Scan a QR code with WhatsApp on your phone (Linked devices), or enter your phone number and type the pairing code Rave shows into the phone. The phone lists Rave as Chrome on Windows, like an ordinary WhatsApp Web session. |
| Signal | Scan a QR code with Signal on your phone (Linked devices). |
| Telegram | Your phone number, then the code Telegram sends. Telegram's QR sign-in is not offered: it fails for accounts kept in another Telegram data centre than the bridge's first. |
| Google Messages | Your Google account's sign-in, copied from a private Firefox window on a computer (below), then tap the matching emoji in Messages on your phone. Only older versions of Messages still have the QR scanner under Device pairing; for those, the QR code is under *Other ways to sign in*. |
| Slack | In the Android app: *Sign in in the app* with your email address and the code Slack sends (below). Elsewhere *Auth token & cookie*: sign in to your workspace in a browser on a computer and paste a request copied from its developer tools (below). Slack's email sign-in usually stops at a captcha Rave cannot show, and the *Slack app* method signs in as a bot, not as you. |
| Messenger, Instagram, LinkedIn, X | Sign in on the network's website and paste a request copied from the developer tools (below). Other methods the bridge offers are listed too. |
| Bluesky | Your user name and password; the server field defaults to bsky.social. |

**Sign-in with a copied request.** Some networks sign in only on their own website. Rave shows the
steps:

1. Open the sign-in page in a private window and sign in (for Google Messages, then open
   messages.google.com/web in the same window; for Messenger and Instagram, open your chats once).
2. Open the browser's developer tools (F12, or ⌥⌘I on a Mac) and choose the **Network** tab.
3. Type the site Rave names (such as `messenger.com`, or `slack.com/api` for Slack) in the tab's
   filter box. If no requests are listed, reload the page.
4. Right-click the first request in the list and choose *Copy → Copy as cURL* (in Firefox:
   *Copy Value → Copy as cURL*).
5. Paste it into Rave.

Rave picks out the cookies the bridge needs; the values are shown, and missing ones can be typed
in. In Chrome and Edge, first turn on *Allow to generate HAR with sensitive data* in the developer
tools' settings, or the cookies are left out; Firefox includes them. For Google Messages use
Firefox anyway: Chrome and Edge bind Google's cookies to the device, and the sign-in soon stops
working in the bridge. Close the private window afterwards without signing out, which would end
the bridge's session too. For Slack the request to `…slack.com/api/` carries both the token
(`xoxc-…`) and the `d` cookie (`xoxd-…`); Rave also explains how to copy them by hand.

**In the Android app** this is easier: *Sign in in the app* opens the network's sign-in page
inside the app (a captcha, such as Slack's in its email sign-in, can be solved there). Sign in as
usual; when the app has found what the bridge needs it closes the page and sends the values, or
tap *Done* and type in what is missing. The app then deletes that network's cookies and storage
on the phone (without signing out, so the bridge's session stays). Google refuses its sign-in
inside an app, so *Sign in with Google* on a network's page does not work there: use the
network's own email sign-in instead (for Slack: your email address and the code Slack sends). For
Google Messages, copy the request from a private window on a computer instead.

After a sign-in your chats appear within a minute or two, newest first, each with its recent
history (see [History](#history)).

### Account state and the bridge's own chat

Each account under Settings → Chat → Networks shows its state as its bridge reports it:
*Connected*, *Connecting…* (also while it reads history), *Connection lost, reconnecting…* (a
passing drop, such as a network outage; the bridge reconnects by itself), *Connection problem*
(another error, with what the bridge says about it) or *Needs signing in again*. The last means the
network ended the bridge's session (bad credentials, or signed out from the phone): **Sign in
again** next to it starts a new sign-in for that account. While an account needs signing in again,
a small notice above the chat list says so and leads to Settings → Chat.

Every bridge also has a chat with its bot (the *management room*), where it posts notices such as
"State update for …: `CONNECTED`" after each reconnect. That room is not a chat with anyone: Rave
keeps it out of the chat list, the unread counts and badges, notifications, webhooks and chat
search, and the state it reports shows in Settings → Chat instead (updated as the notices come).
Rave recognises the room by what the bridge says about it, or as a room on the internal homeserver
with no bridge marking whose only other member is a bridge's bot. To read the notices or send the
bot commands, the chat-bubble button next to an account (*Open bridge chat*) opens it in Chat.

### What each network brings

- **WhatsApp**: after the sign-in the phone sends its recent history (about three months); the 100
  newest chats become chats in Rave at once, the others when a message arrives. WhatsApp does not
  allow third-party clients: bans are rare but possible. Calls are not bridged (a call shows as a
  line; answer it on the phone). People who set no name show as their number, or as your own
  Rave contact with that number.
- **Link to contact…**: right-click a chat with one person (or press and hold it), or a sender's
  name or picture in a group (or use their profile), and pick one of your contacts, or type a name to make a new one.
  Rave then shows that contact's name for the person everywhere in chat: the list, the messages,
  notifications, mentions and search. It is your own link, so it works for anyone (a WhatsApp
  contact with a hidden number, Signal, Telegram, Slack, Matrix) and nobody's own name can take
  its place. The link is kept in Rave, not in the contact (Google and CardDAV have no field for a
  chat person). The same menu then has **Send mail** when the contact has an address and
  **Unlink contact**; the contact's card gets **Open chat**. Messages indexed before the link keep
  their old name for search matching, though hits show the contact's name. Merging duplicate
  contacts moves the link to the contact that stays (an undo moves it back), and an address book
  switched off and on keeps it.

  **Contacts → Duplicates** also suggests links: *People in chats who look like a contact* lists
  the people of your direct chats who are not linked yet and are not already shown by a contact's
  number. A WhatsApp person whose number (the one WhatsApp gives the bridge, not a name they chose)
  is one contact's number is *certain*, also when the contact has it without a country code (the
  default country code in Settings → Contacts). So is a WhatsApp person known only by an id of
  WhatsApp's own (a *LID*, no number in it) whom the bridge names after their number because they
  have no profile name: that number is WhatsApp's too, and certain when exactly one contact has it.
  A number as the name elsewhere (Signal, Telegram: a name the person chose), or a name like a
  contact's (the same rules as for duplicate contacts), is only suggested. A person who matches
  several contacts that look like duplicates of each other gets one hint to merge those first (the
  duplicates are listed above them); after the merge they are suggested the one left. Bridges do not give
  people's email addresses (Slack's included), so addresses are no evidence here. *Link* links
  one person, *Link all certain* all certain ones, each on its own; *Not the same* is remembered.
  Links made there are listed under *Recent links* and can each be undone for 30 days.
- **Signal** asks on the phone, when you link, whether to transfer your message history to the
  new device. Whether that history reaches Rave depends on the bridge version and is untested;
  without it a chat starts at the sign-in. Calls are not bridged.
- **Telegram, Google Messages, LinkedIn, X**: the 100 most recent conversations become chats at
  once, each with its history.
- **Slack** brings every conversation the account is in, channels, group messages and direct
  messages, with threads.
- **Messenger, Instagram, LinkedIn, X** do not allow third-party apps; accounts that use one are
  rarely blocked, but it can happen. Rave says so before the sign-in.
- **Your own Matrix account**: everything Matrix has, including end-to-end encryption (below).

Not in Rave on any network: presence (online, last seen) and calls. No bridge carries presence.
Typing shows where the network and its bridge pass it on (see *Typing* above).

## Your own Matrix account

Settings → Chat → **Your Matrix account** → *Connect a Matrix account*: enter your Matrix ID
(`@alice:matrix.org`) or your server's name. Rave looks the server up and offers what it supports:

- **Sign in with your server**: its own sign-in page opens, and sends you back to Rave. This needs
  Rave on https (the server sends the browser back to `<Rave>/api/chat/connect/oauth/callback`).
- **Sign in with a code**: Rave shows a code to approve on any device where you are signed in.
- **Password**, where the server still allows it. Rave uses it once and does not keep it.

The homeserver must support simplified sliding sync (matrix.org does; Rave tells you when a
server does not).

Rave becomes one of your Matrix devices. To read encrypted messages:

- **Verify** it from another of your Matrix apps (such as Element) by comparing emoji, started
  from either side, or
- **enter your recovery key** (or passphrase): Rave can then read your older encrypted messages
  and signs itself as your device. It keeps the keys it gets from the backup, not the recovery
  key.

If the account has no secure backup or cross-signing yet, set that up in another Matrix app
first. Invitations show above the chat list, to join or decline; the homeserver's name shows next
to the account's chats. *Disconnect* signs the device out and deletes its keys on this server.

A room on a slow homeserver (matrix.org can take many seconds to send a busy room's newest
messages, above all after Rave restarted) opens at once with what Rave showed of it last time,
marked *Updating…*; the new messages slide in below when they have arrived, without moving what
you are reading. After a restart Rave loads the rooms you opened most recently in the
background. See *Privacy and security* for what is kept.

Administrators: this option is offered only with `MATRIX_EXTERNAL=on` (off when unset), `MATRIX_ALLOWED_PRIVATE_HOSTS` lets
users reach a homeserver on your own network, and `MATRIX_PUBLIC_URL` sets the address the
sign-in page sends the browser back to (see [Configuration](configuration.md)).

## History

When a bridge makes a chat, it fills it with that conversation's latest messages: up to 1,000 by
default, and a tenth of that (at least 50) for each thread. The administrator sets this in
`.env`, for all bridges or for one:

```bash
CHAT_BACKFILL_MESSAGES=1000
CHAT_BACKFILL_SLACK=5000
```

followed by `docker compose up -d` (LXC: the same lines in `rave.env`, then `rave-admin chat
enable`). The setting applies to chats the bridge makes from then on. A
chat that already exists cannot take older messages before its first one, so it only gets more
history by being made again. WhatsApp's history comes from the phone, about three months of it;
Signal's history transfer is untested. After a bridge has been down, up to 500 missed messages
per chat are caught up.

**Making a chat again with more history.** This needs a bridge administrator: Matrix IDs listed in
`CHAT_BRIDGE_ADMINS` in `.env` (comma-separated; each user's ID is shown in Settings → Chat as
"Chat is on as …"), then `docker compose up -d` (LXC: in `rave.env`, then `rave-admin chat
enable`). In the chat, a bridge administrator sends the
bridge's command, for Slack:

```text
!slack delete-portal
```

(`!wa` for WhatsApp; each bridge's prefix is `command_prefix` in its `config.yaml`). The bridge
deletes the chat for everyone on this server who is in it, and Rave removes it from the list and
from the chat search. The bridge makes it again, with the current backfill setting, when the
conversation is next synced or has a new message (untested for every network). Nothing changes
on the network itself. Use it with care in chats other users of this server share.

## Pictures and files

Pictures and files go through Rave: it fetches them from the homeserver with your own sign-in,
decrypts those of encrypted chats, and keeps the ones you open in a cache on the server so they
open faster next time. Settings → Chat → **Keep media** (30 days, 90 days, 1 year or always)
says how long a file nobody opened stays in that cache; the chat itself keeps it. Limits for
administrators are in the [stack guide](../deploy/stack/README.md#chat).

## Privacy and security

- **The bridges hold your network sessions on this server.** A WhatsApp or Signal bridge is a
  linked device of your phone; a Slack, Messenger or LinkedIn bridge keeps the session cookies
  you pasted, which give full access to the account. Whoever runs this server could use them, the
  same way they can read your mail here.
- **Messages are readable on the server.** Bridged chats are stored unencrypted on the internal
  homeserver, which is not federated and talks to nothing but Rave and the bridges (in the Docker
  stack its network also has no way out to the internet); the bridges decrypt the
  networks' messages anyway. For your own Matrix account, Rave is one of your devices and holds
  its keys, sealed in your data directory. Settings → Chat says this before you connect.
- **Search index.** The chat search index is kept on the server like the mail index, so it holds
  the text of encrypted chats too. It is deleted when you disconnect a chat account (the whole
  index once none is left) and with the user.
- **Recently opened chats.** For each chat you open, Rave keeps the newest page it showed you
  (up to 60 messages, at most 512 KB a chat and 8 MB an account; chats not opened for 30 days are
  dropped) so the chat opens at once next time. It is kept in that account's Matrix store on the
  server, encrypted with the server's key like the account's keys, goes when you disconnect the
  account or the user is deleted, and is checked against removed messages and removed history
  each time it is shown. A message deleted by its sender (or by a disappearing-messages timer) is
  taken out of the kept page as soon as Rave hears of the deletion, and an edit replaces the
  kept text at once, whether or not the chat is open; with *Keep messages others delete* on, the
  kept copy shows instead, as in the chat. After Rave was stopped or lost the homeserver for a
  while, the homeserver sends only each chat's newest events: a deletion among the ones it
  skipped is known only once the chat has loaded again: until then the old page, marked *Updating…*, can still show the message. The
  chat list (each chat's last message) is also kept in the browser's storage with the rest of the offline cache, until you sign out.
- **Shared names.** On the internal homeserver everyone on the server sees the same names for the
  same WhatsApp or Signal person. By default those are the names people set themselves; Rave
  then shows each user their own Rave contact for a number. `CHAT_CONTACT_NAMES=true` uses the
  names saved in the phone's contacts instead: only for a server where each contact belongs to
  one user. A Rave contact's name stands in only for a ghost whose ID is that phone number
  (`@whatsapp_46701234567:…`): someone who merely calls themselves "+46 70 123 45 67" keeps that
  name, as do WhatsApp's hidden-number (LID), Signal, Telegram and Slack ghosts. For those, use
  **Link to contact…** (below).
- **Removing an account** in Settings → Chat signs the bridge out of that network. Unlink the
  device on the phone too if you want to be sure (WhatsApp, Signal: Linked devices).
- **The bridges' double-puppeting token** (what lets your phone's messages show as yours) can act
  as any Rave user's account on the internal homeserver (not as its admin account or the server's
  own user, which run the admin room). That is how mautrix bridges work, but it means a
  compromised bridge could read and write as every user's internal chat account: every bridge's
  configuration holds the token, so each bridge is trusted with every user's chat. Keep the
  bridges at the versions a Rave release pins and turn off the ones nobody uses.
- **Bridge administrators** (`CHAT_BRIDGE_ADMINS`) can run the bridges' admin commands, which
  affect other users' chats and sign-ins on that bridge, not only `delete-portal`.
- **Backups.** `./rave-stack backup` copies the chat volumes with the rest (see the
  [stack guide](../deploy/stack/README.md#backup-and-restore)), and `rave-admin backup` the chat
  data on the LXC install ([LXC guide](../deploy/lxc/README.md#backups)). A per-user export holds the user's
  chat store sealed with this server's key: it cannot be moved to another server with its chat.

- **Shared task boards** are Matrix rooms too ([tasks](tasks.md#shared-boards)). They are left
  out of the chat list, notifications, unread counts, webhooks and chat search; they show only in
  Tasks. Their cards are room state, which is not end-to-end encrypted. Board rooms don't show in
  Chat; find them under Tasks. While you have a board invitation, a line at the top of the chat
  list says so, with *Open in Tasks* (and × to hide it for that invitation).

## Known issues

These networks are marked *Beta* in Settings → Chat, with a link to their issue, until the issue
is closed:

| Network | Issue |
| --- | --- |
| Google Messages | Sign-in can drop, and you have to sign in again (upstream, mautrix-gmessages): [#103](https://github.com/henrikekblad/rave/issues/103) |
| Messenger, Instagram | Encrypted Messenger chats need mautrix-meta v0.2612.0: [#43](https://github.com/henrikekblad/rave/issues/43) |

## Known limits

- Only the Docker stack, the LXC install and the all-in-one image (Unraid, TrueNAS, Synology) run
  the internal homeserver and the bridges. CasaOS and Umbrel can connect only users' own Matrix
  accounts.
- Own Matrix accounts need a homeserver with simplified sliding sync (matrix.org has it; Rave
  says when a server does not). "Sign in with your server" needs Rave on https; over plain http
  only a code or a password is offered.
- At most 20 chat accounts run per server (`MATRIX_MAX_CLIENTS`); a user's internal account and
  own Matrix account count as two.
- No calls or presence (online, last seen) on any network.
- The first message in a chat that was just created may come without a push notification.
- If more than 5 chats (or over half of them) disappear from the server at once, Rave takes it as
  a server error and removes none of them from the list.
- Pictures and files are held whole in the server's memory while they are served.
- History depends on the network: WhatsApp sends about three months from the phone; Signal's
  history transfer is untested; the others bring up to `CHAT_BACKFILL_MESSAGES` per chat
  ([History](#history)).
- Discord is not included.
- Going back to Rave 0.11.x after upgrading is not possible (the user databases have newer
  migrations).
