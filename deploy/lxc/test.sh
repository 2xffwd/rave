#!/usr/bin/env bash
# Offline tests for rave-admin's configuration migrations and self-update
# (no root, no Dovecot, no network): rave-admin runs with RAVE_ADMIN_ROOT set
# to a scratch directory and stand-ins for sievec, doveconf and systemctl.
#
#   deploy/lxc/test.sh
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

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

# --- Stand-ins -----------------------------------------------------------------
BIN=$TMP/bin
mkdir -p "$BIN"
LOG=$TMP/calls.log
cat >"$BIN/sievec" <<'EOF'
#!/usr/bin/env bash
echo "sievec $*" >>"$FAKE_LOG"
[[ ${FAKE_SIEVEC_FAIL:-0} == 1 ]] && exit 1
script=${!#}
touch "${script%.sieve}.svbin"
EOF
cat >"$BIN/doveconf" <<'EOF'
#!/usr/bin/env bash
echo "doveconf $*" >>"$FAKE_LOG"
# The proxy's login lists while Dovecot checks the settings.
[[ -n ${FAKE_LIST_DIR:-} ]] && echo "lists while checking: $(ls "$FAKE_LIST_DIR" 2>/dev/null | tr '\n' ' ')" >>"$FAKE_LOG"
[[ ${FAKE_DOVECONF_FAIL:-0} == 1 ]] && exit 1
exit 0
EOF
cat >"$BIN/systemctl" <<'EOF'
#!/usr/bin/env bash
echo "systemctl $*" >>"$FAKE_LOG"
# A running unit's main process (its /proc/<pid>/ns/net under the root is the test's).
if [[ $1 == show && $2 == -p && $3 == MainPID ]]; then
  echo "${FAKE_MAINPID:-0}"
  exit 0
fi
# Units that are not running (FAKE_INACTIVE) or not enabled (FAKE_DISABLED).
[[ $1 == is-active && " ${FAKE_INACTIVE:-} " == *" ${!#} "* ]] && exit 3
[[ $1 == is-enabled && " ${FAKE_DISABLED:-} " == *" ${!#} "* ]] && exit 1
# FAKE_DOWN: a file that exists while Dovecot is stopped (a failed restart
# stops it, a start starts it).
case "$1 ${!#}" in
  "is-active dovecot") [[ -n ${FAKE_DOWN:-} && -e $FAKE_DOWN ]] && exit 3 ;;
  "reload dovecot" | "restart dovecot" | "start dovecot")
    [[ -n ${FAKE_LIST_DIR:-} ]] && echo "lists at $1: $(ls "$FAKE_LIST_DIR" 2>/dev/null | tr '\n' ' ')" >>"$FAKE_LOG" ;;
esac
if [[ ${FAKE_RELOAD_FAIL:-0} == 1 && ( $1 == reload || $1 == restart ) ]]; then
  [[ $1 == restart && -n ${FAKE_DOWN:-} ]] && touch "$FAKE_DOWN"
  exit 1
