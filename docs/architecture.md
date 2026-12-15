# Rave architecture

Rave is a self-hosted application for mail, calendars, contacts, tasks and chat.
One Rust server serves the static Next.js web app, the HTTP API and the WebSocket
endpoint. The browser, installed PWA and Android app use that same server.

```mermaid
flowchart LR
    Clients["Browser / PWA / Android shell"]
    Proxy["HTTPS reverse proxy"]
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
        Tika["Apache Tika<br/>Older formats"]
        Editors["Document editors<br/>rave-office, own origin"]
        Converter["Office converter<br/>rave-office"]
        Office["Gotenberg<br/>Spreadsheet previews"]
        Matrix["Matrix homeserver"]
        Bridges["Chat bridges"]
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
    Rave -->|Older formats| Tika
    Rave -->|Office previews| Converter
    Rave -->|Spreadsheet previews| Office
    Rave <-->|Matrix client API| Matrix
```

A reverse proxy such as Caddy can terminate HTTPS and forward web traffic to
Rave. With bundled Dovecot, the mailbox lives in Maildir. With an existing mail
server, that server owns the mailbox.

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
- [Body caching and search rebuilds](body-cache.md) and [attachment search](attachment-search.md)
- [Mail server capabilities](mail-server.md) and [connected accounts and sending](other-accounts.md)
- [Android notifications](android.md), [calendar and contacts](calendar.md), and [chat architecture](chat.md#how-it-works)
