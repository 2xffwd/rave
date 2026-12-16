#!/usr/bin/env bash
# End-to-end test of the Rave all-in-one image (deploy/aio). Runs it the way
# Unraid and TrueNAS do (docker run, one host folder on /data, settings as
# environment variables, empty fields passed as VAR=""), next to a fake mail
# provider and a stock apache/tika, and removes everything again.
#
#   ./test.sh                               build Rave, rave-office and the AIO from this checkout
#   RAVE_TEST_IMAGE=img:tag ./test.sh       build the AIO on an existing Rave image
#   RAVE_OFFICE_TEST_IMAGE=img:tag ./test.sh  ... and an existing rave-office image
#   AIO_VARIANT=full ./test.sh              build (and test) the full variant
#   RAVE_AIO_TEST_IMAGE=img:tag ./test.sh   test an existing AIO image as it is
#   KEEP=1 ./test.sh                        leave the last container running
#
# Needs docker, curl and jq.
#
# Phase 1, a fresh start: healthy; Files on with FILES_ENABLED left empty; the
#   data folder laid out (rave, mail, auth, ssl) with the right owners and
#   modes; the setup code in the log and the first administrator made with
#   POST /api/setup (wrong code refused, page closed afterwards); sign-in and
#   IMAP from Rave; `rave-aio adduser` and an administrator adding a user in
#   the web (user directory helper); mail fetched from the fake provider and
#   delivered over LMTP with the provider's read state; a password change in
#   the web, then IMAPS on the published port with the new password and not
#   the old; only 3001 and 993 published, and Dovecot's other ports (143, 24,
#   4190, 8080) not reachable from the Docker network; Rave runs as its own
#   user without capabilities, and an administrator's export reads the mail; a
#   mail with a PDF whose text Rave reads itself, without Tika. Office
#   previews: the built-in converter runs as its own user without
#   capabilities and with the stack's limits, on 127.0.0.1 only, as Rave's
#   OFFICE_CLI_URL; a Word, an Excel and an ods attachment's previews convert
#   to a PDF without Gotenberg; no Java, Tika, Gotenberg or LibreOffice in the image; a killed
#   converter is started again.
# Phase 2, restart and recreate: `docker restart` keeps users, mail and the
#   closed setup page, prints no new setup code; data left as an older image
#   (Rave as root) left it is handed to Rave's user, the export reads mail
#   Dovecot had made private, a user added with rave-aio changes their
#   password in the web; recreating the container
#   with TIKA_URL pointing at a stock apache/tika (as a changed form field
#   does) keeps everything, Rave reports Tika connected, and the old PDF's
#   text stays searchable.
# Phase 2b, chat: off by default (no homeserver, no /data/chat); recreated
#   with RAVE_CHAT=on the homeserver (on 127.0.0.1 only) and the chosen
#   bridges start as their own users, Telegram without its API keys and a
#   bridge the image lacks are left out, Rave reports the internal chat, a
#   user turns chat on and the bridges answer whoami with their login flows
#   (no real network sign-ins); ffmpeg converts for them; a killed bridge is
#   started again without Rave restarting; a restart keeps the tokens and
#   the user's chat account; `docker stop` within Docker's default 10 s; chat off
#   again stops it all and keeps /data/chat.
# Full image: every bridge; otherwise the same tests.
# Phase 3, supervision: Dovecot killed inside, the container ends and its
#   restart policy brings it back healthy; `docker stop` ends it with status 0
#   within Docker's default 10 s.
# Phase 4, without the built-in Dovecot: IMAP_HOST set (the fake provider)
#   runs Rave alone (no Dovecot, no mail/auth folders, no first-run page) and
#   signs in there, with FILES_ENABLED=false turning Files off; the full
#   image's Tika and Gotenberg settings from 0.18 (TIKA_URL and
#   OFFICE_CONVERTER_URL naming the built-in ones, RAVE_BUILTIN_TIKA=on,
#   RAVE_BUILTIN_OFFICE=off) are dropped with a note each, and the last turns
#   the Office previews off; RAVE_BUILTIN_IMAP=off without IMAP_HOST, =on
#   with it and a bad RAVE_OFFICE_PREVIEWS stop at start with a clear message.
set -euo pipefail

AIO_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$AIO_DIR/../.." && pwd)

for tool in docker curl jq; do
  command -v "$tool" >/dev/null || {
    echo "test.sh needs $tool" >&2
    exit 2
  }
done

P="raveaiotest$$"
TMP=$(mktemp -d)
NET="$P-net"
AIO="$P-aio"
PROVIDER_IMAGE=${PROVIDER_IMAGE:-dovecot/dovecot:2.4.5}
TIKA_IMAGE=${TIKA_IMAGE:-apache/tika:3.4.0.0}
BUILT=()
PASS=0
FAIL=0

free_port() {
  local p
  while :; do
    p=$((20000 + RANDOM % 20000))
    (exec 3<>"/dev/tcp/127.0.0.1/$p") 2>/dev/null || break
  done
  echo "$p"
}
PORT=$(free_port)
IMAPS_PORT=$(free_port)
API="http://127.0.0.1:$PORT/api"