fi
if [[ $1 == start && ${!#} == dovecot ]]; then
  [[ ${FAKE_START_FAIL:-0} == 1 ]] && exit 1
  [[ -n ${FAKE_DOWN:-} ]] && rm -f "$FAKE_DOWN"
fi
exit 0
EOF
cat >"$BIN/systemd-run" <<'EOF'
#!/usr/bin/env bash
echo "systemd-run $*" >>"$FAKE_LOG"
exit "${FAKE_SYSTEMD_RUN_RC:-0}"
EOF
cat >"$BIN/caddy" <<'EOF'
#!/usr/bin/env bash
echo "caddy $*" >>"$FAKE_LOG"
[[ ${FAKE_CADDY_FAIL:-0} == 1 ]] && exit 1
exit 0
EOF
cat >"$BIN/doveadm" <<'EOF2'
#!/usr/bin/env bash
echo "doveadm $*" >>"$FAKE_LOG"
conf=
for ((i = 1; i <= $#; i++)); do [[ ${!i} == -c ]] && { j=$((i + 1)); conf=${!j}; }; done
# The configuration for the other server: kept for the checks, with its mode.
[[ -n $conf ]] && { cp "$conf" "$FAKE_DIR/doveadm.conf"; stat -c %a "$conf" >"$FAKE_DIR/doveadm.conf.mode"; }
login=${!#}
case " $* " in
  # The login's mail below $FAKE_DIR/vmail/<login>; a copy makes it.
  *" user -f mail_path "*) echo "${FAKE_MAIL_PATH:-$FAKE_DIR/vmail/$login/Maildir}" ;;
  *" user -f home "*) echo "$FAKE_DIR/vmail/$login" ;;
  # The messages here: FAKE_HERE, else as many as the last copy left.
  *" search "*) [[ ${FAKE_HERE_FAIL:-0} == 1 ]] && exit 68
    for ((i = 1; i < $#; i++)); do [[ ${!i} == -u ]] && { j=$((i + 1)); login=${!j}; }; done
    # Saved since the date: what copies saved then or later (their times in
    # .saved), and FAKE_SAVED more (delivered here).
    if [[ " $* " == *" SAVEDSINCE "* ]]; then
      saved=$(awk -v s="${!#}" '$1 >= s' "$FAKE_DIR/vmail/$login/Maildir/.saved" 2>/dev/null | wc -l)
      for ((n = 0; n < saved + ${FAKE_SAVED:-0}; n++)); do echo "guid$n $n"; done
      exit 0
    fi
    here=${FAKE_HERE:-$(cat "$FAKE_DIR/vmail/$login/Maildir/.count" 2>/dev/null || echo 0)}
    for ((n = 0; n < here; n++)); do echo "guid$n $n"; done ;;
  *" mailbox status "*) [[ ${FAKE_THERE_FAIL:-0} == 1 ]] && { echo "Authentication failed" >&2; exit 77; }
    printf 'messages\n%s\n' "${FAKE_THERE:-0}" ;;
  # FAKE_BACKUP_RC_ONCE: that exit for the first backup only, as when the copy
  # here no longer fits the mailbox there and a fresh one does.
  # FAKE_BACKUP_SAVES: messages a backup saved here before it failed (or was
  # stopped); FAKE_BACKUP_KILL=1: the run is stopped meanwhile (systemctl
  # stop). A copy made leaves FAKE_THERE. When messages were saved: in .saved.
  *" backup "*) dir=$FAKE_DIR/vmail/${*: -2:1}/Maildir
    count=$(cat "$dir/.count" 2>/dev/null || echo 0)
    saves() { mkdir -p "$dir"; for ((n = 0; n < $1; n++)); do date +%s >>"$dir/.saved"; done; }
    if [[ -n ${FAKE_BACKUP_SAVES:-} ]]; then
      saves "$FAKE_BACKUP_SAVES"
      count=$((count + FAKE_BACKUP_SAVES))
      echo "$count" >"$dir/.count"
    fi
    [[ ${FAKE_BACKUP_KILL:-0} == 1 ]] && { kill -TERM "$PPID"; exit 143; }
    if [[ -n ${FAKE_BACKUP_RC_ONCE:-} && ! -e $FAKE_DIR/backup.once ]]; then
      touch "$FAKE_DIR/backup.once"
      exit "$FAKE_BACKUP_RC_ONCE"
    fi
    rm -f "$FAKE_DIR/backup.once"
    if [[ ${FAKE_BACKUP_RC:-0} == 0 ]]; then
      saves $((${FAKE_THERE:-0} > count ? ${FAKE_THERE:-0} - count : 0))
      echo "${FAKE_THERE:-0}" >"$dir/.count"
    fi
    exit "${FAKE_BACKUP_RC:-0}" ;;
esac
exit 0
EOF2
# Off Debian (a developer's machine): the architecture as dpkg names it.
if ! command -v dpkg >/dev/null; then
  cat >"$BIN/dpkg" <<'EOF'
#!/usr/bin/env bash
[[ $1 == --print-architecture ]] || exit 1
case $(uname -m) in x86_64) echo amd64 ;; aarch64) echo arm64 ;; *) uname -m ;; esac
EOF
fi
chmod +x "$BIN"/*
export PATH="$BIN:$PATH" FAKE_LOG=$LOG FAKE_DIR=$TMP

ADMIN=$HERE/rave-admin

# --- install.sh and rave-admin write the same block and script ------------------
fn_output() { # fn_output <function>: run one of rave-admin's text functions
  bash -c "$(awk -v f="$1() {" '$0 == f { on = 1 } on { print } on && /^EOF$/ { eof = 1 } eof && /^}$/ { exit }' "$ADMIN"); $1"
}
install_block() {
  awk '/^# Before the user.s own script: fetched mail/ { on = 1 } on { print } on && /^}$/ { exit }' "$HERE/install.sh"
}
install_sieve() {
  awk '/rave-flags.sieve <<.SIEVE.$/ { on = 1; next } /^SIEVE$/ { on = 0 } on { print }' "$HERE/install.sh"
}
check "install.sh and rave-admin: the same sieve_before block" \
  bash -c "diff <(echo \"\$1\") <(echo \"\$2\")" _ "$(install_block)" "$(fn_output rave_flags_block)"
check "install.sh and rave-admin: the same rave-flags.sieve" \
  bash -c "diff <(echo \"\$1\") <(echo \"\$2\")" _ "$(install_sieve)" "$(fn_output rave_flags_sieve)"
check "the block is not empty" bash -c "[[ \$(echo \"\$1\" | wc -l) -ge 5 ]]" _ "$(install_block)"
check "the stack's script has the same rules" bash -c \
  "diff <(grep -E '^(require|if header)' \"\$1/../stack/dovecot/start.sh\") <(grep -E '^(require|if header)' <<<\"\$2\")" _ "$HERE" "$(install_sieve)"

# --- An install made before the flags script, with the administrator's edits --------
new_root() {
  ROOT=$TMP/root-$1
  rm -rf "$ROOT"
  mkdir -p "$ROOT/etc/rave" "$ROOT/etc/dovecot"
  cat >"$ROOT/etc/dovecot/dovecot.conf" <<'EOF'
# Written by Rave's install.sh (deploy/lxc); rerunning it rewrites this file.
protocols = imap lmtp sieve
# My own: more connections per address.
mail_max_userip_connections = 50

sieve_script personal {
  driver = file
  path = ~/sieve
  active_path = ~/.dovecot.sieve
}
# No outgoing mail server: Sieve cannot send (Rave has its own vacation responder).
sieve_extensions {
  vacation = no
  enotify = no
}
!include /etc/dovecot/rave-secrets.conf
EOF
  CONF=$ROOT/etc/dovecot/dovecot.conf
  SCRIPT=$ROOT/etc/dovecot/sieve/rave-flags.sieve
  : >"$LOG"
}
admin() { RAVE_ADMIN_ROOT=$ROOT bash "$ADMIN" "$@"; }
sum() { sha256sum "$1" | cut -d' ' -f1; }
count_block() { grep -c '^sieve_script rave_flags {' "$CONF" || true; }

new_root migrate
before=$(cat "$CONF")
check "migrate: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
check "migrate: the block is added once" test "$(count_block)" = 1
# Expected: the old file with the block right after the personal script's '}'.
expected=$(awk -v b="$(fn_output rave_flags_block)" '{ print } /^sieve_script personal/ { s = 1 } s && /^}$/ { print b; s = 0 }' <<<"$before"
  echo
  fn_output rave_proxy_include)
check "migrate: nothing else in dovecot.conf changes" diff <(echo "$expected") "$CONF"
check "migrate: the old file is kept beside it" cmp -s <(echo "$before") "$(echo "$CONF".before-rave-flags-*)"
check "migrate: the script is written" diff <(fn_output rave_flags_sieve) "$SCRIPT"
check "migrate: the script is compiled" test -e "${SCRIPT%.sieve}.svbin"
check "migrate: doveconf validated it" grep -q "^doveconf -c $CONF -n" "$LOG"
check "migrate: Dovecot reloaded" grep -q '^systemctl reload dovecot' "$LOG"
check "migrate: recorded" grep -q '^dovecot-rave-flags ' "$ROOT/etc/rave/config-migrations"
check "migrate: says what it did" grep -q 'added the rave_flags sieve_before block' "$TMP/out"

# Again: nothing to do.
s1=$(sum "$CONF")
: >"$LOG"
check "migrate again: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "migrate again: dovecot.conf unchanged" test "$s1" = "$(sum "$CONF")"
check "migrate again: no reload" bash -c "! grep -q reload '$LOG'"
check "migrate again: recorded once" test "$(grep -c '^dovecot-rave-flags ' "$ROOT/etc/rave/config-migrations")" = 1

# Without the record (e.g. a fresh install.sh config): the block is found, nothing changes.
rm "$ROOT/etc/rave/config-migrations"
: >"$LOG"
check "no record: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "no record: dovecot.conf unchanged" test "$s1" = "$(sum "$CONF")"
check "no record: still one block" test "$(count_block)" = 1
check "no record: no reload" bash -c "! grep -q reload '$LOG'"
check "no record: recorded now" grep -q '^dovecot-rave-flags ' "$ROOT/etc/rave/config-migrations"

# Removed on purpose after the migration: stays removed.
sed -i '/^# Before the user.s own script/,/^}$/d' "$CONF"
s2=$(sum "$CONF")
check "removed by the admin: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "removed by the admin: not added again" test "$s2" = "$(sum "$CONF")"

# A block of the administrator's own (another path): left alone.
new_root own
awk 'BEGIN{n=0} {print} /^  active_path/ {a=1} a && /^}$/ && !n { print "sieve_script rave_flags {\n  type = before\n  driver = file\n  path = /srv/my-flags.sieve\n}"; n=1 }' "$CONF" >"$CONF.x" && mv "$CONF.x" "$CONF"
echo '!include_try /etc/dovecot/rave-proxy.conf' >>"$CONF"
s3=$(sum "$CONF")
check "own block: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "own block: dovecot.conf unchanged" test "$s3" = "$(sum "$CONF")"

# A dovecot.conf install.sh did not write: untouched, not recorded, told what to add.
new_root foreign
sed -i '1d' "$CONF"
s4=$(sum "$CONF")
check "foreign config: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
check "foreign config: unchanged" test "$s4" = "$(sum "$CONF")"
check "foreign config: not recorded" test ! -e "$ROOT/etc/rave/config-migrations"
check "foreign config: shows the block to add" grep -q 'sieve_script rave_flags' "$TMP/out"

# Dovecot refuses the result: the old files come back.
new_root refused
s5=$(sum "$CONF")
check "refused: migrate fails" bash -c "! FAKE_DOVECONF_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "refused: dovecot.conf as before" test "$s5" = "$(sum "$CONF")"
check "refused: no script left" test ! -e "$SCRIPT"
check "refused: not recorded" test ! -e "$ROOT/etc/rave/config-migrations"
check "refused: no reload" bash -c "! grep -q reload '$LOG'"
check "refused, then accepted: migrate works" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "refused, then accepted: one block" test "$(count_block)" = 1

# An older script of ours (install.sh of 0.8.0's text) is brought up to date.
new_root oldscript
cat "$ROOT/../root-migrate/etc/dovecot/dovecot.conf" >"$CONF"
mkdir -p "$(dirname "$SCRIPT")"
printf '%s\n' "# Written by Rave's install.sh (deploy/lxc); rerunning it rewrites this file." 'require "imap4flags";' >"$SCRIPT"
touch "${SCRIPT%.sieve}.svbin"
check "older script: migrate" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "older script: rewritten" diff <(fn_output rave_flags_sieve) "$SCRIPT"
check "older script: compiled again" grep -q "^sievec .*rave-flags.sieve" "$LOG"
# One the administrator wrote: kept.
new_root ownscript
mkdir -p "$(dirname "$SCRIPT")"
echo '# mine' >"$SCRIPT"
check "own script: migrate" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "own script: kept" test "$(cat "$SCRIPT")" = '# mine'

# --- Caddy sets X-Real-IP -------------------------------------------------------------
install_caddy_lines() {
  awk '/^\$RAVE_DOMAIN \{$/ { on = 1 } on && /header_up X-Real-IP|# Replaces any X-Real-IP|# Rave reads X-Forwarded-For/ { print } on && /^EOF$/ { exit }' "$HERE/install.sh"
}
check "install.sh and rave-admin: the same Caddy X-Real-IP lines" \
  bash -c "diff <(echo \"\$1\") <(echo \"\$2\")" _ "$(install_caddy_lines)" "$(fn_output caddy_real_ip_lines)"
check "the stack's Caddyfile sets X-Real-IP" grep -q 'header_up X-Real-IP {remote_host}' "$HERE/../stack/Caddyfile"

new_root caddy
mkdir -p "$ROOT/etc/caddy"
CADDY=$ROOT/etc/caddy/Caddyfile
cat >"$CADDY" <<'EOF'
# Written by Rave's install.sh; rerunning it rewrites this file (remove this
# line to keep your own).
mail.example.com {
	encode zstd gzip
	reverse_proxy 127.0.0.1:3001
}
EOF
check "caddy: migrate runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
check "caddy: X-Real-IP set inside the reverse_proxy block" \
  bash -c "awk '/reverse_proxy 127.0.0.1:3001 \\{/ { on = 1 } on && /header_up X-Real-IP \\{remote_host\\}/ { found = 1 } on && /^\t\\}/ { on = 0 } END { exit !found }' '$CADDY'"
check "caddy: validated" grep -q "^caddy validate --adapter caddyfile --config $CADDY" "$LOG"
check "caddy: recorded" grep -q '^caddy-real-ip ' "$ROOT/etc/rave/config-migrations"
check "caddy: the old file is kept" bash -c "ls '$CADDY'.before-real-ip-* >/dev/null"
s7=$(sum "$CADDY")
check "caddy again: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "caddy again: unchanged" test "$s7" = "$(sum "$CADDY")"
rm "$ROOT/etc/rave/config-migrations" "$CADDY".before-real-ip-*
check "caddy, line there already: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "caddy, line there already: unchanged" test "$s7" = "$(sum "$CADDY")"
check "caddy, line there already: nothing kept beside it" bash -c "! ls '$CADDY'.before-real-ip-* 2>/dev/null"

new_root caddy-refused
mkdir -p "$ROOT/etc/caddy"
CADDY=$ROOT/etc/caddy/Caddyfile
printf '# Written by Rave\nmail.example.com {\n\treverse_proxy 127.0.0.1:3001\n}\n' >"$CADDY"
s8=$(sum "$CADDY")
check "caddy refused: migrate fails" bash -c "! FAKE_CADDY_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "caddy refused: the file is put back" test "$s8" = "$(sum "$CADDY")"
check "caddy refused: not recorded" bash -c "! grep -q '^caddy-real-ip ' '$ROOT/etc/rave/config-migrations' 2>/dev/null"

new_root caddy-own
mkdir -p "$ROOT/etc/caddy"
CADDY=$ROOT/etc/caddy/Caddyfile
printf 'mail.example.com {\n\treverse_proxy 127.0.0.1:3001\n}\n' >"$CADDY"
s9=$(sum "$CADDY")
check "caddy, own file: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
check "caddy, own file: unchanged" test "$s9" = "$(sum "$CADDY")"
check "caddy, own file: says what to add" grep -q 'header_up X-Real-IP' "$TMP/out"
check "caddy, own file: not recorded" bash -c "! grep -q '^caddy-real-ip ' '$ROOT/etc/rave/config-migrations' 2>/dev/null"

# --- MAIL_PROXY_*: one login handed on to another IMAP server ---------------------------
proxy_fn() { # the generator as it is in a file: rave_mail_proxy and rave_proxy_quote
  awk '/^# --- MAIL_PROXY_\*: one login handed on/ { on = 1 } on { print } on && /^rave_proxy_quote\(\) \{/ { q = 1 } q && /^}$/ { exit }' "$1"
}
check "rave-admin and the stack's start.sh: the same proxy generator" \
  diff <(proxy_fn "$ADMIN") <(proxy_fn "$HERE/../stack/dovecot/start.sh")
check "the generator is not empty" test "$(proxy_fn "$ADMIN" | wc -l)" -ge 40
check "install.sh and rave-admin: the same rave-proxy.conf include" \
  bash -c "diff <(echo \"\$1\") <(awk '/^# MAIL_PROXY_\\* in rave.env, written by/ { on = 1 } on { print } on && /^!include_try/ { exit }' \"\$2\")" \
  _ "$(fn_output rave_proxy_include)" "$HERE/install.sh"
check "the stack includes rave-proxy.conf" grep -q '^!include /etc/dovecot/rave-proxy.conf$' "$HERE/../stack/dovecot/dovecot.conf"

new_root proxy
: >"$ROOT/etc/rave/rave.env"
check "proxy: mail-proxy before the migration is refused" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1 && grep -q 'rave-admin migrate' '$TMP/out'"
check "proxy: migrate" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "proxy: the include is added once" test "$(grep -c '^!include_try /etc/dovecot/rave-proxy.conf$' "$CONF")" = 1
check "proxy: recorded" grep -q '^dovecot-rave-proxy ' "$ROOT/etc/rave/config-migrations"
mkdir -p "$ROOT/etc/dovecot/auth"
echo 'anna@own.example:{ARGON2ID}x::::::' >"$ROOT/etc/dovecot/auth/passwd"
cat >"$ROOT/etc/rave/rave.env" <<'EOF'
MAIL_PROXY_LOGIN=old@own.example
# Later lines win.
MAIL_PROXY_LOGIN=Anna@Own.example
MAIL_PROXY_HOST=imap.provider.example
MAIL_PROXY_USER="anna@provider.example"
MAIL_PROXY_PASSWORD='p%{x} "q" \b'
EOF
PROXY=$ROOT/etc/dovecot/rave-proxy.conf
: >"$LOG"
check "proxy: mail-proxy runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1"
check "proxy: the login list" test "$(cat "$ROOT/etc/dovecot/rave-proxy/proxy-imap")" = 'anna@own.example::::::'
check "proxy: host, port and TLS" bash -c "grep -qx '    host = imap.provider.example' '$PROXY' && grep -qx '    port = 993' '$PROXY' && grep -qx '    ssl = yes' '$PROXY'"
check "proxy: the user without its quotes" grep -qx '    destuser = "anna@provider.example"' "$PROXY"
check "proxy: the password escaped for Dovecot" grep -qxF '    pass = "p%%{x} \"q\" \\b"' "$PROXY"
check "proxy: the list per protocol" grep -qx "  passwd_file_path = $ROOT/etc/dovecot/rave-proxy/proxy-%{protocol}" "$PROXY"
check "proxy: root-only" test "$(stat -c %a "$PROXY")" = 600
check "proxy: validated and restarted (a login newly handed on)" bash -c "grep -q '^doveconf -c $CONF -n' '$LOG' && grep -q '^systemctl restart dovecot' '$LOG' && ! grep -q '^systemctl reload dovecot' '$LOG'"
check "proxy: says what to do about the cache" grep -q 'rave-admin reset-mail anna@own.example' "$TMP/out"

s10=$(sum "$PROXY")
echo 'MAIL_PROXY_TLS=plain' >>"$ROOT/etc/rave/rave.env"
check "proxy, bad value: refused" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1 && grep -q 'MAIL_PROXY_TLS is ssl' '$TMP/out'"
check "proxy, bad value: nothing changed" test "$s10" = "$(sum "$PROXY")"
check "proxy, bad value: the list kept" test -s "$ROOT/etc/dovecot/rave-proxy/proxy-imap"
sed -i 's/^MAIL_PROXY_TLS=plain$/MAIL_PROXY_TLS=starttls/' "$ROOT/etc/rave/rave.env"
# The same login: its list stays while the settings change, and a reload does.
LISTS=$ROOT/etc/dovecot/rave-proxy
: >"$LOG"
check "proxy, STARTTLS: runs" bash -c "FAKE_LIST_DIR='$LISTS' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >/dev/null 2>&1"
check "proxy, STARTTLS: port 143" bash -c "grep -qx '    port = 143' '$PROXY' && grep -qx '    starttls = yes' '$PROXY'"
check "proxy, same login: its list stays while checking" grep -qx 'lists while checking: proxy-imap ' "$LOG"
check "proxy, same login: reloaded with its list in place" grep -qx 'lists at reload: proxy-imap ' "$LOG"
check "proxy, same login: not restarted" bash -c "! grep -q '^systemctl restart dovecot' '$LOG'"
check "proxy, same login: the list" test "$(cat "$LISTS/proxy-imap")" = 'anna@own.example::::::'

echo 'MAIL_PROXY_PASSWORD=x' >>"$ROOT/etc/rave/rave.env"
check "proxy, refused by Dovecot: fails" bash -c "! FAKE_DOVECONF_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >/dev/null 2>&1"
check "proxy, refused by Dovecot: the previous file is back" grep -q 'starttls = yes' "$PROXY"
check "proxy, refused by Dovecot: no leftovers" bash -c "! ls '$ROOT'/etc/dovecot/.rave-proxy* 2>/dev/null"

# Another login: never handed on with the settings made for the previous one.
echo 'bob@own.example:{ARGON2ID}x::::::' >>"$ROOT/etc/dovecot/auth/passwd"
sed -i '/^MAIL_PROXY_PASSWORD=x$/d' "$ROOT/etc/rave/rave.env"
echo 'MAIL_PROXY_LOGIN=bob@own.example' >>"$ROOT/etc/rave/rave.env"
s11=$(sum "$PROXY")
: >"$LOG"
check "proxy, another login refused by Dovecot: fails" bash -c "! FAKE_LIST_DIR='$LISTS' FAKE_DOVECONF_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >/dev/null 2>&1"
check "proxy, another login refused by Dovecot: no list while checking" grep -qx 'lists while checking: ' "$LOG"
check "proxy, another login refused by Dovecot: the previous login's list is back" test "$(cat "$LISTS/proxy-imap")" = 'anna@own.example::::::'
check "proxy, another login refused by Dovecot: its settings too" test "$s11" = "$(sum "$PROXY")"
# The old list cannot be copied aside: nothing changes, nothing is left.
mkdir "$LISTS/proxy-x"
check "proxy, old list not copied: fails" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1"
check "proxy, old list not copied: says nothing changed" grep -q 'nothing changed' "$TMP/out"
check "proxy, old list not copied: the list kept" test "$(cat "$LISTS/proxy-imap")" = 'anna@own.example::::::'
check "proxy, old list not copied: the settings kept" test "$s11" = "$(sum "$PROXY")"
check "proxy, old list not copied: no leftovers (the new settings hold the password)" bash -c "! ls -d '$ROOT'/etc/dovecot/.rave-proxy* 2>/dev/null"
rmdir "$LISTS/proxy-x"
# The restart fails and leaves Dovecot stopped: started with the previous
# settings, and only then the previous login's list.
DOWN=$TMP/dovecot-down
: >"$LOG"
check "proxy, restart fails: fails" bash -c "! FAKE_DOWN='$DOWN' FAKE_LIST_DIR='$LISTS' FAKE_RELOAD_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1"
check "proxy, restart fails: says so" grep -q 'did not take the new settings; the previous ones are back' "$TMP/out"
check "proxy, restart fails: restarted, not reloaded (another login)" bash -c "grep -q '^systemctl restart dovecot' '$LOG' && ! grep -q '^systemctl reload dovecot' '$LOG'"
check "proxy, restart fails: Dovecot started again" bash -c "grep -q '^systemctl start dovecot' '$LOG' && test ! -e '$DOWN'"
check "proxy, restart fails: no list until it runs with the previous settings" grep -qx 'lists at start: ' "$LOG"
check "proxy, restart fails: the previous login's list is back" test "$(cat "$LISTS/proxy-imap")" = 'anna@own.example::::::'
check "proxy, restart fails: its settings too" test "$s11" = "$(sum "$PROXY")"
check "proxy, restart fails: no leftovers" bash -c "! ls -d '$ROOT'/etc/dovecot/.rave-proxy* 2>/dev/null"
# Dovecot takes neither the new settings nor the previous ones: the old list
# stays away, and the message says so.
: >"$LOG"
check "proxy, nothing loads: fails" bash -c "! FAKE_DOWN='$DOWN' FAKE_START_FAIL=1 FAKE_RELOAD_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1"
check "proxy, nothing loads: says so" bash -c "grep -q 'nor the previous ones' '$TMP/out' && ! grep -q 'the previous ones are back' '$TMP/out'"
check "proxy, nothing loads: tried to start it" grep -q '^systemctl start dovecot' "$LOG"
check "proxy, nothing loads: no login handed on" bash -c "! ls '$LISTS'/proxy-* 2>/dev/null"
check "proxy, nothing loads: the previous settings in place" test "$s11" = "$(sum "$PROXY")"
check "proxy, nothing loads: no leftovers" bash -c "! ls -d '$ROOT'/etc/dovecot/.rave-proxy* 2>/dev/null"
rm -f "$DOWN"
# Dovecot keeps running but refuses the reload and the restart: not "back".
echo 'anna@own.example::::::' >"$LISTS/proxy-imap"
check "proxy, running Dovecot refuses: fails" bash -c "! FAKE_RELOAD_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1"
check "proxy, running Dovecot refuses: says so" grep -q 'nor the previous ones' "$TMP/out"
check "proxy, running Dovecot refuses: no login handed on" bash -c "! ls '$LISTS'/proxy-* 2>/dev/null"
echo 'anna@own.example::::::' >"$LISTS/proxy-imap"
MB_STATE=$ROOT/var/lib/rave-mail-backup/last
mkdir -p "$(dirname "$MB_STATE")"
printf 'ok 2026-01-01T00:00:00+00:00 anna@own.example 4 4\nfresh anna@own.example\nerror 2026-01-02T00:00:00+00:00 anna@own.example no answer\ntried 2026-01-02T00:00:00+00:00 anna@own.example 5\n' >"$MB_STATE"
: >"$LOG"
check "proxy, another login: runs" bash -c "FAKE_LIST_DIR='$LISTS' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >/dev/null 2>&1"
check "proxy, another login: no list while checking" grep -qx 'lists while checking: ' "$LOG"
check "proxy, another login: restarted without a list" grep -qx 'lists at restart: ' "$LOG"
check "proxy, another login: not just reloaded" bash -c "! grep -q '^systemctl reload dovecot' '$LOG'"
check "proxy, another login: the new list after the restart" test "$(cat "$LISTS/proxy-imap")" = 'bob@own.example::::::'
check "proxy, another login: its list root-only" test "$(stat -c %a "$LISTS/proxy-imap")" = 600
check "proxy, another login: the copies of the previous one forgotten" test ! -e "$MB_STATE"
check "proxy, another login: a copy being made stopped before the list goes" bash -c "grep -E '^systemctl stop rave-mail-backup.service|^lists at restart' '$LOG' | cut -c1-12 | paste -sd'|' | grep -qx 'systemctl st|lists at res'"
printf 'ok 2026-01-01T00:00:00+00:00 bob@own.example 4 4\nfresh bob@own.example\ntried 2026-01-02T00:00:00+00:00 bob@own.example 5\n' >"$MB_STATE"
# Only the password changes: the list stays throughout.
echo 'MAIL_PROXY_PASSWORD=new' >>"$ROOT/etc/rave/rave.env"
: >"$LOG"
check "proxy, new password: runs" bash -c "FAKE_LIST_DIR='$LISTS' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >/dev/null 2>&1"
check "proxy, new password: written" grep -qx '    pass = "new"' "$PROXY"
check "proxy, new password: the list stays while checking and loading" bash -c "grep -qx 'lists while checking: proxy-imap ' '$LOG' && grep -qx 'lists at reload: proxy-imap ' '$LOG'"
check "proxy, new password: a reload is enough" bash -c "! grep -q '^systemctl restart dovecot' '$LOG'"
# The same login, Dovecot refuses the reload and stops: started again with the
# previous settings; the list was never away.
s13=$(sum "$PROXY")
echo 'MAIL_PROXY_PASSWORD=newer' >>"$ROOT/etc/rave/rave.env"
: >"$LOG"
check "proxy, new password refused: fails" bash -c "! FAKE_DOWN='$DOWN' FAKE_LIST_DIR='$LISTS' FAKE_RELOAD_FAIL=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1"
check "proxy, new password refused: says the previous ones are back" grep -q 'the previous ones are back' "$TMP/out"
check "proxy, new password refused: they are" test "$s13" = "$(sum "$PROXY")"
check "proxy, new password refused: started again with its list" grep -qx 'lists at start: proxy-imap ' "$LOG"
check "proxy, new password refused: the list never left" bash -c "! grep -qE '^lists (while checking|at [a-z]+): $' '$LOG'"
rm -f "$DOWN"
sed -i '/^MAIL_PROXY_PASSWORD=newer$/d' "$ROOT/etc/rave/rave.env"
check "proxy, same login: its copies kept" test "$(wc -l <"$MB_STATE")" = 3

s12=$(sum "$PROXY")
echo 'MAIL_PROXY_LOGIN=anna@provider.example' >>"$ROOT/etc/rave/rave.env"
check "proxy, not a login here: refused" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1"
check "proxy, not a login here: says which is which" grep -q 'the login on the other server is MAIL_PROXY_USER' "$TMP/out"
check "proxy, not a login here: nothing changed" test "$s12" = "$(sum "$PROXY")"

echo 'MAIL_PROXY_LOGIN=' >>"$ROOT/etc/rave/rave.env"
: >"$LOG"
check "proxy off: runs, after a copy started by hand" bash -c "(flock '$ROOT/run/rave-mail-backup.lock' sleep 1 &) ; sleep 0.2; RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-proxy --no-restart >'$TMP/out' 2>&1 && grep -q 'Waiting for the copy' '$TMP/out'"
check "proxy off: Dovecot restarted (handed-on connections end)" grep -q '^systemctl restart dovecot' "$LOG"
check "proxy off: only the comment" test "$(grep -vc '^#' "$PROXY")" = 0
check "proxy off: the list is gone" bash -c "! ls '$ROOT'/etc/dovecot/rave-proxy/proxy-* 2>/dev/null"
check "proxy off: the copies forgotten (a next one is a first one)" test ! -e "$MB_STATE"

# reset-mail: Rave's tool as the service runs it, Rave stopped meanwhile.
mkdir -p "$ROOT/opt/rave/current/bin"
printf '#!/bin/sh\n' >"$ROOT/opt/rave/current/bin/rav-email-server"
chmod +x "$ROOT/opt/rave/current/bin/rav-email-server"
: >"$LOG"
check "reset-mail: an unknown login is refused" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' reset-mail --yes nobody@own.example >/dev/null 2>&1"
check "reset-mail: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' reset-mail --yes anna@own.example >'$TMP/out' 2>&1"
check "reset-mail: as rave with rave.env, without the proxy password" grep -q "^systemd-run .*-p User=rave -p EnvironmentFile=$ROOT/etc/rave/rave.env -p UnsetEnvironment=MAIL_PROXY_PASSWORD $ROOT/opt/rave/current/bin/rav-email-server user-reset-mail anna@own.example$" "$LOG"
check "reset-mail: Rave stopped before, started after" bash -c "grep -E '^systemctl (stop|start) rave|^systemd-run' '$LOG' | cut -d' ' -f1-2 | paste -sd' ' | grep -qx 'systemctl stop systemd-run --wait systemctl start'"
check "reset-mail: a failure is reported" bash -c "! FAKE_SYSTEMD_RUN_RC=1 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' reset-mail --yes anna@own.example >/dev/null 2>&1"
check "reset-mail: without a terminal it asks for --yes" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' reset-mail anna@own.example </dev/null >/dev/null 2>&1"

# An own dovecot.conf: the line to add is shown, nothing written.
new_root proxy-own
sed -i 's/^# Written by Rave.s install.sh.*$/# mine/' "$CONF"
s11=$(sum "$CONF")
check "proxy, own dovecot.conf: migrate runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
check "proxy, own dovecot.conf: unchanged" test "$s11" = "$(sum "$CONF")"
check "proxy, own dovecot.conf: says what to add" grep -q '!include_try /etc/dovecot/rave-proxy.conf' "$TMP/out"

# --- rave-admin mail-backup: a copy of MAIL_PROXY_LOGIN's mailbox here -------------------
new_root backup
mkdir -p "$ROOT/etc/dovecot/auth" "$ROOT/etc/dovecot/rave-proxy" "$ROOT/var/lib/rave"
sed -i '1a dovecot_config_version = 2.4.9' "$CONF"
echo 'anna@own.example:{ARGON2ID}x::::::' >"$ROOT/etc/dovecot/auth/passwd"
cat >"$ROOT/etc/rave/rave.env" <<'ENV'
MAIL_PROXY_LOGIN=
ENV
STATE=$ROOT/var/lib/rave-mail-backup/last
UNIT=$ROOT/etc/systemd/system/rave-mail-backup
check "backup: nothing handed on: refused" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'MAIL_PROXY_LOGIN is empty' '$TMP/out'"
cat >"$ROOT/etc/rave/rave.env" <<'ENV'
MAIL_PROXY_LOGIN=Anna@Own.example
MAIL_PROXY_HOST=imap.provider.example
MAIL_PROXY_USER="anna@provider.example"
MAIL_PROXY_PASSWORD='p%{x} "q" \b'
ENV
: >"$LOG"
check "backup: not handed on now: refused" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'is not handed on' '$TMP/out'"
check "backup: not handed on now: Dovecot not asked" bash -c "! grep -q '^doveadm' '$LOG'"
echo 'anna@own.example::::::' >"$ROOT/etc/dovecot/rave-proxy/proxy-imap"
run_mb() { env "$@" RAVE_ADMIN_ROOT="$ROOT" bash "$ADMIN" mail-backup run ${MB_FORCE:+"$MB_FORCE"} >"$TMP/out" 2>&1; }
check "backup: the first copy runs" run_mb FAKE_THERE=7
check "backup: doveadm backup from imapc, for the login here" grep -qE "^doveadm -c $ROOT/etc/dovecot/\.rave-mail-backup\.[A-Za-z0-9]+ backup -R -u anna@own.example imapc:$" "$LOG"
check "backup: counted there without making folders" grep -q "mailbox status -u anna@own.example -t messages \*$" "$LOG"
check "backup: settings root-only while used" test "$(cat "$TMP/doveadm.conf.mode")" = 600
check "backup: settings removed after" bash -c "! ls '$ROOT'/etc/dovecot/.rave-mail-backup.* 2>/dev/null"
check "backup: Dovecot's own settings first" bash -c "head -n 2 '$TMP/doveadm.conf' | paste -sd'|' | grep -qx 'dovecot_config_version = 2.4.9|!include $ROOT/etc/dovecot/dovecot.conf'"
check "backup: the other server over TLS" bash -c "grep -qx 'imapc_host = imap.provider.example' '$TMP/doveadm.conf' && grep -qx 'imapc_port = 993' '$TMP/doveadm.conf' && grep -qx 'imapc_ssl = imaps' '$TMP/doveadm.conf' && grep -qx '  ca_file = /etc/ssl/certs/ca-certificates.crt' '$TMP/doveadm.conf'"
check "backup: user and password escaped" bash -c "grep -qx 'imapc_user = \"anna@provider.example\"' '$TMP/doveadm.conf' && grep -qxF 'imapc_password = \"p%%{x} \\\"q\\\" \\\\b\"' '$TMP/doveadm.conf'"
check "backup: recorded" grep -qE '^ok [0-9T:+-]+ anna@own.example 7 7$' "$STATE"
JSON=$ROOT/var/lib/rave/mail-backup.json
check "backup: for Rave's status page" bash -c "jq -e '.login == \"anna@own.example\" and .enabled == false and (.last_ok_at | type) == \"number\" and .messages == 7 and .last_error == null' '$JSON' >/dev/null"
check "backup: status page file readable by Rave" test "$(stat -c %a "$JSON")" = 644
: >"$LOG"
check "backup: next copy" run_mb FAKE_THERE=8
check "backup: next copy made" grep -q ' backup -R ' "$LOG"
: >"$LOG"
check "backup: all gone there: refused" bash -c "! FAKE_THERE=0 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1"
check "backup: all gone there: not copied" bash -c "! grep -q ' backup -R ' '$LOG'"
check "backup: all gone there: says how to go on" grep -q 'mail-backup run --force' "$TMP/out"
check "backup: all gone there: status shows it" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup status | grep -q '^Failed: .*has 0 messages'"
check "backup: all gone there: the last copy kept in the record" grep -q '^ok .* anna@own.example 8 8$' "$STATE"
check "backup: all gone there: on the status page" bash -c "jq -e '.messages == 8 and (.last_error | test(\"has 0 messages\")) and (.last_error_at | type) == \"number\"' '$JSON' >/dev/null"
check "backup: 100 there" run_mb FAKE_THERE=100
check "backup: less than half of 100: refused" bash -c "! FAKE_THERE=49 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >/dev/null 2>&1"
check "backup: half of 100: copied" run_mb FAKE_THERE=50
check "backup: a copy clears the failure" bash -c "! grep -q '^error ' '$STATE' && jq -e '.last_error == null' '$JSON' >/dev/null"
check "backup: 40 there" run_mb FAKE_THERE=40
check "backup: less than half of 40: copied" run_mb FAKE_THERE=10
MB_FORCE=--force
check "backup: --force copies all gone there" run_mb FAKE_THERE=0
MB_FORCE=
: >"$LOG"
check "backup: no answer there: fails" bash -c "! FAKE_THERE_FAIL=1 FAKE_HERE=5 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'the copy stays as it was' '$TMP/out'"
check "backup: no answer there: not copied, settings removed" bash -c "! grep -q ' backup -R ' '$LOG' && ! ls '$ROOT'/etc/dovecot/.rave-mail-backup.* 2>/dev/null"
check "backup: doveadm backup fails: fails" bash -c "! FAKE_BACKUP_RC=75 FAKE_THERE=5 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'exit 75' '$STATE'"
# Mail delivered to the mailbox here since the last copy: the copy would delete it.
: >"$LOG"
check "backup: delivered here: refused" bash -c "! FAKE_HERE=2 FAKE_THERE=0 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'mail was delivered here' '$TMP/out' && ! grep -q ' backup -R ' '$LOG'"
MB_FORCE=--force
check "backup: delivered here: --force copies" run_mb FAKE_HERE=2 FAKE_THERE=0
MB_FORCE=
# One delivered and one deleted since: the same total, but saved since the last copy.
: >"$LOG"
check "backup: delivered here, total unchanged: refused" bash -c "! FAKE_SAVED=1 FAKE_HERE=2 FAKE_THERE=2 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q '1 messages in anna@own.example.s mailbox here came after the last copy' '$TMP/out' && ! grep -q ' backup -R ' '$LOG'"
check "backup: delivered here: asked for what was saved since the last copy" grep -qE "^doveadm search -u anna@own.example SAVEDSINCE [0-9]+$" "$LOG"
check "backup: delivered here: --force says it deletes it" grep -q 'run --force, which deletes it here' "$TMP/out"
# Mail came or went there during the copy: doveadm backup exits 2 ("run
# again"), and is run again straight away.
: >"$LOG"
check "backup, exit 2: run again and copied" run_mb FAKE_BACKUP_RC_ONCE=2 FAKE_THERE=4
check "backup, exit 2: says so, two backups" bash -c "grep -q 'running it again' '$TMP/out' && test \"\$(grep -c ' backup -R ' '$LOG')\" = 2"
check "backup, exit 2: the copy recorded" grep -q '^ok .* anna@own.example 4 4$' "$STATE"
: >"$LOG"
check "backup, exit 2 twice: fails" bash -c "! FAKE_BACKUP_RC=2 FAKE_THERE=4 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'exit 2' '$STATE'"
check "backup, exit 2 twice: run again only once" test "$(grep -c ' backup -R ' "$LOG")" = 2
# A copy that failed partway had saved messages here: the next run counts
# what came here from where it ended, not from the last copy (#81).
check "backup, failed partway: fails" bash -c "! FAKE_BACKUP_RC=75 FAKE_BACKUP_SAVES=3 FAKE_THERE=7 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1"
check "backup, failed partway: where it ended recorded" grep -qE '^tried [0-9T:+-]+ anna@own.example 7$' "$STATE"
check "backup, failed partway: the last copy kept" grep -q '^ok .* anna@own.example 4 4$' "$STATE"
check "backup, failed partway: still the last copy on the status page" bash -c "jq -e '.messages == 4 and (.last_error | test(\"exit 75\"))' '$JSON' >/dev/null"
check "backup, failed partway: the next copy is made" run_mb FAKE_THERE=7
check "backup, failed partway: then recorded as a copy" bash -c "grep -q '^ok .* anna@own.example 7 7$' '$STATE' && ! grep -q '^tried ' '$STATE'"
# Stopped while copying (systemctl stop, a timeout): the same.
check "backup, stopped partway: stops" bash -c "! FAKE_BACKUP_KILL=1 FAKE_BACKUP_SAVES=2 FAKE_THERE=9 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1"
check "backup, stopped partway: where it got to recorded" grep -qE '^tried [0-9T:+-]+ anna@own.example 9$' "$STATE"
check "backup, stopped partway: settings removed" bash -c "! ls '$ROOT'/etc/dovecot/.rave-mail-backup.* 2>/dev/null"
check "backup, stopped partway: the next copy is made" run_mb FAKE_THERE=9
# Mail delivered here after a failed copy is still found.
check "backup, failed again" bash -c "! FAKE_BACKUP_RC=75 FAKE_BACKUP_SAVES=1 FAKE_THERE=10 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >/dev/null 2>&1"
: >"$LOG"
check "backup, delivered here after a failed copy: refused" bash -c "! FAKE_SAVED=1 FAKE_HERE=10 FAKE_THERE=10 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q '1 messages in anna@own.example.s mailbox here came after the last copy' '$TMP/out' && ! grep -q ' backup -R ' '$LOG'"
check "backup, more here than a failed copy left: refused" bash -c "! FAKE_HERE=12 FAKE_THERE=10 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q '2 messages in anna@own.example.s mailbox here came after the last copy' '$TMP/out' && ! grep -q ' backup -R ' '$LOG'"
check "backup, refused: what the failed copy got to kept" grep -qE '^tried [0-9T:+-]+ anna@own.example 10$' "$STATE"
check "backup, after a failed copy: copied" run_mb FAKE_THERE=10
# A record from before tried lines (only ok): as before.
echo "ok $(date -Is) anna@own.example 10 10" >"$STATE"
check "backup, old record: copied" run_mb FAKE_THERE=10
echo "ok $(date -Is) anna@own.example 10 10" >"$STATE"
check "backup, old record, delivered here: refused" bash -c "! FAKE_SAVED=1 FAKE_THERE=10 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q '1 messages in anna@own.example.s mailbox here came after the last copy' '$TMP/out'"
check "backup, old record, more here: refused" bash -c "! FAKE_HERE=11 FAKE_THERE=10 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q '1 messages in anna@own.example.s mailbox here came after the last copy' '$TMP/out'"
# The copy here no longer fits the mailbox there (a new UIDVALIDITY there):
# doveadm backup exits 65 every time, so the copy starts over.
A=$TMP/vmail/anna@own.example/Maildir
mkdir -p "$A/cur" && touch "$A/cur/stale"
: >"$LOG"
check "backup, exit 65: starts over and copies" run_mb FAKE_BACKUP_RC_ONCE=65 FAKE_THERE=6
check "backup, exit 65: says so" grep -q 'starting over in an empty mailbox' "$TMP/out"
check "backup, exit 65: the mailbox here emptied, then copied" bash -c "test ! -e '$A/cur/stale' && test \"\$(grep -c ' backup -R ' '$LOG')\" = 2"
check "backup, exit 65: the new copy recorded" grep -q '^ok .* anna@own.example 6 6$' "$STATE"
check "backup, exit 65 again after starting over: fails" bash -c "! FAKE_BACKUP_RC=65 FAKE_THERE=6 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'also after starting over' '$TMP/out'"
check "backup, exit 65 again: the next copy starts over too" run_mb FAKE_BACKUP_RC_ONCE=65 FAKE_THERE=6
MB_FORCE=--force
check "backup, exit 65 with --force: starts over" run_mb FAKE_BACKUP_RC_ONCE=65 FAKE_THERE=6
MB_FORCE=
check "backup: another copy at the same time: refused" bash -c "flock '$ROOT/run/rave-mail-backup.lock' bash -c \"! FAKE_HERE=5 FAKE_THERE=5 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1\" && grep -q 'being made already' '$TMP/out'"
sed -i '$a MAIL_PROXY_TLS=starttls' "$ROOT/etc/rave/rave.env"
check "backup, STARTTLS: copied" run_mb FAKE_THERE=5
check "backup, STARTTLS: port 143" bash -c "grep -qx 'imapc_ssl = starttls' '$TMP/doveadm.conf' && grep -qx 'imapc_port = 143' '$TMP/doveadm.conf'"

# Another login handed on: its mailbox here goes before its first copy
# (Dovecot cannot take over an INBOX it did not make).
echo 'bob@own.example:{ARGON2ID}x::::::' >>"$ROOT/etc/dovecot/auth/passwd"
sed -i '$a MAIL_PROXY_LOGIN=bob@own.example' "$ROOT/etc/rave/rave.env"
echo 'bob@own.example::::::' >"$ROOT/etc/dovecot/rave-proxy/proxy-imap"
BOB=$TMP/vmail/bob@own.example
mkdir -p "$BOB/Maildir/cur" "$BOB/sieve"
touch "$BOB/Maildir/cur/old"
: >"$LOG"
check "backup, mail here not a copy: refused" bash -c "! FAKE_HERE=3 FAKE_THERE=9 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >'$TMP/out' 2>&1 && grep -q 'has 3 messages that are not a copy' '$TMP/out'"
check "backup, mail here not a copy: kept, not copied" bash -c "test -e '$BOB/Maildir/cur/old' && ! grep -q ' backup -R ' '$LOG'"
check "backup, on without a terminal: asks for --yes" bash -c "! FAKE_HERE=3 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup on </dev/null >'$TMP/out' 2>&1 && grep -q 'use --yes' '$TMP/out'"
check "backup, on without a terminal: kept, no timer" bash -c "test -e '$BOB/Maildir/cur/old' && test ! -e '$UNIT.timer'"
check "backup, a mail path outside the home: not deleted" bash -c "! FAKE_MAIL_PATH='$TMP/vmail' FAKE_HERE=3 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run --force >'$TMP/out' 2>&1 && test -e '$BOB/Maildir/cur/old' && grep -q 'not below' '$TMP/out'"
: >"$LOG"
check "backup: on --yes" bash -c "FAKE_HERE=3 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup on --yes >'$TMP/out' 2>&1"
check "backup, on: says the mail here is deleted" grep -q 'has 3 messages (from before' "$TMP/out"
check "backup, on: only the mailbox deleted" bash -c "test ! -e '$BOB/Maildir' && test -d '$BOB/sieve'"
check "backup, on: the timer and the service" bash -c "grep -qx 'OnCalendar=hourly' '$UNIT.timer' && grep -qx 'ExecStart=/usr/local/sbin/rave-admin mail-backup run' '$UNIT.service'"
check "backup, on: on for the status page" jq -e '.enabled == true and .login == "bob@own.example"' "$JSON"
check "backup, on: enabled, first copy started" bash -c "grep -q '^systemctl daemon-reload' '$LOG' && grep -q '^systemctl enable --now rave-mail-backup.timer' '$LOG' && grep -q '^systemctl start --no-block rave-mail-backup.service' '$LOG'"
# The first copy failed halfway: the next goes on in the mailbox it began.
mkdir -p "$BOB/Maildir/cur" && touch "$BOB/Maildir/cur/half"
check "backup, first copy failed: fails" bash -c "! FAKE_BACKUP_RC=75 FAKE_HERE=2 FAKE_THERE=9 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup run >/dev/null 2>&1"
check "backup, first copy again: goes on" run_mb FAKE_HERE=3 FAKE_THERE=9
check "backup, first copy again: not deleted again" test -e "$BOB/Maildir/cur/half"
# An empty mailbox here (an INBOX made at a sign-in): deleted without asking.
echo 'carl@own.example:{ARGON2ID}x::::::' >>"$ROOT/etc/dovecot/auth/passwd"
sed -i '$a MAIL_PROXY_LOGIN=carl@own.example' "$ROOT/etc/rave/rave.env"
echo 'carl@own.example::::::' >"$ROOT/etc/dovecot/rave-proxy/proxy-imap"
mkdir -p "$TMP/vmail/carl@own.example/Maildir/.INBOX"
check "backup, an empty mailbox here: copied" run_mb FAKE_HERE=0 FAKE_THERE=4
check "backup, an empty mailbox here: deleted first" bash -c "grep -q 'Deleted carl@own.example.s mailbox here (0 messages)' '$TMP/out' && test ! -e '$TMP/vmail/carl@own.example/Maildir/.INBOX'"
check "backup: status" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup status >'$TMP/out' && grep -q '^Mail backup: on' '$TMP/out' && grep -q '^Last copy: .*carl@own.example: 0 messages here (4 there)' '$TMP/out'"
: >"$LOG"
check "backup: off" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup off >/dev/null 2>&1"
check "backup, off: timer stopped and gone" bash -c "grep -q '^systemctl disable --now rave-mail-backup.timer' '$LOG' && test ! -e '$UNIT.timer' && test ! -e '$UNIT.service'"
check "backup, off: off for the status page" jq -e '.enabled == false' "$JSON"
check "backup, off: status" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup status | grep -q '^Mail backup: off'"
check "backup, off: a copy being made stops" grep -q '^systemctl stop rave-mail-backup.service' "$LOG"
check "backup, off: waits for a copy started by hand" bash -c "(flock '$ROOT/run/rave-mail-backup.lock' sleep 1 &) ; sleep 0.2; RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup off 2>&1 | grep -q 'Waiting for the copy'"
check "backup, on while a copy is made: refused" bash -c "flock '$ROOT/run/rave-mail-backup.lock' bash -c \"! FAKE_HERE=0 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup on --yes >'$TMP/out' 2>&1\" && grep -q 'being made already' '$TMP/out' && test ! -e '$UNIT.timer'"
# A failure of one login is not shown to another.
printf 'ok 2026-01-01T00:00:00+00:00 carl@own.example 4 4\nerror 2026-01-02T00:00:00+00:00 bob@own.example no answer\n' >"$STATE"
check "backup: another login's failure: not on the status page" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup off >/dev/null 2>&1 && jq -e '.login == \"carl@own.example\" and .last_error == null and .last_error_at == null' '$JSON' >/dev/null"
check "backup: never on: nothing on the status page" bash -c "rm -f '$STATE' '$UNIT.timer'; RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' mail-backup off >/dev/null 2>&1 && test ! -e '$JSON'"
check "backup: status, nothing copied yet" bash -c "touch '$UNIT.timer'; rm -f '$STATE'; RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' status 2>/dev/null | grep -qx 'Mail copy: none yet'; rc=\$?; rm -f '$UNIT.timer'; exit \$rc"

# --- rave-admin update brings the release's rave-admin and runs the migrations ------
new_root update
mkdir -p "$ROOT/opt/rave/9.9.9/bin" "$ROOT/usr/local/sbin" "$TMP/release"
printf '#!/bin/sh\n' >"$ROOT/opt/rave/9.9.9/bin/rav-email-server"
chmod +x "$ROOT/opt/rave/9.9.9/bin/rav-email-server"
ln -s "$ROOT/opt/rave/9.9.9" "$ROOT/opt/rave/current"
cp "$ADMIN" "$ROOT/usr/local/sbin/rave-admin"
# The "release's" rave-admin: this one plus a line that shows it ran.
# shellcheck disable=SC2016
sed 's|^cmd=\${1:-}$|echo "NEW RAVE-ADMIN RUNS"\n&|' "$ADMIN" >"$TMP/release/rave-admin"
check "update: the release's rave-admin differs" bash -c "! cmp -s '$ADMIN' '$TMP/release/rave-admin'"
check "update: runs" bash -c "RAVE_SOURCE='file://$TMP/release' RAVE_ADMIN_ROOT='$ROOT' bash '$ROOT/usr/local/sbin/rave-admin' update 9.9.9 >'$TMP/out' 2>&1"
check "update: rave-admin replaced" cmp -s "$TMP/release/rave-admin" "$ROOT/usr/local/sbin/rave-admin"
check "update: the new one ran" grep -q 'NEW RAVE-ADMIN RUNS' "$TMP/out"
check "update: the new one ran once" test "$(grep -c 'NEW RAVE-ADMIN RUNS' "$TMP/out")" = 1
check "update: migrations ran" test "$(count_block)" = 1
check "update: says so" grep -q 'Updated rave-admin' "$TMP/out"
# Not the script: kept.
echo '<html>Not found</html>' >"$TMP/release/rave-admin"
s6=$(sum "$ROOT/usr/local/sbin/rave-admin")
check "update, bad download: runs on" bash -c "RAVE_SOURCE='file://$TMP/release' RAVE_ADMIN_ROOT='$ROOT' bash '$ROOT/usr/local/sbin/rave-admin' update 9.9.9 >'$TMP/out' 2>&1"
check "update, bad download: rave-admin kept" test "$s6" = "$(sum "$ROOT/usr/local/sbin/rave-admin")"
check "update, bad download: says so" grep -q 'is not the script' "$TMP/out"
rm "$TMP/release/rave-admin"
check "update, no download: runs on" bash -c "RAVE_SOURCE='file://$TMP/release' RAVE_ADMIN_ROOT='$ROOT' bash '$ROOT/usr/local/sbin/rave-admin' update 9.9.9 >'$TMP/out' 2>&1"
check "update, no download: rave-admin kept" test "$s6" = "$(sum "$ROOT/usr/local/sbin/rave-admin")"

# --- Rave does not get MAIL_PROXY_PASSWORD (Dovecot's) ---------------------------------
check "install.sh: rave.service unsets MAIL_PROXY_PASSWORD" grep -qx 'UnsetEnvironment=MAIL_PROXY_PASSWORD' "$HERE/install.sh"
check "rave-admin's tools run without it" grep -q -- '-p UnsetEnvironment=MAIL_PROXY_PASSWORD "$BIN"' "$ADMIN"
new_root service
mkdir -p "$ROOT/etc/systemd/system"
UNIT=$ROOT/etc/systemd/system/rave.service
DROPIN=$ROOT/etc/systemd/system/rave.service.d/mail-proxy-password.conf
printf '[Service]\nEnvironmentFile=/etc/rave/rave.env\n' >"$UNIT"
check "service: migrate runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
check "service: a drop-in unsets it" bash -c "grep -qx '\[Service\]' '$DROPIN' && grep -qx 'UnsetEnvironment=MAIL_PROXY_PASSWORD' '$DROPIN'"
check "service: the unit itself unchanged" test "$(cat "$UNIT")" = "$(printf '[Service]\nEnvironmentFile=/etc/rave/rave.env')"
check "service: systemd reloaded, then Rave restarted if it ran" bash -c "grep -E '^systemctl (daemon-reload|try-restart rave)' '$LOG' | paste -sd' ' | grep -qx 'systemctl daemon-reload systemctl try-restart rave'"
check "service: recorded" grep -q '^rave-service-proxy-password ' "$ROOT/etc/rave/config-migrations"
s14=$(sum "$DROPIN")
: >"$LOG"
check "service again: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "service again: no restart" bash -c "! grep -qE 'daemon-reload|try-restart' '$LOG'"
check "service again: drop-in unchanged" test "$s14" = "$(sum "$DROPIN")"
# Not recorded, the drop-in there already (a run stopped before the restart):
# not written again, but loaded.
sed -i '/^rave-service-proxy-password /d' "$ROOT/etc/rave/config-migrations"
: >"$LOG"
check "service, drop-in there: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "service, drop-in there: unchanged" test "$s14" = "$(sum "$DROPIN")"
check "service, drop-in there: loaded" grep -q '^systemctl daemon-reload' "$LOG"
new_root service-new
mkdir -p "$ROOT/etc/systemd/system"
printf '[Service]\nUnsetEnvironment=MAIL_PROXY_PASSWORD\n' >"$ROOT/etc/systemd/system/rave.service"
check "service, new install: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "service, new install: no drop-in" test ! -e "$ROOT/etc/systemd/system/rave.service.d"
check "service, new install: no restart" bash -c "! grep -qE 'daemon-reload|try-restart' '$LOG'"
check "service, new install: recorded" grep -q '^rave-service-proxy-password ' "$ROOT/etc/rave/config-migrations"
new_root service-none
check "service, no unit: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >/dev/null 2>&1"
check "service, no unit: not recorded" bash -c "! grep -q '^rave-service-proxy-password ' '$ROOT/etc/rave/config-migrations'"
# --- rave-admin update --file: a package built elsewhere, the same way ---------------
new_root update-file
O=$ROOT/opt/rave
for v in 0.8.0 0.9.0 1.0.0; do
  mkdir -p "$O/$v/bin"
  printf '#!/bin/sh\n' >"$O/$v/bin/rav-email-server"
  chmod +x "$O/$v/bin/rav-email-server"
done
ln -s "$O/1.0.0" "$O/current"
ln -s "$O/0.9.0" "$O/previous"
mkdir -p "$ROOT/var/backups/rave" "$ROOT/var/lib/rave/abc"
for d in 20250101-000000-0.5.0-to-0.6.0 20250201-000000-0.6.0-to-0.7.0 20250301-000000-0.7.0-to-0.8.0 20250401-000000-0.8.0-to-0.9.0; do
  mkdir -p "$ROOT/var/backups/rave/pre-update-$d"
done
command -v sqlite3 >/dev/null && sqlite3 "$ROOT/var/lib/rave/abc/db.sqlite" 'CREATE TABLE t (x); INSERT INTO t VALUES (7);'
ARCH=$(dpkg --print-architecture)
# make_package <dir name> <file>: a package as scripts/package-release.sh makes it.
make_package() {
  local src=$TMP/pkg-src
  rm -rf "$src"
  mkdir -p "$src/$1/bin" "$src/$1/share/rave/web"
  printf '#!/bin/sh\nexit 0\n' >"$src/$1/bin/rav-email-server"
  chmod +x "$src/$1/bin/rav-email-server"
  echo '<html></html>' >"$src/$1/share/rave/web/index.html"
  tar -C "$src" -czf "$2" "$1"
}
PKG=$TMP/rave_1.0.1-local_linux_$ARCH.tar.gz
make_package rave-1.0.1-local "$PKG"
# Rave answers its health check after the start.
mkdir -p "$TMP/healthy"
printf '#!/bin/sh\nexit 0\n' >"$TMP/healthy/curl"
chmod +x "$TMP/healthy/curl"
# Refused: run in this shell, where ufile is (bash -c would not find it and
# pass on "command not found").
fails() { ! "$@"; }
ufile() { PATH="$TMP/healthy:$PATH" RAVE_ADMIN_ROOT=$ROOT bash "$ADMIN" update "$@" >"$TMP/out" 2>&1; }
check "update --file: runs" ufile --file "$PKG"
check "update --file: current is the package's version" test "$(readlink "$O/current")" = "$O/1.0.1-local"
check "update --file: previous is the one that ran" test "$(readlink "$O/previous")" = "$O/1.0.0"
check "update --file: unpacked" test -x "$O/1.0.1-local/bin/rav-email-server" -a -f "$O/1.0.1-local/share/rave/web/index.html"
check "update --file: older versions removed" test ! -e "$O/0.9.0" -a ! -e "$O/0.8.0"
check "update --file: no unpack directory left" bash -c "! ls -d '$O'/.unpack-* 2>/dev/null"
check "update --file: a database copy before it" test -f "$ROOT/var/backups/rave/pre-update-"*"-1.0.0-to-1.0.1-local/meta"
if command -v sqlite3 >/dev/null; then
  check "update --file: the copy has the databases" test "$(sqlite3 "$ROOT/var/backups/rave/pre-update-"*"-1.0.0-to-1.0.1-local/abc/db.sqlite" 'SELECT x FROM t')" = 7
fi
check "update --file: the last three copies kept" test "$(find "$ROOT/var/backups/rave" -maxdepth 1 -name 'pre-update-*' | wc -l)" = 3
check "update --file: Rave restarted" grep -q '^systemctl start rave' "$LOG"
check "update --file: rave-admin left as it is" bash -c "! grep -qE 'Updated rave-admin|download rave-admin' '$TMP/out'"
check "update --file: names the SHA-256" grep -q "SHA-256 $(sum "$PKG")" "$TMP/out"
check "update --file: says how to go back" grep -q 'rave-admin rollback' "$TMP/out"
check "update --file: no Tika, no hint about it" bash -c "! grep -q 'tika remove' '$TMP/out'"
# Refused, nothing changed.
check "update --file: no version beside it" fails ufile --file "$PKG" 1.2.3
check "update --file: no file given" fails ufile --file
check "update --file: a missing file" fails ufile --file "$TMP/nope.tar.gz"
OLD=$TMP/rave_0.9.5_linux_$ARCH.tar.gz
make_package rave-0.9.5 "$OLD"
check "update --file: older than current needs --yes" fails ufile --file "$OLD"
check "update --file: says rollback" grep -q 'rave-admin rollback' "$TMP/out"
OTHER=$TMP/rave_1.0.2_linux_otherarch.tar.gz
make_package rave-1.0.2 "$OTHER"
check "update --file: another architecture refused" fails ufile --file "$OTHER"
mkdir -p "$TMP/pkg-src/extra"
echo x >"$TMP/pkg-src/extra/x"
BAD=$TMP/rave_1.0.3_linux_$ARCH.tar.gz
tar -C "$TMP/pkg-src" -czf "$BAD" rave-1.0.2 extra
check "update --file: files outside rave-<version>/ refused" fails ufile --file "$BAD"
echo junk >"$TMP/junk.tar.gz"
check "update --file: not a package refused" fails ufile --file "$TMP/junk.tar.gz"
check "update --file: still on the package's version" test "$(readlink "$O/current")" = "$O/1.0.1-local"
check "update --file: only for update" bash -c "! RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' status --file '$PKG' >/dev/null 2>&1"
# With Tika here: from 0.18 on, a hint that it is optional, once per version.
mkdir -p "$ROOT/etc/systemd/system"
printf '[Service]\nPrivateNetwork=yes\n' >"$ROOT/etc/systemd/system/tika.service"
touch "$ROOT/etc/systemd/system/tika-proxy.socket" "$ROOT/etc/systemd/system/tika-proxy.service"
make_package rave-1.0.4 "$TMP/rave_1.0.4_linux_$ARCH.tar.gz"
check "update, Tika here: runs" ufile --file "$TMP/rave_1.0.4_linux_$ARCH.tar.gz"
check "update, Tika here: says it is optional" grep -q 'To free Java and ~0.5–1 GB RAM: rave-admin tika remove' "$TMP/out"
check "update, Tika here: noted for this version" grep -qx '1.0.4' "$ROOT/etc/rave/tika-hint-shown"
echo 1.0.5 >>"$ROOT/etc/rave/tika-hint-shown"
make_package rave-1.0.5 "$TMP/rave_1.0.5_linux_$ARCH.tar.gz"
check "update, Tika here, hint shown before: runs" ufile --file "$TMP/rave_1.0.5_linux_$ARCH.tar.gz"
check "update, Tika here, hint shown before: not again" bash -c "! grep -q 'tika remove' '$TMP/out'"

# --- Tika: optional since 0.18; rave-admin tika remove|status, install.sh's default -------
check "install.sh: Tika off by default on a new install" grep -qx 'RAVE_TIKA=${RAVE_TIKA:-$(tika_default)}' "$HERE/install.sh"
check "install.sh: a Tika set up here is kept" bash -c "sed -n '/^tika_default() {/,/^}/p' '$HERE/install.sh' | grep -q 'tika.service'"
check "install.sh: OCR no longer needs Tika" bash -c "! grep -q 'needs Tika' '$HERE/install.sh'"
check "install.sh: Tika set up by rave-admin" grep -q 'rave-admin tika setup' "$HERE/install.sh"
check "install.sh: no Tika of its own" bash -c "! grep -qE '^TIKA_(VERSION|SHA512)=' '$HERE/install.sh'"
check "install.sh: TIKA_OCR only with Tika" bash -c "grep -q 'RAVE_TIKA == 1 && \$RAVE_OCR == 1 ]] && TIKA_LINES+=' '$HERE/install.sh'"
check "install.sh and rave-admin: the same line without Tika" bash -c \
  "grep -qF '\"# TIKA_URL: Tika is not installed (rave-admin tika install adds it)\"' '$HERE/install.sh' &&
   grep -qF '\"# TIKA_URL: Tika is not installed (rave-admin tika install adds it)\"' '$ADMIN'"
check "rave-admin: the Tika download is pinned" bash -c "grep -qE '^TIKA_SHA512=[0-9a-f]{128}\$' '$ADMIN'"
cat >"$BIN/getent" <<'EOF'
#!/usr/bin/env bash
# The tika user and group while $FAKE_DIR/tika.user exists; the rest as it is.
if [[ ${2:-} == tika ]]; then [[ -e $FAKE_DIR/tika.user ]] && echo "tika:x:999:999::/var/lib/tika:/usr/sbin/nologin"; [[ -e $FAKE_DIR/tika.user ]]; exit; fi
exec /usr/bin/getent "$@"
EOF
cat >"$BIN/userdel" <<'EOF'
#!/usr/bin/env bash
echo "userdel $*" >>"$FAKE_LOG"
rm -f "$FAKE_DIR/tika.user"
EOF
cat >"$BIN/groupdel" <<'EOF'
#!/usr/bin/env bash
echo "groupdel $*" >>"$FAKE_LOG"
EOF
cat >"$BIN/dpkg-query" <<'EOF'
#!/usr/bin/env bash
[[ -e $FAKE_DIR/java.installed ]] && echo "install ok installed" && exit 0
exit 1
EOF
# apt: oldpkg is up for autoremove anyway; Java's packages join it once
# default-jre-headless is automatic, unless FAKE_JAVA_NEEDED (another
# package depends on it).
cat >"$BIN/apt-mark" <<'EOF'
#!/usr/bin/env bash
echo "apt-mark $*" >>"$FAKE_LOG"
case $1 in
  showmanual) [[ -e $FAKE_DIR/java.auto ]] || echo default-jre-headless ;;
  auto) touch "$FAKE_DIR/java.auto" ;;
  manual) rm -f "$FAKE_DIR/java.auto" ;;
esac
EOF
cat >"$BIN/apt-get" <<'EOF'
#!/usr/bin/env bash
echo "apt-get $*" >>"$FAKE_LOG"
if [[ $1 == -s && $2 == autoremove ]]; then
  echo "Remv oldpkg [1.0]"
  if [[ -e $FAKE_DIR/java.auto && ${FAKE_JAVA_NEEDED:-0} != 1 ]]; then
    echo "Remv default-jre-headless [2:1.21]"
    echo "Remv openjdk-21-jre-headless [21.0.9]"
  fi
fi
exit 0
EOF
cat >"$BIN/apt-cache" <<'EOF'
#!/usr/bin/env bash
printf 'default-jre-headless\nReverse Depends:\n  some-java-app\n'
EOF
chmod +x "$BIN"/*
tika_root() {
  new_root "tika-$1"
  mkdir -p "$ROOT/etc/systemd/system" "$ROOT/opt/tika" "$ROOT/etc/tika" "$ROOT/opt/rave/0.18.0/bin"
  printf '#!/bin/sh\n' >"$ROOT/opt/rave/0.18.0/bin/rav-email-server"
  ln -s "$ROOT/opt/rave/0.18.0" "$ROOT/opt/rave/current"
  echo '[Service]' >"$ROOT/etc/systemd/system/tika.service"
  echo jar >"$ROOT/opt/tika/tika-server-standard-3.4.0.jar"
  echo '<properties/>' >"$ROOT/etc/tika/tika-config.xml"
  printf 'RAVE_DOMAIN=mail.example.com\nRAVE_OCR=1\nRAVE_TIKA=1\n' >"$ROOT/etc/rave/install.conf"
  cat >"$ROOT/etc/rave/rave.env" <<'EOF'
# ---- BEGIN managed by install.sh: rerun it to change these (see install.conf) ----
LMTP_RECIPIENT={login}
TIKA_URL=http://127.0.0.1:9998
TIKA_OCR=true
TIKA_TIMEOUT_SECS=60
OCR_TESSDATA=/usr/share/tesseract-ocr/5/tessdata
SERVER_SEARCH=off
# ---- END managed by install.sh ----

# ---- Your settings (kept when install.sh runs again) ----
RAVE_ADMINS=alice@example.com
TIKA_URL=http://127.0.0.1:9998
TIKA_MAX_BYTES=1000
EOF
  touch "$TMP/tika.user" "$TMP/java.installed"
  rm -f "$TMP/java.auto"
}
tika_admin() { PATH="$TMP/healthy:$PATH" RAVE_ADMIN_ROOT=$ROOT bash "$ADMIN" tika "$@" >"$TMP/out" 2>&1 </dev/null; }
ENVF=$ROOT/etc/rave/rave.env

tika_root remove
ENVF=$ROOT/etc/rave/rave.env
s_env=$(sum "$ENVF")
check "tika remove: asks first (no terminal: refused)" fails tika_admin remove
check "tika remove: refused, nothing changed" bash -c "test '$s_env' = \"\$(sha256sum '$ENVF' | cut -d' ' -f1)\" && test -f '$ROOT/etc/systemd/system/tika.service'"
check "tika remove --yes: runs" tika_admin remove --yes
check "tika remove: the unit stopped and disabled" grep -q '^systemctl disable -q --now tika' "$LOG"
check "tika remove: its unit and files gone" test ! -e "$ROOT/etc/systemd/system/tika.service" -a ! -e "$ROOT/opt/tika" -a ! -e "$ROOT/etc/tika"
check "tika remove: the user removed" grep -qx 'userdel tika' "$LOG"
check "tika remove: Rave's TIKA_URL replaced by the note" bash -c "sed -n '/BEGIN managed/,/END managed/p' '$ENVF' | grep -qx '# TIKA_URL: Tika is not installed (rave-admin tika install adds it)'"
check "tika remove: TIKA_OCR lines gone" bash -c "! grep -qE '^(TIKA_OCR|TIKA_TIMEOUT_SECS)=' '$ENVF'"
check "tika remove: the rest of the block kept, in order" bash -c "sed -n '/BEGIN managed/,/END managed/p' '$ENVF' | grep -vE '^#' | paste -sd' ' | grep -qx 'LMTP_RECIPIENT={login} OCR_TESSDATA=/usr/share/tesseract-ocr/5/tessdata SERVER_SEARCH=off'"
check "tika remove: your TIKA_URL for this Tika commented out" grep -qx '# Tika removed (rave-admin tika remove): TIKA_URL=http://127.0.0.1:9998' "$ENVF"
check "tika remove: your other settings kept" bash -c "grep -qx 'TIKA_MAX_BYTES=1000' '$ENVF' && grep -qx 'RAVE_ADMINS=alice@example.com' '$ENVF'"
check "tika remove: no TIKA_URL left for Rave" bash -c "! grep -q '^TIKA_URL=' '$ENVF'"
check "tika remove: install.sh leaves it out from now on" bash -c "grep -qx 'RAVE_TIKA=0' '$ROOT/etc/rave/install.conf' && grep -qx 'RAVE_OCR=1' '$ROOT/etc/rave/install.conf'"
check "tika remove: Java's packages removed" grep -qx 'apt-get remove -y -qq default-jre-headless openjdk-21-jre-headless' "$LOG"
check "tika remove: nothing else autoremove would take" bash -c "! grep -q 'remove.*oldpkg' '$LOG'"
check "tika remove: Rave restarted" grep -q '^systemctl restart rave' "$LOG"
check "tika remove: again, nothing to do" tika_admin remove --yes
check "tika remove: again, says so" grep -q 'Tika is not installed' "$TMP/out"
check "tika status: not installed" bash -c "PATH='$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika status 2>&1 | grep -q '^Tika: *not installed'"

tika_root java-needed
ENVF=$ROOT/etc/rave/rave.env
check "tika remove, Java needed: runs" env FAKE_JAVA_NEEDED=1 PATH="$TMP/healthy:$PATH" RAVE_ADMIN_ROOT="$ROOT" bash "$ADMIN" tika remove --yes --no-restart >"$TMP/out" 2>&1
check "tika remove, Java needed: Java kept" bash -c "! grep -q '^apt-get remove' '$LOG'"
check "tika remove, Java needed: marked manual again" grep -qx 'apt-mark manual default-jre-headless' "$LOG"
check "tika remove, Java needed: says why" grep -q 'Java kept: other installed packages need it (some-java-app)' "$TMP/out"
check "tika remove --no-restart: Rave left running" bash -c "! grep -q '^systemctl restart rave' '$LOG'"

tika_root elsewhere
ENVF=$ROOT/etc/rave/rave.env
sed -i 's|^TIKA_URL=http://127.0.0.1:9998$|TIKA_URL=http://tika.example.com:9998|; 1,/^TIKA_URL=/ s|^TIKA_URL=http://tika.example.com:9998$|TIKA_URL=http://127.0.0.1:9998|' "$ENVF"
check "tika remove, a Tika elsewhere: runs" tika_admin remove --yes
check "tika remove, a Tika elsewhere: your TIKA_URL kept" grep -qx 'TIKA_URL=http://tika.example.com:9998' "$ENVF"
check "tika remove, a Tika elsewhere: says Rave still uses it" grep -q 'tika.example.com:9998 (a Tika elsewhere)' "$TMP/out"

tika_root status
check "tika status: installed" bash -c "PATH='$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika status 2>&1 | grep -q '^Tika: *installed (3.4.0)'"
check "tika status: says it is optional" bash -c "PATH='$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika status 2>&1 | grep -q 'rave-admin tika remove'"
check "tika: unknown subcommand refused" fails tika_admin frobnicate

# Tika in a network namespace of its own: tika install writes it so, and the
# configuration change rewrites the units of a Tika set up before (its
# IPAddressDeny= does nothing in an unprivileged container).
mkdir -p "$TMP/tikabin"
printf '#!/bin/sh\nexit 0\n' >"$TMP/tikabin/java"
printf '#!/bin/sh\nexit 0\n' >"$TMP/tikabin/sha512sum"
chmod +x "$TMP/tikabin"/*
tika_root migrate
printf '[Service]\nExecStart=/usr/bin/java -jar /opt/tika/tika-server-standard-3.4.0.jar --host 127.0.0.1 --port 9998\nIPAddressDeny=any\n' >"$ROOT/etc/systemd/system/tika.service"
: >"$LOG"
check "tika migrate: runs" bash -c "PATH='$TMP/tikabin:$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
U=$ROOT/etc/systemd/system
check "tika migrate: no network of its own, on its inner port" bash -c "grep -qx 'PrivateNetwork=yes' '$U/tika.service' && grep -q -- '--host 127.0.0.1 --port 9997 ' '$U/tika.service'"
check "tika migrate: Tika checks its network before it starts" bash -c "grep -q \"^ExecStart=/bin/sh -c '\\[ .*grep -c : /proc/self/net/dev.* -le 1 \\] || { echo .*exit 79; }; exec /usr/bin/java \" '$U/tika.service'"
check "tika migrate: ... and is not restarted when it fails" grep -qx 'RestartPreventExitStatus=79' "$U/tika.service"
check "tika migrate: no ExecStartPost= check (it restarted every 5 s)" bash -c "! grep -q '^ExecStartPost=' '$U/tika.service'"
# The check itself, as the unit's shell runs it: only a loopback passes.
netcheck() { # netcheck <net/dev file>: the unit's test, on that file
  local cmd
  cmd=$(sed -n "s/^ExecStart=\/bin\/sh -c '\(.*\); exec .*/\1/p" "$U/tika.service" | sed 's/\$\$/$/g; s|/proc/self/net/dev|'"$1"'|')
  sh -c "$cmd" 2>/dev/null
}
printf 'Inter-|   Receive\n face |bytes\n    lo: 1 2 3\n' >"$TMP/netdev.lo"
printf 'Inter-|   Receive\n face |bytes\n    lo: 1 2 3\n  eth0: 4 5 6\n' >"$TMP/netdev.eth"
check "tika migrate: the check passes with only a loopback" netcheck "$TMP/netdev.lo"
check "tika migrate: ... and exits 79 with the container's interfaces" bash -c "$(declare -f netcheck); U='$U'; netcheck '$TMP/netdev.eth'; test \$? = 79"
check "tika migrate: Rave's address is the socket's" grep -qx 'ListenStream=127.0.0.1:9998' "$U/tika-proxy.socket"
check "tika migrate: the proxy in Tika's namespace" bash -c "grep -qx 'JoinsNamespaceOf=tika.service' '$U/tika-proxy.service' && grep -qx 'PrivateNetwork=yes' '$U/tika-proxy.service' && grep -q '^ExecStart=.*systemd-socket-proxyd .*127.0.0.1:9997\$' '$U/tika-proxy.service'"
check "tika migrate: the old Tika stopped before the socket takes its port" bash -c "grep -n 'systemctl stop tika-proxy.service tika.service\|systemctl restart tika-proxy.socket' '$LOG' | cut -d: -f2- | head -n 2 | tr '\n' '|' | grep -qx 'systemctl stop tika-proxy.service tika.service|systemctl restart tika-proxy.socket|'"
check "tika migrate: socket enabled, Tika started again" bash -c "grep -q '^systemctl enable -q tika.service tika-proxy.socket' '$LOG' && grep -q '^systemctl restart tika.service' '$LOG'"
check "tika migrate: recorded" grep -q '^tika-private-network ' "$ROOT/etc/rave/config-migrations"
check "tika migrate: says so" grep -q 'Tika: in a network namespace of its own' "$TMP/out"
check "tika remove: takes the socket and proxy too" bash -c "PATH='$TMP/tikabin:$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika remove --yes >'$TMP/out' 2>&1 </dev/null && test ! -e '$U/tika-proxy.socket' -a ! -e '$U/tika-proxy.service' && grep -q '^systemctl disable -q --now tika-proxy.socket tika-proxy.service tika' '$LOG'"
# The network namespace systemd gave Tika, checked after the start: where the
# container may not create one, systemd runs it with the container's network
# ("proceeding without"); then it is stopped and disabled, with why.
netns() { # netns <pid 1's> <the unit's>: fake /proc links
  rm -rf "$ROOT/proc"
  mkdir -p "$ROOT/proc/1/ns" "$ROOT/proc/4242/ns"
  ln -s "net:[$1]" "$ROOT/proc/1/ns/net"
  ln -s "net:[$2]" "$ROOT/proc/4242/ns/net"
}
admin_t() { FAKE_MAINPID=4242 PATH="$TMP/tikabin:$TMP/healthy:$PATH" RAVE_ADMIN_ROOT=$ROOT bash "$ADMIN" "$@" >"$TMP/out" 2>&1 </dev/null; }
tika_root netns-shared
printf '[Service]\nExecStart=/usr/bin/java -jar /opt/tika/tika-server-standard-3.4.0.jar --host 127.0.0.1 --port 9998\nIPAddressDeny=any\n' >"$ROOT/etc/systemd/system/tika.service"
netns 4026531840 4026531840
: >"$LOG"
check "tika netns shared: the configuration change still completes" admin_t migrate
check "tika netns shared: Tika stopped and disabled with its socket" grep -q '^systemctl disable -q --now tika-proxy.socket tika-proxy.service tika.service' "$LOG"
check "tika netns shared: says why and what to do" bash -c "grep -q 'ran with the container.s network' '$TMP/out' && grep -q 'rave-admin tika install' '$TMP/out'"
check "tika netns shared: recorded (not retried at each update)" grep -q '^tika-private-network ' "$ROOT/etc/rave/config-migrations"
check "tika netns shared: no claim that it is isolated" bash -c "! grep -q 'Tika: in a network namespace of its own' '$TMP/out'"
check "tika netns shared: tika netns refuses (status 4)" bash -c "FAKE_MAINPID=4242 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika netns >/dev/null 2>&1; test \$? = 4"
check "tika netns shared: status says so" bash -c "FAKE_MAINPID=4242 PATH='$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika status 2>&1 | grep -q '^Network: *THE CONTAINER.S NETWORK'"
check "tika netns shared: rave-admin status too" bash -c "FAKE_MAINPID=4242 PATH='$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' status 2>&1 | grep -q '^tika: .*network: THE CONTAINER.S NETWORK'"
netns 4026531840 4026532999
: >"$LOG"
check "tika netns own: tika netns passes" bash -c "FAKE_MAINPID=4242 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika netns"
check "tika netns own: nothing stopped" bash -c "! grep -q '^systemctl disable' '$LOG'"
check "tika netns own: status says so" bash -c "FAKE_MAINPID=4242 PATH='$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika status 2>&1 | grep -q '^Network: *a network namespace of its own'"
check "tika netns: not running is not a refusal" bash -c "FAKE_MAINPID=0 RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' tika netns"
tika_root netns-migrate-own
printf '[Service]\nExecStart=/usr/bin/java -jar x\nIPAddressDeny=any\n' >"$ROOT/etc/systemd/system/tika.service"
netns 4026531840 4026532999
: >"$LOG"
check "tika netns own: migrate restarts it and keeps it" bash -c "FAKE_MAINPID=4242 PATH='$TMP/tikabin:$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1 && grep -q 'Tika: in a network namespace of its own' '$TMP/out' && ! grep -q '^systemctl disable' '$LOG'"
check "install.sh: checks Tika's namespace after starting it, and the converter's setup refusal" bash -c "grep -q 'rave-admin tika netns ||' '$HERE/install.sh' && grep -q '4) OFFICE_NOTE=' '$HERE/install.sh'"
check "office: the start and the update check the converter's namespace" bash -c "test \$(grep -c 'netns_guard rave-office.service' '$ADMIN') = 2"

