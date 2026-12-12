#!/bin/sh
# Chat profile (beta): starts a mautrix bridge (BRIDGE=whatsapp,
# signal, telegram, ...: chat/init.sh's list) with the registration and
# secrets chat/init.sh made. The bridge's own example config is the base; the
# settings below are applied on every start, the rest can be changed in the
# bridge's /data/config.yaml.
#
# The LXC install (deploy/lxc/rave-admin chat) runs this same script as each
# bridge's systemd service, with BRIDGE_NATIVE=1 and these set for it (the
# defaults are the stack's): CHAT_CONFIG_DIR (/chat-config), BRIDGE_DATA
# (/data) and BRIDGE_BIN (/usr/bin/<the bridge's binary>). Then it runs the
# bridge itself instead of the image's /docker-run.sh. It needs mikefarah's
# yq (v4) on the PATH.
set -eu
: "${BRIDGE:?}"
CFG=${CHAT_CONFIG_DIR:-/chat-config}
DATA=${BRIDGE_DATA:-/data}
# Not in CHAT_BRIDGES (or Telegram without its API keys): chat/init.sh left
# it out, so stay idle instead of failing over and over.
if [ ! -f "$CFG/$BRIDGE/bridge.env" ]; then
  echo "mautrix-$BRIDGE: not in CHAT_BRIDGES (see chat-init's log); idle"
  exec sleep 2147483647
