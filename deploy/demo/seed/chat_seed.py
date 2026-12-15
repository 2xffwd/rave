#!/usr/bin/env python3
"""Fill a demo user's chat with made-up bridged conversations.

    python3 chat_seed.py --hs http://127.0.0.1:8008 --user @alex:chat.internal \\
        --state DIR [--admin-password-file FILE] [--reset] [--end-date ISO]

For the chat profile of deploy/stack (Continuwuity, `chat-init`) without any
real bridge: the rooms look as the mautrix bridges make them (an `m.bridge`
state event with the network, bridge bots and ghost users such as
`@whatsapp_15550100123:chat.internal`), so Rave shows network badges,
filters and pictures, but nothing talks to WhatsApp, Signal, Slack or
Telegram. The demo user's own messages are sent as their own Matrix account,
as double puppeting does.

Everything goes through an appservice of its own (`demoseed`, a non-exclusive
namespace over the server's users, no URL): it registers the ghosts, and with
`?user_id=` it acts as them and as the demo user; `?ts=` back-dates every event
so the history spreads over the last week. Its tokens are made once and kept in
`DIR/appservice.json`. With `--admin-password-file` (chat-config's
`secrets/admin_password`) the script signs in as `@_rave_admin` and registers
the appservice in the server's admin room (registering again replaces it); it
needs that once per homeserver database.

The demo user's Matrix account must exist: sign in to Rave once and turn chat
on (internal mode registers `@<login's local part>` then). Rooms the seed made
carry a `rave.demo.seed` state event; a second run refuses while they are
there, `--reset` leaves and forgets them (and lets the ghosts leave) first.
Rave keeps listing rooms left from elsewhere until its chat store is made
again: after a reset, turn chat off and on for the user (Settings -> Chat, or
`DELETE` then `POST /api/chat/connect/internal`).

People and companies are those of the demo mailbox (generate.py): Alex Morgan
of the made-up studio Lumen & Pine, their colleagues, clients, friends and
family. Phone numbers are in the fictional +1 555 0100-0199 range; pictures
(avatars, photos, a moodboard) and the PDF proof are drawn by generate.py's
helpers, so nothing is fetched and nothing is a real photo. Python standard
library only.
"""

import argparse
import datetime as dt
import hashlib
import json
import math
import os
import random
import secrets
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from generate import CHAT_DOCX_NAME, _mix, chat_docx, make_png, make_proof, png_landscape, png_mark, proof_palette  # noqa: E402

try:
    from zoneinfo import ZoneInfo
    TZ = ZoneInfo("Europe/Stockholm")
except Exception:  # pragma: no cover
    TZ = dt.timezone(dt.timedelta(hours=1))

MARKER = "rave.demo.seed"
AS_ID = "demoseed"
# The demo user's own number on the phone networks (fictional range).
OWN_NUMBER = "15550100100"
SLACK_TEAM = "t05lmnp1ne"
SLACK_TEAM_NAME = "Lumen & Pine"

NETWORKS = {
    "whatsapp": "WhatsApp",
    "signal": "Signal",
    "telegram": "Telegram",
    "slack": "Slack",
}


# --- Pictures ----------------------------------------------------------------

def _hue(h, s=0.55, v=0.85):
    """An RGB colour for a hue in [0, 1)."""
    i = int(h * 6) % 6
    f = h * 6 - int(h * 6)
    p, q, t = v * (1 - s), v * (1 - s * f), v * (1 - s * (1 - f))
    r, g, b = [(v, t, p), (q, v, p), (p, v, t), (p, q, v), (t, p, v), (v, p, q)][i]
    return (int(r * 255), int(g * 255), int(b * 255))


def png_avatar(key, size=192):
    """An abstract profile picture: a two-colour gradient with a soft disc
    and a wave or ring, chosen and coloured from `key` (no face, no text)."""
    h = hashlib.sha1(key.encode()).digest()
    base = h[0] / 256
    a, b = _hue(base, 0.5, 0.9), _hue((base + 0.12 + h[1] / 1024) % 1, 0.65, 0.55)
    accent = _hue((base + 0.5) % 1, 0.45, 0.98)
    style = h[2] % 3
    cx, cy = size * (0.3 + h[3] / 640), size * (0.3 + h[4] / 640)
    r = size * (0.22 + h[5] / 1800)
    phase = h[6] / 40

    def px(x, y):
        col = _mix(a, b, (x + y) / (2 * size))
        d = math.hypot(x - cx, y - cy)
        if style == 0:  # a disc over a wave
            if y > size * 0.62 + size * 0.06 * math.sin(x / size * 6 + phase):
                col = _mix(col, b, 0.55)
            if d < r:
                col = _mix(col, accent, 0.85 - 0.3 * d / r)
        elif style == 1:  # rings
            if abs(d - r) < size * 0.05 or abs(d - r * 1.8) < size * 0.035:
                col = _mix(col, accent, 0.8)
        else:  # a split with a disc
            if x * 0.7 + y > size * 1.05:
                col = _mix(col, (20, 24, 30), 0.35)
            if d < r * 0.9:
                col = _mix(col, accent, 0.9)
        return col
    return make_png(size, size, px)


def png_photo(seed, w=640, h=420):
    """A photo-like landscape (sky, sun, hills, water)."""
    return png_landscape(w, h, seed)


