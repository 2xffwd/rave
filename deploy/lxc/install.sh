#!/usr/bin/env bash
# Install Rave without Docker on Debian 13 (trixie): the same pieces as the
# Docker stack in deploy/stack, from Debian packages and the release tarball.
#
#   rave      the webmail, from the GitHub release (/opt/rave/<version>)
#   dovecot   the mail store (Debian's Dovecot 2.4): IMAP, LMTP, ManageSieve
#             and the doveadm HTTP API, on localhost only
#   tika      optional (RAVE_TIKA=1): Apache Tika server (Java), a second
#             reader of attachment text. Rave 0.18 and later reads PDF, Office
#             and OpenDocument files itself; Tika only adds xlsb and Word/Excel
#             95 files (rave-admin tika install|remove later)
#   rave-office  Office previews (RAVE_OFFICE=1, the default on new installs):
#             Rave's rave-office-convert with ArtCraft's command-line tools:
#             Word, Excel, PowerPoint, OpenDocument text and spreadsheet,
#             and RTF to PDF, on localhost (rave-admin office install|remove
#             later)
#   caddy     optional HTTPS with automatic certificates (Debian's package)
#
# Run it as root inside a fresh Debian 13 container or VM. It can be run again:
# it keeps users, mail, data and your own settings, and applies changed
# answers. Without a terminal it takes everything from the environment; in a
# terminal it asks for what is missing.
#
#   RAVE_DOMAIN=mail.example.com bash install.sh
#
# Settings (environment; a re-run remembers them in /etc/rave/install.conf):
#   RAVE_DOMAIN          host name in the browser (mail.example.com). Needed for
#                        RAVE_HTTPS=caddy|proxy; with none it defaults to this
#                        machine's address.
#   RAVE_HTTPS           caddy  HTTPS here with Caddy and Let's Encrypt (ports 80/443)
#                        proxy  your reverse proxy elsewhere forwards to port 3001 (default)
#                        none   plain http on the LAN, for a test only
#   RAVE_VERSION         release to install, e.g. 0.6.0 (default: the latest release)
#   RAVE_PORT            Rave's port (3001)
#   RAVE_TRUSTED_PROXIES addresses whose X-Forwarded-For Rave believes (proxy mode;
#                        default the private ranges)
#   RAVE_OCR             1: Debian's Tesseract language packages (Rave's 12
#                        interface languages and RAVE_OCR_LANGS) for Rave's
#                        OCR, and OCR in Tika (RAVE_TIKA=1) for releases before 0.18
#                        (default 0; Rave 0.18 and later read scans in its
#                        interface languages either way, with its own data)
#   RAVE_OCR_LANGS       Tesseract languages joined with '+' (swe+eng); other
#                        than swe+eng it also fixes Rave's OCR_LANGS
#   RAVE_IMAPS           1: IMAPS on port 993 for native mail apps (default 0)
#   RAVE_IMAPS_CERT, RAVE_IMAPS_KEY
#                        certificate and key for IMAPS (default: a self-signed one)
#   RAVE_ADMIN_USER      login (e-mail address) of a first user, made an administrator
#   RAVE_ADMIN_PASSWORD  their password (default: a random one, printed at the end)
#   RAVE_ADMIN_REQUIRE_2FA  true (default) or false
#   RAVE_TIKA            1: Apache Tika as well, for xlsb and Word 95
#                        attachments (Java, up to 1.5 GB of memory). Default 0
#                        on a new install: Rave 0.18 and later reads attachment
#                        text itself. A re-run keeps a Tika that is installed;
#                        RAVE_TIKA=0 then stops it (rave-admin tika remove
#                        also removes it and Java)
#   RAVE_OFFICE          1: previews of Word, Excel, PowerPoint, OpenDocument
#                        and RTF files (ArtCraft's tools, ~230 MB; Rave 0.19
#                        and later). Default 1 on a new install; a re-run keeps
#                        what is there. 0 stops it (rave-admin office remove also
#                        removes it)
#   RAVE_CHAT            chat with the internal homeserver and bridges:
#                        1 for WhatsApp and Signal, or the bridges, e.g.
#                        whatsapp,signal,slack (rave-admin chat enable; not
#                        remembered: later it is rave-admin chat enable|disable)
#   RAVE_RELEASE_BASE    where releases are downloaded from (default GitHub's
#                        releases/download; file:///dir works for tests)
#   RAVE_SOURCE          where rave-admin is fetched from when it is not next to
#                        this script (default the raw GitHub URL of the main branch)
#
# See deploy/lxc/README.md.
set -euo pipefail

REPO=henrikekblad/rave
RAVE_SOURCE_DEFAULT="https://raw.githubusercontent.com/$REPO/main/deploy/lxc"

CONF_DIR=/etc/rave
INSTALL_CONF=$CONF_DIR/install.conf
RAVE_ENV=$CONF_DIR/rave.env
DATA_DIR=/var/lib/rave
MAIL_ROOT=/srv/vmail
AUTH_DIR=/etc/dovecot/auth
PASSWD=$AUTH_DIR/passwd

# --- Output ----------------------------------------------------------------
if [[ -t 1 ]]; then
  C_OK=$'\e[32m' C_INFO=$'\e[36m' C_WARN=$'\e[33m' C_ERR=$'\e[31m' C_B=$'\e[1m' C_0=$'\e[0m'
else
  C_OK="" C_INFO="" C_WARN="" C_ERR="" C_B="" C_0=""
fi
msg() { printf '%s==>%s %s\n' "$C_INFO" "$C_0" "$*"; }
ok() { printf '%s ✓%s  %s\n' "$C_OK" "$C_0" "$*"; }
warn() { printf '%s !%s  %s\n' "$C_WARN" "$C_0" "$*" >&2; }
die() {
  printf '%s ✗%s  %s\n' "$C_ERR" "$C_0" "$*" >&2
  exit 1
}

[[ $EUID -eq 0 ]] || die "run this as root"
# shellcheck disable=SC1091
[[ -r /etc/os-release ]] && . /etc/os-release
[[ ${ID:-} == debian && ${VERSION_ID:-} == 13 ]] ||
  warn "this is written for Debian 13 (trixie); found ${PRETTY_NAME:-an unknown system}. Continuing."