# The memory cap of the old unit is kept (one set at install time with RAVE_TIKA_MEMORY).
tika_root migrate-memory
printf '[Service]\nExecStart=/usr/bin/java -jar x\nMemoryMax=900M\nIPAddressDeny=any\n' >"$ROOT/etc/systemd/system/tika.service"
check "tika migrate: runs with an install-time memory cap" bash -c "PATH='$TMP/tikabin:$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1"
check "tika migrate: the memory cap carried over" grep -qx 'MemoryMax=900M' "$ROOT/etc/systemd/system/tika.service"
# A run that rewrote the units but could not start Tika: the next run starts
# it instead of recording the change as done.
tika_root migrate-retry
printf '[Service]\nExecStart=/usr/bin/java -jar x\nIPAddressDeny=any\n' >"$ROOT/etc/systemd/system/tika.service"
check "tika migrate retry: the first run fails to start Tika" bash -c "FAKE_INACTIVE=tika.service PATH='$TMP/tikabin:$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1; ! grep -q '^tika-private-network ' '$ROOT/etc/rave/config-migrations' 2>/dev/null"
check "tika migrate retry: the units are the new ones already" grep -qx 'PrivateNetwork=yes' "$ROOT/etc/systemd/system/tika.service"
: >"$LOG"
check "tika migrate retry: the next run starts it" bash -c "FAKE_INACTIVE=tika-proxy.socket PATH='$TMP/tikabin:$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1 && grep -q '^systemctl restart tika-proxy.socket' '$LOG' && grep -q '^systemctl restart tika.service' '$LOG' && grep -q '^tika-private-network ' '$ROOT/etc/rave/config-migrations'"
check "tika migrate retry: units not written again" bash -c "! grep -q 'daemon-reload' '$LOG'"
tika_root migrate-stopped
printf '[Service]\nPrivateNetwork=yes\n' >"$ROOT/etc/systemd/system/tika.service"
touch "$ROOT/etc/systemd/system/tika-proxy.socket" "$ROOT/etc/systemd/system/tika-proxy.service"
: >"$LOG"
check "tika migrate: a stopped Tika with the new units stays stopped" bash -c "FAKE_DISABLED=tika FAKE_INACTIVE=tika-proxy.socket RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1 && ! grep -q '^systemctl restart' '$LOG' && grep -q '^tika-private-network ' '$ROOT/etc/rave/config-migrations'"

