# Rave architecture

Rave is a self-hosted application for mail, calendars, contacts, tasks and chat.
One Rust server serves the static Next.js web app, the HTTP API and the WebSocket
endpoint. The browser, installed PWA and Android app use that same server.

```mermaid
flowchart LR
    Clients["Browser / PWA / Android shell"]
    Proxy["HTTPS reverse proxy<br/>Caddy or your own"]
    Rave["Rave · Axum<br/>Static web app, API, WebSocket, workers<br/>Attachment text and OCR built in"]
    Mail["Primary IMAP mailbox<br/>Bundled Dovecot or existing server"]
    Providers["Connected mail accounts"]
    SMTP["SMTP submission server<br/>Default, connected account or custom"]
    Data["Rave data directory<br/>SQLite, Tantivy and Files"]
    subgraph Optional["Optional integrations"]
        Groupware["Calendar, contacts, tasks<br/>CalDAV and CardDAV servers<br/>Google Calendar, People, Tasks and Drive APIs via OAuth"]
        WebPush["Browser / PWA"]
        Relay["Push relay"]
        Android["Android app"]
        Editors["Document editors<br/>rave-office, own origin"]
        Converter["Office converter<br/>rave-office, previews"]
        Matrix["Matrix homeserver"]
        Bridges["Chat bridges<br/>mautrix"]
        Matrix --- Bridges
    end
    Clients <-->|HTTPS / WSS| Proxy
    Proxy <--> Rave
    Clients <-->|Direct HTTP for local access| Rave
    Rave <-->|IMAP| Mail
    Rave <-->|IMAP fetch| Providers
    Rave -->|SMTP submission| SMTP
    Rave --- Data
    Rave <-->|Sync| Groupware
    Rave -->|Web Push| WebPush
    Rave -->|Notifications| Relay
    Relay -->|FCM| Android
    Clients -->|HTTPS| Editors
    Rave -->|Office previews| Converter
    Rave <-->|Matrix client API| Matrix
    Bridges <--> Networks["Chat networks<br/>WhatsApp, Signal, …"]
```

A reverse proxy such as Caddy (optional in the Docker stack and the LXC install)
can terminate HTTPS and forward web traffic to Rave. With bundled Dovecot, the
mailbox lives in Maildir. With an existing mail server, that server owns the
mailbox. Office previews come from the rave-office converter: a container of
its own in the Docker stack, built into the all-in-one image and the LXC
install.

## How mail reaches the client

The web app calls Rave's HTTP API. Rave serves message headers, list previews
and cached bodies from per-user SQLite databases. Opening a message whose body
is missing from the cache triggers an IMAP fetch from the primary mailbox.

Mailbox workers use IMAP IDLE and, where supported, NOTIFY to learn about changes.
Periodic checks cover servers or folders without those signals. Rave syncs the
mailbox and sends WebSocket events so the browser can refresh its view. If the
WebSocket is unavailable, the browser polls the API.

## Further reading

- [Deployment and storage](architecture-deployment.md)
- [Docker stack guide and service-level diagram](../deploy/stack/README.md)
- [Body caching and search rebuilds](body-cache.md) and [attachment search](search.md)
- [Mail server capabilities](mail-server.md) and [connected accounts and sending](other-accounts.md)
- [Android notifications](android.md), [calendar and contacts](calendar.md), and [chat architecture](chat.md#how-it-works)