# --- Settings: environment, then the last run's answers, then questions -------
# Values from the environment win; what is not set comes from install.conf.
declare -A FROM_ENV=()
for v in RAVE_DOMAIN RAVE_HTTPS RAVE_VERSION RAVE_PORT RAVE_TRUSTED_PROXIES RAVE_OCR RAVE_OCR_LANGS \
  RAVE_IMAPS RAVE_IMAPS_CERT RAVE_IMAPS_KEY RAVE_ADMIN_REQUIRE_2FA RAVE_TIKA RAVE_OFFICE RAVE_RELEASE_BASE; do
  [[ -n ${!v:-} ]] && FROM_ENV[$v]=${!v}
done
FIRST_RUN=1
if [[ -f $INSTALL_CONF ]]; then
  FIRST_RUN=0
  # shellcheck disable=SC1090
  . "$INSTALL_CONF"
  for v in "${!FROM_ENV[@]}"; do printf -v "$v" '%s' "${FROM_ENV[$v]}"; done
fi

INTERACTIVE=0
[[ -t 0 && -t 1 && ${RAVE_NONINTERACTIVE:-0} != 1 ]] && INTERACTIVE=1

ask() { # ask VAR "question" default
  local var=$1 q=$2 def=${3:-} a
  if ((INTERACTIVE)) && [[ -z ${!var:-} ]]; then
    read -r -p "$q${def:+ [$def]}: " a
    printf -v "$var" '%s' "${a:-$def}"
  elif [[ -z ${!var:-} ]]; then
    printf -v "$var" '%s' "$def"
  fi
}

# Tika: off on a new install (Rave 0.18 and later reads attachment text
# itself). Unless RAVE_TIKA is given or remembered, one set up here (by an
# earlier install.sh, which had it on by default, or rave-admin tika install)
# is kept: a changed default never takes it away.
tika_default() {
  if [[ -f /etc/systemd/system/tika.service ]] || systemctl is-enabled -q tika 2>/dev/null; then
    echo 1
  else
    echo 0
  fi
}

# Office previews: on for a new install. An install made before them (no
# RAVE_OFFICE remembered) keeps what it has: a re-run does not add them, the
# update says once how to (rave-admin office install).
office_default() {
  if ((FIRST_RUN)) || [[ -f /etc/systemd/system/rave-office.service ]]; then
    echo 1
  else
    echo 0
  fi
}

if ((INTERACTIVE && FIRST_RUN)); then
  echo "${C_B}Rave for Debian 13${C_0}: webmail, mail store (Dovecot) and attachment search."
  echo "Press Enter to take the default in brackets."
  echo
  ask RAVE_HTTPS "HTTPS: caddy (here, Let's Encrypt), proxy (your reverse proxy) or none (LAN test)" proxy
fi
RAVE_HTTPS=${RAVE_HTTPS:-proxy}
case $RAVE_HTTPS in caddy | proxy | none) ;; *) die "RAVE_HTTPS must be caddy, proxy or none, not '$RAVE_HTTPS'" ;; esac

primary_ip() {
  ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1
}

if [[ $RAVE_HTTPS == none ]]; then
  ask RAVE_DOMAIN "Address people open Rave on" "$(primary_ip)"
else
  ask RAVE_DOMAIN "Host name people open Rave on (e.g. mail.example.com)" ""