new_root tika-none
check "tika migrate: nothing without Tika" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' migrate >'$TMP/out' 2>&1 && ! grep -q '^tika-private-network ' '$ROOT/etc/rave/config-migrations' 2>/dev/null"
check "install.sh: Tika's socket before Tika, the old Tika stopped first" bash -c "sed -n '/^if \[\[ \$RAVE_TIKA == 1 \]\]; then\$/,/^fi\$/p' '$HERE/install.sh' | grep -q 'systemctl stop tika-proxy.service tika.service' && grep -q 'After=.* tika-proxy.socket ' '$HERE/install.sh'"

# --- Office previews: rave-admin office, install.sh's default, the update --------------
DOCKERFILE=$HERE/../office/Dockerfile
office_pins() { sed -n "/^OFFICE_PINS='/,/'\$/p" "$ADMIN" | sed "s/^OFFICE_PINS='//;s/'\$//"; }
check "office: each pin has a repository, tag, version and two SHA-256 sums" bash -c "awk -F'|' 'NF != 6 || \$2 !~ /^[A-Za-z0-9-]+\/[A-Za-z0-9.-]+\$/ || \$5 !~ /^[0-9a-f]{64}\$/ || \$6 !~ /^[0-9a-f]{64}\$/ { bad = 1 } END { exit bad || NR < 3 }' <<<\"\$1\"" _ "$(office_pins)"
# The same releases as the rave-office image's (deploy/office/Dockerfile):
# its ARG <APP>_CLI=repository:tag:version where the CLI comes from a build
# of its own (gridcraft-cli from the fork, W10), else ARG <APP>=tag:version:...,
# and, where it has them, the same tarballs.
compared=0
while IFS='|' read -r app repo tag ver amd arm; do
  up=${app^^}
  cli=$(sed -n "s/^ARG ${up}_CLI=//p" "$DOCKERFILE")
  df=$(sed -n "s/^ARG $up=//p" "$DOCKERFILE")
  if [[ -n $cli ]]; then
    check "office: $app-cli is the rave-office image's build ($cli)" test "$cli" = "$repo:$tag:$ver"
  elif [[ -n $df ]]; then
    check "office: $app is the rave-office image's release" test "$(cut -d: -f1-2 <<<"$df")" = "$tag:$ver"
  fi
  for a in "AMD64 $amd" "ARM64 $arm"; do
    pin=$(sed -n "s/^ARG ${up}_CLI_${a%% *}=//p" "$DOCKERFILE")
    if [[ -n $pin ]]; then
      check "office: $app-cli ${a%% *} is the image's" test "$pin" = "${a#* }"
      compared=$((compared + 1))
    fi
  done
