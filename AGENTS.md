# Notes for AI coding agents (and the people driving them)

Rave is a self-hosted webmail: a Rust server (Axum, Tokio, async-imap, Lettre, Tantivy, SQLite)
that also serves a Next.js 16 / React 19 web app built as a static export, plus an Android app in
`android/`. Start with [docs/development.md](docs/development.md); this file adds what an agent
tends to get wrong.

## Build and check

```bash
cd backend && cargo test && cargo clippy --all-targets -- -D warnings
cd frontend && bun install && bunx vitest run && bun run lint && bunx tsc --noEmit
```

Run both before you say a change is done. A change to the API or to shared behaviour usually needs
a test on both sides.

## Rules

- **Check the documentation a change affects** (docs/, READMEs, examples, diagrams) and update it
  in the same change.
- **Do not run `cargo fmt` or rustfmt on the tree.** The code is not rustfmt-formatted; a
  reformat buries the real change in thousands of lines. Match the style around your edit.
- **No AI attribution** in commits or pull requests: no `Co-Authored-By:` trailers for AI tools,
  no "Generated with …" lines. You (the human) own what you send.
- **Commit messages:** English, one line that says what changed for the user and why, in the
  repo's style (see `git log`), e.g. `Forward as attachment: 7bit also for messages with base64 parts`.
  An area prefix (`Backend:`, `Roadmap:`, `docs:`) is fine for non-feature changes.
- **Test data and docs use generic names only:** `alice`, `bob`, `example.com`, `mail.example.com`.
  Never real people, addresses, domains or hostnames, not even your own.
- **Every user-visible string is translated**, in all 11 files in `frontend/src/messages/`
  (`en.json` is the source). A missing key fails `tsc`. Write the other languages as well as you
  can; native speakers fix them later. See [docs/translating.md](docs/translating.md).
- **Database changes are new migrations** in `backend/migrations/` (`V<next>__what.sql`, refinery).
  Never edit a migration that has shipped. Each user has their own SQLite database.
- **Outbound HTTP to hosts from untrusted input** (mail content, user-entered servers) goes through
  `net_guard::guarded_client` so the server cannot be used to reach the LAN (SSRF).
- **Never log secrets:** passwords, tokens, keys, message bodies. Errors may say *what* failed,
  not with which credential.
- **Mail HTML and anything from a remote server is hostile.** Keep sanitizing, the CSP and the
  image/link proxies in the path; don't add `dangerouslySetInnerHTML` without the sanitizer.
- **State-changing API calls** use the existing auth and CSRF pattern in `backend/src/routes`
  (session cookie plus `X-Requested-With`); copy a neighbouring route rather than inventing one.
- **User-facing changes get a line in [CHANGELOG.md](CHANGELOG.md)** under `[Unreleased]`, written
  for users (what they will notice), not for developers. Update the matching page in `docs/` when
  behaviour or settings change.
- **Keep pull requests to one topic.** For anything larger than a fix, agree on the approach in
  [Discussions](https://github.com/henrikekblad/rave/discussions) (Ideas) first. Stacked PRs are
  fine; say which one goes first.
- **Don't add dependencies casually.** A new crate or npm package needs a reason in the PR; prefer
  what the project already uses.

## Where things are

| Path | What |
|---|---|
| `backend/src/routes/` | HTTP API, one file per area |
| `backend/src/imap/`, `smtp/`, `fetch/` | Mail server access, sending, fetching other accounts |
| `backend/src/db/`, `backend/migrations/` | Per-user SQLite and its migrations |
| `backend/src/search/` | Tantivy index; attachment text read in-process (`builtin/`), optional Apache Tika |
| `backend/src/ocr/` | Built-in OCR (Tesseract in a worker process, feature `ocr`) for attachments |
| `backend/src/realtime/` | WebSocket events and background sync |
| `frontend/src/app`, `components`, `hooks`, `lib` | Web app |
| `frontend/src/messages/` | Translations |
| `deploy/` | Docker stack, all-in-one image, app-store packages, LXC installer |
| `docs/` | User and admin documentation |