fi
[[ -n ${RAVE_DOMAIN:-} ]] || die "set RAVE_DOMAIN (the host name in the browser, e.g. mail.example.com)"
RAVE_DOMAIN=${RAVE_DOMAIN,,}
RAVE_DOMAIN=${RAVE_DOMAIN#https://}
RAVE_DOMAIN=${RAVE_DOMAIN#http://}
RAVE_DOMAIN=${RAVE_DOMAIN%%/*}
[[ $RAVE_DOMAIN =~ ^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$ ]] || die "'$RAVE_DOMAIN' is not a host name"

if ((INTERACTIVE && FIRST_RUN)); then
  echo "  Rave reads scanned PDFs and images itself (built-in OCR), in English and its users' languages."
  ask RAVE_OCR "OCR with Debian's Tesseract language packages (also other languages)? 0/1" 0
  if [[ $RAVE_OCR == 1 ]]; then
    echo "  Any language Tesseract knows, joined with +: eng, swe, deu, fra, spa, ita, nld, nor, dan, fin,"
    echo "  pol, por, jpn, chi_sim … (list: apt-cache search tesseract-ocr-). More languages = slower OCR."
    ask RAVE_OCR_LANGS "OCR languages" swe+eng
  fi
  echo "  Rave reads PDF, Office and OpenDocument attachments itself. Apache Tika (Java, up to"
  echo "  1.5 GB of memory) also reads xlsb and Word 95 files; rave-admin tika install adds it later."
  ask RAVE_TIKA "Apache Tika for those rare formats? 0/1" "$(tika_default)"
  echo "  Previews of Word, Excel, PowerPoint, OpenDocument and RTF files: ArtCraft's tools"
  echo "  (~230 MB), run by a sandboxed service on localhost; rave-admin office remove takes them away."
  ask RAVE_OFFICE "Office previews? 0/1" "$(office_default)"
  ask RAVE_IMAPS "IMAPS on port 993 for Thunderbird, phones etc.? 0/1" 0
  ask RAVE_ADMIN_USER "First user, an administrator (e-mail address; empty: none now)" ""
  echo "  Two-step verification for administrators: an authenticator app (TOTP) or a passkey. A passkey"
  echo "  needs no app: Windows Hello, Touch ID, an Android or iPhone, or a password manager can hold it."
  echo "  'false' only recommends it (fine when Rave is reachable only on your own network)."
  ask RAVE_ADMIN_REQUIRE_2FA "Require two-step verification for administrators? true/false" true
fi
RAVE_PORT=${RAVE_PORT:-3001}
RAVE_OCR=${RAVE_OCR:-0}
RAVE_OCR_LANGS=${RAVE_OCR_LANGS:-swe+eng}
RAVE_IMAPS=${RAVE_IMAPS:-0}
RAVE_IMAPS_CERT=${RAVE_IMAPS_CERT:-}
RAVE_IMAPS_KEY=${RAVE_IMAPS_KEY:-}
RAVE_TIKA=${RAVE_TIKA:-$(tika_default)}
RAVE_OFFICE=${RAVE_OFFICE:-$(office_default)}
RAVE_ADMIN_REQUIRE_2FA=${RAVE_ADMIN_REQUIRE_2FA:-true}
RAVE_TRUSTED_PROXIES=${RAVE_TRUSTED_PROXIES:-}
RAVE_RELEASE_BASE=${RAVE_RELEASE_BASE:-https://github.com/$REPO/releases/download}
RAVE_VERSION=${RAVE_VERSION:-latest}
RAVE_VERSION=${RAVE_VERSION#v}
RAVE_ADMIN_USER=${RAVE_ADMIN_USER:-}
RAVE_ADMIN_USER=${RAVE_ADMIN_USER,,}

[[ $RAVE_PORT =~ ^[0-9]+$ && $RAVE_PORT -ge 1 && $RAVE_PORT -le 65535 ]] || die "RAVE_PORT must be a port number"
[[ $RAVE_OCR =~ ^[01]$ ]] || die "RAVE_OCR must be 0 or 1"
[[ $RAVE_IMAPS =~ ^[01]$ ]] || die "RAVE_IMAPS must be 0 or 1"
[[ $RAVE_TIKA =~ ^[01]$ ]] || die "RAVE_TIKA must be 0 or 1"
[[ $RAVE_OFFICE =~ ^[01]$ ]] || die "RAVE_OFFICE must be 0 or 1"
[[ $RAVE_ADMIN_REQUIRE_2FA =~ ^(true|false)$ ]] || die "RAVE_ADMIN_REQUIRE_2FA must be true or false"
[[ $RAVE_OCR_LANGS =~ ^[a-z0-9_]+(\+[a-z0-9_]+)*$ ]] || die "RAVE_OCR_LANGS must be Tesseract codes joined with '+' (swe+eng)"
if [[ -n $RAVE_IMAPS_CERT || -n $RAVE_IMAPS_KEY ]]; then
  [[ -r $RAVE_IMAPS_CERT && -r $RAVE_IMAPS_KEY ]] || die "RAVE_IMAPS_CERT and RAVE_IMAPS_KEY must both be readable files"
fi

# Where Rave listens and whom it believes about client addresses.
case $RAVE_HTTPS in
  caddy)
    RAVE_HOST=127.0.0.1
    ENVIRONMENT=production
    TRUSTED=${RAVE_TRUSTED_PROXIES:-127.0.0.1/32,::1/128}
    URL="https://$RAVE_DOMAIN"
    ;;
  proxy)
    RAVE_HOST=0.0.0.0
    ENVIRONMENT=production
    TRUSTED=${RAVE_TRUSTED_PROXIES:-10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,127.0.0.1/32,fc00::/7}
    URL="https://$RAVE_DOMAIN"
    ;;
  none)
    RAVE_HOST=0.0.0.0
    # Plain cookies over http by themselves (COOKIE_SECURE=auto, an http
    # WEBAUTHN_RP_ORIGIN); production keeps cross-origin requests out.
    ENVIRONMENT=production
    TRUSTED=${RAVE_TRUSTED_PROXIES:-127.0.0.1/32}
    URL="http://$RAVE_DOMAIN:$RAVE_PORT"
    ;;
esac

# --- Packages ----------------------------------------------------------------
msg "Installing packages"
export DEBIAN_FRONTEND=noninteractive
packages=(ca-certificates curl jq sqlite3 openssl tar gzip iproute2
  dovecot-core dovecot-imapd dovecot-lmtpd dovecot-sieve dovecot-managesieved)
[[ $RAVE_TIKA == 1 ]] && packages+=(default-jre-headless)
if [[ $RAVE_OCR == 1 ]]; then
  packages+=(tesseract-ocr)
  # Rave's interface languages (what its OCR picks from), then RAVE_OCR_LANGS.
  declare -A seen=()
  for code in eng swe dan deu spa fin fra ita nor nld por rus ${RAVE_OCR_LANGS//+/ }; do
    [[ -n ${seen[$code]:-} ]] && continue
    seen[$code]=1
    [[ $code == osd ]] && continue
    packages+=("tesseract-ocr-${code//_/-}")
  done
fi
[[ $RAVE_HTTPS == caddy ]] && packages+=(caddy)
apt-get update -qq
missing=()
for p in "${packages[@]}"; do
  apt-cache show "$p" >/dev/null 2>&1 || missing+=("$p")
done
((${#missing[@]} == 0)) || die "no such package(s): ${missing[*]} (for OCR: is each language a Tesseract code? apt-cache search tesseract-ocr-)"
apt-get install -y -qq --no-install-recommends "${packages[@]}" >/dev/null
ok "packages: ${packages[*]}"

# --- Users and directories -----------------------------------------------------
msg "Users and directories"
getent group vmail >/dev/null || groupadd --system vmail
getent passwd vmail >/dev/null || useradd --system --gid vmail --home-dir "$MAIL_ROOT" --no-create-home --shell /usr/sbin/nologin vmail
getent group rave >/dev/null || groupadd --system rave
getent passwd rave >/dev/null || useradd --system --gid rave --home-dir "$DATA_DIR" --no-create-home --shell /usr/sbin/nologin rave
# Rave reads the Maildirs (Administration → Export) through the vmail group;
# rave-admin keeps the homes group-readable (see rave-mailhomes.path).
usermod -a -G vmail rave
install -d -m 0755 /opt/rave "$CONF_DIR"
install -d -o rave -g rave -m 0700 "$DATA_DIR"
install -d -o root -g root -m 0700 /var/backups/rave
# The mail store: vmail's, group-readable with the setgid bit so new homes
# keep the vmail group. An existing directory's owner is left alone.
if [[ ! -d $MAIL_ROOT ]]; then
  install -d -o vmail -g vmail -m 2750 "$MAIL_ROOT"
fi
# The user list and the doveadm API key: written by Rave's user directory
# helper (password changes, Administration) and by rave-admin as the rave
# user; Dovecot's auth process reads them as root.
install -d -o rave -g rave -m 0700 "$AUTH_DIR"
[[ -e $PASSWD ]] || install -o rave -g rave -m 0600 /dev/null "$PASSWD"
chown rave:rave "$PASSWD"
chmod 0600 "$PASSWD"
KEY_FILE=$AUTH_DIR/doveadm-api.key
if [[ ! -s $KEY_FILE ]]; then
  (umask 077 && od -An -tx1 -N32 /dev/urandom | tr -d ' \n' >"$KEY_FILE.new" && mv "$KEY_FILE.new" "$KEY_FILE")
fi
chown rave:rave "$KEY_FILE"
chmod 0600 "$KEY_FILE"
DOVEADM_KEY=$(cat "$KEY_FILE")
[[ $DOVEADM_KEY =~ ^[0-9a-f]+$ ]] || die "$KEY_FILE must hold the key as hex (delete it to make a new one)"
ok "users vmail and rave; mail in $MAIL_ROOT, users in $PASSWD"

# --- Dovecot -------------------------------------------------------------------
msg "Dovecot"
VMAIL_UID=$(id -u vmail)
VMAIL_GID=$(id -g vmail)
# Debian's own dovecot.conf is kept once, beside ours.
if [[ -f /etc/dovecot/dovecot.conf && ! -f /etc/dovecot/dovecot.conf.debian ]] &&
  ! grep -q 'Written by Rave' /etc/dovecot/dovecot.conf; then
  cp -p /etc/dovecot/dovecot.conf /etc/dovecot/dovecot.conf.debian
fi

if [[ $RAVE_IMAPS == 1 ]]; then
  install -d -m 0755 /etc/dovecot/ssl
  if [[ -n $RAVE_IMAPS_CERT ]]; then
    install -m 0644 "$RAVE_IMAPS_CERT" /etc/dovecot/ssl/tls.crt
    install -m 0600 "$RAVE_IMAPS_KEY" /etc/dovecot/ssl/tls.key
  elif [[ ! -s /etc/dovecot/ssl/tls.crt ]]; then
    openssl req -x509 -newkey rsa:2048 -nodes -days 825 -subj "/CN=$RAVE_DOMAIN" \
      -addext "subjectAltName=DNS:$RAVE_DOMAIN" \
      -keyout /etc/dovecot/ssl/tls.key -out /etc/dovecot/ssl/tls.crt 2>/dev/null
    chmod 0600 /etc/dovecot/ssl/tls.key
    warn "IMAPS uses a self-signed certificate; replace /etc/dovecot/ssl/tls.{crt,key} (or rerun with RAVE_IMAPS_CERT/RAVE_IMAPS_KEY)"
  fi
  SSL_CERT=/etc/dovecot/ssl/tls.crt SSL_KEY=/etc/dovecot/ssl/tls.key
  IMAPS_LISTENER=$'    port = 993\n    ssl = yes\n    listen = *, ::'
else
  # Debian's package makes a self-signed pair; nothing listens with it.
  SSL_CERT=/etc/dovecot/private/dovecot.pem SSL_KEY=/etc/dovecot/private/dovecot.key
  if [[ ! -s $SSL_CERT ]]; then
    install -d -m 0700 /etc/dovecot/private
    openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=$(hostname)" \
      -keyout "$SSL_KEY" -out "$SSL_CERT" 2>/dev/null
  fi
  IMAPS_LISTENER=$'    port = 0'
fi

cat >/etc/dovecot/dovecot.conf <<EOF
# Written by Rave's install.sh (deploy/lxc); rerunning it rewrites this file.
# Debian's original is dovecot.conf.debian. The same setup as the Docker
# stack's deploy/stack/dovecot/dovecot.conf, for Debian 13's Dovecot 2.4:
#
#   IMAP        127.0.0.1:143   Rave (plain text, this machine only)
#   IMAPS       *:993           only with RAVE_IMAPS=1, for native mail apps
#   LMTP        127.0.0.1:24    Rave's delivery of fetched mail (runs Sieve)
#   ManageSieve 127.0.0.1:4190  Rave's filter editor
#   doveadm API 127.0.0.1:8080  Rave's Administration (export, deletion)
#
# No full-text index: Rave keeps its own and reads attachments itself.

dovecot_config_version = 2.4.0
dovecot_storage_version = 2.4.0

protocols = imap lmtp sieve
listen = 127.0.0.1, ::1

# --- Users: one passwd-file (rave-admin, and Rave's helper for password
# changes and Administration). login:{ARGON2ID}hash::::::, "nologin" in the
# extra field = disabled (no IMAP/ManageSieve login, mail still delivered).
passdb passwd-file {
  passwd_file_path = $PASSWD
}
userdb passwd-file {
  passwd_file_path = $PASSWD
}
# The list belongs to the rave user (mode 0600); the auth process reads it as root.
service auth {
  user = root
}
auth_username_format = %{user | lower}
# Plain text is only offered on localhost; IMAPS is TLS from the first byte.
auth_allow_cleartext = yes
# No cache: a changed password takes effect at once.
auth_cache_size = 0

# --- Mail storage: /srv/vmail/<domain>/<user>/Maildir, owned by vmail ---------
first_valid_uid = 1
first_valid_gid = 1
mail_driver = maildir
mail_uid = $VMAIL_UID
mail_gid = $VMAIL_GID
mail_home = $MAIL_ROOT/%{user | domain}/%{user | username}
mail_path = %{home}/Maildir
mailbox_list_layout = maildir++
mailbox_list_utf8 = no

namespace inbox {
  inbox = yes
  separator = /
  mailbox Sent {
    special_use = \\Sent
    auto = subscribe
  }
  mailbox Drafts {
    special_use = \\Drafts
    auto = subscribe
  }
  mailbox Junk {
    special_use = \\Junk
    auto = subscribe
  }
  mailbox Trash {
    special_use = \\Trash
    auto = subscribe
  }
  mailbox Archive {
    special_use = \\Archive
    auto = subscribe
  }
}

# --- IMAP ------------------------------------------------------------------------
service imap-login {
  inet_listener imap {
    port = 143
  }
  inet_listener imaps {
$IMAPS_LISTENER
  }
}
ssl_server {
  cert_file = $SSL_CERT
  key_file = $SSL_KEY
}
protocol sieve {
  ssl = no
}
protocol lmtp {
  ssl = no
  mail_plugins {
    sieve = yes
  }
}

# --- LMTP: Rave delivers fetched mail here ------------------------------------------
service lmtp {
  inet_listener lmtp {
    port = 24
  }
}
lda_mailbox_autocreate = yes
lda_mailbox_autosubscribe = yes

# --- Sieve and ManageSieve ----------------------------------------------------------
service managesieve-login {
  inet_listener sieve {
    port = 4190
  }
}
sieve_script personal {
  driver = file
  path = ~/sieve
  active_path = ~/.dovecot.sieve
}
# Before the user's own script: fetched mail keeps its read, starred and
# answered state (Rave's X-Rave-Flags header; see rave-flags.sieve).
sieve_script rave_flags {
  type = before
  driver = file
  path = /etc/dovecot/sieve/rave-flags.sieve
}
# No outgoing mail server: Sieve cannot send (Rave has its own vacation responder).
sieve_extensions {
  vacation = no
  enotify = no
}
sieve_max_redirects = 0

# --- doveadm HTTP API: Rave's Administration (export, deletion) ---------------------
service doveadm {
  inet_listener http {
    port = 8080
  }
}

# The API key (from $KEY_FILE), root-only.
!include /etc/dovecot/rave-secrets.conf

# MAIL_PROXY_* in rave.env, written by rave-admin mail-proxy: one login whose
# mailbox is on another IMAP server.
!include_try /etc/dovecot/rave-proxy.conf
EOF
(umask 077 && printf 'doveadm_api_key = %s\n' "$DOVEADM_KEY" >/etc/dovecot/rave-secrets.conf)
chmod 0600 /etc/dovecot/rave-secrets.conf
# The sieve_before script (the same as the Docker stack's, dovecot/start.sh).
# Compiled here, as Dovecot cannot write next to it while delivering. The
# block above and this script are also in rave-admin (its migration for
# installs made before them); deploy/lxc/test.sh checks they are the same.
mkdir -p /etc/dovecot/sieve
cat >/etc/dovecot/sieve/rave-flags.sieve <<'SIEVE'
# Written by Rave (deploy/lxc: install.sh, rave-admin update); both rewrite this file.
# Rave puts X-Rave-Flags on the fetched mail it delivers over LMTP, after
# removing any copy a message came with.
require "imap4flags";
if header :contains "X-Rave-Flags" "seen" { addflag "\\Seen"; }
if header :contains "X-Rave-Flags" "flagged" { addflag "\\Flagged"; }
if header :contains "X-Rave-Flags" "answered" { addflag "\\Answered"; }
SIEVE
sievec /etc/dovecot/sieve/rave-flags.sieve || die "Dovecot does not accept the flags script (/etc/dovecot/sieve/rave-flags.sieve)"
doveconf -n >/dev/null || die "Dovecot does not accept the configuration (doveconf -n)"
systemctl enable -q dovecot
systemctl restart dovecot
ok "Dovecot $(dovecot --version | cut -d' ' -f1): IMAP, LMTP, ManageSieve and doveadm API on localhost$([[ $RAVE_IMAPS == 1 ]] && echo ", IMAPS on 993")"

# --- rave-admin --------------------------------------------------------------------
msg "rave-admin"
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" 2>/dev/null && pwd || true)
RAVE_SOURCE=${RAVE_SOURCE:-$RAVE_SOURCE_DEFAULT}
if [[ -n $here && -f $here/rave-admin ]]; then
  install -m 0755 "$here/rave-admin" /usr/local/sbin/rave-admin
else
  tmp=$(mktemp)
  curl -fsSL --retry 3 -o "$tmp" "$RAVE_SOURCE/rave-admin" || die "could not download rave-admin from $RAVE_SOURCE"
  [[ $(head -n 1 "$tmp") == '#!/usr/bin/env bash' ]] || die "$RAVE_SOURCE/rave-admin is not the script"
  install -m 0755 "$tmp" /usr/local/sbin/rave-admin
  rm -f "$tmp"
fi
# Also on the PATH that `pct exec` and cron use (/sbin:/bin:/usr/sbin:/usr/bin, no /usr/local).
ln -sf /usr/local/sbin/rave-admin /usr/sbin/rave-admin
ok "/usr/local/sbin/rave-admin"

# --- Settings files ---------------------------------------------------------------
msg "Settings"
# As rave-admin tika install|remove write them (tika_env).
TIKA_LINES="TIKA_URL=http://127.0.0.1:9998"
[[ $RAVE_TIKA == 1 && $RAVE_OCR == 1 ]] && TIKA_LINES+=$'\nTIKA_OCR=true\nTIKA_TIMEOUT_SECS=60'
[[ $RAVE_TIKA == 1 ]] || TIKA_LINES="# TIKA_URL: Tika is not installed (rave-admin tika install adds it)"
# As rave-admin office install|remove write it (office_env); set once the
# converter runs (rave-admin office setup, below).
OFFICE_LINES="# OFFICE_CLI_URL: Office previews are off (rave-admin office install turns them on)"
[[ $RAVE_OFFICE == 1 && -f /etc/systemd/system/rave-office.service ]] && OFFICE_LINES="OFFICE_CLI_URL=http://127.0.0.1:3000"
OCR_LINES=""
if [[ $RAVE_OCR == 1 ]]; then
  # Rave's built-in OCR (0.18 and later) reads with Debian's language data,
  # which is tessdata_fast as Rave ships it; TIKA_OCR (above) is for older
  # releases with Tika.
  OCR_LINES='OCR_TESSDATA=/usr/share/tesseract-ocr/5/tessdata'
  # Unset, Rave picks English and its users' interface languages itself.
  [[ $RAVE_OCR_LANGS == swe+eng ]] || OCR_LINES+=$'\nOCR_LANGS='"$RAVE_OCR_LANGS"
fi
HELPER="/opt/rave/current/bin/rav-email-server user-directory passwd-file $PASSWD"
# Passkeys need a host name; on a bare address (RAVE_HTTPS=none) they are off.
if [[ $RAVE_DOMAIN =~ ^[0-9.]+$ ]]; then
  WEBAUTHN_LINES="# WEBAUTHN_RP_ID/_ORIGIN: passkeys need a host name, not an address ($RAVE_DOMAIN)"
else
  WEBAUTHN_LINES=$'WEBAUTHN_RP_ID='"$RAVE_DOMAIN"$'\nWEBAUTHN_RP_ORIGIN='"$URL"
fi

managed=$(
  cat <<EOF
# ---- BEGIN managed by install.sh: rerun it to change these (see install.conf) ----
# The wiring of this machine, as the Docker stack's docker-compose.yml.
HOST=$RAVE_HOST
PORT=$RAVE_PORT
STATIC_DIR=/opt/rave/current/share/rave/web
DATA_DIR=$DATA_DIR
ENVIRONMENT=$ENVIRONMENT
TRUSTED_PROXIES=$TRUSTED
$WEBAUTHN_LINES
GOOGLE_REDIRECT_URI=$URL/api/calendar/google/callback
MICROSOFT_REDIRECT_URI=$URL/api/fetch-accounts/oauth/microsoft/callback
# The mail store: Dovecot on this machine, plain text on localhost.
IMAP_HOST=127.0.0.1
IMAP_PORT=143
TLS_ENABLED=false
ALLOW_CUSTOM_MAIL_SERVERS=false
SIEVE_HOST=127.0.0.1
SIEVE_PORT=4190
SIEVE_SCRIPT=active
LMTP_HOST=127.0.0.1
LMTP_PORT=24
LMTP_RECIPIENT={login}
$TIKA_LINES
$OFFICE_LINES
$OCR_LINES
SERVER_SEARCH=off
FETCH_ACCOUNTS_ENABLED=true
IDENTITY_SMTP_ENABLED=true
BACKGROUND_WATCH=true
SESSION_PERSIST=true
PASSWORD_CHANGE_COMMAND=$HELPER
USER_DIRECTORY_COMMAND=$HELPER
DOVEADM_API_URL=http://127.0.0.1:8080/doveadm/v1
DOVEADM_API_KEY_FILE=$KEY_FILE
LOGIN_CASE=lower
# false: rave-admin adduser also takes bare names, and Dovecot here has no
# auth_default_realm. Set true under your settings when every user is an address.
LOGIN_REQUIRE_ADDRESS=false
RAVE_ADMIN_REQUIRE_2FA=$RAVE_ADMIN_REQUIRE_2FA
# ---- END managed by install.sh ----
EOF
)
if [[ -f $RAVE_ENV ]] && grep -q '^# ---- END managed by install.sh' "$RAVE_ENV"; then
  own=$(sed '1,/^# ---- END managed by install.sh/d' "$RAVE_ENV")
else
  own=$(
    cat <<'EOF'

# ---- Your settings (kept when install.sh runs again) ----------------------------
# Later lines win over the block above. Restart after a change:
#   systemctl restart rave
# Every setting: docs/configuration.md in the Rave repository.

# Administrators (comma-separated logins): rave-admin admin <login> on|off
RAVE_ADMINS=

# Files: each user's own files and folders (docs/files.md). FILES_DIR puts
# their contents on another disk or share (the databases stay here): set it
# with rave-admin files-dir <dir>, which also lets the service write there
# and moves what is kept.
#FILES_ENABLED=true

# Contact the push services may use (mailto: or https:).
#PUSH_SUBJECT=mailto:postmaster@example.com
SESSION_TIMEOUT_HOURS=720
IMAGE_PROXY_ENABLED=true
# Sender images (BIMI logos; Gravatar/Libravatar and site icons when a user
# turns them on), looked up and cached here. false: only contacts' photos.
#AVATARS_ENABLED=true
#USER_DELETE_GRACE_DAYS=30

# Connected accounts
FETCH_MAX_ACCOUNTS=10
FETCH_MAX_MESSAGE_MB=50
FETCH_MAX_PARALLEL_DOWNLOADS=4
#FETCH_IMPORT_DAILY_MB=2048

# "Sign in with Google" / "Sign in with Microsoft" (README of deploy/stack,
# "Connecting accounts"); the redirect URIs are set above from RAVE_DOMAIN.
#GOOGLE_CLIENT_ID=
#GOOGLE_CLIENT_SECRET=
#MICROSOFT_CLIENT_ID=
#MICROSOFT_CLIENT_SECRET=
#MICROSOFT_TENANT=common

# Push to the Rave Mail Android app through the public relay (docs/android.md).
#NATIVE_PUSH_RELAY=https://rave.sensnology.se

# Word, Excel, PowerPoint, OpenDocument text and spreadsheet, and RTF
# previews: rave-admin office install|remove (OFFICE_CLI_URL above). Old
# Excel files (xls) and OpenDocument presentations need a Gotenberg server
# elsewhere (not installed here):
#OFFICE_CONVERTER_URL=http://gotenberg.example.lan:3000

# Chat: users may connect their own Matrix account (Settings → Chat).
# off, or the line removed: no one can.
MATRIX_EXTERNAL=on

RUST_LOG=info,tantivy=warn,async_imap=warn
EOF
  )
fi
tmp=$(mktemp "$CONF_DIR/.rave.env.XXXXXX")
printf '%s\n%s\n' "$managed" "$own" >"$tmp"
chmod 0600 "$tmp"
mv "$tmp" "$RAVE_ENV"

# The answers, for the next run and for rave-admin.
tmp=$(mktemp "$CONF_DIR/.install.conf.XXXXXX")
{
  echo "# Answers of the last install.sh run; environment variables override them."
  for v in RAVE_DOMAIN RAVE_HTTPS RAVE_PORT RAVE_TRUSTED_PROXIES RAVE_OCR RAVE_OCR_LANGS RAVE_IMAPS \
    RAVE_IMAPS_CERT RAVE_IMAPS_KEY RAVE_ADMIN_REQUIRE_2FA RAVE_TIKA RAVE_OFFICE RAVE_RELEASE_BASE; do
    printf '%s=%q\n' "$v" "${!v}"
  done
} >"$tmp"
chmod 0600 "$tmp"
mv "$tmp" "$INSTALL_CONF"
ok "$RAVE_ENV (Rave's settings) and $INSTALL_CONF (these answers)"

# --- Tika (optional) -------------------------------------------------------------
# rave-admin sets it up (as rave-admin tika install does later), from the
# answers just written; it is started with Rave below.
TIKA_LEFT=0
if [[ $RAVE_TIKA == 1 ]]; then
  msg "Apache Tika"
  /usr/local/sbin/rave-admin tika setup
elif [[ -f /etc/systemd/system/tika.service ]]; then
  systemctl disable -q --now tika-proxy.socket tika-proxy.service tika 2>/dev/null || true
  TIKA_LEFT=1
  warn "Tika stopped (RAVE_TIKA=0); rave-admin tika remove also removes it and Java"
fi

# --- systemd units for Rave ----------------------------------------------------------
cat >/etc/systemd/system/rave.service <<EOF
# Written by Rave's install.sh; settings are in $RAVE_ENV.
[Unit]
Description=Rave webmail
Documentation=https://github.com/$REPO
After=network-online.target dovecot.service tika.service tika-proxy.socket rave-office.service rave-office-proxy.socket
Wants=network-online.target dovecot.service

[Service]
Type=simple
User=rave
Group=rave
SupplementaryGroups=vmail
EnvironmentFile=$RAVE_ENV
# Dovecot's (rave-admin mail-proxy), not Rave's.
UnsetEnvironment=MAIL_PROXY_PASSWORD
ExecStart=/opt/rave/current/bin/rav-email-server
WorkingDirectory=$DATA_DIR
Restart=on-failure
RestartSec=5
TimeoutStopSec=30
MemoryHigh=1G
MemoryMax=1536M
TasksMax=1024
LimitNOFILE=65536

# Writes only its data and the user list; reads the mail (Administration →
# Export) through the vmail group, never writes it.
ReadWritePaths=$DATA_DIR $AUTH_DIR
ReadOnlyPaths=$MAIL_ROOT
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
ProtectProc=invisible
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged
CapabilityBoundingSet=
AmbientCapabilities=
UMask=0077

[Install]
WantedBy=multi-user.target
EOF

# A user added in the web gets their home prepared at once (group-readable,
# so Administration → Export can read it): the user list changing starts it.
cat >/etc/systemd/system/rave-mailhomes.path <<EOF
# Written by Rave's install.sh.
[Unit]
Description=Prepare mail homes when Rave's user list changes

[Path]
PathChanged=$PASSWD

[Install]
WantedBy=multi-user.target
EOF
cat >/etc/systemd/system/rave-mailhomes.service <<'EOF'
# Written by Rave's install.sh.
[Unit]
Description=Prepare mail homes for new Rave users
After=dovecot.service

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/rave-admin mailhomes
EOF

# --- Caddy ---------------------------------------------------------------------------
if [[ $RAVE_HTTPS == caddy ]]; then
  # Ours, or Debian's default (a plain :80 site): replaced. Anything else is yours.
  if [[ ! -f /etc/caddy/Caddyfile ]] || grep -q 'Written by Rave' /etc/caddy/Caddyfile ||
    grep -q '^:80 *{' /etc/caddy/Caddyfile; then
    if [[ -f /etc/caddy/Caddyfile && ! -f /etc/caddy/Caddyfile.debian ]] && ! grep -q 'Written by Rave' /etc/caddy/Caddyfile; then
      cp -p /etc/caddy/Caddyfile /etc/caddy/Caddyfile.debian
    fi
    cat >/etc/caddy/Caddyfile <<EOF
# Written by Rave's install.sh; rerunning it rewrites this file (remove this
# line to keep your own). Caddy gets and renews a Let's Encrypt certificate
# for $RAVE_DOMAIN: its DNS must point here and ports 80 and 443 be open.
$RAVE_DOMAIN {
	encode zstd gzip
	reverse_proxy 127.0.0.1:$RAVE_PORT {
		# Replaces any X-Real-IP the client sent, for software that reads it.
		# Rave reads X-Forwarded-For (from the right) unless CLIENT_IP_HEADER is set.
		header_up X-Real-IP {remote_host}
	}
}
EOF
  else
    warn "/etc/caddy/Caddyfile is your own; not changed. Proxy $RAVE_DOMAIN to 127.0.0.1:$RAVE_PORT there."
  fi
  systemctl enable -q caddy
  systemctl reload-or-restart caddy
  ok "Caddy: https://$RAVE_DOMAIN → 127.0.0.1:$RAVE_PORT"
fi

systemctl daemon-reload

# --- Start, with a fallback for containers without mount namespaces ------------------
# An unprivileged LXC without nesting cannot set up the sandbox options
# (ProtectSystem, PrivateTmp, ...): systemd then fails the unit with status
# 226/NAMESPACE. Then they are relaxed for that unit, with a warning.
start_unit() {
  local unit=$1
  systemctl enable -q "$unit"
  systemctl restart "$unit" || true
  sleep 2
  if ! systemctl is-active -q "$unit"; then
    local status
    status=$(systemctl show -p ExecMainStatus --value "$unit")
    if [[ $status == 226 ]]; then
      warn "$unit: no mount namespaces here (LXC without nesting?); starting it without the file system sandbox"
      install -d "/etc/systemd/system/$unit.d"
      cat >"/etc/systemd/system/$unit.d/no-namespaces.conf" <<'EOF'
# Written by Rave's install.sh: this container cannot set up mount namespaces
# (status 226/NAMESPACE). Turn on "nesting" for the container and delete this
# file to get the sandbox back.
[Service]
ProtectSystem=no
ProtectHome=no
PrivateTmp=no
PrivateDevices=no
ProtectKernelTunables=no
ProtectKernelModules=no
ProtectKernelLogs=no
ProtectControlGroups=no
ProtectClock=no
ProtectHostname=no
ProtectProc=default
ReadWritePaths=
ReadOnlyPaths=
EOF
      systemctl daemon-reload
      systemctl restart "$unit" || true
      sleep 2
    fi
  fi
  systemctl is-active -q "$unit" || {
    journalctl -u "$unit" -n 30 --no-pager >&2 || true
    die "$unit did not start (journalctl -u $unit)"
  }
}

if [[ $RAVE_TIKA == 1 ]]; then
  # Rave's side of Tika's own network namespace (rave-admin tika setup).
  # Stopped first: one set up before had port 9998 itself.
  systemctl stop tika-proxy.service tika.service 2>/dev/null || true
  systemctl enable -q tika-proxy.socket
  systemctl restart tika-proxy.socket || die "tika-proxy.socket cannot listen on 127.0.0.1:9998 (ss -ltnp)"
  start_unit tika.service
  # Stopped when systemd ran it with the container's network (rave-admin says why).
  /usr/local/sbin/rave-admin tika netns || warn "Tika stopped: no network namespace of its own here (above)"
fi
systemctl enable -q --now rave-mailhomes.path

# --- Rave itself: download, check, install (rave-admin does updates the same way) ---
msg "Rave"
export RAVE_RELEASE_BASE
if [[ -z ${FROM_ENV[RAVE_VERSION]:-} && -L /opt/rave/current ]]; then
  # A re-run keeps the installed version; updates are rave-admin update.
  ok "keeping Rave $(basename "$(readlink /opt/rave/current)") (RAVE_VERSION=... or rave-admin update for another)"
else
  /usr/local/sbin/rave-admin update --install-only "$RAVE_VERSION"
fi

# --- Office previews (optional) --------------------------------------------------------
# The converter comes with the release (0.19 and later), so it is set up
# after Rave and started before it.
OFFICE_NOTE=""
if [[ $RAVE_OFFICE == 1 ]]; then
  msg "Office previews"
  if [[ -x /opt/rave/current/bin/rave-office-convert ]]; then
    rc=0
    /usr/local/sbin/rave-admin office setup || rc=$?
    case $rc in
      0) OFFICE_NOTE="on: Word, Excel, PowerPoint, OpenDocument and RTF previews (rave-admin office remove)" ;;
      # Stopped: systemd ran it with the container's network (rave-admin said why).
      4) OFFICE_NOTE="stopped: no network namespace of its own in this container (above); rave-admin office install after allowing one" ;;
      *) exit "$rc" ;;
    esac
  else
    warn "Rave $(basename "$(readlink /opt/rave/current)") has no Office converter (it comes with 0.19); the update to it sets it up"
    OFFICE_NOTE="with the update to Rave 0.19 or later (RAVE_OFFICE=1)"
  fi
elif [[ -f /etc/systemd/system/rave-office.service ]]; then
  systemctl disable -q --now rave-office-proxy.socket rave-office-proxy.service rave-office.service 2>/dev/null || true
  warn "Office converter stopped (RAVE_OFFICE=0); rave-admin office remove also removes it"
  OFFICE_NOTE="stopped; rave-admin office remove removes it, office install starts it again"
fi
start_unit rave.service
health=""
for _ in $(seq 1 60); do
  health=$(curl -fsS "http://127.0.0.1:$RAVE_PORT/api/health" 2>/dev/null) && break
  sleep 1
done
[[ -n $health ]] || die "Rave does not answer on port $RAVE_PORT (journalctl -u rave)"
ok "Rave $(readlink /opt/rave/current | xargs basename) answers on $RAVE_HOST:$RAVE_PORT"

# --- First user -------------------------------------------------------------------------
ADMIN_NOTE=""
if [[ -n $RAVE_ADMIN_USER ]]; then
  if /usr/local/sbin/rave-admin exists "$RAVE_ADMIN_USER"; then
    ADMIN_NOTE="$RAVE_ADMIN_USER exists already (password unchanged)"
  else
    generated=0
    if [[ -z ${RAVE_ADMIN_PASSWORD:-} ]]; then
      RAVE_ADMIN_PASSWORD=$(head -c 18 /dev/urandom | base64 | tr '+/' '-_')
      generated=1
    fi
    printf '%s\n' "$RAVE_ADMIN_PASSWORD" | /usr/local/sbin/rave-admin adduser --password-stdin --no-restart "$RAVE_ADMIN_USER" >/dev/null
    if ((generated)); then
      ADMIN_NOTE="$RAVE_ADMIN_USER, password: $RAVE_ADMIN_PASSWORD  (shown once; change it under Settings → Security)"
    else
      ADMIN_NOTE="$RAVE_ADMIN_USER, with the password you gave"
    fi
  fi
  /usr/local/sbin/rave-admin admin "$RAVE_ADMIN_USER" on >/dev/null
fi

# --- Chat (optional) ---------------------------------------------------------------------
CHAT_NOTE=""
if [[ -n ${RAVE_CHAT:-} && ${RAVE_CHAT:-} != 0 ]]; then
  msg "Chat: homeserver and bridges"
  # From a checkout: the stack's chat scripts next to this one.
  if [[ -n $here && -f $here/../stack/chat/init.sh && -z ${RAVE_CHAT_SOURCE:-} ]]; then
    chat_dir=$(cd "$here/../stack/chat" && pwd)
    export RAVE_CHAT_SOURCE="file://$chat_dir"
  fi
  chat_list=$RAVE_CHAT
  [[ $chat_list == 1 ]] && chat_list=""
  /usr/local/sbin/rave-admin chat enable $chat_list
  CHAT_NOTE="on (rave-admin chat status); each user: Settings → Chat → Turn on chat"
fi

# --- Summary -----------------------------------------------------------------------------
echo
echo "${C_B}Rave is installed.${C_0}"
echo
case $RAVE_HTTPS in
  caddy) echo "  Open:        $URL  (Caddy fetches the certificate on the first visit)" ;;
  proxy) echo "  Open:        $URL  once your reverse proxy forwards it to http://$(primary_ip):$RAVE_PORT (WebSockets on)" ;;
  none) echo "  Open:        $URL  (plain http: a test on your LAN only)" ;;
esac
[[ -n $ADMIN_NOTE ]] && echo "  Admin:       $ADMIN_NOTE"
echo "  Add users:   rave-admin adduser anna@example.com   (rave-admin help: all commands)"
echo "  Settings:    $RAVE_ENV  (then: systemctl restart rave)"
echo "  Status:      rave-admin status"
echo "  Update:      rave-admin update   (keeps the previous version: rave-admin rollback)"
echo "  Backup:      rave-admin backup /path/to/dir"
if [[ $RAVE_TIKA == 1 ]]; then
  echo "  Tika:        on, for xlsb and Word 95 attachments (optional: rave-admin tika remove)"
elif ((TIKA_LEFT)); then
  echo "  Tika:        stopped; rave-admin tika remove removes it and Java, tika install starts it again"
fi
[[ -n $OFFICE_NOTE ]] && echo "  Office:      $OFFICE_NOTE"
echo "  Data:        mail $MAIL_ROOT, users $PASSWD, Rave $DATA_DIR"
[[ $RAVE_IMAPS == 1 ]] && echo "  IMAPS:       $RAVE_DOMAIN port 993, the Rave login and password"
if [[ -n $CHAT_NOTE ]]; then
  echo "  Chat:        $CHAT_NOTE"
else
  echo "  Chat:        rave-admin chat enable   (WhatsApp, Signal and more; docs/chat.md)"
fi
echo "  Next:        sign in, then Settings → My account → Accounts → Add account"
echo
