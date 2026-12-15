# Rave deployment and storage

[Architecture overview](architecture.md)

| Deployment | Services | Entry points |
| --- | --- | --- |
| Docker stack | Separate Rave and Dovecot containers. Optional Caddy, document editors and Office previews (rave-office), Gotenberg, chat services and, for older formats, Tika. | Rave binds to host loopback by default. Use your proxy or enable Caddy for HTTPS. Dovecot (and Tika, if added) stay on the internal network by default. Publishing IMAPS is opt-in. |
| Existing mail server | Rave runs independently and connects to the configured IMAP and SMTP services. Tika, for older formats, can run separately. | The root Compose file publishes Rave on loopback by default. Mail server exposure is managed separately. |
| Debian / Proxmox LXC | Rave and Dovecot run as services on the same Debian system. Tika, for older formats, is optional (`RAVE_TIKA=1`); installs from before 0.18 keep it. | Rave can sit behind an existing proxy or local Caddy. The local Dovecot service endpoints use loopback, with IMAPS available by opt-in. |
| All-in-one image | Rave, built-in Dovecot and, with chat on, the Matrix homeserver and bridges run in one container. The Office converter (rave-office's `rave-office-convert` with ArtCraft's tools) runs inside it on 127.0.0.1 for Word, Excel, PowerPoint, OpenDocument text and spreadsheet, and RTF previews; the `:full` tag adds every chat bridge. Tika and Gotenberg are separate optional services. The document editors are not in it. | The platform's port mapping or proxy controls web access. Publish the IMAPS port separately if needed. |

The bundled Dovecot is a mailbox store. The Docker stack ships without a
default SMTP service, so sending requires a connected account or a configured
outgoing server.

## Persistent data

- **Mailbox data.** Bundled Dovecot owns the Maildir. Docker Compose mounts it
  separately from Rave's data and keeps Dovecot authentication data in its own
  volume. The all-in-one image puts these under `/data/mail` and `/data/auth`.
  With an existing mail server, back up the mailbox on that server.
- **Rave data.** `DATA_DIR` holds server-wide state, per-user SQLite databases,
  search indexes and encryption keys for stored credentials. The all-in-one
  image sets it to `/data/rave`. Settings and keys are persistent application
  state. Cached message bodies and the Tantivy index can be repopulated from
  the mailbox. Reindexing uncached bodies requires
  [deep indexing](body-cache.md#the-search-index).
- **Files.** With `FILES_ENABLED`, each user's files, their versions and the
  trash are kept under `DATA_DIR/<user>/files/`. Unlike the caches, they exist
  nowhere else: back up `DATA_DIR` for them.
- **Chat data.** Rave stores its Matrix client sessions and keys. Where the
  internal homeserver and bridges are deployed, they keep their own state.
  In the Docker stack this includes separate Matrix and per-bridge volumes, in the all-in-one
  image `/data/chat`.

Use the backup procedure for the deployment to capture its persistent state
together. Backups can contain mail and the keys used to decrypt credentials.

- [Docker stack backup and restore](../deploy/stack/README.md#backup-and-restore)
- [Existing mail server setup and Rave data backups](getting-started.md#running-it)
- [Debian and Proxmox backups](../deploy/lxc/README.md#backups)
- [All-in-one setup and data folder](../deploy/aio/README.md#the-data-folder)
