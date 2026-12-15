#!/usr/bin/env bash
# Offline tests for `./rave-stack update`: fake releases in a directory
# (RAVE_STACK_API, RAVE_STACK_RAW as file:// URLs), a stand-in for docker,
# and stacks made from this checkout's files: a downloaded one and a git
# checkout. No network, no containers.
#
#   deploy/stack/test-update.sh
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
TMP=$(mktemp -d)
trap '[[ -n ${KEEP_TMP:-} ]] || rm -rf "$TMP"' EXIT

PASS=0 FAIL=0
check() {
  local name=$1
  shift
  if "$@"; then
    PASS=$((PASS + 1))
    echo "ok   $name"
  else
    FAIL=$((FAIL + 1))
    echo "FAIL $name"
  fi
}

FILES=(docker-compose.yml compose.build.yml compose.imaps.yml compose.ocr.yml compose.office.yml
  compose.tika.yml compose.convert.yml compose.editors.yml .env.example Caddyfile Caddyfile.editors README.md rave-stack dovecot/dovecot.conf dovecot/start.sh
  tika/Dockerfile tika/install-ocr-langs.sh tika/tika-config.xml tika/tika-config-ocr.xml)

# --- docker stand-in -------------------------------------------------------------
mkdir -p "$TMP/bin"
cat >"$TMP/bin/docker" <<'EOF'
#!/usr/bin/env bash
echo "docker $* | COMPOSE_FILE=${COMPOSE_FILE-unset}" >>"$FAKE_LOG"
# The services of the --profile flags given, else of COMPOSE_PROFILES in
# the stack's .env (${CHAT_BRIDGES} filled in), as compose would run them.
config_services() {
  local dir="" profiles="" p a prev=""
  for a in "$@"; do
    [[ $prev == --project-directory ]] && dir=$a
    [[ $prev == --profile ]] && profiles+=",$a"
    prev=$a
  done
  if [[ -z $profiles && -f $dir/.env ]]; then
    local bridges
    bridges=$(sed -n 's/^CHAT_BRIDGES=//p' "$dir/.env" | tail -n 1)
    profiles=$(sed -n 's/^COMPOSE_PROFILES=//p' "$dir/.env" | tail -n 1)
    profiles=${profiles%%[[:space:]]#*}
    profiles=${profiles//[\"\']/}
    profiles=${profiles//'${CHAT_BRIDGES}'/$bridges}
  fi
  # The default files' services (FAKE_SERVICES: compose.tika.yml adds tika).
  printf '%b' "${FAKE_SERVICES:-rave\ndovecot\n}"
  for p in ${profiles//,/ }; do
    case $p in
      caddy) echo caddy ;;
      chat) printf 'chat-init\nmatrix-admin\nmatrix\nmautrix-whatsapp\nmautrix-signal\n' ;;
      whatsapp | signal) ;;
      *) echo "mautrix-$p" ;;
    esac
  done
}
case " $* " in
  *" ps --services --status running "*) printf '%s\n' "${FAKE_RUNNING:-rave dovecot tika}" | tr ' ' '\n' ;;
  *" ps -a --services "*) printf '%s\n' "${FAKE_RUNNING:-rave dovecot tika}" | tr ' ' '\n' ;;
  *" config --services "*) config_services "$@" ;;
  *" ps --format "*) echo "SERVICE IMAGE STATUS" ;;
  *" pull "*)
    # A RAVE_IMAGE that only exists here (built by hand): compose exits 18.
    if [[ ${FAKE_PULL_DENIED:-0} == 1 ]]; then
      echo "Error response from daemon: pull access denied for rav-local, repository does not exist or may require 'docker login'" >&2
      exit 18
    fi
    ;;
  *" exec "*" doveconf "*) [[ ${FAKE_DOVECONF_FAIL:-0} == 1 ]] && exit 1 ;;
  # A tika container left by an older docker-compose.yml (FAKE_TIKA_ID).
  *" ps -a -q "*"com.docker.compose.service=tika"*) [[ -n ${FAKE_TIKA_ID:-} ]] && echo "$FAKE_TIKA_ID" ;;
  # The image compose.ocr.yml built up to 0.17 (FAKE_OCR_IMAGE=1: it is here).
  *" image inspect "*) [[ ${FAKE_OCR_IMAGE:-0} == 1 ]] || exit 1 ;;
esac
exit 0
EOF
chmod +x "$TMP/bin/docker"
export PATH="$TMP/bin:$PATH" FAKE_LOG=$TMP/docker.log
# What the dry run may ask docker: what runs and what .env turns on.
READ_ONLY=' ps --services --status running | ps -a --services | config --services | ps -a -q | image inspect '
# Must not win over .env's COMPOSE_FILE.
export COMPOSE_FILE=from-the-shell.yml

# --- Fake releases: v0.8.0 = this checkout's files, v0.9.0 changes some ----------
API=$TMP/api RAW=$TMP/raw
mkdir -p "$API/releases"
echo '{"url": "x", "tag_name": "v0.9.0", "name": "Rave 0.9.0"}' >"$API/releases/latest"
echo '[{"name": "v0.9.0"}, {"name": "v0.8.0"}]' >"$API/tags"
release() { # release <tag>: deploy/stack of that fake release
  echo "$RAW/$1/deploy/stack"
}
R8=$(release v0.8.0) R9=$(release v0.9.0)
for f in "${FILES[@]}"; do
  mkdir -p "$(dirname "$R8/$f")" "$(dirname "$R9/$f")"
  cp "$HERE/$f" "$R8/$f"
  cp "$HERE/$f" "$R9/$f"
done
echo "# changed in 0.9.0" >>"$R9/dovecot/dovecot.conf"
echo "# changed in 0.9.0" >>"$R9/docker-compose.yml"
echo "# changed in 0.9.0" >>"$R9/tika/tika-config-ocr.xml"
printf '%s\n' '# New in 0.9.0' 'NEW_SETTING=1' '#OTHER_NEW=2' 'RAVE_DOMAIN_ALIAS=' >>"$R9/.env.example"
export RAVE_STACK_API=file://$API RAVE_STACK_RAW=file://$RAW

tree_sum() { # every file below a directory, with its content
  (cd "$1" && find . -type f ! -path './.git/*' -print0 | sort -z | xargs -0 sha256sum)
}