fi
BINARY=mautrix-$BRIDGE
. "$CFG/$BRIDGE/bridge.env"
BIN=${BRIDGE_BIN:-/usr/bin/$BINARY}
# From a bridge.env written before these were in it: the stack's wiring.
HOMESERVER_URL=${HOMESERVER_URL:-http://matrix:8008}
BRIDGE_URL=${BRIDGE_URL:-http://mautrix-$BRIDGE:$PORT}
LISTEN=${LISTEN:-0.0.0.0}
export BRIDGE SERVER_NAME PORT AS_TOKEN HS_TOKEN SHARED_SECRET DOUBLE_PUPPET_TOKEN HOMESERVER_URL BRIDGE_URL LISTEN DATA

# How many messages a new room gets from the network's history
# (CHAT_BACKFILL_MESSAGES, default 1000; per bridge CHAT_BACKFILL_<BRIDGE>,
# e.g. CHAT_BACKFILL_SLACK=5000). Only rooms the bridge creates from now on:
# a Matrix room can't take older messages before its first ones (that needs
# Beeper's batch send, which Continuwuity lacks), so an existing room gets
# more history only by being made again (bridge command delete-portal).
# WhatsApp takes its history from the phone, Signal gives none.
BRIDGE_UPPER=$(echo "$BRIDGE" | tr '[:lower:]-' '[:upper:]_')
BACKFILL=$(eval echo "\${CHAT_BACKFILL_$BRIDGE_UPPER:-}")
BACKFILL=${BACKFILL:-${CHAT_BACKFILL_MESSAGES:-1000}}
case "$BACKFILL" in *[!0-9]*|'') echo "mautrix-$BRIDGE: CHAT_BACKFILL is not a number: $BACKFILL" >&2; exit 1 ;; esac
# Leading zeros would make it octal in $(( )).
BACKFILL=$(echo "$BACKFILL" | sed 's/^0*//'); BACKFILL=${BACKFILL:-0}
# Threads: a tenth of it, at least 50.
THREAD_BACKFILL=$((BACKFILL / 10 > 50 ? BACKFILL / 10 : 50))
# Bridge admins (CHAT_BRIDGE_ADMINS, comma-separated Matrix IDs, e.g.
# @admin:chat.internal): may run the bridge's admin commands such as
# delete-portal in a room. Everyone else on the server is a plain user.
export BACKFILL THREAD_BACKFILL CHAT_BRIDGE_ADMINS="${CHAT_BRIDGE_ADMINS:-}"

cp "$CFG/$BRIDGE/registration.yaml" "$DATA/registration.yaml"
[ -f "$DATA/config.yaml" ] || "$BIN" -e -c "$DATA/config.yaml"

# Applied on every start. The bot gets no avatar: its default one is on
# another server, which this homeserver cannot reach. Double puppeting uses
# the token of chat/init.sh's "doublepuppet" appservice: what a user sends
# from their phone appears as sent by their own Matrix account.
yq -I4 e -i '
  .homeserver.address = strenv(HOMESERVER_URL) |
  .homeserver.domain = strenv(SERVER_NAME) |
  .homeserver.software = "standard" |
  .appservice.address = strenv(BRIDGE_URL) |
  .appservice.public_address = "" |
  .appservice.hostname = strenv(LISTEN) |
  .appservice.port = env(PORT) |
  .appservice.id = strenv(BRIDGE) |
  .appservice.bot.username = strenv(BRIDGE) + "bot" |
  .appservice.username_template = strenv(BRIDGE) + "_{{.}}" |
  .appservice.bot.avatar = "" |
  .appservice.as_token = strenv(AS_TOKEN) |
  .appservice.hs_token = strenv(HS_TOKEN) |
  .database.type = "sqlite3-fk-wal" |
  .database.uri = "file:" + strenv(DATA) + "/mautrix-" + strenv(BRIDGE) + ".db?_txlock=immediate" |
  .bridge.permissions = {} |
  .bridge.permissions[strenv(SERVER_NAME)] = "user" |
  .provisioning.shared_secret = strenv(SHARED_SECRET) |
  .matrix.federate_rooms = false |
  .matrix.message_status_events = true |
  .encryption.allow = false |
  .encryption.default = false |
  .encryption.require = false |
  .double_puppet.servers = {} |
  .double_puppet.secrets = {} |
  .double_puppet.secrets[strenv(SERVER_NAME)] = "as_token:" + strenv(DOUBLE_PUPPET_TOKEN) |
  .logging.min_level = "info" |
  .logging.writers = [{"type": "stdout", "format": "pretty"}] |
  .backfill.enabled = true |
  .backfill.max_initial_messages = (strenv(BACKFILL) | tonumber) |
  .backfill.max_catchup_messages = 500 |
  .backfill.threads.max_initial_messages = (strenv(THREAD_BACKFILL) | tonumber) |
  .backfill.queue.enabled = false
' "$DATA/config.yaml"
set -f
for ADMIN in $(echo "$CHAT_BRIDGE_ADMINS" | tr ',' ' '); do
  case "$ADMIN" in
    @?*:?*) ;;
    *) echo "mautrix-$BRIDGE: CHAT_BRIDGE_ADMINS: not a Matrix ID, skipped: $ADMIN" >&2; continue ;;
  esac
  ADMIN="$ADMIN" yq -I4 e -i '.bridge.permissions[strenv(ADMIN)] = "admin"' "$DATA/config.yaml"
done
set +f

# Per network: the name the other side shows for this device, how many
# conversations become rooms at once after a login (about 100, like
# WhatsApp; the others when a message arrives, each with its last messages from the
# backfill above), and ghost names without a network
# suffix such as " (WA)" or " (LinkedIn)": Rave shows the network itself.
# Never the phone's contact names where ghosts are shared by every user of
# the server (WhatsApp, Signal, Telegram; WhatsApp and Signal only with
# CONTACT_NAMES=true, below); Google Messages' ghosts belong to one login, so
# its contact names are fine.
#
# WhatsApp sends its recent history after a login (about three months; no
# full sync). Signal gives a linked device no history, so there only missed
# messages are caught up.
#
# The names saved in the phone's contacts only with CONTACT_NAMES=true
# (CHAT_CONTACT_NAMES in .env): a ghost is shared by every user of the
# server, so the others would see one user's names for their contacts. Off,
# someone WhatsApp knows no push name for is named by their number, and Rave
# shows the user's own contact for that number instead.
WA_NAME='.BusinessName .PushName .Phone .RedactedPhone'
SIGNAL_NAME='.ProfileName .PhoneNumber .Username'
if [ "${CONTACT_NAMES:-false}" = true ]; then
  WA_NAME=".FullName $WA_NAME"
  SIGNAL_NAME=".Nickname .ContactName $SIGNAL_NAME"
