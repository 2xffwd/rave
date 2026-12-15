#!/bin/sh
# Rave demo: build the seed snapshot, reset to it, guard the disk.
#
#   sudo ./demo.sh setup  once: put DEMO_STATE on its own fixed-size loopback
#                      ext4 image (nodev,nosuid,noexec), so a full demo
#                      cannot fill the host's disk
#   ./demo.sh seed     generate the made-up mailbox, fill Rave (contacts,
#                      calendar, search index, Files) and the chat (a fresh
#                      homeserver, chat_seed.py) with routing off, convert the
#                      office documents into Rave's preview cache with a
#                      Gotenberg that runs only meanwhile, wait for Files'
#                      text and make the thumbnails, take the snapshot, then
#                      start the demo
#   ./demo.sh reset    put the snapshot back and start again
#   ./demo.sh guard    reset early when the live state or the disk is too full
#   ./demo.sh drip     one new chat message (or a short exchange, a reaction)
#                      or, now and then, one new mail in the running demo
#                      (seed/drip.py); the drip timer runs `drip --timer`,
#                      which follows DEMO_DRIP and DEMO_DRIP_INTERVAL
#   ./demo.sh up|down  start or stop the demo (docker compose)
#
# Settings come from .env next to this script (see .env.example). The state
# lives in DEMO_STATE (default ./state): live/ is mounted into the
# containers, snapshot/ is what `reset` restores. File operations on it run
# in a throwaway container (the files belong to the containers' users), so
# this script needs Docker but not root (except `setup`). seed, reset, guard
# and drip take a lock, so they never run over each other; after every start
# the script checks that Rave reports DEMO_MODE and stops it if not.
set -eu
cd "$(dirname "$0")"
# shellcheck disable=SC1091
[ -f .env ] && set -a && . ./.env && set +a

die() { echo "demo.sh: $*" >&2; exit 1; }

STATE=${DEMO_STATE:-./state}
mkdir -p "$STATE"
STATE=$(cd "$STATE" && pwd)
PROXY_NETWORK=${DEMO_PROXY_NETWORK:-rave-demo-proxy}
PYTHON_IMAGE=${SEED_PYTHON_IMAGE:-python:3.13-alpine}
DEMO_USER=${DEMO_USER:-alex@example.com}
HELPER_IMAGE=${DOVECOT_IMAGE:-dovecot/dovecot:2.4.5-root}
MAX_STATE_MB=${DEMO_MAX_STATE_MB:-1024}
MIN_FREE_MB=${DEMO_MIN_FREE_MB:-512}
# The guard resets for a full disk at most this often (seconds); sooner than
# that the disk is full for another reason, and it only alerts.
GUARD_BACKOFF=${DEMO_GUARD_BACKOFF:-1800}
# The lock and the guard's notes: next to the script, not on the state disk
# (which may be full).
RUN_DIR=${DEMO_RUN_DIR:-./.run}
mkdir -p "$RUN_DIR"

# DEMO_USER becomes a path below the state and a line in Dovecot's user
# list: a plain address only (as dovecot/start.sh checks).
case $DEMO_USER in
  *[!A-Za-z0-9.@_+-]* | *..* | .* | @* | *@ | *@*@* | *@.*) die "DEMO_USER must be a plain address like alex@example.com" ;;
  *@*.*) ;;
  *) die "DEMO_USER must be a plain address like alex@example.com" ;;
esac

case ${RAVE_IMAGE:-} in
  *@sha256:* | sha256:*) ;;
  "") case ${1:-} in setup | down | "") ;; *) die "set RAVE_IMAGE to the image, pinned by digest (repo@sha256:...) or by image ID (sha256:...)" ;; esac ;;
  *) echo "demo.sh: note: RAVE_IMAGE=$RAVE_IMAGE is not pinned by digest; a pull or a new tag could swap the image" >&2 ;;
esac

# DEMO_COMPOSE_EXTRA is split into words on purpose ("-f a.yml -f b.yml").
# shellcheck disable=SC2086
compose() { docker compose -f compose.yml ${DEMO_COMPOSE_EXTRA:-} "$@"; }

# What holds files in the state: stopped before the state is copied or
# swapped (the homeserver's database must not change under the copy).
STATEFUL="rave dovecot matrix"
CHAT_NETWORK=${COMPOSE_PROJECT_NAME:-rave-demo}-chat

# Run a shell command as root on the state directory, without network.
on_state() { docker run --rm --network none -v "$STATE:/state" --entrypoint sh "$HELPER_IMAGE" -c "$1"; }