cleanup() {
  local rc=$?
  if [[ -n ${KEEP:-} ]]; then
    echo "KEEP set: $AIO left running on http://127.0.0.1:$PORT (data: $TMP)."
    echo "Remove with: docker rm -f $AIO $P-provider $P-tika; docker network rm $NET"
    exit "$rc"
  fi
  echo "--- Cleaning up $P"
  docker rm -f "$AIO" "$P-provider" "$P-tika" "$P-once" >/dev/null 2>&1 || true
  # The data folders hold files of root and the mail user.
  if [[ -d $TMP ]]; then
    docker run --rm -v "$TMP:/t" --entrypoint /bin/sh "${IMAGE:-$PROVIDER_IMAGE}" -c 'rm -rf /t/*' >/dev/null 2>&1 || true
  fi
  docker network rm "$NET" >/dev/null 2>&1 || true
  if ((${#BUILT[@]})); then docker image rm -f "${BUILT[@]}" >/dev/null 2>&1 || true; fi
  rm -rf "$TMP"
  exit "$rc"
}
trap cleanup EXIT

ok() {
  PASS=$((PASS + 1))
  echo "  ok   $*"
}
bad() {
  FAIL=$((FAIL + 1))
  echo "  FAIL $*"
}
check() {
  local what=$1
  shift
  if "$@" >/dev/null; then ok "$what"; else bad "$what"; fi
}
refused() { ! "$@"; }
wait_for() {
  local t=$1
  shift
  local end=$((SECONDS + t))
  until "$@"; do
    ((SECONDS < end)) || return 1
    sleep 2
  done
}

# --- The image ------------------------------------------------------------------
# The AIO's pins are tag@digest, the stack's the tag.
pinned_by_digest() { grep -Eqx "ARG $1=[^@ ]+:[^@ ]+@sha256:[0-9a-f]{64}" "$AIO_DIR/Dockerfile"; }
check "the AIO's third-party base pinned by digest" bash -c "$(declare -f pinned_by_digest); AIO_DIR='$AIO_DIR'; pinned_by_digest DOVECOT_IMAGE"
check "RAVE_IMAGE and OFFICE_IMAGE have no default (never latest)" bash -c "grep -qx 'ARG RAVE_IMAGE' '$AIO_DIR/Dockerfile' && grep -qx 'ARG OFFICE_IMAGE' '$AIO_DIR/Dockerfile'"
DOVECOT_PIN=$(sed -n 's/^ARG DOVECOT_IMAGE=\([^@]*\).*/\1/p' "$AIO_DIR/Dockerfile")
STACK_PIN=$(sed -n 's/.*image: \${DOVECOT_IMAGE:-\([^}]*\)}.*/\1/p' "$ROOT/deploy/stack/docker-compose.yml")
check "Dovecot in lockstep with the stack ($DOVECOT_PIN)" [ -n "$DOVECOT_PIN" ] && [ "$DOVECOT_PIN" = "$STACK_PIN" ]
# The Office converter: the stack's settings and defaults
# (compose.convert.yml: `CONVERT_X: ${VAR:-default}`) in rave-aio's, and the
# fonts rave-office installs for the tools' PDFs in the image too.
convert_settings_same() {
  local name value missing=0
  while read -r name value; do
    grep -qF -- "$name=\"$value\"" "$AIO_DIR/rave-aio" || { echo "       not as in the stack: $name: $value" >&2; missing=1; }
  done < <(sed -n 's/^ *\(CONVERT_[A-Z_]*\): \(\${[^}]*}\)$/\1 \2/p' "$ROOT/deploy/stack/compose.convert.yml")
  [[ $(sed -n 's/^ *\(CONVERT_[A-Z_]*\): .*/\1/p' "$ROOT/deploy/stack/compose.convert.yml" | wc -l) -ge 3 ]] && ((missing == 0))
}
check "Office converter: the stack's settings and defaults" convert_settings_same
office_fonts_same() {
  local f missing=0
  for f in $(grep -o 'fonts-[a-z0-9-]*' "$ROOT/deploy/office/Dockerfile" | grep -v '^fonts-noto' | sort -u); do
    grep -q -- "$f" "$AIO_DIR/Dockerfile" || { echo "       not in the AIO: $f" >&2; missing=1; }
  done
  ((missing == 0))
}
check "Office converter: rave-office's fonts for the tools' PDFs" office_fonts_same
# The chat's binaries are the LXC install's pins (deploy/lxc/test.sh ties
# those to the stack's images), and every bridge the stack knows has a user.
check "chat: the image fetches the LXC install's pinned binaries" grep -q 'fetch-chat.sh /tmp/chat-build/rave-admin' "$AIO_DIR/Dockerfile"
stack_bridges() {
  sed -n "s/^\([a-z]*\)|[^|]*|[0-9]*|mautrix-.*/\1/p;s/^KNOWN_BRIDGES='\([a-z]*\)|.*/\1/p" "$ROOT/deploy/stack/chat/init.sh" | sort | tr '\n' ' '
}
image_bridge_users() {
  grep -o 'for b in [a-z ]*; do' "$AIO_DIR/Dockerfile" | head -1 | sed 's/for b in //; s/; do//' | tr ' ' '\n' | sed '/^$/d' | sort | tr '\n' ' '
}
check "chat: a user in the image for every bridge the stack knows" test "$(stack_bridges)" = "$(image_bridge_users)"

if [[ -n ${RAVE_AIO_TEST_IMAGE:-} ]]; then
  IMAGE=$RAVE_AIO_TEST_IMAGE
else
  RAVE_BASE=${RAVE_TEST_IMAGE:-}
  if [[ -z $RAVE_BASE ]]; then
    echo "--- Building Rave from this checkout (cached layers make reruns quick)"
    RAVE_BASE="$P-rave:test"
    BUILT+=("$RAVE_BASE")
    docker build -q -t "$RAVE_BASE" "$ROOT" >/dev/null
  fi
  OFFICE_BASE=${RAVE_OFFICE_TEST_IMAGE:-}
  if [[ -z $OFFICE_BASE ]]; then
    echo "--- Building rave-office from this checkout"
    OFFICE_BASE="$P-office:test"
    BUILT+=("$OFFICE_BASE")
    docker build -q -t "$OFFICE_BASE" "$ROOT/deploy/office" >/dev/null
  fi
  echo "--- Building the ${AIO_VARIANT:-default} AIO image on $RAVE_BASE and $OFFICE_BASE"
  IMAGE="$P-aio:test"
  BUILT+=("$IMAGE")
  docker build -q -f "$AIO_DIR/Dockerfile" --build-arg RAVE_IMAGE="$RAVE_BASE" --build-arg OFFICE_IMAGE="$OFFICE_BASE" \
    --build-arg AIO_VARIANT="${AIO_VARIANT:-default}" --build-arg RAVE_VERSION=test -t "$IMAGE" "$ROOT" >/dev/null
fi
check "the image declares no volume (one /data mapping only)" bash -c "[[ \$(docker image inspect -f '{{json .Config.Volumes}}' '$IMAGE') == null ]]"
check "the image has a healthcheck" bash -c "docker image inspect -f '{{json .Config.Healthcheck.Test}}' '$IMAGE' | grep -q 'rave-aio'"
VARIANT=$(docker image inspect -f '{{index .Config.Labels "se.sensnology.rave.aio-variant"}}' "$IMAGE")
FULL=
[[ $VARIANT != full ]] || FULL=1
echo "--- The $VARIANT image ($IMAGE)"
check "the image's chat scripts are the stack's" bash -c "[[ \$(docker run --rm --entrypoint cat '$IMAGE' /usr/local/lib/rave-aio/chat/init.sh /usr/local/lib/rave-aio/chat/bridge-start.sh | sha256sum) == \$(cat '$ROOT/deploy/stack/chat/init.sh' '$ROOT/deploy/stack/chat/bridge-start.sh' | sha256sum) ]]"

docker network create "$NET" >/dev/null
# The user's "other account" (Gmail, ...): a second Dovecot on plain IMAP 31143.
docker run -d --name "$P-provider" --network "$NET" --network-alias provider -e USER_PASSWORD=provider-pass \
  -v "$ROOT/deploy/stack/test/provider.conf:/etc/dovecot/conf.d/zz-test.conf:ro" "$PROVIDER_IMAGE" >/dev/null

# run_aio <data dir> [docker run options...]: the container as Unraid starts
# it, fields left empty passed as VAR="".
run_aio() {
  local data=$1
  shift
  mkdir -p "$data"
  docker rm -f "$AIO" >/dev/null 2>&1 || true
  docker run -d --name "$AIO" --network "$NET" --restart unless-stopped \
    -p "127.0.0.1:$PORT:3001" -p "127.0.0.1:$IMAPS_PORT:993" -v "$data:/data" \
    -e TZ=Europe/Stockholm -e RAVE_ADMINS= -e TRUSTED_PROXIES= -e TIKA_URL= -e IMAP_HOST= \
    -e RAVE_BUILTIN_IMAP=auto -e RAVE_ADMIN_REQUIRE_2FA=false -e RAVE_CHAT= -e CHAT_BRIDGES= \
    -e RAVE_OFFICE_PREVIEWS= -e OFFICE_CONVERTER_URL= -e OFFICE_CLI_URL= -e FILES_ENABLED= \
    -e FETCH_ALLOW_PLAIN_IMAP=true -e FETCH_ALLOW_PRIVATE_HOSTS=true -e FETCH_ALLOWED_PORTS=31143 \
    "$@" "$IMAGE" >/dev/null
}
health_status() { docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{end}}' "$AIO" 2>/dev/null; }
healthy() { [[ $(health_status) == healthy ]]; }
wait_healthy() { wait_for "${1:-180}" healthy; }
x() { docker exec -i "$AIO" "$@"; }
logs() { docker logs "$AIO" 2>&1; }
container_ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$AIO"; }

# --- Rave API helpers (as deploy/stack/test.sh) -----------------------------------
declare -A ACCOUNT=()
login_status() {
  local name=$1 user=$2 password=$3 body status
  body=$(jq -nc --arg e "$user" --arg p "$password" '{email: $e, password: $p}')
  for _ in 1 2 3 4; do
    status=$(curl -s -o "$TMP/login-$name.json" -w '%{http_code}' -c "$TMP/jar-$name" -H 'X-Requested-With: XMLHttpRequest' \
      -H 'Content-Type: application/json' -d "$body" "$API/auth/login")
    [[ $status == 429 ]] || break
    sleep 13
  done
  ACCOUNT[$name]=$(jq -r '.account.id // empty' "$TMP/login-$name.json" 2>/dev/null)
  echo "$status"
}
login() {
  # Not in $(...): login_status sets ACCOUNT in this shell.
  login_status "$@" >"$TMP/status-$1"
  [[ -n ${ACCOUNT[$1]:-} ]] || {
    echo "       (sign-in as $2: HTTP $(cat "$TMP/status-$1") $(head -c 300 "$TMP/login-$1.json" 2>/dev/null))" >&2
    return 1
  }
}
login_refused() { [[ $(login_status "$@") == 401 ]]; }
api() {
  local name=$1
  shift
  curl -s -b "$TMP/jar-$name" -H "X-Active-Account: ${ACCOUNT[$name]}" \
    -H 'X-Requested-With: XMLHttpRequest' -H 'Content-Type: application/json' "$@"
}
folder_id() { api "$1" "$API/folders" | jq -r --arg n "$2" '.folders[] | select(.name == $n) | .id'; }
subjects() {
  local id
  id=$(folder_id "$1" "$2")
  [[ -n $id ]] || return 0
  api "$1" "$API/folders/$id/messages?refresh=true" | jq -r '.messages[]? | .subject'
}
has_subject() { grep -qxF "$3" < <(subjects "$1" "$2"); }
has_folders() { api "$1" "$API/folders" | jq -e '[.folders[].name] | (index("INBOX") != null and index("Sent") != null)' >/dev/null; }
admin_call() {
  local name=$1 method=$2 path=$3 body=${4:-'{}'}
  local -a data=()
  [[ $method == GET ]] || data=(-d "$body")
  curl -s -o "$TMP/admin.json" -w '%{http_code}' -b "$TMP/jar-$name" -H "X-Active-Account: ${ACCOUNT[$name]}" \
    -H 'X-Requested-With: XMLHttpRequest' -H 'Content-Type: application/json' -X "$method" "${data[@]}" "$API$path"
}
setup_needed() { curl -s "$API/setup" | jq -e '.needed == true' >/dev/null; }
setup_closed() { curl -s "$API/setup" | jq -e '.needed == false' >/dev/null; }
setup_post() {
  curl -s -o "$TMP/setup.json" -w '%{http_code}' -H 'X-Requested-With: XMLHttpRequest' -H 'Content-Type: application/json' \
    -d "$(jq -nc --arg c "$1" --arg l "$2" --arg p "$3" '{code: $c, login: $l, password: $p}')" "$API/setup"
}
# The setup code from the log: the field of the JSON log entry.
setup_code() { logs | grep -o '"setup_code":"[^"]*"' | tail -1 | cut -d'"' -f4; }
tika_status() { api "$1" "$API/status" | jq -r '.search.tika'; }
dove_count() { x doveadm mailbox status -u "$1" messages "$2" 2>/dev/null | sed -n 's/.*messages=\([0-9]*\).*/\1/p'; }
mailbox_has() { [[ $(dove_count "$1" "$2") == "$3" ]]; }
provider_mail() {
  printf 'From: sender@example.org\r\nTo: %s\r\nSubject: %s\r\nMessage-ID: <%s@example.org>\r\nDate: %s\r\n\r\nTest message.\r\n' \
    "$1" "$2" "$3" "$(date -R)" | docker exec -i "$P-provider" doveadm save -u "$1" >/dev/null 2>&1
}
# IMAPS from the host on the published port, as another mail app would.
imaps_login() { curl -sk --max-time 20 -u "$1:$2" "imaps://127.0.0.1:$IMAPS_PORT/" >/dev/null; }
# Search hits: the attachment that matched, one per line.
found_in() {
  subjects "$1" INBOX >/dev/null
  api "$1" -X POST -d "$(jq -nc --arg q "$2" '{q: $q}')" "$API/search" | jq -r '.results[]? | .attachment_match.name // "-"'
}
finds() { [[ $(found_in "$1" "$2") == *"$3"* ]]; }
pdf_mail() {
  {
    printf 'From: shop@example.org\r\nTo: %s\r\nSubject: %s\r\nMessage-ID: <pdf-%s@example.org>\r\nDate: %s\r\n' "$1" "$2" "$$" "$(date -R)"
    printf 'MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary="b0"\r\n\r\n'
    printf -- '--b0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee the attachment.\r\n'
    printf -- '--b0\r\nContent-Type: application/pdf; name="text.pdf"\r\nContent-Disposition: attachment; filename="text.pdf"\r\nContent-Transfer-Encoding: base64\r\n\r\n'
    base64 -w 76 "$ROOT/deploy/stack/test/ocr/text.pdf" | sed 's/$/\r/'
    printf -- '--b0--\r\n'
  } | x doveadm save -u "$1" -m INBOX
}

# office_mail <user> <subject> <file> <content type>: a mail with that
# file from backend/testdata/extract attached.
office_mail() {
  {
    printf 'From: office@example.org\r\nTo: %s\r\nSubject: %s\r\nMessage-ID: <%s-%s@example.org>\r\nDate: %s\r\n' "$1" "$2" "$3" "$$" "$(date -R)"
    printf 'MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary="b0"\r\n\r\n'
    printf -- '--b0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe document is attached.\r\n'
    printf -- '--b0\r\nContent-Type: %s; name="%s"\r\n' "$4" "$3"
    printf 'Content-Disposition: attachment; filename="%s"\r\nContent-Transfer-Encoding: base64\r\n\r\n' "$3"
    base64 -w 76 "$ROOT/backend/testdata/extract/$3" | sed 's/$/\r/'
    printf -- '--b0--\r\n'
  } | x doveadm save -u "$1" -m INBOX
}
# The Office preview of the first attachment of the message with that
# subject: a PDF.
office_preview_pdf() {
  local id msg
  id=$(folder_id "$1" INBOX)
  msg=$(api "$1" "$API/folders/$id/messages?refresh=true" | jq -c --arg s "$2" '[.messages[]? | select(.subject == $s)][0]')
  [[ -n $msg && $msg != null ]] || return 1
  api "$1" -o "$TMP/preview.pdf" "$API/messages/$(jq -r .folder_id <<<"$msg")/$(jq -r .uid <<<"$msg")/attachments/0/preview.pdf" || return 1
  [[ $(head -c 5 "$TMP/preview.pdf") == %PDF- ]]
}

PW_ANNA="anna-test-password-1"
PW_BOB="bob-test-password-1"
PW_CAROL="carol-own-password-1"
DATA="$TMP/appdata"

# ================================================================================
echo "=== Phase 1: fresh start ($AIO, http://127.0.0.1:$PORT)"
run_aio "$DATA"
check "healthy" wait_healthy 180
check "the log names the versions and the built-in mail server" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Rave [0-9a-z.]*, Dovecot $(cut -d: -f2 <<<"${DOVECOT_PIN%-root}") (image $VARIANT); built-in mail server on'"
check "data folder: rave, mail, auth, ssl" bash -c "[[ \$(cd '$DATA' && ls | tr '\n' ' ') == 'auth mail rave ssl ' ]]"
check "data folder: rave/ and auth/ Rave's only (61000)" bash -c "[[ \$(docker exec '$AIO' stat -c '%a %u' /data/rave /data/auth | tr '\n' ' ') == '700 61000 700 61000 ' ]]"
check "data folder: mail/ belongs to the mail user (1000)" bash -c "[[ \$(docker exec '$AIO' stat -c '%u %g' /data/mail) == '1000 1000' ]]"
check "data folder: the user list and doveadm key Rave's only" bash -c "[[ \$(docker exec '$AIO' stat -c '%a %u' /data/auth/passwd /data/auth/doveadm-api.key | tr '\n' ' ') == '600 61000 600 61000 ' ]]"
check "IMAPS certificate made for this install" bash -c "docker exec '$AIO' openssl x509 -in /data/ssl/tls.crt -noout -subject | grep -q 'CN *= *rave'"
files_capability() { curl -s "$API/health" | jq -e '.capabilities | index("files") != null' >/dev/null; }
check "Files on by default (FILES_ENABLED left empty): the log and Rave's capabilities" bash -c "$(declare -f files_capability); $(declare -p API); docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Files: on' && files_capability"
# Rave's own environment (the process whose binary is /app/rav-email-server).
# Found by its command line (/proc/<pid>/exe and environ of another user's
# process need CAP_SYS_PTRACE); the environment is read as Rave's user.
rave_env() { docker exec -u 61000 "$AIO" sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " <"$d/cmdline" 2>/dev/null)" = "/app/rav-email-server " ] && tr "\0" "\n" <"$d/environ"; done' 2>/dev/null; }
check "Rave's environment: production, COOKIE_SECURE=auto, DATA_DIR=/data/rave" bash -c "$(declare -f rave_env x); AIO='$AIO'; e=\$(rave_env); grep -qx ENVIRONMENT=production <<<\"\$e\" && grep -qx COOKIE_SECURE=auto <<<\"\$e\" && grep -qx DATA_DIR=/data/rave <<<\"\$e\""
# Rave's process: its user, MAIL_GID as an extra group, no capabilities.
rave_status() { x sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " <"$d/cmdline" 2>/dev/null)" = "/app/rav-email-server " ] && grep -E "^(Uid|Gid|Groups|CapEff|CapBnd|NoNewPrivs):" "$d/status"; done' 2>/dev/null; }
rave_unprivileged() {
  local st
  st=$(rave_status)
  grep -qP '^Uid:\t61000\t61000\t61000\t61000$' <<<"$st" && grep -qP '^Gid:\t61000\t' <<<"$st" &&
    grep -qP '^Groups:.*\b1000\b' <<<"$st" && grep -qP '^CapEff:\t0+$' <<<"$st" && grep -qP '^CapBnd:\t0+$' <<<"$st" &&
    grep -qP '^NoNewPrivs:\t1$' <<<"$st" || { echo "       $(tr '\n' ' ' <<<"$st")" >&2; return 1; }
}
check "Rave runs as its own user (61000, MAIL_GID 1000 as an extra group), no capabilities" rave_unprivileged
check "Rave's environment: empty fields unset (no TIKA_URL=), no RAVE_BUILTIN_IMAP" bash -c "$(declare -f rave_env x); AIO='$AIO'; e=\$(rave_env); [[ -n \$e ]] && ! grep -q '^TIKA_URL=' <<<\"\$e\" && ! grep -q '^RAVE_BUILTIN_IMAP=' <<<\"\$e\""

check "setup: the page is offered" setup_needed
CODE=$(setup_code)
check "setup: the code is in the log (plain lines too)" bash -c "[[ ${#CODE} -ge 16 ]] && docker logs '$AIO' 2>&1 | grep -A4 'Rave first-run setup' | grep -qF -- '$CODE'"
check "setup: a wrong code is refused" bash -c "[[ \$($(declare -f setup_post); $(declare -p TMP API); setup_post wrong-code-wrong-code anna@example.com '$PW_ANNA') =~ ^4 ]]"
check "setup: the first administrator is made" bash -c "[[ \$($(declare -f setup_post); $(declare -p TMP API); setup_post '$CODE' anna@example.com '$PW_ANNA') == 201 ]]"
check "setup: then closed" setup_closed
check "setup: a second try is refused (410)" bash -c "[[ \$($(declare -f setup_post); $(declare -p TMP API); setup_post '$CODE' eve@example.com eve-password-123) == 410 ]]"
check "setup: anna is in the user list" bash -c "docker exec '$AIO' rave-aio users | jq -e '[.users[].username] == [\"anna@example.com\"]' >/dev/null"
check "setup: recorded in /data/rave/first-admin.json" bash -c "docker exec '$AIO' cat /data/rave/first-admin.json | jq -e '.login == \"anna@example.com\"' >/dev/null"

check "anna signs in (plain http, COOKIE_SECURE=auto)" login anna anna@example.com "$PW_ANNA"
check "the sign-in cookies are not Secure over http" bash -c "[[ \$(awk -F'\t' 'NF >= 7' '$TMP/jar-anna' | wc -l) -gt 0 && -z \$(awk -F'\t' 'NF >= 7 && \$4 == \"TRUE\"' '$TMP/jar-anna') ]]"
check "IMAP from Rave to the built-in Dovecot (INBOX, Sent)" wait_for 30 has_folders anna
check "anna is an administrator" bash -c "$(declare -f api); $(declare -p ACCOUNT TMP API); api anna '$API/auth/accounts' | jq -e '.accounts[] | select(.email == \"anna@example.com\") | .isAdmin == true' >/dev/null"
check "her home is on the data folder" wait_for 20 docker exec "$AIO" test -d /data/mail/example.com/anna/Maildir

# rave-aio adduser (docker exec, password on stdin)
check "rave-aio adduser bob" bash -c "printf '%s\n' '$PW_BOB' | docker exec -i '$AIO' rave-aio adduser bob@example.com"
check "rave-aio adduser: a short password is refused" bash -c "! printf 'short\n' | docker exec -i '$AIO' rave-aio adduser dan@example.com 2>/dev/null"
# Rave lists the users again for an unknown login at most every 2 s (users/listing.rs).
sleep 3
check "bob signs in" login bob bob@example.com "$PW_BOB"
check "bob is no administrator" bash -c "[[ \$($(declare -f admin_call); $(declare -p ACCOUNT TMP API); admin_call bob GET /admin/users) == 403 ]]"

# Administration → Users (the user directory helper through the web)
admin_call anna POST /admin/reauth "{\"password\":\"$PW_ANNA\"}" >/dev/null
admin_call anna POST /admin/users '{"login":"carol@example.com"}' >/dev/null
PW_CAROL_ONCE=$(jq -r '.password // empty' "$TMP/admin.json")
check "admin adds carol in the web (one-time password)" [ "${#PW_CAROL_ONCE}" -ge 20 ]
sleep 3
check "carol signs in with it and must change it" bash -c "$(declare -f login login_status); $(declare -p ACCOUNT TMP API); login carol carol@example.com '$PW_CAROL_ONCE' && jq -e '.account.mustChangePassword == true' '$TMP/login-carol.json' >/dev/null"
login carol carol@example.com "$PW_CAROL_ONCE" || true
api carol -X POST -d "$(jq -nc --arg c "$PW_CAROL_ONCE" --arg n "$PW_CAROL" '{current_password: $c, new_password: $n}')" "$API/auth/password" >"$TMP/carol-pw.json"
check "carol chooses her own password (helper writes the list)" jq -e '.status == "changed"' "$TMP/carol-pw.json"
check "admin lists anna, bob and carol" bash -c "$(declare -f admin_call); $(declare -p ACCOUNT TMP API); admin_call anna GET /admin/users >/dev/null; jq -e '[.users[].login] | sort == [\"anna@example.com\", \"bob@example.com\", \"carol@example.com\"]' '$TMP/admin.json' >/dev/null"

# Fetching from the provider, delivered over LMTP
api anna -X POST -d '{"name":"Provider","host":"provider","port":31143,"security":"plain","username":"anna-ext@provider.test","password":"provider-pass"}' "$API/fetch-accounts" >"$TMP/acct.json"
check "connected account added" jq -e '.id' "$TMP/acct.json" >/dev/null
sleep 3
provider_mail anna-ext@provider.test "Hello anna" hello-anna
provider_mail anna-ext@provider.test "Already read" read-one
docker exec "$P-provider" doveadm flags add -u anna-ext@provider.test '\Seen' mailbox INBOX subject "Already read" >/dev/null 2>&1 || true
api anna -X POST "$API/fetch-accounts/$(jq -r .id "$TMP/acct.json")/fetch" >/dev/null || true
check "fetch + LMTP: delivered into anna's mailbox" wait_for 90 mailbox_has anna@example.com INBOX 2
check "fetch + LMTP: read at the provider arrives read (Sieve before-script)" bash -c "docker exec '$AIO' doveadm fetch -u anna@example.com flags mailbox INBOX subject 'Already read' | grep -q Seen"
check "Rave shows anna the mail" wait_for 30 has_subject anna INBOX "Hello anna"
# Administration → Users → Export: Rave (not root) reads the Maildir files.
export_has() { # export_has <admin> <login> <subject>
  local token
  [[ $(admin_call "$1" POST "/admin/users/$2/export") == 200 ]] || return 1
  token=$(jq -r '.token // empty' "$TMP/admin.json")
  [[ -n $token ]] || return 1
  api "$1" -o "$TMP/export.tar.gz" "$API/admin/exports/$token" || return 1
  tar -xzOf "$TMP/export.tar.gz" 2>/dev/null | grep -F "Subject: $3" >/dev/null
}
admin_call anna POST /admin/reauth "{\"password\":\"$PW_ANNA\"}" >/dev/null
check "export: anna's mail is in it (read by Rave's user)" export_has anna anna@example.com "Hello anna"
check "mail homes: group-readable for the export" bash -c "[[ \$(docker exec '$AIO' find /data/mail/example.com/anna/Maildir -type f ! -perm -040 | wc -l) == 0 ]]"

# Password change in the web, then IMAPS from outside
PW_ANNA2="anna-web-password-2"
api anna -X POST -d "$(jq -nc --arg c "$PW_ANNA" --arg n "$PW_ANNA2" '{current_password: $c, new_password: $n}')" "$API/auth/password" >"$TMP/anna-pw.json"
check "web password change: changed and verified over IMAP" jq -e '.status == "changed" and .verified == true' "$TMP/anna-pw.json"
check "IMAPS on the published port: the new password" imaps_login anna@example.com "$PW_ANNA2"
check "IMAPS: the old password is refused" refused imaps_login anna@example.com "$PW_ANNA"
# From another container on the same network (as with host or macvlan
# networking from the LAN): IMAPS answers, the rest is on 127.0.0.1 only.
not_outside() { ! x nc -z -w 2 "$(container_ip)" "$1"; }
check "Dovecot: plain IMAP, LMTP, ManageSieve and the doveadm API on 127.0.0.1 only" bash -c "$(declare -f container_ip not_outside x); AIO='$AIO'; not_outside 143 && not_outside 24 && not_outside 4190 && not_outside 8080"
check "Dovecot: IMAPS on every address" bash -c "docker exec '$P-provider' nc -z -w 2 '$(container_ip)' 993"
check "only 3001 and 993 are published" bash -c "[[ \$(docker port '$AIO' | cut -d' ' -f1 | sort -u | tr '\n' ' ') == '3001/tcp 993/tcp ' ]]"
PW_ANNA=$PW_ANNA2
login anna anna@example.com "$PW_ANNA" || true

# No Tika: Rave reads the PDF's text itself
api anna -X PUT -d '{"deep_index": true}' "$API/settings/display" >/dev/null
pdf_mail anna@example.com "Invoice with a PDF"
check "Rave lists the PDF mail" wait_for 60 has_subject anna INBOX "Invoice with a PDF"
check "without Tika: Rave reports no Tika" bash -c "[[ \$($(declare -f api tika_status); $(declare -p ACCOUNT TMP API); tika_status anna) != connected ]]"
check "without Tika: the PDF's text is found (Rave reads it itself)" wait_for 300 finds anna xylofon text.pdf

# Office previews: the built-in converter (rave-office-convert and ArtCraft's
# tools), no Gotenberg.
office_capability() { curl -s "$API/health" | jq -e '.capabilities | index("office_preview") != null' >/dev/null; }
check "Office previews: the log names the built-in converter" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Office previews: built-in converter'"
check "Office previews: Rave's OFFICE_CLI_URL is the built-in converter, no OFFICE_CONVERTER_URL" bash -c "$(declare -f rave_env x); AIO='$AIO'; e=\$(rave_env); grep -qx OFFICE_CLI_URL=http://127.0.0.1:3010 <<<\"\$e\" && ! grep -q '^OFFICE_CONVERTER_URL=' <<<\"\$e\" && ! grep -q '^RAVE_OFFICE_' <<<\"\$e\""
# The converter's process: found by its command line, as Rave's.
convert_status() { x sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " <"$d/cmdline" 2>/dev/null)" = "/usr/local/bin/rave-office-convert " ] && grep -E "^(Uid|Gid|Groups|CapEff|CapBnd|NoNewPrivs):" "$d/status" && cat "$d/limits"; done' 2>/dev/null; }
convert_unprivileged() {
  local st
  st=$(convert_status)
  grep -qP '^Uid:\t61012\t61012\t61012\t61012$' <<<"$st" && grep -qP '^Gid:\t61012\t' <<<"$st" &&
    grep -qP '^Groups:\t(61012 ?)?$' <<<"$st" && grep -qP '^CapEff:\t0+$' <<<"$st" && grep -qP '^CapBnd:\t0+$' <<<"$st" &&
    grep -qP '^NoNewPrivs:\t1$' <<<"$st" || { echo "       $(tr '\n' ' ' <<<"$st")" >&2; return 1; }
}
check "Office previews: the converter runs as its own user (rave-office, 61012), no capabilities" wait_for 30 convert_unprivileged
convert_limited() {
  local st
  st=$(convert_status)
  grep -qE '^Max processes +128 +128 ' <<<"$st" && grep -qE '^Max file size +536870912 +536870912 ' <<<"$st" &&
    grep -qE '^Max address space +2147483648 +2147483648 ' <<<"$st" && grep -qE '^Max core file size +0 +0 ' <<<"$st" ||
    { echo "       $(grep -E '^Max (processes|file size|address space|core)' <<<"$st" | tr -s ' ' | tr '\n' ';')" >&2; return 1; }
}
check "Office previews: the converter's limits (128 processes, 512 MB files, 2 GB address space, no core)" convert_limited
# Its directory (documents being converted): made new at each start, its own,
# and in memory when the container has a tmpfs for it (run_aio has none here,
# and Docker's /dev/shm is 64 MB: the log says how).
convert_dir() { x sh -c 'ls -d /run/rave-aio/rave-office-convert.* /dev/shm/rave-office-convert.* 2>/dev/null'; }
convert_dir_own() {
  local d
  d=$(convert_dir)
  [[ $(wc -l <<<"$d") == 1 && -n $d ]] && [[ $(x stat -c '%a %U' "$d" "$d/tmp" | tr '\n' ' ') == '700 rave-office 700 rave-office ' ]]
}
check "Office previews: the converter's directory is its own (0700, rave-office), one of it" convert_dir_own
check "Office previews: without a tmpfs the log says how to keep documents in memory" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Office converter: .*add --tmpfs /run/rave-aio:size=512m'"
loopback_only() { # loopback_only <port>...
  local ip p
  ip=$(container_ip)
  for p; do
    x nc -z 127.0.0.1 "$p" || return 1
    ! x nc -z -w 2 "$ip" "$p" || return 1
  done
}
check "Office previews: the converter listens on 127.0.0.1 only" loopback_only 3010
check "Office previews: ... and nothing else listens on 3010's wildcard" bash -c "! docker exec '$AIO' sh -c 'cat /proc/net/tcp /proc/net/tcp6' | awk '\$4 == \"0A\" { print \$2 }' | grep -qiE '^(00000000|0{32}):0BC2$'"
check "Office previews: Rave offers them" office_capability
office_mail anna@example.com "Letter as Word" sample.docx application/vnd.openxmlformats-officedocument.wordprocessingml.document
check "Office previews: Rave lists the Word mail" wait_for 60 has_subject anna INBOX "Letter as Word"
check "Office previews: the Word attachment's preview converts to a PDF (no Gotenberg)" wait_for 120 office_preview_pdf anna "Letter as Word"
office_mail anna@example.com "Figures as Excel" sample.xlsx application/vnd.openxmlformats-officedocument.spreadsheetml.sheet
check "Office previews: the Excel attachment's preview converts to a PDF (no Gotenberg)" wait_for 120 office_preview_pdf anna "Figures as Excel"
office_mail anna@example.com "Figures as ODS" sample.ods application/vnd.oasis.opendocument.spreadsheet
check "Office previews: the ods attachment's preview converts to a PDF (the CLI, no Gotenberg)" wait_for 120 office_preview_pdf anna "Figures as ODS"
check "Office previews: the converter's log has the conversion" bash -c "docker logs '$AIO' 2>&1 | grep -q '^\[convert\] POST .* 200 '"
no_old_converters() {
  x sh -c '! command -v java && ! command -v gotenberg && ! command -v soffice && ! command -v lok && [ ! -e /opt/tika ] && [ ! -e /usr/lib/libreoffice ] && [ ! -e /opt/gotenberg ] && ! getent passwd rave-tika gotenberg' >/dev/null
}
check "no Java, Tika, Gotenberg or LibreOffice in the image" no_old_converters
convert_pid() { x sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " <"$d/cmdline" 2>/dev/null)" = "/usr/local/bin/rave-office-convert " ] && echo ${d#/proc/}; done; :'; }
# A process of the converter's user that outlives it (what a CLI started).
docker exec -d "$AIO" setpriv --reuid=rave-office --regid=rave-office --clear-groups sleep 600
stray() { x sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " <"$d/cmdline" 2>/dev/null)" = "sleep 600 " ] && echo ${d#/proc/}; done; :'; }
check "Office previews: (a stray process of rave-office's runs)" wait_for 10 bash -c "$(declare -f stray x); AIO='$AIO'; [[ -n \$(stray) ]]"
x kill -9 "$(convert_pid)" >/dev/null 2>&1 || true
check "Office previews: a killed converter is started again" wait_for 30 bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: convert ended (status 137); starting it again'"
check "Office previews: ... after what the old one left running is killed" wait_for 30 bash -c "$(declare -f stray x); AIO='$AIO'; [[ -z \$(stray) ]]"
check "Office previews: ... and answers again" wait_for 30 x curl -fs -o /dev/null http://127.0.0.1:3010/health

# ================================================================================
echo "=== Phase 2: restart and recreate"
# As an older image left them, which ran Rave as root: /data/rave and
# /data/auth root's, the mail homes as Dovecot makes them (0700, 0600).
x sh -c 'chown -R 0:0 /data/rave /data/auth && find /data/mail -mindepth 1 -type d -exec chmod 0700 {} + && find /data/mail -type f -exec chmod 0600 {} +'
SINCE=$(date +%s)
docker restart "$AIO" >/dev/null
check "restart: healthy again" wait_healthy 180
check "restart: an older image's root-owned rave/ and auth/ handed to Rave" bash -c "[[ -z \$(docker exec '$AIO' find /data/rave /data/auth ! -user 61000) ]]"
check "restart: Rave runs as its own user" rave_unprivileged
check "restart: no new setup code in the log" bash -c "! docker logs --since '$SINCE' '$AIO' 2>&1 | grep -q 'first-run setup'"
check "restart: the setup page stays closed" setup_closed
check "restart: anna signs in" login anna anna@example.com "$PW_ANNA"
check "restart: her mail is there" wait_for 30 has_subject anna INBOX "Hello anna"
check "restart: carol's password kept" login carol carol@example.com "$PW_CAROL"
admin_call anna POST /admin/reauth "{\"password\":\"$PW_ANNA\"}" >/dev/null
check "restart: the export reads mail Dovecot had made private" wait_for 20 export_has anna anna@example.com "Hello anna"
check "restart: a user added from the console can change their password in the web" bash -c "printf '%s\n' dave-test-password-1 | docker exec -i '$AIO' rave-aio adduser dave@example.com"
sleep 3
login dave dave@example.com dave-test-password-1 || true
api dave -X POST -d '{"current_password":"dave-test-password-1","new_password":"dave-test-password-2"}' "$API/auth/password" >"$TMP/dave-pw.json"
check "  ... Rave's helper rewrites the list rave-aio wrote" jq -e '.status == "changed"' "$TMP/dave-pw.json"
check "  ... and it stays Rave's" bash -c "[[ \$(docker exec '$AIO' stat -c '%a %u' /data/auth/passwd) == '600 61000' ]]"
check "  ... dave's home group-readable from the start" wait_for 20 bash -c "[[ \$(docker exec '$AIO' stat -c '%a' /data/mail/example.com/dave /data/mail/example.com/dave/Maildir | tr '\n' ' ') == '2750 2750 ' ]]"

echo "--- Starting a stock $TIKA_IMAGE and recreating the container with TIKA_URL"
docker run -d --name "$P-tika" --network "$NET" --network-alias tika "$TIKA_IMAGE" >/dev/null
wait_for 120 docker exec "$P-provider" sh -c 'curl -sf http://tika:9998/version >/dev/null' || true
TIKA_ARGS=(-e TIKA_URL=http://tika:9998)
# With a tmpfs for /run/rave-aio, as the README suggests.
run_aio "$DATA" "${TIKA_ARGS[@]}" --tmpfs /run/rave-aio:size=512m
check "recreate: healthy" wait_healthy 180
check "recreate: the converter's documents in memory (/run/rave-aio is a tmpfs)" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Office converter: documents in memory (/run/rave-aio is a tmpfs)'"
check "recreate: ... its directory on that tmpfs" bash -c "$(declare -f convert_dir x); AIO='$AIO'; d=\$(convert_dir); [[ \$d == /run/rave-aio/* && \$(docker exec '$AIO' stat -f -c %T \"\$d/tmp\") == tmpfs ]]"
check "recreate: no setup page, no code" bash -c "$(declare -f setup_closed); $(declare -p API); setup_closed && ! docker logs '$AIO' 2>&1 | grep -q 'first-run setup'"
check "recreate: anna signs in" login anna anna@example.com "$PW_ANNA"
tika_connected() { [[ $(tika_status anna) == connected ]]; }
check "recreate: Rave reports Tika connected" wait_for 120 tika_connected
check "recreate: the old PDF is still found" wait_for 300 finds anna xylofon text.pdf
check "recreate: mail, users and admin kept" bash -c "$(declare -f api); $(declare -p ACCOUNT TMP API); api anna '$API/auth/accounts' | jq -e '.accounts[0].isAdmin == true' >/dev/null && [[ \$(docker exec '$AIO' rave-aio users | jq '.users | length') == 4 ]]"

check "recreate: the Office preview is still there" office_preview_pdf anna "Letter as Word"
office_mail anna@example.com "Slides as PowerPoint" slides.pptx application/vnd.openxmlformats-officedocument.presentationml.presentation
check "recreate: a PowerPoint attachment converts there" wait_for 120 office_preview_pdf anna "Slides as PowerPoint"

# ================================================================================
echo "=== Phase 2b: chat"
check "chat off by default: the log says so" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: chat off'"
check "chat off by default: no /data/chat" test ! -e "$DATA/chat"
check "chat off by default: no homeserver" refused x nc -z 127.0.0.1 8008
check "chat off by default: Rave has no MATRIX_MODE" bash -c "$(declare -f rave_env x); AIO='$AIO'; e=\$(rave_env); [[ -n \$e ]] && ! grep -q '^MATRIX_MODE=' <<<\"\$e\""
chat_state() { api "$1" "$API/chat/state"; }
check "chat off by default: Rave offers no internal chat" bash -c "$(declare -f api chat_state); $(declare -p ACCOUNT TMP API); [[ \$(chat_state anna | jq -r '.mode') != internal ]]"

# In the default image slack is not there; in the full one it is.
CHAT_LIST=whatsapp,signal,telegram,slack
if [[ -n $FULL ]]; then RUNNING="signal slack whatsapp"; else RUNNING="signal whatsapp"; fi
run_aio "$DATA" "${TIKA_ARGS[@]}" -e RAVE_CHAT=on -e CHAT_BRIDGES="$CHAT_LIST" -e TELEGRAM_API_ID= -e TELEGRAM_API_HASH=
check "chat on: healthy" wait_healthy 180
check "chat on: the log names the bridges" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: chat on: homeserver chat.internal, bridges: whatsapp,signal,telegram'"
check "chat on: Telegram without its API keys is left out" bash -c "docker logs '$AIO' 2>&1 | grep -q 'telegram needs TELEGRAM_API_ID'"
if [[ -z $FULL ]]; then
  check "chat on: a bridge only the full image has is left out" bash -c "docker logs '$AIO' 2>&1 | grep -q 'the slack bridge is not in this image'"
fi
hs_up() { x curl -fsS -o /dev/null http://127.0.0.1:8008/_matrix/client/versions; }
check "chat on: the homeserver answers" wait_for 60 hs_up
check "chat on: the homeserver's admin account was made" bash -c "docker logs '$AIO' 2>&1 | grep -q 'making the homeserver.s admin account'"
check "chat on: its password is not in the log" bash -c "pw=\$(docker exec '$AIO' cat /data/chat/config/secrets/admin_password); [[ \${#pw} -ge 20 ]] && ! docker logs '$AIO' 2>&1 | grep -qF \"\$pw\""
admin_login() {
  x sh -c 'curl -s -o /dev/null -w "%{http_code}" -d "{\"type\":\"m.login.password\",\"identifier\":{\"type\":\"m.id.user\",\"user\":\"_rave_admin\"},\"password\":\"$(cat /data/chat/config/secrets/admin_password)\"}" http://127.0.0.1:8008/_matrix/client/v3/login'
}
check "chat on: the admin account signs in with it" bash -c "$(declare -f admin_login x); AIO='$AIO'; [[ \$(admin_login) == 200 ]]"
# The chat processes: name:uid, from the binaries they run (their command
# line: /proc/<pid>/exe of another user's process needs CAP_SYS_PTRACE).
chat_procs() {
  x sh -c 'for d in /proc/[0-9]*; do e=$(tr "\0" "\n" <$d/cmdline 2>/dev/null | head -n 1) || continue; case $e in /opt/rave-chat/bin/*) echo "${e##*/}:$(awk "/^Uid:/{print \$2}" $d/status)";; esac; done' | sort -u | tr '\n' ' '
}
expected_procs() {
  local b out="continuwuity:61100"
  for b in $RUNNING; do out="$out mautrix-$b:$(x id -u "mautrix-$b")"; done
  tr ' ' '\n' <<<"$out" | sort | tr '\n' ' '
}
procs_as_expected() { [[ $(chat_procs) == "$(expected_procs)" ]]; }
check "chat on: the homeserver and the bridges ($RUNNING) run, each as its own user" wait_for 60 procs_as_expected
bridge_ping() { x curl -s -o /dev/null "http://127.0.0.1:$1/_matrix/app/v1/ping"; }
check "chat on: the WhatsApp bridge answers" wait_for 90 bridge_ping 29318
check "chat on: the Signal bridge answers" wait_for 90 bridge_ping 29328
check "chat on: the homeserver and the bridges on 127.0.0.1 only" bash -c "$(declare -f container_ip not_outside x); AIO='$AIO'; not_outside 8008 && not_outside 29318 && not_outside 29328"
# Inside the container: secrets/ and config/secrets are root-only (700), so a
# test run as an ordinary user (a CI runner) cannot look into them from outside.
check "chat on: data in /data/chat" docker exec "$AIO" sh -c "cd /data/chat && [ -d config/secrets ] && [ -s secrets/registration_token ] && [ -s secrets/bridges.json ] && [ -d matrix ] && [ -d bridges/whatsapp ] && [ -d bridges/signal ]"
check "chat on: secrets root-only, Rave's copy for group rave" bash -c "[[ \$(docker exec '$AIO' stat -c '%a %u %G' /data/chat/config/secrets /data/chat/secrets | tr '\n' ' ') == '700 0 root 750 0 rave ' ]]"
check "chat on: a bridge's directory is its own" bash -c "[[ \$(docker exec '$AIO' stat -c '%a %U' /data/chat/bridges/whatsapp) == '700 mautrix-whatsapp' ]]"
check "chat on: a bridge cannot read Rave's data or another bridge's" bash -c "! docker exec '$AIO' setpriv --reuid=mautrix-whatsapp --regid=mautrix-whatsapp --init-groups ls /data/rave /data/chat/bridges/signal /data/chat/config/secrets >/dev/null 2>&1"
check "chat on: Rave's wiring (MATRIX_MODE=internal, the homeserver on 127.0.0.1)" bash -c "$(declare -f rave_env x); AIO='$AIO'; e=\$(rave_env); grep -qx MATRIX_MODE=internal <<<\"\$e\" && grep -qx MATRIX_HOMESERVER_URL=http://127.0.0.1:8008 <<<\"\$e\" && grep -qx CHAT_SECRETS_DIR=/data/chat/secrets <<<\"\$e\" && ! grep -q '^RAVE_CHAT=' <<<\"\$e\""
# What the bridges ask of it: voice to Opus, video to H.264 and AAC (with a
# generated picture, as the X bridge does), a GIF to WebM (VP9).
ffmpeg_converts() {
  [[ $(x setpriv --reuid=mautrix-whatsapp --regid=mautrix-whatsapp --init-groups sh -c '
    t=$(mktemp -d) && cd "$t" &&
    ffmpeg -v error -f lavfi -i sine=d=1 -c:a libopus voice.ogg &&
    ffmpeg -v error -f lavfi -i color=black:s=64x64:r=5 -f lavfi -i sine=d=1 -c:v h264 -c:a aac -shortest video.mp4 &&
    ffmpeg -v error -f lavfi -i testsrc=s=32x32:r=5:d=1 gif.gif &&
    ffmpeg -v error -i gif.gif -c:v libvpx-vp9 -pix_fmt yuva420p -f webm sticker.webm &&
    for f in voice.ogg video.mp4 sticker.webm; do ffprobe -v error -show_entries stream=codec_name -of csv=p=0 "$f"; done | sort | tr "\n" " "
    cd / && rm -rf "$t"') == 'aac h264 opus vp9 ' ]]
}
check "chat on: ffmpeg converts voice, video and GIFs as a bridge's user" ffmpeg_converts

check "chat on: anna signs in" login anna anna@example.com "$PW_ANNA"
internal_offered() { [[ $(chat_state anna | jq -r '.mode + " " + (.bridges_available | tostring)') == "internal true" ]]; }
check "chat on: Rave offers the internal chat with bridges" wait_for 60 internal_offered
api anna -X POST "$API/chat/connect/internal" >"$TMP/chat-connect.json"
check "chat on: anna turns chat on (an account on chat.internal)" jq -e '.user_id | test("^@.+:chat\\.internal$")' "$TMP/chat-connect.json"
CHAT_USER=$(jq -r '.user_id // empty' "$TMP/chat-connect.json")
# The bridges' double-puppet token acts as Rave's users, not as the
# homeserver's admin account or its server user.
dp_whoami() {
  x sh -c 'curl -s -o /dev/null -w "%{http_code}" -H "Authorization: Bearer $(cat /data/chat/config/secrets/doublepuppet_as_token)" "http://127.0.0.1:8008/_matrix/client/v3/account/whoami?user_id=$1"' sh "$1"
}
check "chat on: the double-puppet token acts as anna's chat account" bash -c "$(declare -f dp_whoami x); AIO='$AIO'; [[ \$(dp_whoami '$CHAT_USER') == 200 ]]"
check "chat on: ... but not as the homeserver's admin or server user" bash -c "$(declare -f dp_whoami x); AIO='$AIO'; [[ \$(dp_whoami '@_rave_admin:chat.internal') =~ ^4 && \$(dp_whoami '@conduit:chat.internal') =~ ^4 ]]"
chat_connected() { [[ $(chat_state anna | jq -r '.connected') == true ]]; }
check "chat on: Rave reports her connected" wait_for 60 chat_connected
# The bridges' provisioning API through Rave: whoami with each one's login
# flows (no network sign-in is tried).
bridges_answer() {
  api anna "$API/chat/bridges" >"$TMP/chat-bridges.json"
  jq -e --arg ids "$1" '[.[] | select(.error == null and (.login_flows | length) > 0) | .id] | sort == ($ids | split(" ") | sort)' \
    <(jq 'if type == "object" then .bridges else . end' "$TMP/chat-bridges.json") >/dev/null
}
check "chat on: every running bridge answers whoami with its login flows ($RUNNING)" wait_for 90 bridges_answer "$RUNNING"
check "chat on: WhatsApp offers a QR login" jq -e '(if type == "object" then .bridges else . end)[] | select(.id == "whatsapp") | .login_flows | map(.id) | index("qr") != null' "$TMP/chat-bridges.json"
sha_secrets() { x sh -c 'cat /data/chat/config/secrets/* | sha256sum'; }
SECRETS_SUM=$(sha_secrets)

echo "--- A bridge killed inside"
RESTARTS=$(docker inspect -f '{{.RestartCount}}' "$AIO")
rave_pid() { x sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " <"$d/cmdline" 2>/dev/null)" = "/app/rav-email-server " ] && echo ${d#/proc/}; done; :'; }
RAVE_PID_BEFORE=$(rave_pid)
x sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" "\n" <$d/cmdline 2>/dev/null | head -n 1)" = /opt/rave-chat/bin/mautrix-whatsapp ] && kill -9 ${d#/proc/}; done; :' || true
check "killed bridge: the log says it is started again" wait_for 30 bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: whatsapp ended (status 137); starting it again'"
check "killed bridge: it answers again" wait_for 90 bridge_ping 29318
rave_kept() { [[ $(docker inspect -f '{{.RestartCount}}' "$AIO") == "$RESTARTS" && -n $RAVE_PID_BEFORE && $(rave_pid) == "$RAVE_PID_BEFORE" ]]; }
check "killed bridge: Rave kept running (same process, no container restart)" rave_kept

echo "--- Restart with chat on"
docker restart "$AIO" >/dev/null
check "chat restart: healthy" wait_healthy 180
check "chat restart: the tokens are kept" bash -c "[[ \$(docker exec '$AIO' sh -c 'cat /data/chat/config/secrets/* | sha256sum') == '$SECRETS_SUM' ]]"
check "chat restart: no second admin account is made" bash -c "! docker exec '$AIO' grep -q create-user /data/chat/config/continuwuity.toml"
check "chat restart: anna signs in" login anna anna@example.com "$PW_ANNA"
check "chat restart: her chat account is back" wait_for 60 chat_connected
check "chat restart: the same account" bash -c "$(declare -f api chat_state); $(declare -p ACCOUNT TMP API); [[ \$(chat_state anna | jq -r .user_id) == '$CHAT_USER' ]]"
check "chat restart: the bridges answer whoami again" wait_for 90 bridges_answer "$RUNNING"

# Docker's default stop timeout (10 s), not the templates' 20 s: status 0
# means rave-aio ended on its own rather than by SIGKILL (137).
START=$SECONDS
docker stop "$AIO" >/dev/null
check "chat on, docker stop (default 10 s): ends with status 0" bash -c "[[ \$(docker inspect -f '{{.State.ExitCode}}' '$AIO') == 0 ]]"
check "chat on, docker stop: within 9 s" [ $((SECONDS - START)) -le 9 ]
check "chat on, docker stop: nothing had to be killed" bash -c "! docker logs '$AIO' 2>&1 | grep -q 'did not stop in'"

echo "--- Chat off again"
run_aio "$DATA" "${TIKA_ARGS[@]}"
check "chat off again: healthy" wait_healthy 180
check "chat off again: the log says the data is kept" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: chat off (its data in /data/chat is kept)'"
check "chat off again: no homeserver, no bridges" bash -c "$(declare -f chat_procs x); AIO='$AIO'; [[ -z \$(chat_procs | tr -d ' ') ]]"
check "chat off again: /data/chat and its tokens are kept" bash -c "[[ \$(docker exec '$AIO' sh -c 'cat /data/chat/config/secrets/* | sha256sum') == '$SECRETS_SUM' ]] && [ -d '$DATA/chat/matrix' ]"
check "chat off again: anna signs in" login anna anna@example.com "$PW_ANNA"

# ================================================================================
echo "=== Phase 3: supervision"
RESTARTS=$(docker inspect -f '{{.RestartCount}}' "$AIO")
x sh -c 'kill -9 "$(cat /run/dovecot/master.pid)"' || true
restarted() { (($(docker inspect -f '{{.RestartCount}}' "$AIO") > RESTARTS)); }
check "Dovecot killed: the container ends and is restarted" wait_for 60 restarted
check "after the restart: healthy" wait_healthy 180
check "after the restart: the log says why" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Dovecot exited'"
check "after the restart: anna signs in" login anna anna@example.com "$PW_ANNA"
START=$SECONDS
docker stop "$AIO" >/dev/null
check "docker stop (default 10 s): ends with status 0" bash -c "[[ \$(docker inspect -f '{{.State.ExitCode}}' '$AIO') == 0 ]]"
check "docker stop: within 9 s" [ $((SECONDS - START)) -le 9 ]
check "docker stop: Rave and Dovecot were stopped in turn" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: stopping'"

# ================================================================================
echo "=== Phase 4: without the built-in Dovecot"
EXT="$TMP/external"
run_aio "$EXT" -e IMAP_HOST=provider -e IMAP_PORT=31143 -e TLS_ENABLED=false -e SMTP_HOST=smtp.invalid -e FILES_ENABLED=false \
  -e TIKA_URL=http://127.0.0.1:9998 -e OFFICE_CONVERTER_URL=http://localhost:3000/ -e RAVE_BUILTIN_TIKA=on -e RAVE_BUILTIN_OFFICE=off
check "IMAP_HOST set: healthy" wait_healthy 180
check "IMAP_HOST set: the log says built-in off" bash -c "docker logs '$AIO' 2>&1 | grep -q 'built-in mail server off (IMAP_HOST=provider)'"
check "IMAP_HOST set: no Dovecot running" refused x nc -z 127.0.0.1 143
check "IMAP_HOST set: only rave/ in the data folder" bash -c "[[ \$(ls '$EXT' | tr '\n' ' ') == 'rave ' ]]"
check "IMAP_HOST set: no first-run page" setup_closed
check "FILES_ENABLED=false: Files off (log and capabilities)" bash -c "$(declare -f files_capability); $(declare -p API); docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Files: off' && ! files_capability"
check "IMAP_HOST set: signs in at the external server" login ext anna-ext@provider.test provider-pass
check "IMAP_HOST set: its folders" bash -c "$(declare -f api); $(declare -p ACCOUNT TMP API); api ext '$API/folders' | jq -e '[.folders[].name] | index(\"INBOX\") != null' >/dev/null"
# This container has the full image's settings from 0.18 (run_aio below).
check "0.18 settings: TIKA_URL of the built-in Tika dropped with a note" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: TIKA_URL=http://127.0.0.1:9998 was the full image.s built-in Tika'"
check "0.18 settings: OFFICE_CONVERTER_URL of the built-in Gotenberg dropped with a note" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: OFFICE_CONVERTER_URL=http://localhost:3000/ was the full image.s built-in Gotenberg'"
check "0.18 settings: RAVE_BUILTIN_TIKA=on ignored with a note" bash -c "docker logs '$AIO' 2>&1 | grep -q 'rave-aio: RAVE_BUILTIN_TIKA=on: ignored'"
check "0.18 settings: RAVE_BUILTIN_OFFICE=off turns the Office previews off" bash -c "docker logs '$AIO' 2>&1 | grep -q 'RAVE_BUILTIN_OFFICE=off read as RAVE_OFFICE_PREVIEWS=off' && docker logs '$AIO' 2>&1 | grep -q 'rave-aio: Office previews: off' && [[ -z \$($(declare -f convert_pid x); AIO='$AIO'; convert_pid) ]]"
check "0.18 settings: Rave has no TIKA_URL, OFFICE_CONVERTER_URL or OFFICE_CLI_URL" bash -c "$(declare -f rave_env x); AIO='$AIO'; e=\$(rave_env); [[ -n \$e ]] && ! grep -qE '^(TIKA_URL|OFFICE_CONVERTER_URL|OFFICE_CLI_URL)=' <<<\"\$e\""
check "0.18 settings: no Office previews" refused office_capability

docker rm -f "$AIO" >/dev/null
once() {
  docker rm -f "$P-once" >/dev/null 2>&1 || true
  mkdir -p "$TMP/once"
  docker run --name "$P-once" -v "$TMP/once:/data" "$@" "$IMAGE" >"$TMP/once.log" 2>&1 && return 1
  return 0
}
check "RAVE_BUILTIN_IMAP=off without IMAP_HOST: stops at start" once -e RAVE_BUILTIN_IMAP=off -e IMAP_HOST=
check "  ... saying IMAP_HOST is needed" grep -q 'RAVE_BUILTIN_IMAP=off needs IMAP_HOST' "$TMP/once.log"
check "RAVE_BUILTIN_IMAP=on with IMAP_HOST: stops at start" once -e RAVE_BUILTIN_IMAP=on -e IMAP_HOST=imap.example.com
check "  ... naming the conflict" grep -q 'RAVE_BUILTIN_IMAP=on, but IMAP_HOST is set' "$TMP/once.log"
check "RAVE_BUILTIN_IMAP=maybe: stops at start" once -e RAVE_BUILTIN_IMAP=maybe
check "RAVE_OFFICE_PREVIEWS=maybe: stops at start" once -e RAVE_OFFICE_PREVIEWS=maybe
check "  ... naming the setting" grep -q 'RAVE_OFFICE_PREVIEWS is on or off' "$TMP/once.log"

echo "=== $PASS passed, $FAIL failed"
((FAIL == 0))