fi
export WA_TEMPLATE="{{or $WA_NAME \"Unknown user\"}}"
export SIGNAL_TEMPLATE="{{or $SIGNAL_NAME \"Unknown user\"}}"
case $BRIDGE in
  # WhatsApp shows the bridge as a linked device. As Chrome on Windows it
  # looks like an ordinary WhatsApp Web session, not an unknown client
  # (users report fewer account suspensions that way); it takes effect at
  # the next linking.
  whatsapp) yq -I4 e -i '
    .network.os_name = "Windows" |
    .network.browser_name = "chrome" |
    .network.displayname_template = strenv(WA_TEMPLATE) |
    .network.history_sync.max_initial_conversations = 100 |
    .network.history_sync.request_full_sync = false
  ' "$DATA/config.yaml" ;;
  signal) yq -I4 e -i '
    .network.device_name = "Rave" |
    .network.displayname_template = strenv(SIGNAL_TEMPLATE)
  ' "$DATA/config.yaml" ;;
  telegram)
    # The app id and hash from my.telegram.org (.env).
    : "${TELEGRAM_API_ID:?TELEGRAM_API_ID is not set}" "${TELEGRAM_API_HASH:?TELEGRAM_API_HASH is not set}"
    export TELEGRAM_API_ID TELEGRAM_API_HASH
    yq -I4 e -i '
    .network.api_id = env(TELEGRAM_API_ID) |
    .network.api_hash = strenv(TELEGRAM_API_HASH) |
    .network.device_info.device_model = "Rave" |
    .network.contact_names = false |
    .network.displayname_template = "{{ if .Deleted }}Deleted account{{ else }}{{ .FullName }}{{ end }}" |
    .network.sync.update_limit = 100 |
    .network.sync.create_limit = 100 |
    .network.sync.direct_chats = true
  ' "$DATA/config.yaml" ;;
  gmessages) yq -I4 e -i '
    .network.device_meta.os = "Rave" |
    .network.initial_chat_sync_count = 100
  ' "$DATA/config.yaml" ;;
  facebook|instagram) yq -I4 e -i '
    .network.displayname_template = "{{or .DisplayName .Username \"Unknown user\"}}"
  ' "$DATA/config.yaml" ;;
  slack) yq -I4 e -i '
    .network.displayname_template = "{{or .Profile.DisplayName .Profile.RealName .Name}}{{if .IsBot}} (bot){{end}}"
  ' "$DATA/config.yaml" ;;
  linkedin) yq -I4 e -i '
    .network.displayname_template = "{{ with .Organization }}{{ . }}{{ else }}{{ .FirstName }} {{ .LastName }}{{ end }}" |
    .network.sync.create_limit = 100
  ' "$DATA/config.yaml" ;;
  bluesky) yq -I4 e -i '.network.displayname_template = "{{or .DisplayName .Handle}}"' "$DATA/config.yaml" ;;
  twitter) yq -I4 e -i '
    .network.displayname_template = "{{ .DisplayName }}" |
    .network.conversation_sync_limit = 100
  ' "$DATA/config.yaml" ;;
esac

if [ -n "${BRIDGE_NATIVE:-}" ]; then
  # The LXC install: the bridge itself, as this service's own user (the
  # image's /docker-run.sh changes owners and users, which systemd does).
  cd "$DATA"
  exec "$BIN" -c "$DATA/config.yaml" -r "$DATA/registration.yaml"
fi
exec /docker-run.sh
