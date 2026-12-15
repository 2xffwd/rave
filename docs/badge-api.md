# Badge API and app tokens

A user can make **app tokens** under My account → Security → App tokens: narrow tokens
(`rave_<id>_<secret>`) for programs of their own that can only read the unread count, so those
programs need no mail password. The token is shown once; Rave keeps only its SHA-256. With
`Authorization: Bearer <token>` (no cookies or session):

| Endpoint | Answer |
|---|---|
| `GET /api/badge` | `{"unread": 5, "mail": 3, "chat": 2}` |
| `GET /api/badge/stream` | Server-Sent Events: `event: unread` / `data: {"unread": 5, "mail": 3, "chat": 2}` on connect and on every change, a `:` keep-alive every 30 s |

`unread` is the count on Rave's app icon (and in push notifications): `mail`, unread mail in
subscribed folders except junk, trash, drafts and sent, plus `chat`, the unread chat messages the
Chat icon counts (without chats that are off, low priority, or on a network or login whose
notifications are off in Settings → Chat; 0 without chat). The stream sends a new count at once
after mail changes and about a second after chat changes, one count for a burst of messages;
a change to the chat notification settings shows with the next keep-alive. Tokens for AI agents (Settings → AI agents, [MCP](mcp.md)) are separate: they cannot read
the badge, and badge tokens cannot use MCP. A wrong or revoked token gets 401, too many failures from one address 429. Tokens are
revoked by the user, or when an administrator disables the user, resets their password or deletes
their data. While a client asks, Rave keeps the mailbox synced in the background (as for push
notifications; not with `BACKGROUND_WATCH=false`), so the count is fresh without a Rave window. Example: the Linux badge script in
[`contrib/linux-badge`](../contrib/linux-badge).

```bash
curl -H "Authorization: Bearer $TOKEN" https://mail.example.com/api/badge
curl -N -H "Authorization: Bearer $TOKEN" https://mail.example.com/api/badge/stream
```