user_dir() {
  domain=${DEMO_USER#*@}
  local=${DEMO_USER%@*}
  echo "vmail/$(echo "$domain" | tr '[:upper:]' '[:lower:]')/$(echo "$local" | tr '[:upper:]' '[:lower:]')"
}

# One of seed/reset/guard/drip/up at a time. `lock wait` waits (up to 15
# minutes), `lock try` gives up at once (the guard and the drip: whatever
# holds the lock is a reset or a seed, which leave a fresh state).
lock() {
  exec 9>"$RUN_DIR/lock"
  if [ "$1" = try ]; then
    flock -n 9 || { echo "Another demo.sh run holds the lock; skipping"; exit 0; }
  else
    flock -w 900 9 || die "timed out waiting for the lock ($RUN_DIR/lock)"
  fi
}

# Rave must say it is in DEMO_MODE: an image without it would serve an
# ordinary, open Rave. Asked over the proxy network, as the proxy would.
check_demo() {
  tries=0
  while [ $tries -lt 45 ]; do
    rc=0
    docker run --rm --network "$PROXY_NETWORK" "$PYTHON_IMAGE" python3 -I -c '
import json, sys, urllib.request
h = json.load(urllib.request.urlopen("http://rave:3001/api/health", timeout=5))
sys.exit(0 if "demo" in h.get("capabilities", []) else 3)' 2>/dev/null || rc=$?
    [ $rc -eq 0 ] && return 0
    [ $rc -eq 3 ] && break
    tries=$((tries + 1))
    sleep 2
  done
  compose stop rave >/dev/null 2>&1 || true
  die "Rave does not report DEMO_MODE (capability \"demo\" in /api/health); stopped it. Check RAVE_IMAGE."
}

start() {
  compose up -d
  check_demo
}

alert() {
  echo "demo.sh: ALERT: $*" >&2
  [ -n "${DEMO_NTFY_URL:-}" ] || return 0
  # At most one alert an hour.
  last=$(cat "$RUN_DIR/alerted" 2>/dev/null || echo 0)
  now=$(date +%s)
  [ $((now - last)) -ge 3600 ] || return 0
  echo "$now" > "$RUN_DIR/alerted"
  curl -fsS -m 10 -H "Title: Rave demo" -d "$*" "$DEMO_NTFY_URL" >/dev/null || echo "demo.sh: could not send the alert" >&2
}

setup() {
  [ "$(id -u)" = 0 ] || die "setup needs root: sudo ./demo.sh setup"
  img=${DEMO_STATE_IMAGE:-/var/lib/rave-demo/state.img}
  size=${DEMO_STATE_IMAGE_GB:-3}
  owner=${DEMO_OWNER:-${SUDO_USER:-rave-demo}}
  if mountpoint -q "$STATE"; then
    echo "$STATE is already a mount point:"; df -h "$STATE"; return 0
  fi
  [ -z "$(ls -A "$STATE")" ] || die "$STATE is not empty; move its contents away first (and seed again afterwards)"
  mkdir -p "$(dirname "$img")"
  if [ ! -e "$img" ]; then
    fallocate -l "${size}G" "$img"
    chmod 600 "$img"
    mkfs.ext4 -q -m 0 -L rave-demo "$img"
    echo "Made $img (${size} GB)"
  fi
  if ! awk -v d="$STATE" '$2 == d { found = 1 } END { exit !found }' /etc/fstab; then
    line="$img $STATE ext4 loop,nodev,nosuid,noexec,noatime 0 2"
    echo "$line" >> /etc/fstab
    echo "Added to /etc/fstab: $line"
  fi
  systemctl daemon-reload 2>/dev/null || true
  mount "$STATE"
  chown "$owner" "$STATE"
  # The lock directory was made as root while running setup; the timers run as the owner.
  [ -d "$RUN_DIR" ] && chown -R "$owner" "$RUN_DIR"
  echo "Mounted:"; df -h "$STATE"
  echo "Next, as $owner: ./demo.sh seed"
}

seed() {
  lock wait
  mountpoint -q "$STATE" || echo "demo.sh: note: $STATE is not a filesystem of its own (sudo ./demo.sh setup)" >&2
  out="$STATE/build"
  # Containers keep a removed directory mounted: stop them before replacing it.
  compose stop $STATEFUL >/dev/null 2>&1 || true
  on_state 'rm -rf /state/build /state/live /state/live.new && mkdir -p /state/build && chown '"$(id -u):$(id -g)"' /state/build'
  python3 seed/generate.py --out "$out" --user "$DEMO_USER" --name "${DEMO_NAME:-Alex Morgan}" \
    --seed "${DEMO_SEED:-42}" ${DEMO_END_DATE:+--end-date "$DEMO_END_DATE"}
  dir=$(user_dir)
  on_state "mkdir -p /state/live/data /state/live/$dir && cp -a /state/build/Maildir /state/live/$dir/ \
    && chown -R 1000:1000 /state/live/vmail && chmod -R go-rwx /state/live/vmail \
    && mkdir -p /state/live/matrix /state/live/chat-config /state/live/chat-secrets \
    && chmod 700 /state/live/matrix /state/live/chat-config /state/live/chat-secrets"
  # The example connected accounts (Gmail-style and work, see generate.py):
  # Rave adds them, switched off, at the demo login's first sign-in, which is
  # seed_api.py's below. The demo itself starts without DEMO_ACCOUNTS.
  accounts=$(python3 -I -c 'import json, sys
print(";".join("|".join(a[k] for k in ("name", "address", "auth", "host")) for a in json.load(open(sys.argv[1]))))' "$out/accounts.json")
  # Routing off while seeding: the proxy must not send visitors to a
  # half-filled demo (the router follows DEMO_TRAEFIK, see README.md).
  DEMO_TRAEFIK=false DEMO_ACCOUNTS="$accounts" DEMO_CHAT_SEEDING=true DEMO_SEEDING=true compose up -d dovecot rave
  check_demo
  # The API part runs on the chat network (Rave has no published port), which
  # reaches Rave and the homeserver: the chat is seeded while Rave is
  # connected, so Rave receives every event and counts the unread ones.
  docker run --rm --network "$CHAT_NETWORK" -v "$PWD/seed:/seed:ro" -v "$out:/build:ro" \
    -v "$STATE/live/chat-config/secrets/admin_password:/run/admin_password:ro" "$PYTHON_IMAGE" \
    python3 -I /seed/seed_api.py --url http://rave:3001 --dir /build --name "${DEMO_NAME:-Alex Morgan}" \
    --chat-hs http://matrix:8008 --chat-admin-password-file /run/admin_password \
    ${DEMO_END_DATE:+--chat-end-date "$DEMO_END_DATE"}
  # With Rave still running (its preview cache is plain files): the office
  # previews, then the second pass, which waits until Files has read every
  # example file (OCR included) and makes the thumbnails of the example
  # files and mail attachments, so the snapshot holds them all.
  if [ "${DEMO_OFFICE_PREVIEWS:-true}" = true ]; then
    warm_office_previews || { stop_office; die "could not pre-convert the office previews (DEMO_OFFICE_PREVIEWS=false skips them)"; }
    stop_office
  fi
  docker run --rm --network "$CHAT_NETWORK" -v "$PWD/seed:/seed:ro" "$PYTHON_IMAGE" \
    python3 -I /seed/seed_api.py --url http://rave:3001 --warm
  compose stop $STATEFUL
  on_state 'rm -rf /state/snapshot /state/build && cp -a /state/live /state/snapshot'
  echo "Snapshot taken: $(on_state 'du -sh /state/snapshot | cut -f1')"
  # Now with routing as configured (and no DEMO_ACCOUNTS: they are in the
  # snapshot; no new chat accounts or rooms).
  DEMO_ACCOUNTS= DEMO_CHAT_SEEDING=false DEMO_SEEDING=false start
}

# The demo serves office previews from Rave's cache only
# (OFFICE_PREVIEW_CACHE_ONLY): fill it once from the seed's attachments, its
# example files and its chat's document (their previews and Files'
# thumbnails) with a Gotenberg that runs only now, on a network of its own
# (compose.yml).
OFFICE_NETWORK=${COMPOSE_PROJECT_NAME:-rave-demo}-office-seed
warm_office_previews() {
  compose --profile seed up -d gotenberg
  docker run --rm --network "$OFFICE_NETWORK" -v "$PWD/seed:/seed:ro" -v "$STATE/build:/build:ro" \
    -v "$STATE/live/data:/data" "$PYTHON_IMAGE" \
    python3 -I /seed/warm_previews.py --maildir /build/Maildir --files /build/files --files /build/chat-files \
    --data /data --user "$DEMO_USER" --converter http://gotenberg:3000
}

stop_office() {
  compose --profile seed rm -fsv gotenberg >/dev/null 2>&1 || true
  docker network rm "$OFFICE_NETWORK" >/dev/null 2>&1 || true
}

# Put the snapshot back. The copy is made next to the live state while the
# demo still runs and swapped in while it is stopped; without room for a
# second copy, the live state goes first.
reset_locked() {
  [ -d "$STATE/snapshot" ] || die "No snapshot yet: run ./demo.sh seed first"
  if on_state 'rm -rf /state/live.new && cp -a /state/snapshot /state/live.new'; then
    compose stop $STATEFUL
    on_state 'rm -rf /state/live.old; if [ -d /state/live ]; then mv /state/live /state/live.old; fi; mv /state/live.new /state/live && rm -rf /state/live.old'
  else
    echo "demo.sh: no room for a second copy; replacing the live state in place" >&2
    compose stop $STATEFUL
    on_state 'rm -rf /state/live.new /state/live && cp -a /state/snapshot /state/live'
  fi
  start
  echo "Reset to the snapshot at $(date -u +%FT%TZ)"
}

reset() {
  lock wait
  reset_locked
}

guard() {
  lock try
  mountpoint -q "$STATE" || echo "demo.sh: note: $STATE is not a filesystem of its own (sudo ./demo.sh setup)" >&2
  # du as root in the helper: vmail belongs to the containers' users.
  used=$(on_state 'du -sm /state/live 2>/dev/null | cut -f1' || echo 0)
  free=$(df -Pm "$STATE" | awk 'NR==2 {print $4}')
  if [ "${used:-0}" -gt "$MAX_STATE_MB" ]; then
    echo "Demo state ${used} MB (max $MAX_STATE_MB): resetting"
    reset_locked
    used=$(on_state 'du -sm /state/live 2>/dev/null | cut -f1' || echo 0)
    [ "${used:-0}" -le "$MAX_STATE_MB" ] || alert "The demo state is ${used} MB right after a reset (max $MAX_STATE_MB): the snapshot is too large; seed again or raise DEMO_MAX_STATE_MB."
  elif [ "${free:-0}" -lt "$MIN_FREE_MB" ]; then
    last=$(cat "$RUN_DIR/guard-reset" 2>/dev/null || echo 0)
    now=$(date +%s)
    if [ $((now - last)) -lt "$GUARD_BACKOFF" ]; then
      alert "Disk under $STATE has ${free} MB free (min $MIN_FREE_MB) although the guard reset the demo $(((now - last) / 60)) min ago; the demo state is ${used} MB. Not resetting again: something else fills the disk."
      return 0
    fi
    echo "Disk free ${free} MB (min $MIN_FREE_MB), demo state ${used} MB: resetting"
    echo "$now" > "$RUN_DIR/guard-reset"
    reset_locked
    free=$(df -Pm "$STATE" | awk 'NR==2 {print $4}')
    [ "${free:-0}" -ge "$MIN_FREE_MB" ] || alert "Disk under $STATE still has only ${free} MB free after a reset (min $MIN_FREE_MB)."
  fi
  return 0
}

# The drip (seed/drip.py): between the hourly resets, a new chat message
# every few minutes and now and then a mail, so visitors see things arrive.
# Harmless by design: it skips (one line, exit 0) while anything else holds
# the lock, while the demo is not running as configured (routing as in .env,
# the homeserver not in seeding mode, Rave healthy and in DEMO_MODE), over
# the hourly cap, and on any error. Its state (the appservice's tokens, the
# last hour's posts) is .run/drip/state.json, mode 600, never printed.
DRIP_DIR=$RUN_DIR/drip
drip_note() { echo "drip: $*"; }

# A random number in 0..n-1.
rand() { echo $(( $(od -An -N2 -tu2 /dev/urandom | tr -d ' ') % $1 )); }

drip() {
  umask 077
  mkdir -p "$DRIP_DIR" || { drip_note "cannot make $DRIP_DIR"; return 0; }
  interval=${DEMO_DRIP_INTERVAL:-5}
  case $interval in '' | *[!0-9]* | 0) drip_note "DEMO_DRIP_INTERVAL must be whole minutes; using 5"; interval=5 ;; esac
  if [ "$1" = --timer ]; then
    case ${DEMO_DRIP:-on} in
      on | true | yes | 1) ;;
      *) return 0 ;;
    esac
    # The timer ticks every minute; run when due (DEMO_DRIP_INTERVAL
    # minutes after the last run, give or take one).
    now=$(date +%s)
    next=$(cat "$DRIP_DIR/next" 2>/dev/null || echo 0)
    case $next in '' | *[!0-9]*) next=0 ;; esac
    [ "$now" -ge "$next" ] || return 0
    echo $((now + interval * 60 - 60 + $(rand 121))) > "$DRIP_DIR/next" || true
  fi
  lock try
  # Running as configured: the three services up, routing as .env has it
  # (seed starts Rave with routing off), the homeserver out of seeding mode.
  rave=$(compose ps -q rave 2>/dev/null) || rave=
  dovecot=$(compose ps -q dovecot 2>/dev/null) || dovecot=
  matrix=$(compose ps -q matrix 2>/dev/null) || matrix=
  if [ -z "$rave" ] || [ -z "$dovecot" ] || [ -z "$matrix" ]; then
    drip_note "the demo is not running; skipping"; return 0
  fi
  routed=$(docker inspect -f '{{index .Config.Labels "traefik.enable"}} {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$rave" 2>/dev/null) || routed=
  if [ "${routed% *}" != "${DEMO_TRAEFIK:-false}" ]; then
    drip_note "Rave is not routed as configured (seeding?); skipping"; return 0
  fi
  case ${routed#* } in healthy | none) ;; *) drip_note "Rave is ${routed#* }; skipping"; return 0 ;; esac
  if ! docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$matrix" 2>/dev/null | grep -qx 'CONTINUWUITY_ALLOW_REGISTRATION=false'; then
    drip_note "the homeserver is in seeding mode; skipping"; return 0
  fi
  # About one run in DEMO_DRIP_MAIL_EVERY delivers a mail (to Dovecot, on
  # the demo network); the others chat (on the chat network).
  every=${DEMO_DRIP_MAIL_EVERY:-5}
  case $every in '' | *[!0-9]* | 0) every=5 ;; esac
  project=${COMPOSE_PROJECT_NAME:-rave-demo}
  if [ "$(rand "$every")" = 0 ]; then
    set -- --mode mail --network "${project}_demo"
  else
    set -- --mode chat --network "$CHAT_NETWORK" \
      --mount "type=bind,src=$STATE/live/chat-config/secrets/admin_password,dst=/run/admin_password,readonly"
  fi
  mode=$2; shift 2
  [ -f "$DRIP_DIR/state.json" ] || : > "$DRIP_DIR/state.json"
  # A small, read-only, unprivileged helper; root inside only to read the
  # admin password (owned by root in the state). --mount fails instead of
  # making a missing file, should the state be half there.
  # A helper left over from a killed run (we hold the lock: none is running).
  docker rm -f "$project-drip" >/dev/null 2>&1 || true
  rc=0
  timeout 180 docker run --rm -i --name "$project-drip" "$@" \
    --read-only --cap-drop ALL --security-opt no-new-privileges --memory 128m --pids-limit 32 \
    --mount "type=bind,src=$PWD/seed,dst=/seed,readonly" "$PYTHON_IMAGE" \
    python3 -I /seed/drip.py --mode "$mode" --user "$DEMO_USER" --name "${DEMO_NAME:-Alex Morgan}" \
    --server-name "${DEMO_CHAT_SERVER_NAME:-chat.internal}" --admin-password-file /run/admin_password \
    --max-per-hour "${DEMO_DRIP_MAX_PER_HOUR:-20}" \
    < "$DRIP_DIR/state.json" > "$DRIP_DIR/state.new" 2> "$DRIP_DIR/log" || rc=$?
  # drip.py logs one or two lines; docker's own errors may be longer.
  head -n 3 "$DRIP_DIR/log" | cut -c 1-300
  if [ $rc -eq 124 ]; then
    docker rm -f "$project-drip" >/dev/null 2>&1 || true
    drip_note "timed out; skipping"
  elif [ $rc -ne 0 ]; then
    drip_note "the helper container failed ($rc); skipping"
  fi
  # drip.py prints the state even after an error (what it did still counts).
  if [ -s "$DRIP_DIR/state.new" ] && [ "$(head -c 1 "$DRIP_DIR/state.new")" = "{" ]; then
    mv "$DRIP_DIR/state.new" "$DRIP_DIR/state.json" || true
  else
    rm -f "$DRIP_DIR/state.new"
  fi
  return 0
}

case ${1:-} in
  setup) setup ;;
  seed) seed ;;
  reset) reset ;;
  guard) guard ;;
  up) lock wait; start ;;
  down) compose down ;;
  drip) drip "${2:-}" ;;
  *) sed -n '2,21p' "$0"; exit 2 ;;
esac
