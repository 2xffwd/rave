# Porting to community-scripts.org

`proxmox-rave.sh` and `install.sh` are written so they can later become a
[community-scripts ProxmoxVE](https://github.com/community-scripts/ProxmoxVE) entry. Their
framework splits a script in three files; this is what goes where.

## `ct/rave.sh` (runs on the host) ← `proxmox-rave.sh`

| Here | There |
|---|---|
| `header_info`, colours, `msg_info`/`msg_ok`/`msg_error` | Provided by `build.func` (`header_info "$APP"`, `variables`, `color`, `catch_errors`). Drop ours. |
| Defaults: 2 cores, 2048 MB (3072 with OCR), 16 GB, Debian 13, unprivileged | `var_cpu="2"`, `var_ram="2048"`, `var_disk="16"`, `var_os="debian"`, `var_version="13"`, `var_unprivileged="1"`, `var_tags="mail"`. |
| Default/advanced mode, CT ID from `pvesh get /cluster/nextid`, storage, bridge, DHCP/static, VLAN, password, SSH key | `start` + `build_container` (their whiptail dialogs do all of it). |
| `--features nesting=1` | Their default for unprivileged containers (`var_nesting`). Keep it: the systemd sandboxing in our units needs mount namespaces. |
| Template via `pveam`, `pct create`, `pct start`, wait for network | `build_container`. |
| Pushing and running `install.sh` with the answers | `build_container` runs `install/rave-install.sh` inside; the Rave questions (domain, HTTPS mode, OCR, IMAPS, admin) have to become `whiptail` prompts in the install script or defaults plus a note, since their install scripts run without our environment file. |
| Closing text with the URL | `description` and the final `msg_ok`/`echo` block with `${IP}:3001`. |
| `rave-admin update` | `update_script()`: check `/opt/rave/current` exists, then `rave-admin update` (it already compares versions, verifies SHA256SUMS, backs up the databases and rolls back on a failed start). |

## `install/rave-install.sh` (runs in the container) ← `install.sh`

| Here | There |
|---|---|
| Root/OS checks, `apt-get update` | `setting_up_container`, `network_check`, `update_os`. |
| Package installation | `$STD apt-get install -y ...` (the same package list). |
| Downloading and checking the release tarball (`rave-admin update --install-only`) | `fetch_and_deploy_gh_release "rave" "henrikekblad/rave" "prebuild" "latest" "/opt/rave/<version>" "rave_*_linux_amd64.tar.gz"`, but it does not check `SHA256SUMS` and has no `current`/`previous` links. Keeping `rave-admin update` is simpler and keeps the checksum check and rollback; their reviewers may ask for the helper. They record the version in `~/.rave` (`check_for_gh_release`); `rave-admin` reads it from `/opt/rave/current`. |
| Tika (optional, `RAVE_TIKA=1`; off by default since 0.18): `rave-admin tika setup` downloads the jar with a pinned SHA-512 and writes its config and unit | Leave it out of the install script, as chat: Rave 0.18 and later reads attachment text itself. A note in `rave.json` (`rave-admin tika install` for xlsb and Word/Excel 95 files) is enough. |
| Writing `dovecot.conf`, `rave.env`, the units | Unchanged (heredocs). Their style puts each step between `msg_info`/`msg_ok`. |
| `rave-admin` (separate file) | Must be written by the install script (a heredoc) or downloaded from this repository; they do not ship extra files. |
| Chat (`RAVE_CHAT`, `rave-admin chat enable`) | Leave it out of the install script: it downloads more release binaries (Continuwuity, mautrix bridges, yq; SHA-256 pinned in `rave-admin`) and the stack's `chat/*.sh` from this repository's tag. A note in `rave.json` (`rave-admin chat enable` for WhatsApp, Signal ...) is enough; `update_script()` keeps it current through `rave-admin update`. |
| Summary | `motd_ssh`, `customize`, `cleanup_lxc` at the end. |

## `frontend/public/json/rave.json`

```json
{
  "name": "Rave",
  "slug": "rave",
  "categories": [12],
  "date_created": "YYYY-MM-DD",
  "type": "ct",
  "updateable": true,
  "privileged": false,
  "interface_port": 3001,
  "documentation": "https://github.com/henrikekblad/rave/blob/main/docs/proxmox.md",
  "website": "https://rave.sensnology.se",
  "logo": "<a square logo URL>",
  "config_path": "/etc/rave/rave.env",
  "description": "Self-hosted webmail that collects the mail of your other accounts in one mailbox, with search inside attachments.",
  "install_methods": [
    {
      "type": "default",
      "script": "ct/rave.sh",
      "resources": { "cpu": 2, "ram": 2048, "hdd": 16, "os": "debian", "version": "13" }
    }
  ],
  "default_credentials": { "username": null, "password": null },
  "notes": [
    { "text": "Add users with: rave-admin adduser you@example.com", "type": "info" },
    { "text": "Needs HTTPS for use from other devices: a reverse proxy, or RAVE_HTTPS=caddy.", "type": "warning" }
  ]
}
```

(Check the category number and the current schema against their repository when porting.)

## Things their review will look at

- Only Debian packages plus one download: the Rave release (SHA-256 checked). Tika, if an
  administrator adds it, is a jar with a pinned SHA-512 and Debian's Java. Chat, if an administrator turns it on later, adds pinned release binaries
  from Continuwuity's Forgejo and the mautrix and yq GitHub releases, and Debian's `ffmpeg`.
- Nothing listens publicly except Rave (and Caddy/IMAPS when chosen).
- `nesting=1`, no `keyctl`, unprivileged.