done <<<"$(office_pins)"
check "office: the image's wordcraft-cli, deckcraft-cli and gridcraft-cli pins were compared" test "$compared" -ge 6
check "install.sh: Office previews on by default on a new install" grep -qx 'RAVE_OFFICE=${RAVE_OFFICE:-$(office_default)}' "$HERE/install.sh"
check "install.sh: an install made before them keeps what it has" bash -c "sed -n '/^office_default() {/,/^}/p' '$HERE/install.sh' | grep -q 'FIRST_RUN)) || \[\[ -f /etc/systemd/system/rave-office.service'"
check "install.sh: the converter set up by rave-admin" grep -q 'rave-admin office setup' "$HERE/install.sh"
check "install.sh and rave-admin: the same line without the converter" bash -c \
  "grep -qF '\"# OFFICE_CLI_URL: Office previews are off (rave-admin office install turns them on)\"' '$HERE/install.sh' &&
   grep -qF '\"# OFFICE_CLI_URL: Office previews are off (rave-admin office install turns them on)\"' '$ADMIN'"
check "install.sh and rave-admin: the same converter address" bash -c \
  "grep -qF 'OFFICE_LINES=\"OFFICE_CLI_URL=http://127.0.0.1:3000\"' '$HERE/install.sh' && grep -qx 'OFFICE_PORT=3000' '$ADMIN'"

