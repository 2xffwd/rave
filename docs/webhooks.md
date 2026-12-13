# Webhooks

A webhook lets Rave tell a service of yours (Home Assistant, n8n, Node-RED, your own script, an
agent runner) that something happened: new mail in your inbox (or other folders you choose), a new chat message, or a task added,
changed, done or deleted. Rave sends an HTTP `POST` with a small JSON body to an address you
choose, signed with a secret only you and Rave know.

For mail and chat the body says **who, where and when, never the content**: no message text, no
attachments, no chat text. Task events carry the task's title, list, column, due date and
assignees, and its notes only if you tick that for the hook ([Task events](#task-events)). A receiver that should read the message fetches it through the [MCP server](mcp.md)
with its own agent token, which you give only the scopes it needs. The example in
[`contrib/webhook-mcp-mail`](../contrib/webhook-mcp-mail/) does exactly that: it receives the
hook, reads the message over MCP and posts a short summary to a chat room.

Webhooks are per user. Each user sets up their own (up to five) under **Settings → Webhooks**;
there are no server-wide hooks.

## Setting one up

1. Open **Settings → Webhooks** and click **New webhook**.
2. Give it a name and the address to send to (`https://…`). Rave does not follow redirects, so
   give the final address.
3. Tick the events (see [Events](#events)). For new mail, choose which folders: the inbox (the
   default), all folders, or folders you pick ([Which folders](#which-folders)). For chat, choose
   which messages: those that would notify you (your notification settings), direct messages and
   mentions, or all; and from which chat account. For tasks, choose whether the task's notes go
   along (off by default).
4. Rave asks for your password (and second factor, if you have one), then shows the **secret**
   once. Copy it into the receiver. Rave keeps it encrypted and never shows it again; if it is
   lost, make a new one (**New secret**).
5. Click **Test**: Rave sends a `webhook.test` event at once and shows the answer.

Adding a hook, changing its address, adding events, mail folders or chat accounts, widening the
chat filter, sending task notes, turning a hook back on and making a new secret all ask for the
password again. Renaming,
narrowing, turning off and deleting do not.

**Deliveries** shows the last attempts (status, time taken, error) and recent events, with
**Send again** for one that failed or was dropped.

## Events

| Event | When |
|-------|------|
| `message.received` | New mail arrives in your inbox (including mail Rave fetched from another account into it), or in another folder the hook covers ([Which folders](#which-folders)): mail a filter files there, or that Rave fetches into it. Mail you move yourself gives no event. |
| `chat.message.received` | A new chat message from someone else (chat must be on). Filtered by the hook's chat setting: `notify` (what would notify you), `direct_or_mention` or `all`; and by account: `main` (this server's chat account and its bridges) and/or `external` (your own Matrix account). |
| `task.created` | A task was added to one of your lists (Rave's own, CalDAV, Google Tasks) or to a shared board you are on, by you or by another member of the board. |
| `task.updated` | A task changed: title, notes, due date, priority, column or place in it, assignees, labels, milestone, links to other cards, done or not, archived. `changes` says which. |
| `task.completed` | A task was marked done (on a board: moved to *Done*). A hook without `task.completed` gets it as `task.updated`. |
| `task.deleted` | A task was deleted. |
| `task.many_changed` | Not picked: sent instead of single task events when many come at once ([Many changes at once](#many-changes-at-once)), to any hook with a task event. |
| `webhook.test` | Only from the **Test** button. |

A hook only announces mail that arrives after it was made. Rave notes the newest message in your
inbox when you add the hook, when you turn it back on and when you add `message.received` to it;
mail at or below that mark never gives an event, even if Rave first sees it later. The first time
Rave loads your inbox, and when the server rebuilds it (a new UIDVALIDITY), Rave sets a new mark
and sends nothing.

When more than 100 new messages arrive at once (an import, a first sync), Rave sends no events for
them and writes one line in the delivery log instead (per folder).

### Which folders

Each hook chooses which folders `message.received` covers:

| Choice | Covers |
|--------|--------|
| **Inbox only** (default; `"mail_folders": "inbox"`) | The inbox, as before. |
| **All folders** (`"all"`) | The inbox and every other folder except **Sent**, **Drafts**, **Trash** and **Spam** (by the server's special-use flags, else by the usual names), Gmail's virtual folders (*All Mail*, *Starred*, *Important*), an *Outbox* or *Templates* folder, and Rave's *Snoozed* folder. |
| **Folders I pick** (`"picked"`, the IMAP names in `mail_folder_list`) | Exactly those, the inbox only if picked. Sent, Drafts, Trash and Spam can be picked too. |

In another folder than the inbox, an event means **new mail landed there**:

- mail a filter files there: the server's Sieve filters, or one of Rave's own rules that moves it
  out of the inbox (it then gives no inbox event, only this one);
- mail Rave fetches from another account into that folder (its *Deliver to folder*, or Spam).

No event for:

- mail **you move** there: in Rave (the app, an agent through MCP, a bulk move, a snooze), or with
  another mail program (Rave sees it leave its old folder, or finds it still in its old folder);
- a copy of mail that is in another folder too (a Gmail label on inbox mail gives one event,
  for whichever folder Rave sees it in first); Gmail's *All Mail* does not count as that other
  folder;
- mail that arrived (the server's arrival time) before the hook covered the folder: when it was
  made, turned on, given `message.received`, or given more folders. A folder Rave loads for the
  first time sends nothing either;
- imported, muted or snoozed mail, as in the inbox.

A hook that covers more than the inbox gets **one event per message** (by its Message-ID), whatever
folder it shows up in and if it moves on later. `folder` in the body says where it was seen;
read the message there with the MCP tools. A picked folder that is renamed or deleted stays in
the list (no events) until you untick it.

Other folders are checked when Rave syncs your mailbox: at once on servers with IMAP NOTIFY,
otherwise within about 30 seconds.

New mail is seen while Rave watches your inbox in the background, which it does while it keeps
your mail login (see `BACKGROUND_WATCH` in [configuration](configuration.md)). A user with a mail
webhook stays watched. If the page warns that Rave is not watching your inbox, sign in again.

## The request

```http
POST /your/path HTTP/1.1
Content-Type: application/json
User-Agent: Rave-Webhook/0.13.0
X-Rave-Event: message.received
X-Rave-Delivery: 9b1d4c7e2f0a48d6b3e5a1c8f7d2e604
X-Rave-Attempt: 1
X-Rave-Timestamp: 1797000000
X-Rave-Signature: sha256=5c0f…
```

| Header | Meaning |
|--------|---------|
| `X-Rave-Event` | The event type, as in the body. |
| `X-Rave-Delivery` | This delivery's id: the same on every retry of the event to this hook, so use it to drop duplicates. (`id` in the body is the event's id, the same for all your hooks that get it.) |
| `X-Rave-Attempt` | 1 for the first try, then 2, 3, … |
| `X-Rave-Timestamp` | Unix seconds when this attempt was signed. |
| `X-Rave-Signature` | `sha256=` and the hex HMAC-SHA256 of `<timestamp>.<body>` with the secret. |
| `X-Rave-Signature-Previous` | For 24 hours after **New secret**: the same, signed with the old secret, so you can switch the receiver without missing events. |

### `message.received`

```json
{
  "event": "message.received",
  "id": "3f6a9c1e8b2d4f70a5c3e9b1d7f2a684",
  "sent_at": "2027-01-11T09:20:00Z",
  "login": "anna@example.com",
  "folder": "INBOX",
  "uid": 4711,
  "uid_validity": 1700000000,
  "message_id": "<abc123@mail.example.org>",
  "subject": "Quarterly numbers",
  "from_name": "Bob Example",
  "from_address": "bob@example.org",
  "date_epoch": 1797000000,
  "size": 48213,
  "has_attachments": true,
  "account": null,
  "hook": "wh_8f2c1aQx7z"
}
```

`folder` is the folder the mail arrived in (`INBOX`, or another folder the hook covers, as its
IMAP name). `folder` and `uid` are what the MCP tools `get_message`, `get_thread`, `add_tags` and the like
take. `uid_validity` changes only if the mail server renumbers the folder; check it if you store
UIDs. `subject` is cut at 300 characters. `account` is the address of the other account the mail
was fetched from, or `null` for your own mailbox. `hook` is the hook's id.

### `chat.message.received`

```json
{
  "event": "chat.message.received",
  "id": "c2e8a4f6b0d1937e5a8c2f4b6d0e1a39",
  "sent_at": "2027-01-11T09:21:04Z",
  "login": "anna@example.com",
  "account": "main",
  "room": "!AbCdEfGh:chat.example.com",
  "room_name": "Book club",
  "network": "signal",
  "direct": false,
  "encrypted": true,
  "event_id": "$Qw3rTy…",
  "sender": "@signal_1234:chat.example.com",
  "sender_name": "Bob Example",
  "msgtype": "m.text",
  "has_attachment": false,
  "mention": true,
  "reply_to_own": false,
  "thread": null,
  "reply_to": null,
  "notify": true,
  "ts": 1797000064000,
  "hook": "wh_8f2c1aQx7z"
}
```

Never the text, formatted body or file name. Read the message with `chat_read_messages` (scope
`chat.read`). `ts` is the message's time in milliseconds.

### Task events

```json
{
  "event": "task.updated",
  "id": "8d1f0c2a6b4e4f19a7c3d5e9b1f2a6c4",
  "sent_at": "2027-01-11T09:30:02Z",
  "login": "anna@example.com",
  "by": "@bob:chat.example.com",
  "changed_at": "2027-01-11T09:29:59Z",
  "list": { "id": 12, "name": "Garden", "kind": "matrix", "room": "!GaRdEn:chat.example.com" },
  "task": {
    "id": "5b0f6e2c-3a1d-4c8e-9f27-6d4b1a0e8c35",
    "title": "Plant the bulbs",
    "column": { "id": "doing", "name": "In progress", "role": "in_progress" },
    "assignees": ["@anna:chat.example.com"],
    "labels": ["Outdoor"],
    "milestone": "Spring",
    "links": [{ "type": "blocked_by", "card": 12 }],
    "due": "2027-01-15",
    "due_all_day": true,
    "priority": 0,
    "completed": false,
    "archived": false,
    "path": "#/tasks/12/5b0f6e2c-3a1d-4c8e-9f27-6d4b1a0e8c35",
    "url": "https://mail.example.com/#/tasks/12/5b0f6e2c-3a1d-4c8e-9f27-6d4b1a0e8c35"
  },
  "changes": ["column", "assignees"],
  "previous": {
    "column": { "id": "todo", "name": "To do", "role": "todo" },
    "assignees": []
  },
  "hook": "wh_8f2c1aQx7z"
}
```

- **`by`**: who made the change. `"me"` for you (in Rave, the app or an agent with your token),
  a Matrix ID for another member of a shared board, `"sync"` for a change another app made in a
  CalDAV or Google Tasks list (seen at Rave's next sync), or `null` when Rave cannot tell (a
  change found when Rave read a whole board again after missing some of it).
- **`list`**: `kind` is `local` (Rave's own), `caldav`, `google` or `matrix` (a shared board, with
  its `room`).
- **`task.column`**: the board column the task is in, also when the list is shown as a list
  (`null` for a done task on a board without a *Done* column). A column named after its role has
  the role's English name. `assignees` are Matrix IDs on a shared board and `"me"` (or nothing)
  elsewhere. `labels` and `milestone` are the names the list gives them now ([labels and
  milestones](tasks.md#labels-milestones-and-numbers); `[]` and `null` when it has none). `links`
  are the [links to other cards](tasks.md#links-between-cards) the task holds, by the other card's
  number (`type`: `blocked_by`, `blocks` or `related`); a link is held by one of its two cards
  (*A blocks B* by B, as *B is blocked by A*), and only that card's event reports it. `due`
  is a date (`due_all_day`), or a date and time as stored (`…Z` for UTC, otherwise in the task's
  own time zone). `priority`: 0 none, 1 highest … 9 lowest.
- **`task.notes`**: only when the hook has **Include the task's notes** on (at most 8000
  characters; also in `previous` when they changed). Off by default, like chat text, which is
  never sent.
- **`changes`** (updates): what changed, from `title`, `notes`, `due`, `priority`, `column`,
  `position` (moved within its column), `assignees`, `labels`, `milestone`, `links`, `completed`,
  `archived`, `list`; renaming a label or milestone is no change of its tasks. Several
  changes made close together come as one event with all of them. **`previous`** has the earlier
  values of what changed (not `position`; `notes` only with the notes option). Empty for
  `task.created` and `task.deleted`.
- **`path`** opens the task in Rave (`#/tasks/<list>/<task>`; a deleted task's list). **`url`** is
  the same on the address where you set up the hook (the page tells Rave when you save it), or
  `null` for a hook saved before task events existed: save it once to fill it in.
- A task moved to another list is a `task.deleted` in the old list and a `task.created` in the new
  one (with a new `id`).
- Read more, or change the task, through the [MCP server](mcp.md) (`list_tasks`, `update_task`,
  `claim_task`) with a token that has `tasks.read` (and `tasks.write`). A hook linked to an agent
  token needs `tasks.read` for task events.

#### When task events are sent

Rave notes each change as it is saved and sends the events once your tasks have been quiet for
**2 seconds** (at most **10 seconds** after the first change), comparing each task with how it was
before: a card drawn, moved and assigned in one go is one event, and a change undone in that time
is none. Changes from other board members are sent when Rave sees them in the room, changes in
CalDAV and Google lists at Rave's next sync of the list.

No task events at all for:

- a list or board being loaded the first time: an account's lists when Tasks is turned on or a
  list is switched on, a shared board you join or create (its first full read);
- **Share…** of a list (the same tasks become the board's cards, or a copy of them);
- a whole list going away: deleting it, turning a list or an account's Tasks off, leaving a
  board, a list detached from an account that went away.

#### Many changes at once

- A batch with **more than 20 events** for a hook (a board read again after a long time offline,
  a sync bringing a list another app rewrote, a bulk change by an agent) goes as **one**
  `task.many_changed` instead.
- A hook gets at most **60 task events a minute** (a summary counts as one). What comes beyond
  that in the minute is counted and sent as one `task.many_changed` when the minute is over.

```json
{
  "event": "task.many_changed",
  "id": "…",
  "sent_at": "2027-01-11T09:31:00Z",
  "login": "anna@example.com",
  "reason": "burst",
  "count": 412,
  "events": { "task.created": 400, "task.updated": 12 },
  "lists": [
    { "id": 12, "name": "Garden", "kind": "matrix", "count": 412,
      "path": "#/tasks/12", "url": "https://mail.example.com/#/tasks/12" }
  ],
  "more_lists": false,
  "from": "2027-01-11T09:30:41Z",
  "until": "2027-01-11T09:30:58Z",
  "hook": "wh_8f2c1aQx7z"
}
```

`reason` is `burst` (one big batch) or `rate` (over the minute's cap). It names no task: read
the lists through MCP if you need to know what changed. At most 20 lists are named
(`more_lists`: there were more). The minute's count is kept in memory, so a restart starts a new
minute and a summary not yet sent is lost.

#### Home Assistant

Home Assistant cannot check the signature (see [Checking the signature](#checking-the-signature)):
use a long random webhook id, `local_only: true`, and let the server reach it with
`WEBHOOK_ALLOWED_PRIVATE_HOSTS=homeassistant.internal:8123`. In Rave, the hook's address is
`http://homeassistant.internal:8123/api/webhook/<the id>`, with the task events you want.

Tell your phone when someone else gives you a card on a shared board:

```yaml
- alias: "Rave: a card was given to me"
  triggers:
    - trigger: webhook
      webhook_id: "rave-tasks-7Qm2x9LrT4vB8nKc"
      allowed_methods: [POST]
      local_only: true
  conditions:
    - condition: template
      value_template: >
        {{ trigger.json.event in ['task.created', 'task.updated']
           and trigger.json.by not in ['me', none]
           and '@anna:chat.example.com' in trigger.json.task.assignees
           and (trigger.json.event == 'task.created'
                or ('assignees' in trigger.json.changes
                    and '@anna:chat.example.com' not in trigger.json.previous.assignees)) }}
  actions:
    - action: notify.mobile_app_annas_phone
      data:
        title: "New card on {{ trigger.json.list.name }}"
        message: "{{ trigger.json.task.title }}"
        data:
          clickAction: "{{ trigger.json.task.url }}"
```

Flash the hall light when a card of the *Chores* board is done, by anyone:

```yaml
- alias: "Rave: a chore is done"
  triggers:
    - trigger: webhook
      webhook_id: "rave-tasks-7Qm2x9LrT4vB8nKc"
      allowed_methods: [POST]
      local_only: true
  conditions:
    - "{{ trigger.json.event == 'task.completed' and trigger.json.list.name == 'Chores' }}"
  actions:
    - action: light.turn_on
      target: { entity_id: light.hall }
      data: { flash: short }
```

One hook can feed several automations: each one's conditions pick the events it is about. When a
`task.many_changed` comes, refresh whatever you show from MCP rather than acting on each task.

### `webhook.test`

```json
{ "event": "webhook.test", "id": "…", "sent_at": "…", "login": "anna@example.com", "hook": "wh_8f2c1aQx7z" }
```

## Checking the signature

Always check it, on the **raw body** as received (before any JSON parsing), and refuse a timestamp
more than **300 seconds** from your clock: that stops someone who saw one request from sending it
again later. Compare in constant time.

**Python**

```python
import hashlib, hmac, time

def verify(secret: str, headers, body: bytes, window: int = 300) -> bool:
    ts = headers.get("X-Rave-Timestamp", "")
    if not ts.isdigit() or abs(time.time() - int(ts)) > window:
        return False
    mac = hmac.new(secret.encode(), ts.encode() + b"." + body, hashlib.sha256).hexdigest()
    expected = "sha256=" + mac
    return any(
        hmac.compare_digest(expected, headers.get(h, ""))
        for h in ("X-Rave-Signature", "X-Rave-Signature-Previous")
    )
```

(Checking `X-Rave-Signature-Previous` as well is only needed while you switch to a new secret
with the old one still configured; most receivers check `X-Rave-Signature` alone.)

**Node.js**

```js
const crypto = require("crypto");

function verify(secret, headers, rawBody, windowSecs = 300) {
  const ts = headers["x-rave-timestamp"];
  if (!/^\d+$/.test(ts || "") || Math.abs(Date.now() / 1000 - Number(ts)) > windowSecs) return false;
  const mac = crypto.createHmac("sha256", secret).update(`${ts}.`).update(rawBody).digest("hex");
  const a = Buffer.from(`sha256=${mac}`);
  const b = Buffer.from(headers["x-rave-signature"] || "");
  return a.length === b.length && crypto.timingSafeEqual(a, b);
}
```

With Express, take the body with `express.raw({ type: "application/json" })` so `rawBody` is the
bytes Rave signed.

**Go**

```go
func verify(secret string, r *http.Request, body []byte) bool {
	ts := r.Header.Get("X-Rave-Timestamp")
	n, err := strconv.ParseInt(ts, 10, 64)
	if err != nil || math.Abs(float64(time.Now().Unix()-n)) > 300 {
		return false
	}
	m := hmac.New(sha256.New, []byte(secret))
	m.Write([]byte(ts + "."))
	m.Write(body)
	want := "sha256=" + hex.EncodeToString(m.Sum(nil))
	return hmac.Equal([]byte(want), []byte(r.Header.Get("X-Rave-Signature")))
}
```

**Home Assistant**: its webhook trigger cannot check a signature. Use a long random webhook id,
keep `local_only: true` when Rave is on the same network, and treat the event only as a nudge
(e.g. turn on a light), or put a small receiver like the contrib example in front of it.

## Answering, retries and turning off

Answer with any `2xx` within 15 seconds; Rave reads at most 4 KiB of the answer and ignores it.
Do the real work after answering, or in the background.

| Answer | What Rave does |
|--------|----------------|
| `2xx` | Delivered. |
| `408`, `425`, `429`, `5xx`, timeout, connection or TLS error | Tries again after 30 s, 2 min, 10 min, 30 min, 1 h, 3 h, 6 h and 12 h (±20 %). A `Retry-After` on `429` and `503` is followed, up to an hour. |
| `410 Gone` | Turns the hook off at once. |
| Other `4xx`, any `3xx` (redirects are not followed) | Gives up on that event after 3 attempts. |

- Events for one hook go out **one at a time, in order**; a hook that is failing holds back only
  its own events. An event not delivered within 24 hours is dropped.
- At most 1000 events wait per hook; beyond that the oldest waiting ones are dropped.
- After **10 failures in a row with no success for 24 hours** Rave turns the hook off and sends you
  a notice (Web Push, if you have it on). Turn it back on from Settings once the receiver works.
- Changing your password pauses all your hooks (`password_changed`): turn on again those you still
  want. An administrator resetting your account pauses them too.
- A hook linked to an agent token is turned off when that token is revoked or loses a scope the
  hook's events need.
- The log keeps 30 days (at most 500 attempts per hook).

## Security

- **Content never leaves in the hook.** Only headers of the mail (sender, subject, size) and the
  chat room and sender. Treat even that as personal data: send chat events only to a service you
  trust, since it learns who writes to you and when. Task events carry the task's title, list,
  column, due date and assignees (on a shared board, the members' Matrix IDs); its notes only
  when you turn that on for the hook.
- **The address must be public and https.** Rave refuses addresses that resolve to private,
  loopback, link-local or cloud metadata ranges, checks again at every connection (so DNS cannot
  be switched afterwards), and does not follow redirects. An administrator can allow some private
  hosts, e.g. Home Assistant on the LAN, with `WEBHOOK_ALLOWED_PRIVATE_HOSTS` (same format as
  `CALENDAR_ALLOWED_PRIVATE_HOSTS`); listed hosts may also use plain http. Link-local and metadata
  addresses stay refused even when listed.
- **Secrets and addresses are encrypted at rest**, with a key of their own (`webhook.key` in the
  data directory). The full address is never shown again after saving (only `scheme://host`), as
  it may hold a token.
- **Re-authentication** guards everything that sends more of your data somewhere new (see
  [Setting one up](#setting-one-up)). Changes are written to the activity log under
  Settings → AI agents → Activity.
- **Limits**: 5 hooks per user, 8 deliveries in flight on the server, one in flight per hook,
  15 s per attempt, one test every 5 seconds per hook.
- The hook is a nudge, not an authorization: a receiver that acts on mail should read it through
  MCP with a token limited to what it does, and treat the mail as untrusted input (it was written
  by someone else).

## For administrators

| Setting | Default | |
|---------|---------|---|
| `WEBHOOKS_ENABLED` | `true` | `false` turns webhooks off for everyone (the tab disappears, nothing is sent). Always off with `DEMO_MODE`. |
| `WEBHOOK_ALLOWED_PRIVATE_HOSTS` | empty | Private hosts hooks may reach, e.g. `homeassistant.internal:8123, 192.168.1.0/24`. |

See [configuration](configuration.md).
