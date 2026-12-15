#!/usr/bin/env bash
# Rave on Proxmox VE: creates a Debian 13 LXC container and installs Rave in
# it with deploy/lxc/install.sh (webmail + Dovecot, optional Tika, no Docker).
#
# On the Proxmox VE 8 or 9 host, as root:
#
#   bash -c "$(curl -fsSL https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/lxc/proxmox-rave.sh)"
#
# It asks a few questions (or takes them from the environment, see below),
# downloads the Debian 13 template if needed, creates and starts the
# container, and runs the installer in it. DRY_RUN=1 only prints what it
# would do (the pct/pveam commands), and works on any machine.
#
# Environment (all optional; set any of them to skip that question):
#   CTID CT_HOSTNAME DISK_SIZE(GB) CORES RAM_SIZE(MB) SWAP_SIZE BRIDGE
#   NET (dhcp or 192.168.1.50/24)  GATE (gateway for a static address)
#   VLAN  CONTAINER_STORAGE  TEMPLATE_STORAGE  CT_PASSWORD  SSH_KEY_FILE
#   RAVE_DOMAIN RAVE_HTTPS(caddy|proxy|none) RAVE_VERSION RAVE_OCR(0|1)
#   RAVE_OCR_LANGS RAVE_IMAPS(0|1) RAVE_ADMIN_USER RAVE_ADMIN_PASSWORD
#   RAVE_ADMIN_REQUIRE_2FA(true|false)
#   RAVE_TIKA        1: Apache Tika as well (xlsb, Word/Excel 95 files);
#                    default 0, not asked (later: rave-admin tika install)
#   RAVE_OFFICE      0: no Office previews (Word, PowerPoint; default 1, not
#                    asked; later: rave-admin office install|remove)
#   RAVE_CHAT        chat with the internal homeserver and bridges: 1, or
#                    the bridges (whatsapp,signal,slack); not asked
#   RAVE_INSTALL_REF  git ref the installer is taken from (default: the
#                     release tag if it has deploy/lxc, else main)
#   MODE=default|advanced   DRY_RUN=1   NONINTERACTIVE=1
#
# The layout follows community-scripts.org's ct/*.sh scripts (see PORTING.md).
set -euo pipefail

APP="Rave"
REPO=henrikekblad/rave
RAW="https://raw.githubusercontent.com/$REPO"

# --- Look ----------------------------------------------------------------------
if [[ -t 1 ]]; then
  YW=$'\e[33m' GN=$'\e[1;92m' RD=$'\e[01;31m' BL=$'\e[36m' BOLD=$'\e[1m' CL=$'\e[m'
else
  YW="" GN="" RD="" BL="" BOLD="" CL=""
fi
CM="${GN}✔️${CL}"
CROSS="${RD}✖️${CL}"
INFO="${BL}💡${CL}"