cat >"$BIN/getent" <<'EOF'
#!/usr/bin/env bash
# The tika and rave-office users and groups while $FAKE_DIR/<name>.user exists.
if [[ ${2:-} == tika || ${2:-} == rave-office ]]; then [[ -e $FAKE_DIR/$2.user ]] && echo "$2:x:999:999::/nonexistent:/usr/sbin/nologin"; [[ -e $FAKE_DIR/$2.user ]]; exit; fi
exec /usr/bin/getent "$@"
EOF
cat >"$BIN/userdel" <<'EOF'
#!/usr/bin/env bash
echo "userdel $*" >>"$FAKE_LOG"
rm -f "$FAKE_DIR/${!#}.user"
EOF
cat >"$BIN/useradd" <<'EOF'
#!/usr/bin/env bash
echo "useradd $*" >>"$FAKE_LOG"
touch "$FAKE_DIR/${!#}.user"
EOF
cat >"$BIN/groupadd" <<'EOF'
#!/usr/bin/env bash
echo "groupadd $*" >>"$FAKE_LOG"
EOF
chmod +x "$BIN"/*

# The tools as rave-admin leaves them after a download: nothing to fetch.
office_tools() {
  local a app ver amd arm sum
  a=$(dpkg --print-architecture)
  mkdir -p "$ROOT/opt/rave-office/dl" "$ROOT/opt/rave-office/bin"
  while IFS='|' read -r app _ _ ver amd arm; do
    [[ $a == amd64 ]] && sum=$amd || sum=$arm
    printf '#!/bin/sh\n' >"$ROOT/opt/rave-office/dl/$app-cli-$ver"
    chmod +x "$ROOT/opt/rave-office/dl/$app-cli-$ver"
    echo "$sum" >"$ROOT/opt/rave-office/dl/$app-cli-$ver.sha256"
    ln -sfn "../dl/$app-cli-$ver" "$ROOT/opt/rave-office/bin/$app-cli"
  done <<<"$(office_pins)"
}
office_root() {
  new_root "office-$1"
  mkdir -p "$ROOT/etc/systemd/system" "$ROOT/opt/rave/1.0.0/bin"
  printf '#!/bin/sh\n' >"$ROOT/opt/rave/1.0.0/bin/rav-email-server"
  chmod +x "$ROOT/opt/rave/1.0.0/bin/rav-email-server"
  ln -s "$ROOT/opt/rave/1.0.0" "$ROOT/opt/rave/current"
  printf 'RAVE_DOMAIN=mail.example.com\n' >"$ROOT/etc/rave/install.conf"
  cat >"$ROOT/etc/rave/rave.env" <<'EOF'
# ---- BEGIN managed by install.sh: rerun it to change these (see install.conf) ----
LMTP_RECIPIENT={login}
# TIKA_URL: Tika is not installed (rave-admin tika install adds it)
SERVER_SEARCH=off
# ---- END managed by install.sh ----

# ---- Your settings (kept when install.sh runs again) ----
RAVE_ADMINS=alice@example.com
EOF
  rm -f "$TMP/rave-office.user" "$TMP/java.installed"
}
with_converter() {
  printf '#!/bin/sh\n' >"$ROOT/opt/rave/current/bin/rave-office-convert"
  chmod +x "$ROOT/opt/rave/current/bin/rave-office-convert"
}
office_admin() { PATH="$TMP/healthy:$PATH" RAVE_ADMIN_ROOT=$ROOT bash "$ADMIN" office "$@" >"$TMP/out" 2>&1 </dev/null; }

office_root install-old
check "office install, a release without the converter: refused" fails office_admin install
check "office install, a release without the converter: says 0.19" grep -q 'comes with Rave 0.19' "$TMP/out"
check "office install, a release without the converter: nothing written" test ! -e "$ROOT/etc/systemd/system/rave-office.service"

office_root install
with_converter
office_tools
check "office install: runs" office_admin install
U=$ROOT/etc/systemd/system/rave-office.service
check "office install: the unit runs the release's converter, after the network check" grep -q "^ExecStart=/bin/sh -c '.*/proc/self/net/dev.*; exec /opt/rave/current/bin/rave-office-convert'\$" "$U"
check "office install: not restarted when the network check fails" grep -qx 'RestartPreventExitStatus=79' "$U"
check "office install: as its own user" grep -qx 'User=rave-office' "$U"
check "office install: no network of its own" grep -qx 'PrivateNetwork=yes' "$U"
check "office install: Rave's socket on localhost" grep -qx 'ListenStream=127.0.0.1:3000' "$ROOT/etc/systemd/system/rave-office-proxy.socket"
check "office install: the proxy in the converter's namespace" bash -c "grep -qx 'JoinsNamespaceOf=rave-office.service' '$ROOT/etc/systemd/system/rave-office-proxy.service' && grep -q '^ExecStart=.*systemd-socket-proxyd .*127.0.0.1:3002\$' '$ROOT/etc/systemd/system/rave-office-proxy.service'"
check "office install: both sandboxed" test "$(cat "$U" "$ROOT/etc/systemd/system/rave-office-proxy.service" | grep -c '^SystemCallFilter=~@privileged')" = 2
check "office install: sandboxed" bash -c "grep -qx 'NoNewPrivileges=yes' '$U' && grep -qx 'ProtectSystem=strict' '$U' && grep -qx 'CapabilityBoundingSet=' '$U'"
check "office install: the stack's limits" bash -c "grep -qx 'MemoryMax=1G' '$U' && grep -qx 'CPUQuota=100%' '$U' && grep -qx 'TasksMax=128' '$U' && grep -qx 'Environment=CONVERT_TIMEOUT_SECS=60' '$U' && grep -q '^TemporaryFileSystem=/tmp:size=512M' '$U'"
check "office install: the tools from /opt/rave-office" grep -qx 'Environment=WORDCRAFT_CLI=/opt/rave-office/bin/wordcraft-cli' "$U"
check "office install: the user made" grep -q '^useradd .*rave-office$' "$LOG"
check "office install: fonts installed" grep -q '^apt-get install .*fonts-crosextra-carlito' "$LOG"
check "office install: nothing downloaded (the tools were there)" bash -c "! grep -q Downloading '$TMP/out'"
check "office install: started" grep -q '^systemctl restart rave-office.service' "$LOG"
check "office install: Rave gets OFFICE_CLI_URL in the block" bash -c "sed -n '/BEGIN managed/,/END managed/p' '$ROOT/etc/rave/rave.env' | grep -qx 'OFFICE_CLI_URL=http://127.0.0.1:3000'"
check "office install: before SERVER_SEARCH, the rest in order" bash -c "sed -n '/BEGIN managed/,/END managed/p' '$ROOT/etc/rave/rave.env' | grep -vE '^#' | paste -sd' ' | grep -qx 'LMTP_RECIPIENT={login} OFFICE_CLI_URL=http://127.0.0.1:3000 SERVER_SEARCH=off'"
check "office install: install.sh keeps it from now on" grep -qx 'RAVE_OFFICE=1' "$ROOT/etc/rave/install.conf"
check "office install: Rave restarted" grep -q '^systemctl restart rave$' "$LOG"
check "office status: installed, the tools' versions" bash -c "PATH='$TMP/healthy:$PATH' RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' office status 2>&1 | grep -q '^Tool: *wordcraft-cli 0\.'"
check "office install again: runs" office_admin install
check "office install again: one line in the block" test "$(grep -c '^OFFICE_CLI_URL=' "$ROOT/etc/rave/rave.env")" = 1
# A tool of an older pin is removed; a new sum for the same version fetches again.
touch "$ROOT/opt/rave-office/dl/wordcraft-cli-0.0.1" "$ROOT/opt/rave-office/dl/wordcraft-cli-0.0.1.sha256"
check "office install, an old tool: runs" office_admin install
check "office install, an old tool: removed" test ! -e "$ROOT/opt/rave-office/dl/wordcraft-cli-0.0.1"