def png_moodboard():
    """A moodboard: four colour swatches in a row and a strip of tints."""
    cols = [(46, 64, 54), (196, 120, 59), (238, 236, 225), (120, 140, 110)]
    w, h = 640, 400

    def px(x, y):
        i = min(3, x * 4 // w)
        if y < h * 0.72:
            return cols[i]
        j = min(7, x * 8 // w)
        return _mix(cols[j // 2], (255, 255, 255), 0.25 + 0.35 * (j % 2))
    return make_png(w, h, px)


def png_sketch():
    """A whiteboard snapshot: off-white with boxes and arrows of a site map."""
    w, h = 640, 420
    boxes = [(260, 40, 380, 90), (80, 180, 200, 230), (260, 180, 380, 230), (440, 180, 560, 230),
             (260, 310, 380, 360)]

    def px(x, y):
        col = (246, 245, 240)
        for (x0, y0, x1, y1) in boxes:
            if x0 <= x <= x1 and y0 <= y <= y1:
                edge = min(x - x0, x1 - x, y - y0, y1 - y)
                if edge < 3:
                    return (40, 70, 140)
                if y0 + 18 <= y <= y0 + 22 and x0 + 15 <= x <= x1 - 25:
                    return (80, 80, 90)
                return (232, 238, 250) if (x0, y0) != (260, 40) else (252, 236, 200)
        # Lines from the home box down to the three pages, and on to the last.
        if 90 <= y <= 180:
            for tx in (140, 320, 500):
                xx = 320 + (tx - 320) * (y - 90) / 90
                if abs(x - xx) < 2:
                    return (40, 70, 140)
        if 230 <= y <= 310 and abs(x - 320) < 2:
            return (200, 60, 60)
        return col
    return make_png(w, h, px)


# --- Matrix ------------------------------------------------------------------

NO_AUTH = object()


class Matrix:
    def __init__(self, hs, server_name, as_token=None):
        self.hs = hs.rstrip("/")
        self.server = server_name
        self.as_token = as_token
        self.txn = 0

    def call(self, method, path, body=None, token=None, query=None, raw=None, ctype=None, ok=(200,)):
        q = {k: v for k, v in (query or {}).items() if v is not None}
        url = self.hs + path + ("?" + urllib.parse.urlencode(q) if q else "")
        data = raw if raw is not None else (None if body is None else json.dumps(body).encode())
        req = urllib.request.Request(url, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", ctype or "application/json")
        # token: another account's access token; NO_AUTH: none (the login).
        tok = None if token is NO_AUTH else token or self.as_token
        if tok:
            req.add_header("Authorization", "Bearer " + tok)
        for attempt in range(5):
            try:
                with urllib.request.urlopen(req, timeout=60) as resp:
                    status, out = resp.status, resp.read()
            except urllib.error.HTTPError as e:
                status, out = e.code, e.read()
            if status == 429 and attempt < 4:
                time.sleep(1 + attempt)
                continue
            break
        if status not in ok:
            raise RuntimeError(f"{method} {path}: {status} {out[:300]!r}")
        return json.loads(out) if out else {}

    def mxid(self, local):
        return f"@{local}:{self.server}"


def q(s):
    return urllib.parse.quote(s, safe="")


# --- The appservice ----------------------------------------------------------

def load_appservice(state_dir):
    os.makedirs(state_dir, mode=0o700, exist_ok=True)
    path = os.path.join(state_dir, "appservice.json")
    if os.path.exists(path):
        with open(path) as f:
            return json.load(f)
    a = {"as_token": secrets.token_hex(24), "hs_token": secrets.token_hex(24)}
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(a, f)
    return a


def registration_yaml(server_name, a, as_id=AS_ID):
    esc = server_name.replace(".", "\\.")
    return (f"id: {as_id}\nurl: null\nas_token: {a['as_token']}\nhs_token: {a['hs_token']}\n"
            f"sender_localpart: _{as_id}\nrate_limited: false\nnamespaces:\n  users:\n"
            f"  - regex: '^@.*:{esc}$'\n    exclusive: false\n  aliases: []\n  rooms: []\n")


def register_appservice(m, a, admin_password, as_id=AS_ID):
    """Sign in as the server's admin and register the appservice in the
    admin room (Continuwuity's `!admin appservices register`). Registering
    an id again replaces its tokens."""
    login = m.call("POST", "/_matrix/client/v3/login", {
        "type": "m.login.password", "identifier": {"type": "m.id.user", "user": "_rave_admin"},
        "password": admin_password, "initial_device_display_name": as_id}, token=NO_AUTH)
    tok = login["access_token"]
    try:
        room = m.call("GET", "/_matrix/client/v3/directory/room/" + q(f"#admins:{m.server}"), token=tok)["room_id"]
        body = "!admin appservices register\n```\n" + registration_yaml(m.server, a, as_id) + "```"
        sent = m.call("PUT", f"/_matrix/client/v3/rooms/{q(room)}/send/m.room.message/{secrets.token_hex(8)}",
                      {"msgtype": "m.text", "body": body}, token=tok)["event_id"]
        for _ in range(20):
            time.sleep(0.5)
            msgs = m.call("GET", f"/_matrix/client/v3/rooms/{q(room)}/messages", token=tok,
                          query={"dir": "b", "limit": "10"})["chunk"]
            for ev in msgs:
                if ev["event_id"] == sent:
                    break
                text = ev.get("content", {}).get("body", "")
                if ev["sender"] != login["user_id"] and as_id in text:
                    if "registered" not in text.lower():
                        raise RuntimeError("appservice registration: " + text[:200])
                    return
        raise RuntimeError("appservice registration: no answer from the admin room")
    finally:
        m.call("POST", "/_matrix/client/v3/logout", {}, token=tok)


# --- People and rooms --------------------------------------------------------

class Ghost:
    def __init__(self, key, local, name, avatar=True):
        self.key, self.local, self.name, self.avatar = key, local, name, avatar


def signal_uuid(name):
    return str(uuid.uuid5(uuid.NAMESPACE_DNS, name.lower().replace(" ", ".") + ".signal.example"))


def people():
    """key → (network, local part, display name, has picture)."""
    P = {}

    def wa(key, n, name, pic=True):
        P[key] = Ghost(key, f"whatsapp_1555010{n:04d}", name, pic)

    def sg(key, name, pic=True):
        P[key] = Ghost(key, "signal_" + signal_uuid(name), name, pic)

    def tg(key, n, name, pic=True):
        P[key] = Ghost(key, f"telegram_{n}", name, pic)

    def sl(key, uid, name, pic=True):
        P[key] = Ghost(key, f"slack_{SLACK_TEAM}-{uid}", name, pic)

    def mx(key, local, name, pic=True):
        P[key] = Ghost(key, local, name, pic)

    # WhatsApp: friends, family, a client and the shoot crew.
    wa("nora", 112, "Nora Sandberg")
    wa("jamie", 121, "Jamie Morgan")
    wa("chris", 122, "Chris Morgan", False)
    wa("ruth", 123, "Ruth Morgan")
    wa("rosa", 131, "Rosa Delgado")
    wa("ben", 132, "Ben Carter", False)
    wa("kai", 141, "Kai Sorensen")
    # Signal.
    sg("leo", "Leo Park")
    sg("elin", "Elin Ström", False)
    sg("dana", "Dana Whitfield")
    sg("grace", "Grace Holloway", False)
    sg("lena", "Lena Fischer")
    # Telegram: the running club and a friend.
    tg("ravi", 5550101201, "Ravi Mehta")
    tg("mateo", 5550101202, "Mateo Ruiz")
    tg("tomas", 5550101203, "Tomas Varga", False)
    tg("freya", 5550101204, "Freya Lund")
    tg("oskar", 5550101205, "Oskar Nyström", False)
    tg("sana", 5550101206, "Sana Holm")
    tg("erik", 5550101207, "Erik Dahl", False)
    # Slack: the studio's workspace.
    sl("theo", "u05th30l1n", "Theo Lindqvist")
    sl("priya", "u05pr1y4nk", "Priya Nandakumar")
    sl("jonas", "u05j0n4sbg", "Jonas Berg")
    sl("maya", "u05m4y40kf", "Maya Okafor", False)
    sl("ingrid", "u05ingr1dh", "Ingrid Holm")
    sl("sam", "u05s4mr1vr", "Sam Rivera", False)
    sl("noah", "u05n04hbck", "Noah Becker")
    # Plain Matrix users on the same server.
    mx("paula", "paula.reyes", "Paula Reyes")
    mx("hugo", "hugo.laine", "Hugo Laine", False)
    mx("adam", "adam.wiklund", "Adam Wiklund", False)
    return P


class Clock:
    """Event times: `day(d, "HH:MM")` on the calendar day `d` days before the
    end (Stockholm time), `ago(minutes)` before the end."""

    def __init__(self, end):
        self.end = end

    def day(self, d, hm):
        h, m = map(int, hm.split(":"))
        local = self.end.astimezone(TZ)
        t = (local - dt.timedelta(days=d)).replace(hour=h, minute=m, second=0, microsecond=0)
        return min(t, self.end - dt.timedelta(minutes=5 * (d + 1)))

    def ago(self, minutes):
        return self.end - dt.timedelta(minutes=minutes)


class Seeder:
    def __init__(self, m, user, user_name, end, own_avatar=True):
        self.m = m
        self.user = user
        self.user_name = user_name
        self.clock = Clock(end)
        self.P = people()
        self.registered = set()
        self.rooms = []
        self.own_avatar = own_avatar
        self.direct = {}

    # Accounts --------------------------------------------------------------

    def mxid(self, who):
        if who == "me":
            return self.user
        if who.endswith("bot") and who[:-3] in NETWORKS:
            return self.m.mxid(who)
        return self.m.mxid(self.P[who].local)

    def upload(self, as_user, data, name, mime="image/png"):
        r = self.m.call("POST", "/_matrix/media/v3/upload", raw=data, ctype=mime,
                        query={"user_id": as_user, "filename": name})
        return r["content_uri"]

    def ensure(self, who):
        """Register a ghost or bot once, with its name and picture."""
        uid = self.mxid(who)
        if uid in self.registered or who == "me":
            return uid
        local = uid[1:].split(":")[0]
        self.m.call("POST", "/_matrix/client/v3/register",
                    {"type": "m.login.application_service", "username": local, "inhibit_login": True},
                    ok=(200, 400))
        if who.endswith("bot") and who[:-3] in NETWORKS:
            name, pic = f"{NETWORKS[who[:-3]]} bridge bot", None
        else:
            g = self.P[who]
            name, pic = g.name, png_avatar(g.name) if g.avatar else None
        self.m.call("PUT", f"/_matrix/client/v3/profile/{q(uid)}/displayname", {"displayname": name},
                    query={"user_id": uid})
        if pic:
            mxc = self.upload(uid, pic, "avatar.png")
            self.m.call("PUT", f"/_matrix/client/v3/profile/{q(uid)}/avatar_url", {"avatar_url": mxc},
                        query={"user_id": uid})
        self.registered.add(uid)
        return uid

    def own_profile(self):
        self.m.call("PUT", f"/_matrix/client/v3/profile/{q(self.user)}/displayname",
                    {"displayname": self.user_name}, query={"user_id": self.user})
        if self.own_avatar:
            mxc = self.upload(self.user, png_avatar(self.user_name + "!"), "avatar.png")
            self.m.call("PUT", f"/_matrix/client/v3/profile/{q(self.user)}/avatar_url", {"avatar_url": mxc},
                        query={"user_id": self.user})

    # Rooms -----------------------------------------------------------------

    def room(self, network, members, name=None, kind="dm", avatar=None, topic=None, channel_id=None):
        return Room(self, network, members, name, kind, avatar, topic, channel_id)

    def finish(self):
        if self.direct:
            path = f"/_matrix/client/v3/user/{q(self.user)}/account_data/m.direct"
            try:
                current = self.m.call("GET", path, query={"user_id": self.user})
            except RuntimeError:
                current = {}
            for k, v in self.direct.items():
                current[k] = sorted(set(current.get(k, [])) | set(v))
            self.m.call("PUT", path, current, query={"user_id": self.user})


class Room:
    def __init__(self, s, network, members, name, kind, avatar, topic, channel_id):
        self.s, self.m = s, s.m
        self.network = network
        self.members = members
        self.events = {}
        self.ts_of = {}
        self.last_ts = 0
        self.last_event = None
        self.first_ts = None
        self.pending = []
        self.name = name
        self.kind = kind
        self.avatar = avatar
        self.topic = topic
        self.channel_id = channel_id
        self.id = None
        s.rooms.append(self)

    def _create(self, ts):
        s, m = self.s, self.m
        creator = s.ensure(self.network + "bot") if self.network else s.ensure(self.members[0])
        others = [s.ensure(w) for w in self.members if s.mxid(w) != creator]
        state = [{"type": MARKER, "state_key": "", "content": {"version": 1}}]
        if self.network:
            room_type = {"dm": "dm", "group": "group_dm", "channel": ""}[self.kind]
            receiver = OWN_NUMBER if self.network in ("whatsapp", "signal", "telegram") else f"{SLACK_TEAM}-u05al3xm0r"
            chan = {"id": self.channel_id or (self.name or self.members[0]), "fi.mau.receiver": receiver}
            if self.name:
                chan["displayname"] = self.name
            content = {
                "bridgebot": creator, "creator": creator,
                "protocol": {"id": self.network, "displayname": NETWORKS[self.network]},
                "channel": chan, "com.beeper.room_type": room_type,
            }
            if self.network == "slack":
                content["network"] = {"id": SLACK_TEAM, "displayname": SLACK_TEAM_NAME}
            state.append({"type": "m.bridge", "state_key": f"fi.mau.{self.network}://{self.network}/{chan['id']}",
                          "content": content})
            state.append({"type": "uk.half-shot.bridge",
                          "state_key": f"fi.mau.{self.network}://{self.network}/{chan['id']}", "content": content})
        if self.name:
            state.append({"type": "m.room.name", "state_key": "", "content": {"name": self.name}})
        if self.topic:
            state.append({"type": "m.room.topic", "state_key": "", "content": {"topic": self.topic}})
        if self.avatar:
            mxc = s.upload(creator, self.avatar, "room.png")
            state.append({"type": "m.room.avatar", "state_key": "", "content": {"url": mxc}})
        body = {"preset": "private_chat", "initial_state": state,
                "invite": others + [s.user], "is_direct": self.kind == "dm",
                "power_level_content_override": {"users": {creator: 100}}}
        self.id = m.call("POST", "/_matrix/client/v3/createRoom", body, query={"user_id": creator})["room_id"]
        for uid in others + [s.user]:
            m.call("POST", f"/_matrix/client/v3/join/{q(self.id)}", {}, query={"user_id": uid, "ts": ts})
        if self.kind == "dm":
            other = [s.mxid(w) for w in self.members if w != "me"][0]
            s.direct.setdefault(other, []).append(self.id)

    def _send(self, who, when, etype, content):
        ts = int(when.timestamp() * 1000)
        if ts <= self.last_ts:
            ts = self.last_ts + 20_000
        if self.id is None:
            self._create(ts - 3_600_000)
        uid = self.s.mxid(who)
        self.m.txn += 1
        r = self.m.call("PUT", f"/_matrix/client/v3/rooms/{q(self.id)}/send/{etype}/seed{self.m.txn}-{int(time.time())}",
                        content, query={"user_id": uid, "ts": ts})
        self.last_ts = ts
        self.last_event = (r["event_id"], who)
        self.ts_of[r["event_id"]] = ts
        return r["event_id"]

    def _ref(self, label):
        return self.events[label]

    def say(self, who, when, text, label=None, reply=None, thread=None, mention=None, html=None, notice=False):
        content = {"msgtype": "m.notice" if notice else "m.text", "body": text}
        if html:
            content["format"] = "org.matrix.custom.html"
            content["formatted_body"] = html
        if mention:
            uids = [self.s.mxid(w) for w in mention]
            content["m.mentions"] = {"user_ids": uids}
            if not html:
                names = {self.s.mxid(w): (self.s.user_name if w == "me" else self.s.P[w].name) for w in mention}
                fb = text
                for uid, n in names.items():
                    fb = fb.replace("@" + n.split()[0], f'<a href="https://matrix.to/#/{uid}">{n}</a>', 1)
                content["format"] = "org.matrix.custom.html"
                content["formatted_body"] = fb
        rel = {}
        if thread:
            root = self._ref(thread)
            last = self.events.get(f"{thread}~last", root)
            rel = {"rel_type": "m.thread", "event_id": root, "is_falling_back": reply is None,
                   "m.in_reply_to": {"event_id": self._ref(reply) if reply else last}}
        elif reply:
            rel = {"m.in_reply_to": {"event_id": self._ref(reply)}}
        if rel:
            content["m.relates_to"] = rel
        eid = self._send(who, when, "m.room.message", content)
        if thread:
            self.events[f"{thread}~last"] = eid
        if label:
            self.events[label] = eid
        return eid

    def react(self, who, when, label, key):
        self._send(who, when, "m.reaction",
                   {"m.relates_to": {"rel_type": "m.annotation", "event_id": self._ref(label), "key": key}})

    def edit(self, who, when, label, text):
        self._send(who, when, "m.room.message", {
            "msgtype": "m.text", "body": "* " + text,
            "m.new_content": {"msgtype": "m.text", "body": text},
            "m.relates_to": {"rel_type": "m.replace", "event_id": self._ref(label)}})

    def image(self, who, when, data, name, w, h, caption=None, label=None, thread=None):
        if self.id is None:
            self._create(int(when.timestamp() * 1000) - 3_600_000)
        uid = self.s.mxid(who)
        mxc = self.s.upload(uid, data, name)
        content = {"msgtype": "m.image", "body": caption or name, "url": mxc,
                   "info": {"mimetype": "image/png", "size": len(data), "w": w, "h": h}}
        if caption:
            content["filename"] = name
        if thread:
            content["m.relates_to"] = {"rel_type": "m.thread", "event_id": self._ref(thread), "is_falling_back": True,
                                       "m.in_reply_to": {"event_id": self.events.get(f"{thread}~last", self._ref(thread))}}
        eid = self._send(who, when, "m.room.message", content)
        if label:
            self.events[label] = eid
        return eid

    def file(self, who, when, data, name, mime, label=None):
        if self.id is None:
            self._create(int(when.timestamp() * 1000) - 3_600_000)
        mxc = self.s.upload(self.s.mxid(who), data, name, mime)
        eid = self._send(who, when, "m.room.message", {"msgtype": "m.file", "body": name, "filename": name, "url": mxc,
                                                       "info": {"mimetype": mime, "size": len(data)}})
        if label:
            self.events[label] = eid
        return eid

    def read_up_to(self, label=None):
        """The demo user has read the room up to `label` (default: all)."""
        eid = self._ref(label) if label else self.last_event[0]
        self.m.call("POST", f"/_matrix/client/v3/rooms/{q(self.id)}/read_markers",
                    {"m.fully_read": eid, "m.read": eid}, query={"user_id": self.s.user, "ts": self.ts_of[eid] + 30_000})

    def mute(self):
        self.m.call("PUT", f"/_matrix/client/v3/pushrules/global/override/{q(self.id)}",
                    {"conditions": [{"kind": "event_match", "key": "room_id", "pattern": self.id}], "actions": []},
                    query={"user_id": self.s.user})


# --- The conversations -------------------------------------------------------

def seed(s):
    C = s.clock
    day, ago = C.day, C.ago

    # Slack #dev: a deploy, a thread about Safari, reactions; a mention of the user, unread.
    dev = s.room("slack", ["me", "jonas", "maya", "theo", "noah"], name="#dev", kind="channel",
                 topic="Builds, deploys and the occasional rabbit hole", channel_id="C05DEV0001")
    dev.say("jonas", day(2, "10:12"), "Harbor & Finch: the new image pipeline is merged. Responsive crops are now generated at build time, so the hero no longer jumps on load.", label="pipe")
    dev.react("theo", day(2, "10:20"), "pipe", "🙌")
    dev.react("me", day(2, "10:31"), "pipe", "🙌")
    dev.say("me", day(2, "10:33"), "Lovely. Does that cover the case-study pages too or only the landing page?")
    dev.say("jonas", day(2, "10:40"), "Both. Case studies pick the art-directed crop if one exists, otherwise the focal point from the CMS.")
    dev.say("noah", day(1, "09:05"), "Quick one: what's the command to run the site locally with the staging CMS? The README mentions two.")
    dev.say("jonas", day(1, "09:11"), "`npm run dev -- --cms=staging`, the other one is from before the move. I'll fix the README.", html="<code>npm run dev -- --cms=staging</code>, the other one is from before the move. I'll fix the README.")
    dev.react("noah", day(1, "09:12"), "pipe", "👀")
    dev.say("jonas", day(1, "16:30"), "New navigation as agreed with Eleanor: Work, Services and About under Home, Contact moves into About.")
    dev.image("jonas", day(1, "16:31"), png_sketch(), "harborfinch-sitemap.png", 640, 420, label="map")
    dev.react("maya", day(1, "16:40"), "map", "👍")
    dev.say("jonas", ago(170), "Staging is deployed with the new navigation 🚀 https://staging.harborfinch.example — could someone check the hero on Safari? I only have Chrome on this machine.", label="deploy")
    dev.react("theo", ago(165), "deploy", "🚀")
    dev.react("maya", ago(162), "deploy", "🚀")
    dev.react("me", ago(160), "deploy", "👀")
    dev.say("me", ago(150), "On it. Safari 18 on the Mac: hero is fine, but the menu overlaps the logo between 1024 and 1100 px.", thread="deploy", label="t1")
    dev.say("jonas", ago(140), "Ah, the breakpoint is still 1000. Moving it to 1120 and shortening \"Our work\" to \"Work\" on that range.", thread="deploy")
    dev.say("maya", ago(132), "Fine by me design-wise, \"Work\" reads better anyway.", thread="deploy")
    dev.say("jonas", ago(95), "Fixed and redeployed, thanks both!", thread="deploy", label="tfix")
    dev.react("me", ago(93), "tfix", "🙏")
    dev.say("me", ago(90), "Confirmed on Safari and on the iPad. Ship it ✅", thread="deploy")
    dev.react("jonas", ago(88), "deploy", "✅")
    dev.read_up_to()
    dev.say("theo", ago(38), "Nice work on the staging site. @Alex can you walk Eleanor through it on Thursday's call? 15 minutes is plenty.", mention=["me"], label="ask")
    dev.react("jonas", ago(36), "ask", "👍")
    dev.say("jonas", ago(22), "I'll keep the staging CMS frozen until after the call so nothing moves under you.")

    # Slack #general.
    gen = s.room("slack", ["me", "theo", "priya", "jonas", "maya", "ingrid", "sam", "noah"], name="#general",
                 kind="channel", topic="Studio news. Fika on Fridays at 15:00.", channel_id="C05GEN0001")
    gen.say("sam", day(4, "08:45"), "Reminder: timesheets for November by Friday please. The Harbor & Finch invoice goes out on Monday.", label="ts")
    gen.react("theo", day(4, "08:50"), "ts", "👍")
    gen.react("ingrid", day(4, "09:02"), "ts", "👍")
    gen.say("theo", day(3, "16:20"), "Big news: Quillmark Press signed for the spring catalogue! 🎉 Thanks everyone for the pitch, especially Ingrid for the copy and Priya for the cover sketches.", label="win")
    for who, k, m_ in [("priya", "🎉", 1), ("jonas", "🎉", 2), ("maya", "🎉", 3), ("me", "🎉", 4), ("sam", "🥂", 5), ("noah", "🔥", 6), ("ingrid", "❤️", 9)]:
        gen.react(who, day(3, f"16:{20 + m_:02d}"), "win", k)
    gen.say("ingrid", day(3, "16:41"), "Team effort! The cover sketches sold it 😊")
    gen.say("sam", day(1, "13:30"), "The printer for the meeting room is fixed. It also prints double-sided again, so please stop printing proofs one page at a time 🙃")
    gen.say("theo", day(1, "17:05"), "Fika tomorrow is on me: cardamom buns from Copperleaf.", label="fika")
    gen.react("noah", day(1, "17:06"), "fika", "😋")
    gen.react("me", day(1, "17:10"), "fika", "😋")
    gen.read_up_to()

    # Slack #random.
    rand = s.room("slack", ["me", "noah", "maya", "priya", "jonas"], name="#random", kind="channel",
                  topic="Anything goes", channel_id="C05RND0001")
    rand.say("noah", day(5, "12:02"), "Lunch walk view from the bridge today")
    rand.image("noah", day(5, "12:03"), png_photo(31), "IMG_2048.png", 640, 420, label="view")
    rand.react("maya", day(5, "12:10"), "view", "😍")
    rand.react("me", day(5, "12:15"), "view", "😍")
    rand.say("maya", day(2, "15:44"), "Does anyone have a spare USB-C to HDMI adapter? Mine has gone the way of all adapters.")
    rand.say("me", day(2, "15:50"), "Top drawer of the meeting room cabinet, there are two.")
    rand.read_up_to()

    # Slack DM with Priya: a moodboard and an edited message.
    pri = s.room("slack", ["me", "priya"], kind="dm", channel_id="D05PRI0001")
    pri.say("priya", ago(240), "Moodboard for Bramble's winter campaign, first pass:")
    pri.image("priya", ago(239), png_moodboard(), "bramble-winter-moodboard.png", 640, 400, label="mood")
    pri.say("priya", ago(238), "Forest green and rust as the main pair, the light sage for backgrounds.", label="p1")
    pri.edit("priya", ago(236), "p1", "Forest green and rust as the main pair, the warm off-white for backgrounds, sage only for accents.")
    pri.react("me", ago(220), "mood", "🔥")
    pri.say("me", ago(218), "This is really good. Could we try the rust a touch less orange? It fights with their logo.", reply="mood")
    pri.say("priya", ago(205), "Yes, I'll pull it towards brick and send two options before lunch tomorrow.")
    pri.read_up_to()

    # WhatsApp: family group, unread.
    fam = s.room("whatsapp", ["me", "jamie", "chris", "ruth"], name="Morgan family", kind="group",
                 avatar=png_photo(5, 256, 256), channel_id="120363000000000001@g.us")
    fam.say("ruth", day(3, "19:02"), "Dad's 70th: we've booked the long table at the harbour restaurant for Saturday the 20th, 18:00 🎂")
    fam.say("jamie", day(3, "19:15"), "Perfect, I'll fly in on Friday evening.", label="fly")
    fam.say("me", day(3, "19:40"), "Same, I'm on the 17:30 train. Shall we do one present together?", label="present")
    fam.react("ruth", day(3, "19:41"), "present", "❤️")
    fam.say("jamie", day(3, "20:05"), "Yes! He keeps talking about a new pair of binoculars for the birds.", reply="present")
    fam.say("me", day(2, "08:12"), "I found a good pair, 8x42, about 200 each split three ways. Link in a sec.", label="bino")
    fam.react("jamie", day(2, "08:20"), "bino", "👍")
    fam.react("ruth", day(2, "08:31"), "bino", "👍")
    fam.read_up_to()
    fam.say("chris", ago(75), "Are you all plotting something? My phone keeps buzzing 😄")
    fam.say("ruth", ago(60), "Nothing to see here, Chris!", label="nothing")
    fam.image("ruth", ago(58), png_photo(12), "IMG_20261208_1432.jpg", 640, 420, caption="View from the cabin this afternoon ❄️")
    fam.say("jamie", ago(45), "Gorgeous! Save me a seat by that window.")

    # WhatsApp DM with Nora: weekend plans and a hike photo, two unread.
    nora = s.room("whatsapp", ["me", "nora"], kind="dm", channel_id="15550100112@s.whatsapp.net")
    nora.say("nora", day(1, "18:02"), "Still on for Saturday? Forecast says -3 and sunny ☀️")
    nora.say("me", day(1, "18:20"), "Absolutely. Same trail as last time, or the one along the lake?", label="trail")
    nora.say("nora", day(1, "18:25"), "Lake! It's flat enough for the thermos and the cinnamon buns.", reply="trail")
    nora.say("me", day(1, "18:27"), "Deal 😂")
    nora.read_up_to()
    nora.image("nora", ago(118), png_photo(44), "lake.jpg", 640, 420, caption="Found the frozen bit by the jetty last weekend", label="lake")
    nora.say("nora", ago(116), "Meet at the station at 9?")

    # WhatsApp DM with Rosa (client): the menu board proof, read.
    rosa = s.room("whatsapp", ["me", "rosa"], kind="dm", channel_id="15550100131@s.whatsapp.net")
    rosa.say("rosa", day(2, "07:41"), "Good morning! Is the proof for the menu boards ready? The printer can take it Thursday.")
    rosa.say("rosa", day(2, "07:43"), "And here are my notes for the spring menu, with the new items.")
    rosa.file("rosa", day(2, "07:43"), chat_docx(), CHAT_DOCX_NAME,
              "application/vnd.openxmlformats-officedocument.wordprocessingml.document", label="notes")
    rosa.say("me", day(2, "09:15"), "Morning Rosa! Here it is, with the new prices and the oat milk line.")
    proof = make_proof("Copperleaf Bakery", "Pressworks Print", proof_palette("Copperleaf Bakery"), 4, 500,
                       random.Random("chat-proof"), C.day(2, "09:00"))
    rosa.file("me", day(2, "09:16"), proof, "Copperleaf menu boards - proof v3.pdf", "application/pdf", label="pdf")
    rosa.say("rosa", day(2, "10:02"), "Looks wonderful. One thing: the sourdough is 65, not 56 🙈", reply="pdf", label="price")
    rosa.say("me", day(2, "10:05"), "Oops, fixed in v4. Sending it straight to Pressworks.")
    rosa.react("rosa", day(2, "10:06"), "price", "🙏")
    rosa.read_up_to()

    # WhatsApp group: the shoot crew.
    crew = s.room("whatsapp", ["me", "rosa", "ben", "kai"], name="Copperleaf shoot 📸", kind="group",
                  avatar=png_mark(256, (138, 75, 42), (246, 234, 216), "leaf"), channel_id="120363000000000002@g.us")
    crew.say("kai", day(4, "11:00"), "Shoot plan for Friday: arrive 6:30, first bake out of the oven at 7. I'll bring two lights and the big reflector.")
    crew.say("ben", day(4, "11:30"), "First batch at 6:50 then, so the steam is still visible.", label="steam")
    crew.react("kai", day(4, "11:32"), "steam", "👌")
    crew.say("me", day(4, "12:10"), "Shot list is in the folder: counter, hands with dough, the window table, and the new boards.", label="shots")
    crew.edit("me", day(4, "12:12"), "shots", "Shot list is in the shared folder: counter, hands with dough, the window table, the new menu boards and a few of the team.")
    crew.say("kai", day(1, "07:58"), "Test shot from the window table this morning, the light is great at this hour")
    crew.image("kai", day(1, "07:59"), png_photo(77), "test-window.jpg", 640, 420, label="test")
    crew.react("rosa", day(1, "08:05"), "test", "😍")
    crew.react("me", day(1, "08:30"), "test", "🔥")
    crew.read_up_to()

    # Signal DM with Leo: different time zones.
    leo = s.room("signal", ["me", "leo"], kind="dm", channel_id=signal_uuid("Leo Park"))
    leo.say("leo", day(5, "02:10"), "Sorry for the hour, I keep forgetting it's the middle of the night for you 🙈")
    leo.say("leo", day(5, "02:11"), "The gallery wants my posters in a show in March. Would you look at the typography before I send them?", label="ask")
    leo.say("me", day(5, "07:20"), "Of course! Send the files and I'll have a look this weekend. Congratulations!!", reply="ask", label="yes")
    leo.react("leo", day(5, "07:25"), "yes", "❤️")
    leo.say("leo", day(3, "13:40"), "Sent to your mail. No rush, the deadline is the 10th of January.")
    leo.say("me", day(3, "21:05"), "Got them. First impression: the condensed sans works well, the serif titles less so. Notes tomorrow.")
    leo.read_up_to()

    # Signal DM with Elin.
    elin = s.room("signal", ["me", "elin"], kind="dm", channel_id=signal_uuid("Elin Ström"))
    elin.say("elin", day(6, "17:30"), "Did you get the tickets for the jazz evening?")
    elin.say("me", day(6, "17:45"), "Yes, two in row F. Thursday the 18th, doors at 19:00.")
    elin.say("elin", day(6, "17:46"), "🎷🎷🎷")
    elin.read_up_to()

    # Signal group: the book club, muted.
    book = s.room("signal", ["me", "dana", "grace", "lena"], name="Book club 📚", kind="group",
                  avatar=png_mark(256, (91, 42, 74), (217, 164, 65), "bars"), channel_id="signal-group-bookclub")
    book.say("dana", day(4, "20:00"), "Vote for January's book: 1) The Glass Orchard 2) Winter Tides 3) A Short History of Maps", label="vote")
    book.say("grace", day(4, "20:12"), "2 for me")
    book.say("lena", day(4, "20:30"), "3! I love a book with diagrams")
    book.say("me", day(4, "21:02"), "3 as well", label="three")
    book.react("lena", day(4, "21:03"), "three", "🗺️")
    book.read_up_to()
    book.say("dana", day(1, "19:00"), "It's A Short History of Maps then. Meeting on the 15th at mine 🍷")
    book.say("grace", day(1, "19:20"), "I'll bring the cheese")
    book.say("lena", day(1, "19:21"), "And I'll bring a map, obviously")
    book.mute()

    # Telegram group: the running club, busy, muted with unread.
    run = s.room("telegram", ["me", "ravi", "tomas", "freya", "oskar", "sana", "erik"], name="Södermalm Runners 🏃",
                 kind="group", avatar=png_mark(256, (29, 92, 122), (230, 242, 241), "wave"), channel_id="-1005550101200")
    run.say("ravi", day(2, "18:00"), "Thursday intervals: 6 x 800 m at the track, 19:00 sharp. Headlamps, it's dark already.", label="int")
    run.react("freya", day(2, "18:05"), "int", "👍")
    run.react("me", day(2, "18:40"), "int", "👍")
    lines = [("sana", "Count me in"), ("erik", "Is the track cleared of snow?"), ("ravi", "It was on Monday, should be fine"),
             ("oskar", "I'll be 10 min late, start without me"), ("tomas", "Anyone up for a long run on Sunday? 18 km along the water"),
             ("freya", "Yes! But not before 10"), ("sana", "10:30 at the bridge?"), ("tomas", "10:30 it is"),
             ("erik", "Spikes or no spikes?"), ("ravi", "Spikes. Trust me.")]
    for i, (who, text) in enumerate(lines):
        run.say(who, ago(230 - i * 9), text, label=f"l{i}")
    # Read up to the long-run plan: four unread (Rave counts unread from the
    # events it has loaded, so a receipt far back shows as none).
    run.read_up_to("l5")

    # Telegram DM with Mateo.
    mat = s.room("telegram", ["me", "mateo"], kind="dm", channel_id="5550101202")
    mat.say("mateo", day(3, "11:20"), "Saw this and thought of you: a type foundry in Berlin is doing open studio days in January")
    mat.say("mateo", day(3, "11:21"), "https://openstudio.example/berlin-2027")
    mat.say("me", day(3, "12:02"), "Oh nice, that's tempting. Are you going?", label="go")
    mat.say("mateo", day(3, "12:05"), "If you come, yes 😄", reply="go")
    mat.read_up_to()

    # Plain Matrix: the building's tenants.
    bldg = s.room(None, ["paula", "me", "hugo", "adam"], name="Studio Commons tenants", kind="group",
                  avatar=png_mark(256, (60, 64, 72), (240, 236, 226), "grid"),
                  topic="Notices from the building and the shared kitchen")
    bldg.say("paula", day(5, "08:30"), "The lift on the B side is out for service on Wednesday 08:00–12:00. Please use the A side for deliveries.", label="lift")
    bldg.react("hugo", day(5, "08:42"), "lift", "👍")
    bldg.say("adam", day(3, "15:10"), "Someone left a very nice lemon cake in the shared kitchen. Whose is it and may we have some? 🍋")
    bldg.say("me", day(3, "15:12"), "Ours, from a client! Help yourselves, there's more than we can eat.")
    bldg.say("paula", day(1, "10:00"), "Reminder: the courtyard bike racks are cleared on Friday. Label your bikes if you want to keep them!", notice=True)
    bldg.read_up_to()

    # Plain Matrix DM with Hugo (prepress).
    hug = s.room(None, ["hugo", "me"], kind="dm")
    hug.say("hugo", day(2, "14:02"), "The menu boards v4 are through preflight. Spot colour is set, printing tomorrow morning.")
    hug.say("me", day(2, "14:10"), "Thanks Hugo, perfect timing.")
    hug.read_up_to()


# --- Reset -------------------------------------------------------------------

def seeded_rooms(m, user):
    out = []
    for rid in m.call("GET", "/_matrix/client/v3/joined_rooms", query={"user_id": user})["joined_rooms"]:
        try:
            m.call("GET", f"/_matrix/client/v3/rooms/{q(rid)}/state/{MARKER}/", query={"user_id": user})
        except RuntimeError:
            continue
        out.append(rid)
    return out


def reset(m, user):
    rooms = seeded_rooms(m, user)
    for rid in rooms:
        members = m.call("GET", f"/_matrix/client/v3/rooms/{q(rid)}/joined_members", query={"user_id": user})["joined"]
        for uid in members:
            if uid != user:
                m.call("POST", f"/_matrix/client/v3/rooms/{q(rid)}/leave", {}, query={"user_id": uid}, ok=(200, 403, 404))
        m.call("POST", f"/_matrix/client/v3/rooms/{q(rid)}/leave", {}, query={"user_id": user})
        m.call("POST", f"/_matrix/client/v3/rooms/{q(rid)}/forget", {}, query={"user_id": user}, ok=(200, 404))
        m.call("DELETE", f"/_matrix/client/v3/pushrules/global/override/{q(rid)}", query={"user_id": user}, ok=(200, 404))
    if rooms:
        path = f"/_matrix/client/v3/user/{q(user)}/account_data/m.direct"
        try:
            direct = m.call("GET", path, query={"user_id": user})
        except RuntimeError:
            direct = {}
        gone = set(rooms)
        direct = {k: [r for r in v if r not in gone] for k, v in direct.items()}
        m.call("PUT", path, {k: v for k, v in direct.items() if v}, query={"user_id": user})
    return len(rooms)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--hs", default="http://127.0.0.1:8008", help="the homeserver's client API")
    ap.add_argument("--server-name", default=None, help="default: the part of --user after ':'")
    ap.add_argument("--user", required=True, help="the demo user's Matrix ID, e.g. @alex:chat.internal")
    ap.add_argument("--name", default="Alex Morgan", help="the demo user's display name")
    ap.add_argument("--state", default="chat-seed-state", help="directory for the appservice's tokens")
    ap.add_argument("--admin-password-file", help="register the appservice as @_rave_admin (chat-config secrets/admin_password)")
    ap.add_argument("--reset", action="store_true", help="leave and forget the rooms an earlier run made first")
    ap.add_argument("--reset-only", action="store_true", help="only that")
    ap.add_argument("--end-date", help="ISO time of the newest messages (default: now)")
    ap.add_argument("--no-avatar", action="store_true", help="leave the demo user's own picture alone")
    args = ap.parse_args(argv)

    server = args.server_name or args.user.split(":", 1)[1]
    a = load_appservice(args.state)
    m = Matrix(args.hs, server, a["as_token"])
    if args.admin_password_file:
        with open(args.admin_password_file) as f:
            register_appservice(m, a, f.read().strip())
        print("chat_seed: appservice registered")

    if args.reset or args.reset_only:
        print(f"chat_seed: reset {reset(m, args.user)} rooms")
        if args.reset_only:
            return 0
    elif seeded_rooms(m, args.user):
        print("chat_seed: the user already has seeded rooms (use --reset)", file=sys.stderr)
        return 1

    end = dt.datetime.fromisoformat(args.end_date) if args.end_date else dt.datetime.now(dt.timezone.utc)
    if end.tzinfo is None:
        end = end.replace(tzinfo=TZ)
    s = Seeder(m, args.user, args.name, end, own_avatar=not args.no_avatar)
    s.own_profile()
    seed(s)
    s.finish()
    print(f"chat_seed: {len(s.rooms)} rooms, {len(s.registered)} accounts")
    return 0


if __name__ == "__main__":
    sys.exit(main())