header_info() {
  cat <<'EOF'
    ____
   / __ \____ __   _____
  / /_/ / __ `/ | / / _ \
 / _, _/ /_/ /| |/ /  __/
/_/ |_|\__,_/ |___/\___/   webmail + mail store, in a Proxmox LXC

EOF
}
msg_info() { printf ' %s %s%s%s\n' "⏳" "$YW" "$1" "$CL"; }
msg_ok() { printf ' %s %s%s%s\n' "$CM" "$GN" "$1" "$CL"; }
msg_error() { printf ' %s %s%s%s\n' "$CROSS" "$RD" "$1" "$CL" >&2; }
die() {
  msg_error "$1"
  exit 1
}

# Every step's own output goes to a log on the host; a failing step names
# itself and shows the end of that log instead of just stopping.
LOG=${RAVE_LXC_LOG:-/tmp/rave-lxc-$(date +%Y%m%d-%H%M%S).log}
STEP="starting"
on_error() {
  local code=$1 line=$2 cmd=$3
  trap - ERR
  msg_error "Failed while: $STEP (exit $code, line $line)"
  [[ $cmd == *'"$@"'* ]] || printf '     command: %s\n' "$cmd" >&2
  if [[ -s $LOG ]]; then
    printf '     last lines of %s:\n' "$LOG" >&2
    tail -n 25 "$LOG" | sed 's/^/       /' >&2
  fi
  if [[ -n ${CTID:-} ]] && pct status "$CTID" >/dev/null 2>&1; then
    printf '     The container is kept for a look: pct enter %s (remove it: pct stop %s; pct destroy %s)\n' \
      "$CTID" "$CTID" "$CTID" >&2
  fi
  printf '     Please attach this output and %s to an issue: https://github.com/henrikekblad/rave/issues\n' "$LOG" >&2
  exit "$code"
}
trap 'on_error $? $LINENO "$BASH_COMMAND"' ERR
set -E

DRY_RUN=${DRY_RUN:-0}
INTERACTIVE=1
[[ -t 0 && ${NONINTERACTIVE:-0} != 1 ]] || INTERACTIVE=0

# run <command...>: execute, or print it in a dry run.
run() {
  if [[ $DRY_RUN == 1 ]]; then
    printf '%s+%s' "$BOLD" "$CL"
    printf ' %q' "$@"
    printf '\n'
  else
    "$@"
  fi
}
# runlog <command...>: like run, with the command's output in $LOG.
runlog() {
  if [[ $DRY_RUN == 1 ]]; then
    run "$@"
  else
    printf '\n$ %s\n' "$*" >>"$LOG"
    "$@" >>"$LOG" 2>&1
  fi
}

# ask VAR "question" default [validator-regex]
ask() {
  local var=$1 q=$2 def=$3 re=${4:-} a
  if [[ -n ${!var:-} ]]; then
    a=${!var}
  elif ((INTERACTIVE)) && [[ $MODE == advanced || ${ALWAYS_ASK[$var]:-0} == 1 ]]; then
    while :; do
      read -r -p "   ${q}${def:+ [$def]}: " a </dev/tty
      a=${a:-$def}
      [[ -z $re || $a =~ $re ]] && break
      msg_error "not valid: $a"
    done
  else
    a=$def
  fi
  [[ -z $re || $a =~ $re ]] || die "$var: '$a' is not valid"
  printf -v "$var" '%s' "$a"
}

# --- Checks ---------------------------------------------------------------------
header_info
if [[ $DRY_RUN == 1 ]]; then
  msg_info "Dry run: nothing is changed; the commands are printed"
else
  [[ $EUID -eq 0 ]] || die "run this as root on the Proxmox VE host"
  command -v pveversion >/dev/null || die "this is not a Proxmox VE host (no pveversion); DRY_RUN=1 to see the commands"
  pve=$(pveversion | sed -n 's|^pve-manager/\([0-9]*\)\..*|\1|p')
  [[ $pve == 8 || $pve == 9 ]] || die "Proxmox VE 8 or 9 needed (found: $(pveversion))"
fi

# --- Settings ---------------------------------------------------------------------
# Questions asked in the default mode too (the rest take their defaults there).
declare -A ALWAYS_ASK=([RAVE_DOMAIN]=1 [RAVE_HTTPS]=1 [RAVE_ADMIN_USER]=1)
MODE=${MODE:-}
if [[ -z $MODE ]]; then
  if ((INTERACTIVE)); then
    echo "   1) Default settings (2 cores, 2 GB RAM, 16 GB disk, DHCP on vmbr0)"
    echo "   2) Advanced settings"
    read -r -p "   Choose [1]: " choice </dev/tty
    [[ ${choice:-1} == 2 ]] && MODE=advanced || MODE=default
  else
    MODE=default
  fi
fi

if [[ $DRY_RUN == 1 ]] || ! command -v pvesh >/dev/null; then
  NEXTID=100
  STORAGES_ROOT="local-lvm"
  STORAGES_TMPL="local"
else
  NEXTID=$(pvesh get /cluster/nextid)
  STORAGES_ROOT=$(pvesm status -content rootdir 2>/dev/null | awk 'NR > 1 && $3 == "active" { print $1 }' | paste -sd' ' -)
  STORAGES_TMPL=$(pvesm status -content vztmpl 2>/dev/null | awk 'NR > 1 && $3 == "active" { print $1 }' | paste -sd' ' -)
  [[ -n $STORAGES_ROOT ]] || die "no active storage for containers (content rootdir)"
  [[ -n $STORAGES_TMPL ]] || die "no active storage for templates (content vztmpl)"
fi

echo
echo "   ${BOLD}Container${CL}"
ask CTID "Container ID" "$NEXTID" '^[1-9][0-9]{2,8}$'
ask CT_HOSTNAME "Host name" "rave" '^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$'
ask CONTAINER_STORAGE "Storage for the disk ($STORAGES_ROOT)" "${STORAGES_ROOT%% *}" '^[A-Za-z0-9_.-]+$'
ask TEMPLATE_STORAGE "Storage for the template ($STORAGES_TMPL)" "${STORAGES_TMPL%% *}" '^[A-Za-z0-9_.-]+$'
ask DISK_SIZE "Disk size in GB (mail and search index live here)" 16 '^[0-9]+$'
ask CORES "CPU cores" 2 '^[0-9]+$'
echo
echo "   ${BOLD}Rave${CL}"
ask RAVE_HTTPS "HTTPS: proxy (your reverse proxy), caddy (Let's Encrypt here) or none (LAN test)" proxy '^(proxy|caddy|none)$'
if [[ $RAVE_HTTPS == none ]]; then
  ask RAVE_DOMAIN "Address people open Rave on (empty: the container's IP)" "" '^([a-z0-9]([a-z0-9.-]*[a-z0-9])?)?$'
else
  ask RAVE_DOMAIN "Host name people open Rave on (e.g. mail.example.com)" "" '^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$'
fi
ask RAVE_OCR "OCR for scanned PDFs and images (needs about 1 GB more RAM), 0/1" 0 '^[01]$'
if [[ $RAVE_OCR == 1 ]]; then
  ask RAVE_OCR_LANGS "OCR languages, any Tesseract codes joined with + (eng, swe, deu, fra, spa, fin …)" "swe+eng" '^[a-z0-9_]+(\+[a-z0-9_]+)*$'
fi
ask RAVE_IMAPS "IMAPS on port 993 for native mail apps, 0/1" 0 '^[01]$'
ask RAVE_ADMIN_USER "First user, an administrator (e-mail address; empty: none)" "" '^([a-z0-9][a-z0-9._%+-]*@[a-z0-9.-]+\.[a-z]+)?$'
ask RAVE_ADMIN_REQUIRE_2FA "Administrators must use two-step verification (app or passkey: Windows Hello, Touch ID, phone), true/false" true '^(true|false)$'
ask RAVE_VERSION "Rave version (latest: the newest release)" latest '^(latest|v?[0-9]+\.[0-9]+\.[0-9]+.*)$'
DEFAULT_RAM=2048
[[ $RAVE_OCR == 1 ]] && DEFAULT_RAM=3072
# The homeserver and bridges: about 150 MB with two bridges, more as they fill.
[[ -n ${RAVE_CHAT:-} && ${RAVE_CHAT:-} != 0 ]] && DEFAULT_RAM=$((DEFAULT_RAM + 512))
echo
echo "   ${BOLD}Resources and network${CL}"
ask RAM_SIZE "Memory in MB" "$DEFAULT_RAM" '^[0-9]+$'
ask SWAP_SIZE "Swap in MB" 512 '^[0-9]+$'
ask BRIDGE "Network bridge" vmbr0 '^[A-Za-z0-9_.-]+$'
ask NET "IPv4: dhcp, or an address with prefix (192.168.1.50/24)" dhcp '^(dhcp|[0-9]{1,3}(\.[0-9]{1,3}){3}/[0-9]{1,2})$'
if [[ $NET != dhcp ]]; then
  ask GATE "Gateway" "" '^[0-9]{1,3}(\.[0-9]{1,3}){3}$'
fi
ask VLAN "VLAN tag (empty: none)" "" '^([0-9]{1,4})?$'
CT_PASSWORD=${CT_PASSWORD:-}
SSH_KEY_FILE=${SSH_KEY_FILE:-}
if ((INTERACTIVE)) && [[ $MODE == advanced && -z $CT_PASSWORD ]]; then
  read -r -s -p "   Root password for the container (empty: none, use pct enter $CTID): " CT_PASSWORD </dev/tty
  echo
fi
[[ -z $SSH_KEY_FILE || -r $SSH_KEY_FILE ]] || die "SSH_KEY_FILE $SSH_KEY_FILE is not readable"

if [[ $RAVE_VERSION == latest ]]; then
  if [[ $DRY_RUN == 1 ]] && ! command -v curl >/dev/null; then
    RAVE_VERSION=0.0.0
  else
    tag=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1) ||
      die "could not ask GitHub for the latest release (set RAVE_VERSION)"
    [[ -n $tag ]] || die "GitHub named no latest release (set RAVE_VERSION)"
    RAVE_VERSION=${tag#v}
  fi
fi
RAVE_VERSION=${RAVE_VERSION#v}

# The installer from the release's own tag when it has one, else from main.
if [[ -z ${RAVE_INSTALL_REF:-} ]]; then
  RAVE_INSTALL_REF=main
  if command -v curl >/dev/null && curl -fsIL -o /dev/null "$RAW/v$RAVE_VERSION/deploy/lxc/install.sh" 2>/dev/null; then
    RAVE_INSTALL_REF=v$RAVE_VERSION
  fi
fi
HERE=$(cd "$(dirname "${BASH_SOURCE[0]:-.}")" 2>/dev/null && pwd || true)
LOCAL_INSTALLER=0
[[ -n $HERE && -f $HERE/install.sh && -f $HERE/rave-admin && ${RAVE_USE_LOCAL:-1} == 1 ]] && LOCAL_INSTALLER=1

net0="name=eth0,bridge=$BRIDGE,ip=$NET"
[[ $NET != dhcp ]] && net0+=",gw=$GATE"
[[ -n $VLAN ]] && net0+=",tag=$VLAN"

echo
echo "   ${BOLD}Summary${CL}"
echo "   CT $CTID '$CT_HOSTNAME': Debian 13, unprivileged, $CORES cores, ${RAM_SIZE} MB RAM, ${DISK_SIZE} GB on $CONTAINER_STORAGE"
echo "   Network: $net0"
echo "   Rave $RAVE_VERSION, HTTPS: $RAVE_HTTPS, domain: ${RAVE_DOMAIN:-the container IP}, OCR: $RAVE_OCR, IMAPS: $RAVE_IMAPS"
echo "   Installer: $([[ $LOCAL_INSTALLER == 1 ]] && echo "$HERE (pushed)" || echo "$RAW/$RAVE_INSTALL_REF/deploy/lxc")"
if ((INTERACTIVE)) && [[ $DRY_RUN != 1 ]]; then
  read -r -p "   Create it? [Y/n] " answer </dev/tty
  [[ ${answer,,} != n* ]] || die "nothing created"
fi
echo

if [[ $DRY_RUN != 1 ]] && pct status "$CTID" >/dev/null 2>&1; then
  die "container $CTID exists already"
fi

# --- Template -------------------------------------------------------------------
msg_info "Finding the Debian 13 template"
if [[ $DRY_RUN == 1 ]]; then
  TEMPLATE=debian-13-standard_13.1-2_amd64.tar.zst
  run pveam update
else
  pveam update >/dev/null 2>&1 || msg_error "pveam update failed; using the list as it is"
  # The host's own architecture: Proxmox lists arm64 templates too, and "arm64" sorts after
  # "amd64", so the newest-version pick must be limited to this host's architecture.
  HOST_ARCH=$(dpkg --print-architecture 2>/dev/null || echo amd64)
  TEMPLATE=$(pveam available --section system | awk -v arch="$HOST_ARCH" '$2 ~ /^debian-13-standard_/ && $2 ~ ("_" arch "\\.tar") { print $2 }' | sort -V | tail -n 1)
  [[ -n $TEMPLATE ]] || die "no debian-13-standard template for $HOST_ARCH in 'pveam available'"
fi
if [[ $DRY_RUN == 1 ]] || ! grep -q "/$TEMPLATE" <<<"$(pveam list "$TEMPLATE_STORAGE")"; then
  msg_info "Downloading $TEMPLATE"
  run pveam download "$TEMPLATE_STORAGE" "$TEMPLATE"
fi
msg_ok "Template $TEMPLATE"

# --- Container --------------------------------------------------------------------
# nesting=1: Debian 13's systemd sandboxes services in mount namespaces
# (Rave's, Tika's and Dovecot's units use ProtectSystem, PrivateTmp, ...),
# which an unprivileged container can only set up with nesting. It gives no
# extra privileges to the host; Proxmox sets it by default for new
# unprivileged containers too. keyctl is not needed (no Docker).
create=(pct create "$CTID" "$TEMPLATE_STORAGE:vztmpl/$TEMPLATE"
  --hostname "$CT_HOSTNAME" --ostype debian --unprivileged 1 --features nesting=1
  --cores "$CORES" --memory "$RAM_SIZE" --swap "$SWAP_SIZE"
  --rootfs "$CONTAINER_STORAGE:$DISK_SIZE" --net0 "$net0" --onboot 1 --tags rave
  --description "Rave webmail (https://github.com/$REPO). Update: pct exec $CTID -- rave-admin update")
[[ -n $CT_PASSWORD ]] && create+=(--password "$CT_PASSWORD")
[[ -n $SSH_KEY_FILE ]] && create+=(--ssh-public-keys "$SSH_KEY_FILE")
msg_info "Creating container $CTID"
run "${create[@]}"
msg_ok "Created container $CTID"
msg_info "Starting it"
run pct start "$CTID"
msg_ok "Started"

msg_info "Waiting for the network"
if [[ $DRY_RUN == 1 ]]; then
  run pct exec "$CTID" -- getent hosts deb.debian.org
else
  for i in $(seq 1 60); do
    pct exec "$CTID" -- getent hosts deb.debian.org >/dev/null 2>&1 && break
    ((i == 60)) && die "container $CTID has no network after 60 s (bridge $BRIDGE, $NET)"
    sleep 1
  done
fi
msg_ok "Network is up"

msg_info "Preparing the container (log: $LOG)"
STEP="installing curl in the container (apt-get)"
runlog pct exec "$CTID" -- bash -c 'export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8; apt-get update && apt-get install -y curl ca-certificates'
run pct exec "$CTID" -- install -d -m 0700 /root/rave-lxc
if [[ $LOCAL_INSTALLER == 1 ]]; then
  STEP="copying the installer into the container"
  run pct push "$CTID" "$HERE/install.sh" /root/rave-lxc/install.sh --perms 0755
  run pct push "$CTID" "$HERE/rave-admin" /root/rave-lxc/rave-admin --perms 0755
else
  STEP="reaching raw.githubusercontent.com over HTTPS from the container (DNS, IPv6 route, proxy?)"
  runlog pct exec "$CTID" -- curl -sS -I --max-time 30 https://raw.githubusercontent.com/
  for f in install.sh rave-admin; do
    STEP="downloading $f from $RAW/$RAVE_INSTALL_REF/deploy/lxc/$f"
    runlog pct exec "$CTID" -- curl -fsSL --retry 3 --max-time 120 -o "/root/rave-lxc/$f" "$RAW/$RAVE_INSTALL_REF/deploy/lxc/$f"
    run pct exec "$CTID" -- test -s "/root/rave-lxc/$f"
    run pct exec "$CTID" -- chmod 0755 "/root/rave-lxc/$f"
  done
fi
msg_ok "Installer in /root/rave-lxc"

# The answers go in a root-only file (the admin password is in it), removed after.
envfile=$(mktemp)
chmod 0600 "$envfile"
trap 'rm -f "$envfile"' EXIT
{
  for v in RAVE_DOMAIN RAVE_HTTPS RAVE_VERSION RAVE_OCR RAVE_OCR_LANGS RAVE_IMAPS RAVE_ADMIN_USER \
    RAVE_ADMIN_PASSWORD RAVE_ADMIN_REQUIRE_2FA RAVE_TIKA RAVE_OFFICE RAVE_CHAT; do
    [[ -n ${!v:-} ]] && printf '%s=%q\n' "$v" "${!v}"
  done
  printf 'RAVE_SOURCE=%q\n' "$RAW/$RAVE_INSTALL_REF/deploy/lxc"
  printf 'RAVE_NONINTERACTIVE=1\n'
} >"$envfile"
if [[ $DRY_RUN == 1 ]]; then
  echo "   (answers for the installer, pushed as /root/rave-lxc/install.env:)"
  grep -v PASSWORD "$envfile" | sed 's/^/     /'
fi
run pct push "$CTID" "$envfile" /root/rave-lxc/install.env --perms 0600

msg_info "Installing Rave (packages, Dovecot, Rave): a few minutes"
STEP="running the installer inside the container (its output is above)"
run pct exec "$CTID" -- bash -c 'export LC_ALL=C.UTF-8; set -a; . /root/rave-lxc/install.env; set +a; rm -f /root/rave-lxc/install.env; bash /root/rave-lxc/install.sh'
# `pct exec` has no /usr/local on its PATH; installers from 0.6.0 did not link rave-admin there.
run pct exec "$CTID" -- ln -sf /usr/local/sbin/rave-admin /usr/sbin/rave-admin
msg_ok "$APP is installed in container $CTID"

if [[ $DRY_RUN == 1 ]]; then
  IP="<container IP>"
else
  IP=$(pct exec "$CTID" -- ip -4 -o addr show dev eth0 | awk '{ print $4 }' | cut -d/ -f1 | head -n 1)
fi
echo
echo "   ${INFO} Container $CTID ($CT_HOSTNAME) at $IP"
case $RAVE_HTTPS in
  caddy) echo "   Open https://$RAVE_DOMAIN once its DNS points at $IP and ports 80/443 reach it." ;;
  proxy) echo "   Point your reverse proxy for https://$RAVE_DOMAIN at http://$IP:3001 (WebSockets on)." ;;
  none) echo "   Open http://${RAVE_DOMAIN:-$IP}:3001 (plain http: a LAN test only)." ;;
esac
echo "   Users:   pct exec $CTID -- rave-admin adduser anna@example.com"
echo "   Update:  pct exec $CTID -- rave-admin update"
echo "   Shell:   pct enter $CTID"