# --- A downloaded stack at 0.8.0, with the administrator's changes -----------------
S=$TMP/stack
mkdir -p "$S"
cp -R "$R8/." "$S/"
echo "# my own change" >>"$S/docker-compose.yml"
rm "$S/tika/tika-config-ocr.xml"
printf 'RAVE_DOMAIN=mail.example.test\nCOMPOSE_FILE=docker-compose.yml:compose.office.yml\nRAVE_DOMAIN_ALIAS=x\n' >"$S/.env"
env_sum=$(sha256sum <"$S/.env")

# Dry run: says what it would do, changes nothing.
before=$(tree_sum "$S")
: >"$FAKE_LOG"
check "dry run: runs" bash -c "bash '$S/rave-stack' update --dry-run >'$TMP/out' 2>&1"
check "dry run: nothing changed in the stack" test "$before" = "$(tree_sum "$S")"
check "dry run: docker only asked what runs" bash -c "! grep -Ev '$READ_ONLY' '$FAKE_LOG' | grep -q ."
check "dry run: the latest release" grep -q 'to v0.9.0 (dry run' "$TMP/out"
check "dry run: changed file would be updated" grep -q 'dovecot/dovecot.conf: would be updated' "$TMP/out"
check "dry run: .env.example would be updated" grep -q '\.env\.example: would be updated' "$TMP/out"
check "dry run: missing file would be added" grep -q 'tika/tika-config-ocr.xml: new in v0.9.0, would be added' "$TMP/out"
check "dry run: edited file would be kept" grep -q 'docker-compose.yml: changed here, so kept; v0.9.0.s version would be written to docker-compose.yml.new' "$TMP/out"
check "dry run: diff hint" grep -q 'diff -u docker-compose.yml docker-compose.yml.new' "$TMP/out"
check "dry run: unchanged files are not listed" bash -c "! grep -q 'Caddyfile' '$TMP/out'"
check "dry run: new variables listed" bash -c "grep -qx '  NEW_SETTING' '$TMP/out' && grep -qx '  OTHER_NEW' '$TMP/out'"
check "dry run: a new variable set in .env is marked" grep -qx '  RAVE_DOMAIN_ALIAS (already set in .env)' "$TMP/out"
check "dry run: old variables not listed" bash -c "! grep -qx '  RAVE_DOMAIN' '$TMP/out'"
check "dry run: would restart dovecot" grep -q 'restart dovecot' "$TMP/out"
check "dry run: says why dovecot would restart" grep -q 'would restart dovecot (its files changed)' "$TMP/out"

# The update.
: >"$FAKE_LOG"
check "update: runs" bash -c "bash '$S/rave-stack' update >'$TMP/out' 2>&1"
check "update: .env untouched" test "$env_sum" = "$(sha256sum <"$S/.env")"
check "update: changed file replaced" cmp -s "$R9/dovecot/dovecot.conf" "$S/dovecot/dovecot.conf"
check "update: .env.example replaced" cmp -s "$R9/.env.example" "$S/.env.example"
check "update: missing file added" cmp -s "$R9/tika/tika-config-ocr.xml" "$S/tika/tika-config-ocr.xml"
check "update: edited file kept" grep -q '# my own change' "$S/docker-compose.yml"
check "update: the release's beside it" cmp -s "$R9/docker-compose.yml" "$S/docker-compose.yml.new"
check "update: scripts stay executable" test -x "$S/dovecot/start.sh" -a -x "$S/rave-stack"
check "update: manifest written" grep -q "  dovecot/dovecot.conf$" "$S/.rave-stack.sums"
check "update: pulled with .env's COMPOSE_FILE" grep -q 'pull --ignore-buildable --ignore-pull-failures | COMPOSE_FILE=docker-compose.yml:compose.office.yml$' "$FAKE_LOG"
check "update: up -d" grep -q 'up -d --build | COMPOSE_FILE=docker-compose.yml:compose.office.yml$' "$FAKE_LOG"
check "update: dovecot restarted" grep -q 'restart dovecot' "$FAKE_LOG"
check "update: tika not restarted (only its OCR image changed)" bash -c "! grep -q 'restart tika' '$FAKE_LOG'"
check "update: status shown" grep -q 'ps --format' "$FAKE_LOG"
check "update: no stray files" bash -c "! find '$S' -name '*.rave-stack-tmp' -o -name '.env.example.before*' | grep -q ."