echo 'OFFICE_CLI_URL=http://127.0.0.1:3000' >>"$ROOT/etc/rave/rave.env"
: >"$LOG"
check "office remove: asks first (no terminal: refused)" fails office_admin remove
check "office remove: refused, nothing changed" test -f "$U" -a -d "$ROOT/opt/rave-office"
check "office remove --yes: runs" office_admin remove --yes
check "office remove: stopped and disabled" grep -q '^systemctl disable -q --now rave-office' "$LOG"
check "office remove: its units and tools gone" test ! -e "$U" -a ! -e "$ROOT/etc/systemd/system/rave-office-proxy.socket" -a ! -e "$ROOT/etc/systemd/system/rave-office-proxy.service" -a ! -e "$ROOT/opt/rave-office"
check "office remove: the user removed" grep -qx 'userdel rave-office' "$LOG"
check "office remove: the block's line replaced by the note" bash -c "sed -n '/BEGIN managed/,/END managed/p' '$ROOT/etc/rave/rave.env' | grep -qx '# OFFICE_CLI_URL: Office previews are off (rave-admin office install turns them on)'"
check "office remove: your OFFICE_CLI_URL for it commented out" grep -qx '# Office converter removed (rave-admin office remove): OFFICE_CLI_URL=http://127.0.0.1:3000' "$ROOT/etc/rave/rave.env"
check "office remove: no OFFICE_CLI_URL left for Rave" bash -c "! grep -q '^OFFICE_CLI_URL=' '$ROOT/etc/rave/rave.env'"
check "office remove: your other settings kept" grep -qx 'RAVE_ADMINS=alice@example.com' "$ROOT/etc/rave/rave.env"
check "office remove: install.sh leaves it out from now on" grep -qx 'RAVE_OFFICE=0' "$ROOT/etc/rave/install.conf"
check "office remove: Rave restarted" grep -q '^systemctl restart rave$' "$LOG"
check "office remove: again, nothing to do" office_admin remove --yes
check "office remove: again, says so" grep -q 'not installed' "$TMP/out"
check "office: unknown subcommand refused" fails office_admin frobnicate

# The update: the converter comes with the release.
office_package() { # office_package <version> [converter]: a package, with bin/rave-office-convert or not
  make_package "rave-$1" "$TMP/rave_$1_linux_$ARCH.tar.gz"
  if [[ ${2:-} == converter ]]; then
    printf '#!/bin/sh\n' >"$TMP/pkg-src/rave-$1/bin/rave-office-convert"
    chmod +x "$TMP/pkg-src/rave-$1/bin/rave-office-convert"
    tar -C "$TMP/pkg-src" -czf "$TMP/rave_$1_linux_$ARCH.tar.gz" "rave-$1"
  fi
  echo "$TMP/rave_$1_linux_$ARCH.tar.gz"
}
office_root update
check "update without the converter: runs" ufile --file "$(office_package 1.0.1)"
check "update without the converter: no hint" bash -c "! grep -q 'office install' '$TMP/out'"
check "update with the converter: runs" ufile --file "$(office_package 1.0.2 converter)"
check "update with the converter: says how to turn it on" grep -q 'Turn them on with: rave-admin office install' "$TMP/out"
check "update with the converter: not set up by itself" test ! -e "$ROOT/etc/systemd/system/rave-office.service"
check "update with the converter: once" ufile --file "$(office_package 1.0.3 converter)"
check "update with the converter: not again" bash -c "! grep -q 'office install' '$TMP/out'"

office_root update-on
printf 'RAVE_OFFICE=1\n' >>"$ROOT/etc/rave/install.conf"
office_tools
check "update, RAVE_OFFICE=1 before 0.19: runs" ufile --file "$(office_package 1.0.1 converter)"
check "update, RAVE_OFFICE=1 before 0.19: the converter set up now" test -f "$ROOT/etc/systemd/system/rave-office.service"
check "update, RAVE_OFFICE=1 before 0.19: Rave uses it" grep -qx 'OFFICE_CLI_URL=http://127.0.0.1:3000' "$ROOT/etc/rave/rave.env"
: >"$LOG"
check "update, converter set up: runs" ufile --file "$(office_package 1.0.2 converter)"
check "update, converter set up: restarted with the new release" grep -q '^systemctl restart rave-office.service' "$LOG"
check "update, converter set up: no hint" bash -c "! grep -q 'Turn them on' '$TMP/out'"
sed -i 's/^RAVE_OFFICE=.*/RAVE_OFFICE=0/' "$ROOT/etc/rave/install.conf"
: >"$LOG"
check "update, converter stopped by RAVE_OFFICE=0: runs" ufile --file "$(office_package 1.0.3 converter)"
check "update, converter stopped by RAVE_OFFICE=0: stays stopped" bash -c "! grep -q 'rave-office' '$LOG'"
sed -i 's/^RAVE_OFFICE=.*/RAVE_OFFICE=1/' "$ROOT/etc/rave/install.conf"
: >"$LOG"
check "update to a release without the converter: runs" ufile --file "$(office_package 1.0.4)"
check "update to a release without the converter: stopped" grep -q '^systemctl disable -q --now rave-office' "$LOG"

# --- Chat: the stack's chat scripts, run for the LXC install -----------------
STACK_CHAT=$HERE/../stack/chat
COMPOSE=$HERE/../stack/docker-compose.yml
# The pinned versions are the stack's images' (instagram: its ig- tag).
pin_version() { awk -F'|' -v n="$1" '$1 == n || $1 ~ "^CHAT_PINS=.?" n "$" { print $2 }' <(sed "s/^CHAT_PINS='//" "$ADMIN"); }
# (One version: matrix-admin and matrix are the same image.)
image_version() { sed -n "s|.*\${$1:-[^}]*:\(ig-\)\{0,1\}\(v[0-9.]*\)}.*|\2|p" "$COMPOSE" | sort -u; }
same_version() { [[ -n $(pin_version "$1") && $(pin_version "$1") == "$(image_version "$2")" ]]; }
check "chat: Continuwuity is the stack's version" same_version continuwuity MATRIX_IMAGE
for b in $(sed -n 's/^mautrix-\([a-z]*\)|.*/\1/p' "$ADMIN"); do
  check "chat: $b is the stack's version" same_version "mautrix-$b" "MAUTRIX_${b^^}_IMAGE"
done
pin_of() { sed -n "s/^$1|//p" <<<"$(sed -n "/^CHAT_SCRIPT_PINS='/,/'\$/p" "$ADMIN" | tr -d "'" | sed 's/^CHAT_SCRIPT_PINS=//')"; }
check "chat: rave-admin pins the stack's init.sh as it is" test "$(pin_of init.sh)" = "$(sha256sum "$STACK_CHAT/init.sh" | cut -d' ' -f1)"
check "chat: rave-admin pins the stack's bridge-start.sh as it is" test "$(pin_of bridge-start.sh)" = "$(sha256sum "$STACK_CHAT/bridge-start.sh" | cut -d' ' -f1)"
check "chat: every bridge of init.sh can be installed" test \
  "$(sed -n 's/^\([a-z]*\)|[^|]*|[0-9]*|mautrix-.*/\1/p;s/^KNOWN_BRIDGES=.\([a-z]*\)|.*/\1/p' "$STACK_CHAT/init.sh" | sort | tr '\n' ' ')" = \
  "$(sed -n 's/^mautrix-\([a-z]*\)|.*/\1/p' "$ADMIN" | sort | tr '\n' ' ')"
check "chat: each pin has two SHA-256 sums" bash -c "sed -n \"/^CHAT_PINS='/,/'\$/p\" '$ADMIN' | sed \"s/^CHAT_PINS='//;s/'\$//\" |
  awk -F'|' 'NF != 5 || \$4 !~ /^[0-9a-f]{64}\$/ || \$5 !~ /^[0-9a-f]{64}\$/ { bad = 1 } END { exit bad }'"

# The stack's defaults are unchanged: what chat-init writes in the containers.
S=$TMP/stack-chat
mkdir -p "$S/hs"
CHAT_CONFIG_DIR=$S/cfg CHAT_SECRETS_OUT=$S/out CHAT_HS_DATA=$S/hs CHAT_BRIDGES=whatsapp,signal \
  sh "$STACK_CHAT/init.sh" >"$TMP/out" 2>&1
check "chat, stack: the bridge at its service" grep -qx 'url: http://mautrix-whatsapp:29318' "$S/cfg/whatsapp/registration.yaml"
check "chat, stack: Rave provisions it there" grep -q '"provisioning_url":"http://mautrix-signal:29328/_matrix/provision"' "$S/out/bridges.json"
check "chat, stack: the homeserver on every address" grep -qx 'address = \["0.0.0.0"\]' "$S/cfg/continuwuity.toml"
check "chat, stack: its database in its volume" grep -qx 'database_path = "/var/lib/continuwuity"' "$S/cfg/continuwuity.toml"
check "chat, stack: bridges reach it at matrix" grep -qx "HOMESERVER_URL='http://matrix:8008'" "$S/cfg/whatsapp/bridge.env"
check "chat, stack: bridges listen on every address" grep -qx "LISTEN='0.0.0.0'" "$S/cfg/whatsapp/bridge.env"

# The LXC install: rave-admin chat prepare (the homeserver's ExecStartPre).
ROOT=$TMP/chat-root
mkdir -p "$ROOT/etc/rave" "$ROOT/usr/local/lib/rave/chat" "$ROOT/var/lib/continuwuity"
cp "$STACK_CHAT/init.sh" "$STACK_CHAT/bridge-start.sh" "$ROOT/usr/local/lib/rave/chat/"
cat >"$ROOT/etc/rave/rave.env" <<'EOF'
# ---- END managed by install.sh ----
GOOGLE_CLIENT_SECRET=not-for-bridges
CHAT_BACKFILL_SLACK=5000
CHAT_CONTACT_NAMES=true
CHAT_BRIDGE_ADMINS=@admin:chat.internal
# ---- BEGIN managed by rave-admin chat: rave-admin chat enable|disable changes these ----
MATRIX_MODE=internal
CHAT_BRIDGES=whatsapp,slack,telegram
# ---- END managed by rave-admin chat ----
EOF
CFG=$ROOT/var/lib/rave-chat/config
prep() { RAVE_ADMIN_ROOT=$ROOT bash "$ADMIN" chat prepare >"$TMP/out" 2>&1; }
check "chat prepare: runs" prep
check "chat prepare: the bridge on localhost" grep -qx 'url: http://127.0.0.1:29318' "$CFG/whatsapp/registration.yaml"
check "chat prepare: Rave provisions it there" grep -q '"provisioning_url":"http://127.0.0.1:29335/_matrix/provision"' "$ROOT/var/lib/rave-chat/secrets/bridges.json"
check "chat prepare: the homeserver on localhost" grep -qx 'address = \["127.0.0.1"\]' "$CFG/continuwuity.toml"
check "chat prepare: its database in its state directory" grep -qx 'database_path = "/var/lib/continuwuity"' "$CFG/continuwuity.toml"
check "chat prepare: the admin account on a new database, in a run of its own" grep -q 'users create-user _rave_admin' "$CFG/continuwuity-admin.toml"
check "chat prepare: ... which then stops" grep -q '"server shutdown"' "$CFG/continuwuity-admin.toml"
check "chat prepare: the homeserver's own config never has the admin password" bash -c "! grep -qF \"\$(cat '$CFG/secrets/admin_password')\" '$CFG/continuwuity.toml'"
check "chat prepare: bridges reach it on localhost" grep -qx "HOMESERVER_URL='http://127.0.0.1:8008'" "$CFG/slack/bridge.env"
check "chat prepare: bridges listen on localhost" grep -qx "LISTEN='127.0.0.1'" "$CFG/slack/bridge.env"
check "chat prepare: telegram left out without its keys" test ! -e "$CFG/telegram/bridge.env"
check "chat prepare: Rave gets the token" test -s "$ROOT/var/lib/rave-chat/secrets/registration_token"
check "chat prepare: the bridges' settings from rave.env" grep -qx 'CHAT_BACKFILL_SLACK=5000' "$CFG/bridge-settings.env"
check "chat prepare: contact names for the bridges" grep -qx 'CONTACT_NAMES=true' "$CFG/bridge-settings.env"
check "chat prepare: bridge admins" grep -qx 'CHAT_BRIDGE_ADMINS=@admin:chat.internal' "$CFG/bridge-settings.env"
check "chat prepare: none of Rave's own secrets" bash -c "! grep -q GOOGLE '$CFG/bridge-settings.env'"
token=$(cat "$ROOT/var/lib/rave-chat/secrets/registration_token")
as=$(grep '^as_token' "$CFG/whatsapp/registration.yaml")
touch "$ROOT/var/lib/continuwuity/db"
check "chat prepare again: runs" prep
check "chat prepare again: the same token" test "$token" = "$(cat "$ROOT/var/lib/rave-chat/secrets/registration_token")"
check "chat prepare again: the same bridge tokens" test "$as" = "$(grep '^as_token' "$CFG/whatsapp/registration.yaml")"
check "chat prepare again: no admin account on an existing database" bash -c "! grep -q 'create-user' '$CFG/continuwuity.toml' '$CFG/continuwuity-admin.toml'"
check "chat prepare again: the admin run would only stop, on a database of its own" bash -c "grep -q '\"server shutdown\"' '$CFG/continuwuity-admin.toml' && ! grep -q '/var/lib/continuwuity' '$CFG/continuwuity-admin.toml'"
check "chat prepare again: failing startup commands stop the homeserver again" grep -qx 'admin_execute_errors_ignore = false' "$CFG/continuwuity.toml"
sed -i 's/^CHAT_BRIDGES=.*/CHAT_BRIDGES=whatsapp/' "$ROOT/etc/rave/rave.env"
check "chat prepare, a bridge taken out: runs" prep
check "chat prepare, a bridge taken out: not offered" bash -c "! grep -q slack '$ROOT/var/lib/rave-chat/secrets/bridges.json'"
check "chat prepare, a bridge taken out: its tokens kept" test -s "$CFG/secrets/slack_as_token"

# chat disable: the block goes, the rest of rave.env stays.
mkdir -p "$ROOT/etc/systemd/system/rave.service.d"
touch "$ROOT/etc/systemd/system/rave.service.d/chat.conf"
before_block=$(sed '/^# ---- BEGIN managed by rave-admin chat/,$d' "$ROOT/etc/rave/rave.env")
: >"$LOG"
check "chat disable: runs" bash -c "RAVE_ADMIN_ROOT='$ROOT' bash '$ADMIN' chat disable --no-restart >'$TMP/out' 2>&1"
check "chat disable: the block removed" bash -c "! grep -q 'MATRIX_MODE\|managed by rave-admin chat' '$ROOT/etc/rave/rave.env'"
check "chat disable: your settings kept" diff <(echo "$before_block") "$ROOT/etc/rave/rave.env"
check "chat disable: Rave no longer waits for the homeserver" test ! -e "$ROOT/etc/systemd/system/rave.service.d/chat.conf"
check "chat disable: the homeserver stopped" grep -q "^systemctl disable -q --now rave-chat-matrix.service" "$LOG"
check "chat disable: its data kept" test -s "$CFG/continuwuity.toml" -a -e "$ROOT/var/lib/continuwuity/db"
check "chat disable: says how to come back" grep -q 'rave-admin chat enable' "$TMP/out"

# bridge-start.sh as the LXC's bridge service, with a stand-in for the bridge.
if command -v yq >/dev/null && grep -q 'mikefarah' <<<"$(yq --version 2>&1)"; then
  D=$TMP/bridge-data
  mkdir -p "$D"
  cat >"$BIN/fake-bridge" <<'EOF'
#!/usr/bin/env bash
[[ $1 == -e ]] && { echo '{}' >"$3"; exit 0; }
echo "ran $*" >"$FAKE_DIR/bridge.ran"
EOF
  chmod +x "$BIN/fake-bridge"
  check "chat bridge-start: runs the bridge" env BRIDGE=whatsapp BRIDGE_NATIVE=1 BRIDGE_DATA="$D" BRIDGE_BIN="$BIN/fake-bridge" \
    CHAT_CONFIG_DIR="$CFG" CONTACT_NAMES=false sh "$STACK_CHAT/bridge-start.sh"
  check "chat bridge-start: with its config and registration" grep -qx "ran -c $D/config.yaml -r $D/registration.yaml" "$TMP/bridge.ran"
  check "chat bridge-start: the homeserver on localhost" test "$(yq '.homeserver.address' "$D/config.yaml")" = http://127.0.0.1:8008
  check "chat bridge-start: listens on localhost" test "$(yq '.appservice.hostname' "$D/config.yaml")" = 127.0.0.1
  check "chat bridge-start: its database in its directory" test "$(yq '.database.uri' "$D/config.yaml")" = "file:$D/mautrix-whatsapp.db?_txlock=immediate"
else
  echo "skip chat bridge-start: needs mikefarah's yq v4 on the PATH"
fi

# --- rave-admin files-dir: never a silent switch away from the files -----------------
ROOT=$TMP/files-root
mkdir -p "$ROOT/etc/rave" "$ROOT/var/lib/rave" "$ROOT/opt/rave/current/bin" "$ROOT/etc/systemd/system"
printf '#!/bin/sh\n' >"$ROOT/opt/rave/current/bin/rav-email-server"
chmod +x "$ROOT/opt/rave/current/bin/rav-email-server"
printf 'FILES_ENABLED=true\n' >"$ROOT/etc/rave/rave.env"
cat >"$BIN/runuser" <<'EOF'
#!/usr/bin/env bash
# runuser -u <user> -- <command...>: as this user here.
shift 3
exec "$@"
EOF
chmod +x "$BIN/runuser"
fd() { RAVE_ADMIN_ROOT=$ROOT bash "$ADMIN" files-dir "$@" >"$TMP/out" 2>&1; }
fd_refused() { ! fd "$@"; }
FD_A=$TMP/files-a FD_B=$TMP/files-b DROPIN=$ROOT/etc/systemd/system/rave.service.d/files-dir.conf
check "files-dir: a first one is made" bash -c "$(declare -f fd); TMP='$TMP' ROOT='$ROOT' ADMIN='$ADMIN' fd '$FD_A' && test -d '$FD_A'"
check "files-dir: set in rave.env" grep -qx "FILES_DIR=$FD_A" "$ROOT/etc/rave/rave.env"
check "files-dir: the unit waits for the mount" grep -qx "RequiresMountsFor=$FD_A" "$DROPIN"
check "files-dir: and may write there" grep -qx "ReadWritePaths=$FD_A" "$DROPIN"
# Rave used it (its marker in both places, as the server writes them).
echo 0123abcd >"$ROOT/var/lib/rave/files-dir.id"
echo 0123abcd >"$FD_A/.rave-files"
mkdir -p "$FD_A/$(printf 'a%.0s' {1..64})/blobs"
check "files-dir: another folder while the files are in use is refused" fd_refused "$FD_B"
check "files-dir: says how to move them" grep -q "cp -a $FD_A/. $FD_B/" "$TMP/out"
check "files-dir: nothing changed" bash -c "grep -qx 'FILES_DIR=$FD_A' '$ROOT/etc/rave/rave.env' && test ! -e '$FD_B' && grep -qx 'RequiresMountsFor=$FD_A' '$DROPIN'"
mkdir -p "$FD_B"
echo someone-else >"$FD_B/.rave-files"
check "files-dir: another Rave's folder is refused" fd_refused "$FD_B"
cp -a "$FD_A/." "$FD_B/"
check "files-dir: a copy of this one is taken" fd "$FD_B"
check "files-dir: switched" bash -c "grep -qx 'FILES_DIR=$FD_B' '$ROOT/etc/rave/rave.env' && grep -qx 'RequiresMountsFor=$FD_B' '$DROPIN'"
check "files-dir: says the old folder is no longer used" grep -q "$FD_A are no longer used" "$TMP/out"
# The share not mounted: an empty mount point is not taken as the files.
mv "$FD_B" "$FD_B.away"
mkdir "$FD_B"
check "files-dir: an unmounted share is refused" fd_refused "$FD_B"
check "files-dir: says to mount it" grep -q "mounted" "$TMP/out"
rmdir "$FD_B"
check "files-dir: a missing one is not made once Rave used one" bash -c "$(declare -f fd fd_refused); TMP='$TMP' ROOT='$ROOT' ADMIN='$ADMIN' fd_refused '$FD_B' && test ! -e '$FD_B'"
# export and deluser refuse while FILES_DIR cannot be reached.
reach() { bash -c "$(awk '/^marker_id\(\) \{/,/^}/; /^files_dir_reachable\(\) \{/,/^}/' "$ADMIN"); DATA_DIR='$ROOT/var/lib/rave'; files_dir_reachable \"\$1\"" _ "$1"; }
unreachable() { ! reach "$@"; }
check "files-dir: reachable when unset" reach ""
check "files-dir: not reachable while unmounted" unreachable "$FD_B"
mv "$FD_B.away" "$FD_B"
check "files-dir: reachable when mounted" reach "$FD_B"
check "files-dir: export and deluser check it" test "$(grep -c 'files_dir_reachable "$fdir"' "$ADMIN")" -eq 2

echo
echo "$PASS passed, $FAIL failed"
((FAIL == 0))