# Again: nothing to replace; the edited file is still the admin's.
rm "$S/docker-compose.yml.new"
before=$(tree_sum "$S")
: >"$FAKE_LOG"
check "again: runs" bash -c "bash '$S/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "again: nothing changed (but the records' dates)" diff <(grep -Ev 'rave-stack.(sums|applied)$' <<<"$before") <(tree_sum "$S" | grep -Ev 'rave-stack.(sums|applied)$')
check "again: edited file kept without a new .new" bash -c "grep -q '# my own change' '$S/docker-compose.yml' && grep -q '1 changed here that v0.9.0 does not change' '$TMP/out'"
check "again: no restart" bash -c "! grep -q ' restart ' '$FAKE_LOG'"

# A file changed after an update (the manifest knows the release's version): kept.
echo "# tuned" >>"$S/tika/tika-config.xml"
check "after an update: dry run" bash -c "bash '$S/rave-stack' update v0.8.0 --dry-run >'$TMP/out' 2>&1"
check "after an update: dovecot.conf back to 0.8.0 would be updated" grep -q 'dovecot/dovecot.conf: would be updated' "$TMP/out"
check "after an update: own change the release does not touch: kept quietly" bash -c "! grep -q 'tika-config.xml: changed here' '$TMP/out' && grep -q '1 changed here that v0.8.0 does not change' '$TMP/out'"
check "after an update: own change not applied yet: says so" grep -q 'tika/tika-config.xml: changed since the last update applied it' "$TMP/out"
check "after an update: own change not applied yet: tika would restart" grep -q 'would restart tika (its files changed)' "$TMP/out"

# A release with a newer rave-stack: that one runs the update.
R10=$(release v1.0.0)
mkdir -p "$R10"
cp -R "$R9/." "$R10/"
sed -i 's|^cmd_update() {$|&\n  echo "THE NEW RAVE-STACK RUNS"|' "$R10/rave-stack"
check "newer rave-stack: runs" bash -c "bash '$S/rave-stack' update 1.0.0 --dry-run >'$TMP/out' 2>&1"
check "newer rave-stack: it ran" grep -q 'THE NEW RAVE-STACK RUNS' "$TMP/out"
check "newer rave-stack: on this stack" grep -q "to v1.0.0 (dry run" "$TMP/out"
check "newer rave-stack: would replace this one" grep -q 'rave-stack: would be updated' "$TMP/out"
check "newer rave-stack: no temporary copy left" bash -c "! ls '${TMPDIR:-/tmp}'/rave-stack.* 2>/dev/null | xargs -r grep -l 'THE NEW RAVE-STACK RUNS' | grep -q ."
check "no such release: fails" bash -c "! bash '$S/rave-stack' update 7.7.7 --dry-run >/dev/null 2>&1"
check "not a version: fails" bash -c "! bash '$S/rave-stack' update banana --dry-run >/dev/null 2>&1"

# --- Chat: the profiles come from .env, not from what runs ------------------------
chat_stack() { # chat_stack <dir> <.env lines...>: a stack at 0.9.0 with that .env
  rm -rf "$1"
  mkdir -p "$1"
  cp -R "$R9/." "$1/"
  printf '%s\n' "${@:2}" >"$1/.env"
  chmod 600 "$1/.env"
}
CHAT_RUNNING="rave dovecot tika matrix mautrix-whatsapp mautrix-signal mautrix-telegram"
up_line() { grep ' up -d' "$FAKE_LOG"; }

H1=$TMP/chat1
chat_stack "$H1" 'RAVE_DOMAIN=mail.example.test'
: >"$FAKE_LOG"
check "chat off in .env, dry run: runs" bash -c "FAKE_RUNNING='$CHAT_RUNNING' bash '$H1/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1"
check "chat off in .env, dry run: says it would stop chat" grep -q 'would stop and remove matrix mautrix-whatsapp mautrix-signal mautrix-telegram' "$TMP/out"
check "chat off in .env, dry run: nothing stopped" bash -c "! grep -q ' rm ' '$FAKE_LOG'"
: >"$FAKE_LOG"
check "chat off in .env: update runs" bash -c "FAKE_RUNNING='$CHAT_RUNNING' bash '$H1/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "chat off in .env: chat stopped and removed" grep -q ' rm --stop --force matrix mautrix-whatsapp mautrix-signal mautrix-telegram ' "$FAKE_LOG"
check "chat off in .env: says so" grep -q 'stopping and removing matrix mautrix-whatsapp mautrix-signal mautrix-telegram' "$TMP/out"
check "chat off in .env: up -d without chat's profiles" bash -c "up_line() { grep ' up -d' '$FAKE_LOG'; }; up_line | grep -q . && ! up_line | grep -q -- '--profile'"
check "chat off in .env: no volume removed" bash -c "! grep -Eq ' volume rm | down ' '$FAKE_LOG'"

H2=$TMP/chat2
chat_stack "$H2" 'CHAT_BRIDGES=whatsapp,signal,telegram' 'COMPOSE_PROFILES=chat,${CHAT_BRIDGES}' 'MATRIX_MODE=internal'
: >"$FAKE_LOG"
check "chat on in .env: update runs" bash -c "FAKE_RUNNING='$CHAT_RUNNING' bash '$H2/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "chat on in .env: nothing removed" bash -c "! grep -q ' rm ' '$FAKE_LOG'"
check "chat on in .env: up -d with chat and telegram" bash -c "grep -q -- '--profile chat --profile telegram up -d' '$FAKE_LOG'"
check "chat on in .env: pulled with them" bash -c "grep -q -- '--profile chat --profile telegram pull' '$FAKE_LOG'"

H3=$TMP/chat3
chat_stack "$H3" 'CHAT_BRIDGES=whatsapp,signal' 'COMPOSE_PROFILES=chat,${CHAT_BRIDGES}' 'MATRIX_MODE=internal'
: >"$FAKE_LOG"
check "a bridge taken out of .env: update runs" bash -c "FAKE_RUNNING='$CHAT_RUNNING' bash '$H3/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "a bridge taken out of .env: only it is removed" grep -q ' rm --stop --force mautrix-telegram ' "$FAKE_LOG"
check "a bridge taken out of .env: chat stays" bash -c "grep -q -- '--profile chat up -d' '$FAKE_LOG'"

H4=$TMP/chat4
chat_stack "$H4" 'MATRIX_MODE=internal'
: >"$FAKE_LOG"
check "chat started by hand (--profile chat): update runs" bash -c "FAKE_RUNNING='$CHAT_RUNNING caddy' bash '$H4/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "chat started by hand: kept as it runs" bash -c "grep -q -- '--profile caddy --profile chat --profile telegram up -d' '$FAKE_LOG' && ! grep -q ' rm ' '$FAKE_LOG'"
check "chat started by hand: warns" grep -q 'COMPOSE_PROFILES in .env does not turn it on' "$TMP/out"

# ./rave-stack chat off and on.
H5=$TMP/chat5
chat_stack "$H5" 'RAVE_DOMAIN=mail.example.test' 'CHAT_BRIDGES=whatsapp,signal,telegram' 'COMPOSE_PROFILES="caddy,chat,${CHAT_BRIDGES}"  # https and chat' 'MATRIX_MODE=internal'
: >"$FAKE_LOG"
check "chat off: runs" bash -c "FAKE_RUNNING='$CHAT_RUNNING caddy' bash '$H5/rave-stack' chat off >'$TMP/out' 2>&1"
check "chat off: COMPOSE_PROFILES keeps caddy, quotes and comment" grep -qx 'COMPOSE_PROFILES="caddy"  # https and chat' "$H5/.env"
check "chat off: MATRIX_MODE commented out" grep -qx '#MATRIX_MODE=internal' "$H5/.env"
check "chat off: other lines kept" bash -c "grep -qx 'RAVE_DOMAIN=mail.example.test' '$H5/.env' && grep -qx 'CHAT_BRIDGES=whatsapp,signal,telegram' '$H5/.env' && test \$(wc -l <'$H5/.env') -eq 4"
check "chat off: mode kept" test "$(stat -c %a "$H5/.env")" = 600
check "chat off: chat removed" grep -q ' rm --stop --force matrix mautrix-whatsapp mautrix-signal mautrix-telegram ' "$FAKE_LOG"
check "chat off: up -d with caddy only" bash -c "grep -q -- '--profile caddy up -d' '$FAKE_LOG' && ! grep -q -- '--profile chat' '$FAKE_LOG'"
check "chat off: says the volumes stay" grep -q 'volumes stay' "$TMP/out"
check "chat off again: nothing to change" bash -c "FAKE_RUNNING='rave dovecot tika caddy' bash '$H5/rave-stack' chat off >'$TMP/out' 2>&1 && grep -q 'chat off already' '$TMP/out'"
: >"$FAKE_LOG"
check "chat on: runs" bash -c "FAKE_RUNNING='rave dovecot tika caddy' bash '$H5/rave-stack' chat on >'$TMP/out' 2>&1"
check "chat on: COMPOSE_PROFILES gets chat and the bridges" grep -qx 'COMPOSE_PROFILES="caddy,chat,${CHAT_BRIDGES}"  # https and chat' "$H5/.env"
check "chat on: MATRIX_MODE back" bash -c "grep -qx 'MATRIX_MODE=internal' '$H5/.env' && test \$(wc -l <'$H5/.env') -eq 4"
check "chat on: up -d with chat and telegram" bash -c "grep -q -- '--profile caddy --profile chat --profile telegram up -d' '$FAKE_LOG'"

# From .env.example: chat on uses its commented lines, chat off comments them again.
H6=$TMP/chat6
chat_stack "$H6"
cp "$H6/.env.example" "$H6/.env"
check "chat on from .env.example: runs" bash -c "bash '$H6/rave-stack' chat on >'$TMP/out' 2>&1"
check "chat on from .env.example: one COMPOSE_PROFILES, chat only" bash -c "test \"\$(grep -E '^COMPOSE_PROFILES=' '$H6/.env')\" = 'COMPOSE_PROFILES=chat'"
check "chat on from .env.example: MATRIX_MODE=internal once" bash -c "test \"\$(grep -c '^MATRIX_MODE=' '$H6/.env')\" = 1 && grep -qx 'MATRIX_MODE=internal' '$H6/.env'"
check "chat on from .env.example: no line added" test "$(wc -l <"$H6/.env")" = "$(wc -l <"$H6/.env.example")"
check "chat off after: back to .env.example" bash -c "bash '$H6/rave-stack' chat off >'$TMP/out' 2>&1 && diff -u '$H6/.env.example' '$H6/.env' | sed -n '/^[-+][^-+]/p' | grep -v '^[-+]#COMPOSE_PROFILES=chat' | (! grep -q .)"
check "chat: bad argument fails" bash -c "! bash '$H6/rave-stack' chat maybe >/dev/null 2>&1"

# --- compose.ocr.yml (OCR in Tika, empty since 0.18) leaves COMPOSE_FILE ----------
ocr_stack() { # ocr_stack <dir> <COMPOSE_FILE line>: a 0.9.0 stack with that line in .env
  mkdir -p "$1"
  cp -R "$R9/." "$1/"
  printf 'RAVE_DOMAIN=mail.example.test\n%s\nTIKA_OCR_LANGS=swe+eng\n' "$2" >"$1/.env"
  chmod 0600 "$1/.env"
}
O1=$TMP/ocr1
ocr_stack "$O1" 'COMPOSE_FILE=docker-compose.yml:compose.ocr.yml:compose.office.yml'
before=$(sha256sum <"$O1/.env")
check "compose.ocr.yml: dry run says so" bash -c "bash '$O1/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1 && grep -q 'compose.ocr.yml would be taken out of COMPOSE_FILE' '$TMP/out'"
check "compose.ocr.yml: dry run leaves .env" test "$before" = "$(sha256sum <"$O1/.env")"
check "compose.ocr.yml: no OCR image here, nothing said of it" bash -c "! grep -q 'rave-tika-ocr' '$TMP/out'"
check "compose.ocr.yml, OCR image here: dry run says how to remove it" bash -c "FAKE_OCR_IMAGE=1 bash '$O1/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1 && grep -q 'docker image rm rave-tika-ocr:local' '$TMP/out'"
check "compose.ocr.yml, OCR image here: dry run removes nothing" bash -c "! grep -q 'image rm' '$FAKE_LOG'"
: >"$FAKE_LOG"
check "compose.ocr.yml: update runs" bash -c "bash '$O1/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "compose.ocr.yml: taken out, the rest kept" grep -qx 'COMPOSE_FILE=docker-compose.yml:compose.office.yml' "$O1/.env"
check "compose.ocr.yml: other lines untouched" bash -c "grep -qx 'RAVE_DOMAIN=mail.example.test' '$O1/.env' && grep -qx 'TIKA_OCR_LANGS=swe+eng' '$O1/.env' && test \$(wc -l <'$O1/.env') -eq 3"
check "compose.ocr.yml: mode kept" test "$(stat -c %a "$O1/.env")" = 600
check "compose.ocr.yml: output says so" grep -q '.env: compose.ocr.yml taken out of COMPOSE_FILE' "$TMP/out"
check "compose.ocr.yml: compose runs without it" grep -q 'up -d --build | COMPOSE_FILE=docker-compose.yml:compose.office.yml$' "$FAKE_LOG"
check "compose.ocr.yml: again, nothing to do" bash -c "bash '$O1/rave-stack' update 0.9.0 >'$TMP/out' 2>&1 && ! grep -q 'compose.ocr.yml' '$TMP/out'"
O2=$TMP/ocr2
ocr_stack "$O2" 'COMPOSE_FILE="docker-compose.yml:./compose.ocr.yml"'
check "compose.ocr.yml alone, quoted: update runs" bash -c "bash '$O2/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "compose.ocr.yml alone, quoted: docker-compose.yml left" grep -qx 'COMPOSE_FILE="docker-compose.yml"' "$O2/.env"
check "compose.ocr.yml: the shipped file is a valid, empty compose file" grep -qx 'services: {}' "$HERE/compose.ocr.yml"
# The line the 0.17 README gave, comment and all: the comment stays, the value loses compose.ocr.yml.
O3=$TMP/ocr3
ocr_stack "$O3" "COMPOSE_FILE=docker-compose.yml:compose.ocr.yml   # with other overrides: join them with ':'"
: >"$FAKE_LOG"
check "compose.ocr.yml with a comment: update runs" bash -c "bash '$O3/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "compose.ocr.yml with a comment: taken out, comment kept" grep -qx "COMPOSE_FILE=docker-compose.yml   # with other overrides: join them with ':'" "$O3/.env"
check "compose.ocr.yml with a comment: output says so" grep -q '.env: compose.ocr.yml taken out of COMPOSE_FILE' "$TMP/out"
check "compose.ocr.yml with a comment: compose gets the value only" grep -q 'up -d --build | COMPOSE_FILE=docker-compose.yml$' "$FAKE_LOG"
check "compose.ocr.yml with a comment: again, nothing said" bash -c "bash '$O3/rave-stack' update 0.9.0 >'$TMP/out' 2>&1 && ! grep -q 'compose.ocr.yml taken out' '$TMP/out'"
O4=$TMP/ocr4
ocr_stack "$O4" "COMPOSE_FILE='docker-compose.yml:compose.ocr.yml:compose.office.yml' # quoted"
check "compose.ocr.yml quoted with a comment: update runs" bash -c "bash '$O4/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "compose.ocr.yml quoted with a comment: taken out" grep -qx "COMPOSE_FILE='docker-compose.yml:compose.office.yml' # quoted" "$O4/.env"
# A comment that names compose.ocr.yml, the value without it: nothing to do, nothing said.
O5=$TMP/ocr5
ocr_stack "$O5" 'COMPOSE_FILE=docker-compose.yml   # was docker-compose.yml:compose.ocr.yml'
before=$(sha256sum <"$O5/.env")
check "comment naming compose.ocr.yml: update runs" bash -c "bash '$O5/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "comment naming compose.ocr.yml: .env unchanged" test "$before" = "$(sha256sum <"$O5/.env")"
check "comment naming compose.ocr.yml: nothing said" bash -c "! grep -q 'compose.ocr.yml taken out' '$TMP/out'"

# --- TIKA_OCR_LANGS (OCR in Tika) no longer counts: said, with what to set ----------
# ocr_stack's .env has TIKA_OCR_LANGS=swe+eng, both in the image.
check "TIKA_OCR_LANGS: named with the OCR_LANGS to set" grep -q 'add OCR_LANGS=swe+eng to .env' "$TMP/out"
check "TIKA_OCR_LANGS: bundled languages need no data" bash -c "! grep -q 'no language data' '$TMP/out'"
O6=$TMP/ocr6
ocr_stack "$O6" 'COMPOSE_FILE=docker-compose.yml'
sed -i 's/^TIKA_OCR_LANGS=.*/TIKA_OCR_LANGS=pol+eng/' "$O6/.env"
check "TIKA_OCR_LANGS with another language: update runs" bash -c "bash '$O6/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "TIKA_OCR_LANGS with another language: how to add its data" bash -c "grep -q 'no language data for: pol' '$TMP/out' && grep -q 'pol.traineddata' '$TMP/out' && grep -q 'add OCR_LANGS=pol+eng' '$TMP/out'"
echo 'OCR_LANGS=pol+eng' >>"$O6/.env"
check "TIKA_OCR_LANGS with OCR_LANGS set: nothing said" bash -c "bash '$O6/rave-stack' update 0.9.0 >'$TMP/out' 2>&1 && ! grep -q 'TIKA_OCR_LANGS' '$TMP/out'"

# --- Tika left the default stack (0.18): its old container is removed, said -----
T1=$TMP/tika1
ocr_stack "$T1" 'COMPOSE_FILE=docker-compose.yml'
: >"$FAKE_LOG"
check "tika orphan: dry run says so" bash -c "FAKE_TIKA_ID=abc123 bash '$T1/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1 && grep -q 'Tika is no longer part of the stack' '$TMP/out' && grep -q 'old tika container would be removed' '$TMP/out'"
check "tika orphan: dry run removes nothing" bash -c "! grep -q 'docker rm' '$FAKE_LOG'"
check "tika orphan: update runs" bash -c "FAKE_TIKA_ID=abc123 bash '$T1/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "tika orphan: only that container removed" grep -q '^docker rm -f abc123 ' "$FAKE_LOG"
check "tika orphan: looked up by project and service" grep -q 'label=com.docker.compose.project=rave --filter label=com.docker.compose.service=tika' "$FAKE_LOG"
check "tika orphan: says how to keep Tika" grep -q 'add compose.tika.yml to COMPOSE_FILE' "$TMP/out"
check "tika orphan: no --remove-orphans" bash -c "! grep -q 'remove-orphans' '$FAKE_LOG'"
: >"$FAKE_LOG"
check "tika kept with compose.tika.yml: update runs" bash -c "FAKE_TIKA_ID=abc123 FAKE_SERVICES='rave\\ndovecot\\ntika\\n' bash '$T1/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "tika kept with compose.tika.yml: not removed, nothing said" bash -c "! grep -q 'docker rm' '$FAKE_LOG' && ! grep -q 'no longer part of the stack' '$TMP/out'"
: >"$FAKE_LOG"
# The dry run of a 0.17 stack: compose still sees the old files (tika in
# docker-compose.yml, compose.ocr.yml in COMPOSE_FILE), no record of what
# runs, so everything would restart to be sure; tika is the release's to drop.
T2=$TMP/tika2
ocr_stack "$T2" 'COMPOSE_FILE=docker-compose.yml:compose.ocr.yml'
: >"$FAKE_LOG"
check "tika orphan, old files: dry run runs" bash -c "FAKE_TIKA_ID=abc123 FAKE_SERVICES='rave\\ndovecot\\ntika\\n' bash '$T2/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1"
check "tika orphan, old files: dry run says it goes" bash -c "grep -q 'Tika is no longer part of the stack' '$TMP/out' && grep -q 'old tika container would be removed' '$TMP/out'"
check "tika orphan, old files: not also restarted" bash -c "! grep -q 'restart tika' '$TMP/out' && grep -q 'would restart dovecot' '$TMP/out'"
check "tika orphan, old files: dry run removes nothing" bash -c "! grep -q 'docker rm' '$FAKE_LOG'"
T3=$TMP/tika3
ocr_stack "$T3" 'COMPOSE_FILE=docker-compose.yml:compose.ocr.yml:compose.tika.yml'
check "tika kept with compose.tika.yml: dry run says nothing of it going" bash -c "FAKE_TIKA_ID=abc123 FAKE_SERVICES='rave\\ndovecot\\ntika\\n' bash '$T3/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1 && ! grep -q 'no longer part of the stack' '$TMP/out' && grep -q 'would restart tika' '$TMP/out'"
: >"$FAKE_LOG"
check "no tika container: nothing said" bash -c "bash '$T1/rave-stack' update 0.9.0 >'$TMP/out' 2>&1 && ! grep -q 'Tika is no longer' '$TMP/out' && ! grep -q 'docker rm' '$FAKE_LOG'"
check "compose.tika.yml: defines tika and TIKA_URL" bash -c "grep -q '^  tika:' '$HERE/compose.tika.yml' && grep -q 'TIKA_URL: http://tika:9998' '$HERE/compose.tika.yml'"
check "docker-compose.yml: no tika service any more" bash -c "! grep -qE '^  tika:|TIKA_URL:' '$HERE/docker-compose.yml'"

# --- Every compose file and Caddyfile of the stack is one an update brings ----------
for f in "$HERE"/compose.*.yml "$HERE"/Caddyfile*; do
  f=$(basename "$f")
  check "update brings $f" bash -c "sed -n '/^STACK_FILES=(/,/^)/p' '$HERE/rave-stack' | grep -qw -- '$f'"
done

# --- Every compose file and Caddyfile of the stack is one an update brings ----------
for f in "$HERE"/compose.*.yml "$HERE"/Caddyfile*; do
  f=$(basename "$f")
  check "update brings $f" bash -c "sed -n '/^STACK_FILES=(/,/^)/p' '$HERE/rave-stack' | grep -qw -- '$f'"
done

# --- The update goes on when an image cannot be pulled ------------------------------
: >"$FAKE_LOG"
check "pull denied: update still succeeds" bash -c "FAKE_PULL_DENIED=1 bash '$S/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "pull denied: up -d after it" grep -q 'up -d --build' "$FAKE_LOG"
check "pull denied: warning names the image" grep -q 'warning: could not pull rav-local' "$TMP/out"
check "pull denied: done" grep -q 'done: the stack is at v0.9.0' "$TMP/out"

# --- A changed dovecot.conf without the rave_flags block (0.8.0 and older) ----------
shipped_block() { # the block as the stack's dovecot.conf has it (or the given file)
  awk '/^# Before the user.s own script: fetched mail/ { on = 1 } on { print } on && /^}$/ { exit }' "${1:-$HERE/dovecot/dovecot.conf}"
}
script_block() { # rave-stack's rave_flags_block
  bash -c "$(awk '$0 == "rave_flags_block() {" { on = 1 } on { print } on && /^EOF$/ { eof = 1 } eof && /^}$/ { exit }' "$HERE/rave-stack"); rave_flags_block"
}
check "rave_flags block: rave-stack's is the shipped dovecot.conf's" diff <(shipped_block) <(script_block)
check "rave_flags block: not empty" test "$(shipped_block | wc -l)" -ge 5
no_block() { # dovecot.conf of 0.8.0: without the block, plus the admin's change
  awk '/^# Before the user.s own script: fetched mail/ { skip = 1 } !skip { print } skip && /^}$/ { skip = 0 }' "$HERE/dovecot/dovecot.conf"
  echo "# my dovecot tweak"
}
flags_stack() { # flags_stack <dir>: a 0.8.0 stack whose dovecot.conf was changed here
  mkdir -p "$1"
  cp -R "$R8/." "$1/"
  cp "$S/.env" "$1/.env"
  no_block >"$1/dovecot/dovecot.conf"
}
S5=$TMP/stack5
flags_stack "$S5"
conf_before=$(cat "$S5/dovecot/dovecot.conf")
check "flags dry run: runs" bash -c "bash '$S5/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1"
check "flags dry run: says it would add the block" grep -q 'dovecot/dovecot.conf: it lacks the rave_flags script.*would be added' "$TMP/out"
check "flags dry run: file unchanged" test "$conf_before" = "$(cat "$S5/dovecot/dovecot.conf")"
: >"$FAKE_LOG"
check "flags: update runs" bash -c "bash '$S5/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "flags: the release's beside it" cmp -s "$R9/dovecot/dovecot.conf" "$S5/dovecot/dovecot.conf.new"
check "flags: block added once" test "$(grep -c '^sieve_script rave_flags {' "$S5/dovecot/dovecot.conf")" = 1
check "flags: block is the shipped text" diff <(shipped_block) <(shipped_block "$S5/dovecot/dovecot.conf")
check "flags: right after sieve_script personal" bash -c "awk '/^sieve_script personal/ { p = 1 } p && /^}\$/ { getline a; getline b; print a \"|\" b; exit }' '$S5/dovecot/dovecot.conf' | grep -qx '|# Before the user.s own script: fetched mail keeps its read, starred and'"
check "flags: own change kept" grep -qx '# my dovecot tweak' "$S5/dovecot/dovecot.conf"
check "flags: rest of the file as it was (but blank lines)" diff <(grep -v '^$' <<<"$conf_before") <(awk '/^# Before the user.s own script: fetched mail/ { skip = 1 } !skip { print } skip && /^}$/ { skip = 0 }' "$S5/dovecot/dovecot.conf" | grep -v '^$')
check "flags: backup of the file before" bash -c "for f in '$S5'/dovecot/dovecot.conf.before-rave-flags-*; do test \"\$(cat \"\$f\")\" = \"\$1\"; done" _ "$conf_before"
check "flags: dovecot restarted" grep -q 'restart dovecot' "$FAKE_LOG"
check "flags: validated with doveconf -n" grep -q 'exec -T dovecot doveconf -n' "$FAKE_LOG"
check "flags: says so" grep -q 'Dovecot accepts dovecot/dovecot.conf with the rave_flags block' "$TMP/out"
check "flags: record has the new dovecot.conf" grep -q "^$(sha256sum <"$S5/dovecot/dovecot.conf" | cut -d' ' -f1)  dovecot/dovecot.conf$" "$S5/.rave-stack.applied"

# Dovecot refuses it: the file before goes back, Dovecot restarts again.
S6=$TMP/stack6
flags_stack "$S6"
: >"$FAKE_LOG"
check "flags refused: update fails" bash -c "! FAKE_DOVECONF_FAIL=1 bash '$S6/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "flags refused: file put back" test "$conf_before" = "$(cat "$S6/dovecot/dovecot.conf")"
check "flags refused: dovecot restarted again" test "$(grep -c 'restart dovecot' "$FAKE_LOG")" = 2
check "flags refused: says the fix is off" bash -c "grep -q 'putting your file back' '$TMP/out' && grep -q 'does NOT keep its read' '$TMP/out'"

# Not the stack's own file: left alone, the block printed.
S7=$TMP/stack7
flags_stack "$S7"
sed -i 1d "$S7/dovecot/dovecot.conf"
conf7=$(cat "$S7/dovecot/dovecot.conf")
check "flags, foreign file: update runs" bash -c "bash '$S7/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "flags, foreign file: not edited" test "$conf7" = "$(cat "$S7/dovecot/dovecot.conf")"
check "flags, foreign file: says the fix stays off" bash -c "grep -q 'is not edited' '$TMP/out' && grep -q 'does NOT keep its read, starred and answered state' '$TMP/out'"
check "flags, foreign file: prints the block" grep -q '^    sieve_script rave_flags {' "$TMP/out"
check "flags, foreign file: no backup" bash -c "! ls '$S7'/dovecot/*.before-rave-flags-* >/dev/null 2>&1"

# The admin's own note above the stack's first line: still the stack's file, the block is added.
S7b=$TMP/stack7b
flags_stack "$S7b"
sed -i '1i # local admin note' "$S7b/dovecot/dovecot.conf"
check "flags, note on top: update runs" bash -c "bash '$S7b/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
check "flags, note on top: block added" test "$(grep -c '^sieve_script rave_flags {' "$S7b/dovecot/dovecot.conf")" = 1
check "flags, note on top: note kept first" test "$(head -n 1 "$S7b/dovecot/dovecot.conf")" = "# local admin note"

# --- Earlier releases from a tags list in compact JSON (one line) ---------------------
R95=$(release v0.9.5)
mkdir -p "$R95"
cp -R "$R9/." "$R95/"
echo "# changed in 0.9.5" >>"$R95/dovecot/dovecot.conf"
S3=$TMP/stack3
mkdir -p "$S3"
cp -R "$R9/." "$S3/" # 0.9.0's files, no manifest
cp "$API/tags" "$TMP/tags.saved"
printf '%s' '[{"name":"v0.9.5","commit":{"sha":"c"}},{"name":"v0.9.0","commit":{"sha":"b"}},{"name":"v0.8.0","commit":{"sha":"a"}}]' >"$API/tags"
check "compact tags: runs" bash -c "bash '$S3/rave-stack' update 0.9.5 --dry-run >'$TMP/out' 2>&1"
check "compact tags: 0.9.0's file known as a release's" grep -q 'dovecot/dovecot.conf: would be updated' "$TMP/out"
cp "$TMP/tags.saved" "$API/tags"

# --- A git checkout of the repository at 0.8.0 ---------------------------------------
if command -v git >/dev/null; then
  export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com
  O=$TMP/origin
  mkdir -p "$O/deploy"
  git init -q -b main "$O"
  cp -R "$R8" "$O/deploy/stack"
  printf '.env\n' >"$O/.gitignore"
  git -C "$O" add -A && git -C "$O" commit -qm 0.8.0 && git -C "$O" tag v0.8.0
  C=$TMP/clone
  git clone -q "$O" "$C"
  cp -R "$R9/." "$O/deploy/stack/"
  # 0.9.0 also adds a file and takes one away.
  echo "services: {}" >"$O/deploy/stack/compose.new.yml"
  rm "$O/deploy/stack/compose.imaps.yml"
  git -C "$O" add -A && git -C "$O" commit -qm 0.9.0 && git -C "$O" tag v0.9.0
  G=$C/deploy/stack
  cp "$S/.env" "$G/.env"
  echo "# my own change" >>"$G/docker-compose.yml" # the release changes it too
  echo "# my own proxy" >>"$G/Caddyfile"           # the release does not
  head8=$(git -C "$C" rev-parse HEAD)

  : >"$FAKE_LOG"
  check "git dry run: runs" bash -c "bash '$G/rave-stack' update --dry-run >'$TMP/out' 2>&1"
  check "git dry run: HEAD unchanged" test "$head8" = "$(git -C "$C" rev-parse HEAD)"
  check "git dry run: no .new" test ! -e "$G/docker-compose.yml.new"
  check "git dry run: docker only asked what runs" bash -c "! grep -Ev '$READ_ONLY' '$FAKE_LOG' | grep -q ."
  check "git dry run: says it would move main" grep -q 'would move main from .* to v0.9.0' "$TMP/out"
  check "git dry run: conflict reported" grep -q 'deploy/stack/docker-compose.yml: changed here, so kept' "$TMP/out"
  check "git dry run: new variables listed" grep -qx '  NEW_SETTING' "$TMP/out"
  check "git dry run: an added file is new" grep -q 'compose.new.yml: new in v0.9.0, would be added' "$TMP/out"
  check "git dry run: a taken-away file is said so" grep -q 'compose.imaps.yml: not in v0.9.0, would be removed' "$TMP/out"
  check "git dry run: a changed file would be updated" grep -q 'dovecot/dovecot.conf: would be updated' "$TMP/out"

  check "git update: runs" bash -c "bash '$G/rave-stack' update >'$TMP/out' 2>&1"
  check "git update: main at v0.9.0" test "$(git -C "$C" rev-parse HEAD)" = "$(git -C "$C" rev-parse 'v0.9.0^{commit}')"
  check "git update: still on main" test "$(git -C "$C" symbolic-ref --short HEAD)" = main
  check "git update: release's dovecot.conf" cmp -s "$R9/dovecot/dovecot.conf" "$G/dovecot/dovecot.conf"
  check "git update: edited file kept" grep -q '# my own change' "$G/docker-compose.yml"
  check "git update: the release's beside it" cmp -s "$R9/docker-compose.yml" "$G/docker-compose.yml.new"
  check "git update: other local change carried" grep -q '# my own proxy' "$G/Caddyfile"
  check "git update: .env untouched" test "$env_sum" = "$(sha256sum <"$G/.env")"
  check "git update: dovecot restarted" grep -q 'restart dovecot' "$FAKE_LOG"
  check "git update: no manifest in a checkout" test ! -e "$G/.rave-stack.sums"

  check "git again: at the tag already" bash -c "bash '$G/rave-stack' update >'$TMP/out' 2>&1 && grep -q 'at v0.9.0 or newer' '$TMP/out'"
  git -C "$C" -c user.name=t -c user.email=t@example.com commit -qam "local commit"
  git -C "$O" commit -q --allow-empty -m 1.0.0 && git -C "$O" tag v1.0.0
  check "git, local commits: refused with advice" bash -c "! bash '$G/rave-stack' update 1.0.0 >'$TMP/out' 2>&1 && grep -q 'git merge v1.0.0' '$TMP/out'"

  # Pulled by hand (git pull) past the tag: the files are there, the running
  # services must still be restarted; .rave-stack.applied records what they read.
  C2=$TMP/clone2
  git clone -q "$O" "$C2"
  G2=$C2/deploy/stack
  cp "$S/.env" "$G2/.env"
  : >"$FAKE_LOG"
  check "git pulled by hand: dry run" bash -c "bash '$G2/rave-stack' update 0.9.0 --dry-run >'$TMP/out' 2>&1"
  check "git pulled by hand, dry run: running ones would restart to be sure" bash -c "grep -q 'would restart dovecot (no record of what it read' '$TMP/out' && grep -q 'would restart tika (no record' '$TMP/out'"
  check "git pulled by hand, dry run: caddy not running, not listed" bash -c "! grep -q 'caddy' '$TMP/out'"
  check "git pulled by hand: runs" bash -c "bash '$G2/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
  check "git pulled by hand: at the tag" grep -q 'at v0.9.0 or newer' "$TMP/out"
  check "git pulled by hand, no record: dovecot restarted" grep -q 'restart dovecot' "$FAKE_LOG"
  check "git pulled by hand, no record: tika restarted" grep -q 'restart tika' "$FAKE_LOG"
  check "git pulled by hand, no record: caddy not running, not restarted" bash -c "! grep -q 'restart caddy' '$FAKE_LOG'"
  check "git pulled by hand, no record: one reason per service, no 'files changed'" bash -c "test \"\$(grep -c '^rave-stack: restarting dovecot' '$TMP/out')\" = 1 && grep -q 'restarting dovecot (no record of what it read' '$TMP/out' && ! grep -q 'its files changed' '$TMP/out'"
  check "git pulled by hand: record written" grep -q '^tag v0.9.0 ' "$G2/.rave-stack.applied"
  check "git pulled by hand: record has dovecot.conf" grep -q "^$(sha256sum <"$G2/dovecot/dovecot.conf" | cut -d' ' -f1)  dovecot/dovecot.conf$" "$G2/.rave-stack.applied"
  : >"$FAKE_LOG"
  check "git pulled by hand, again: runs" bash -c "bash '$G2/rave-stack' update 0.9.0 >'$TMP/out' 2>&1"
  check "git pulled by hand, again: no restart" bash -c "! grep -q ' restart ' '$FAKE_LOG'"
  echo '<!-- changed in 1.1.0 -->' >>"$O/deploy/stack/tika/tika-config.xml"
  git -C "$O" commit -qam 1.1.0 && git -C "$O" tag v1.1.0
  git -C "$C2" pull -q --ff-only
  : >"$FAKE_LOG"
  check "git pulled by hand, tika changed: runs" bash -c "bash '$G2/rave-stack' update 1.1.0 >'$TMP/out' 2>&1"
  check "git pulled by hand, tika changed: says why" bash -c "grep -q 'tika/tika-config.xml: changed since the last update applied it' '$TMP/out' && grep -q 'restarting tika (its files changed)' '$TMP/out'"
  check "git pulled by hand, tika changed: tika restarted" grep -q 'restart tika' "$FAKE_LOG"
  check "git pulled by hand, tika changed: dovecot not restarted" bash -c "! grep -q 'restart dovecot' '$FAKE_LOG'"
  check "git pulled by hand, tika changed: record at v1.1.0" grep -q '^tag v1.1.0 ' "$G2/.rave-stack.applied"

  # A rave-stack fetched with curl into the checkout: the tag's own file, no conflict.
  echo "# changed in 1.2.0" >>"$O/deploy/stack/rave-stack"
  git -C "$O" commit -qam 1.2.0 && git -C "$O" tag v1.2.0
  git -C "$O" show v1.2.0:deploy/stack/rave-stack >"$G2/rave-stack"
  check "curled rave-stack: update runs" bash -c "bash '$G2/rave-stack' update 1.2.0 >'$TMP/out' 2>&1"
  check "curled rave-stack: main at v1.2.0" test "$(git -C "$C2" rev-parse HEAD)" = "$(git -C "$C2" rev-parse 'v1.2.0^{commit}')"
  check "curled rave-stack: no .new" test ! -e "$G2/rave-stack.new"
  check "curled rave-stack: no warning" bash -c "! grep -q 'warning' '$TMP/out'"
  check "curled rave-stack: checkout clean" git -C "$C2" diff --quiet HEAD

  # main's rave-stack, newer than the release, as the README's curl fetches it.
  echo "# changed in 1.3.0" >>"$O/deploy/stack/rave-stack"
  git -C "$O" commit -qam 1.3.0 && git -C "$O" tag v1.3.0
  echo "# changed on main after 1.3.0" >>"$O/deploy/stack/rave-stack"
  git -C "$O" commit -qam "main after 1.3.0"
  git -C "$O" show main:deploy/stack/rave-stack >"$G2/rave-stack"
  check "rave-stack from main: update runs" bash -c "bash '$G2/rave-stack' update 1.3.0 >'$TMP/out' 2>&1"
  check "rave-stack from main: main at v1.3.0" test "$(git -C "$C2" rev-parse HEAD)" = "$(git -C "$C2" rev-parse 'v1.3.0^{commit}')"
  check "rave-stack from main: no .new" test ! -e "$G2/rave-stack.new"
  check "rave-stack from main: the release's rave-stack" bash -c "git -C '$O' show v1.3.0:deploy/stack/rave-stack | cmp -s - '$G2/rave-stack'"
fi

echo
echo "$PASS passed, $FAIL failed"
((FAIL == 0))
