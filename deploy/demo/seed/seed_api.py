#!/usr/bin/env python3
"""Fill the demo's Rave data through its API, after Dovecot has the seed Maildir.

    python3 seed_api.py --url http://127.0.0.1:3011 --dir OUT [--timeout 900]

Signs in to the demo account (POST /api/auth/demo), keeps a WebSocket open
so Rave syncs and indexes the mailbox, creates the contacts and calendar
events from OUT/contacts.json and OUT/calendar.json (written by generate.py),
checks the identity's display name (DEMO_NAME), waits until the search index covers the
mailbox, names and colours the tags Rave made from the Maildir's keywords
(OUT/tags.json), uploads the example files (OUT/files.json, with Files on and
DEMO_SEEDING), and signs out. Python standard library only; talks to Rave over
plain HTTP on the host (Rave's published loopback port).

With --chat-hs (the demo's own homeserver), it also turns chat on for the demo
login (POST /api/chat/connect/internal), fills it with chat_seed.py while
Rave is connected (so Rave receives every event and counts the unread ones),
and waits until Rave lists the seeded rooms.

    python3 seed_api.py --url http://127.0.0.1:3011 --warm

The second pass, after warm_previews.py has filled the office preview cache:
waits until Files has read the text of every example file (OCR of the
receipt and the scan included), then asks once for the thumbnail of every
example file and every mail attachment that has one, so the snapshot holds
them and the running demo makes none (no worker process, no memory) for
what the seed brought. Signs out again.
"""

import argparse
import base64
import datetime
import json
import os
import socket
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request


class DemoLimit(Exception):
    """429 DEMO_LIMIT: the demo's limit of changes a minute."""


class Multipart:
    """A multipart/form-data body: text fields and files, in order."""

    def __init__(self, parts):
        boundary = "rave-seed-" + base64.b16encode(os.urandom(8)).decode()
        out = []
        for name, filename, value in parts:
            disposition = f'form-data; name="{name}"' + (f'; filename="{filename}"' if filename is not None else "")
            out.append(f"--{boundary}\r\nContent-Disposition: {disposition}\r\n".encode())
            if filename is not None:
                out.append(b"Content-Type: application/octet-stream\r\n")
            out.append(b"\r\n" + (value if isinstance(value, bytes) else value.encode()) + b"\r\n")
        out.append(f"--{boundary}--\r\n".encode())
        self.data = b"".join(out)
        self.content_type = f"multipart/form-data; boundary={boundary}"


class Rave:
    def __init__(self, url):
        self.url = url.rstrip("/")
        self.cookies = {}
        self.account = None

    def request(self, method, path, body=None, ok=(200, 201, 202, 204)):
        # The seed is one client of the demo: past its limit of changes a
        # minute (DEMO_LIMIT), wait for the window to move on and try again.
        for _ in range(20):
            try:
                return self._request(method, path, body, ok)
            except DemoLimit:
                time.sleep(10)
        return self._request(method, path, body, ok)

    def _request(self, method, path, body, ok):
        if isinstance(body, Multipart):
            data, content_type = body.data, body.content_type
        else:
            data, content_type = (None, None) if body is None else (json.dumps(body).encode(), "application/json")
        req = urllib.request.Request(self.url + "/api" + path, data=data, method=method)
        req.add_header("X-Requested-With", "XMLHttpRequest")
        if content_type is not None:
            req.add_header("Content-Type", content_type)
        if self.cookies:
            req.add_header("Cookie", "; ".join(f"{k}={v}" for k, v in self.cookies.items()))
        if self.account:
            req.add_header("X-Active-Account", self.account)
        try:
            with urllib.request.urlopen(req, timeout=60) as resp:
                status, headers, raw = resp.status, resp.headers, resp.read()
        except urllib.error.HTTPError as e:
            status, headers, raw = e.code, e.headers, e.read()
        for c in headers.get_all("Set-Cookie") or []:
            name, _, rest = c.partition("=")
            value = rest.split(";", 1)[0]
            if value:
                self.cookies[name.strip()] = value
            else:
                self.cookies.pop(name.strip(), None)
        if status == 429 and b"DEMO_LIMIT" in raw and 429 not in ok:
            raise DemoLimit()
        if status not in ok:
            raise RuntimeError(f"{method} {path}: {status} {raw[:300]!r}")
        return json.loads(raw) if raw else None

    def websocket(self, stop):
        """Hold /api/ws open (Rave syncs while a client is connected)."""
        u = urllib.parse.urlsplit(self.url)
        host, port = u.hostname, u.port or 80
        key = base64.b64encode(os.urandom(16)).decode()
        cookie = "; ".join(f"{k}={v}" for k, v in self.cookies.items())
        while not stop.is_set():
            try:
                s = socket.create_connection((host, port), timeout=30)
                s.sendall(
                    (
                        f"GET /api/ws HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n"
                        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
                        f"Origin: {self.url}\r\nCookie: {cookie}\r\n\r\n"
                    ).encode()
                )
                head = s.recv(4096)
                if b" 101 " not in head.split(b"\r\n", 1)[0]:
                    raise RuntimeError(head[:200])
                s.settimeout(5)
                while not stop.is_set():
                    try:
                        if not s.recv(65536):
                            break
                    except socket.timeout:
                        pass
                s.close()
            except Exception as e:  # reconnect: Rave may still be starting
                print(f"  websocket: {e}", file=sys.stderr)
                stop.wait(3)


def name_tags(rave, out_dir):
    """The Maildir carries the tags' keywords (generate.py); listing the tags
    makes Rave create a tag for each keyword in its cache, named after the
    keyword. Give them their names and colours (renaming keeps the keyword)."""
    with open(os.path.join(out_dir, "tags.json")) as f:
        wanted = json.load(f)
    tags = {t["keyword"].lower(): t for t in rave.request("GET", "/tags")["tags"]}
    done = 0
    for w in wanted:
        tag = tags.get(w["keyword"].lower())
        if tag is None:
            print(f"  tag {w['name']!r}: no messages with keyword {w['keyword']!r} synced", file=sys.stderr)
            continue
        if (tag["name"], tag["color"]) != (w["name"], w["color"]):
            rave.request("PUT", f"/tags/{urllib.parse.quote(tag['id'], safe='')}",
                         {"name": w["name"], "color": w["color"], "branch": False})
        done += 1
        print(f"  tag {w['name']}: {tag.get('message_count')} messages")
    print(f"named {done} of {len(wanted)} tags")


def seed_files(rave, out_dir):
    """Files (generate.py's files/ and files.json): each file uploaded with
    its path (folders are made on the way), then tagged. Uploads need
    DEMO_SEEDING (demo.sh seed sets it); a Rave without Files is skipped."""
    path = os.path.join(out_dir, "files.json")
    if not os.path.exists(path):
        return
    if "files" not in rave.request("GET", "/health").get("capabilities", []):
        print("  Files are off (FILES_ENABLED): no example files", file=sys.stderr)
        return
    with open(path) as f:
        wanted = json.load(f)
    tags = {t["name"]: t["id"] for t in rave.request("GET", "/tags")["tags"]}
    for w in wanted:
        with open(os.path.join(out_dir, "files", *w["path"].split("/")), "rb") as fh:
            data = fh.read()
        name = w["path"].rsplit("/", 1)[-1]
        body = Multipart([("path", None, w["path"]), ("file", name, data)])
        up = rave.request("POST", "/files?conflict=version", body)
        file_id = up["files"][0]["id"]
        for tag in w["tags"]:
            if tag in tags:
                rave.request("PUT", f"/files/{file_id}/tags/{urllib.parse.quote(tags[tag], safe='')}")
    print(f"uploaded {len(wanted)} files")


def get_ok(rave, path):
    """GET for its side effect (a thumbnail made and kept); 404 and the
    like are fine (no thumbnail for that type)."""
    req = urllib.request.Request(rave.url + "/api" + path)
    req.add_header("Cookie", "; ".join(f"{k}={v}" for k, v in rave.cookies.items()))
    if rave.account:
        req.add_header("X-Active-Account", rave.account)
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            return resp.status == 200 and bool(resp.read())
    except urllib.error.HTTPError as e:
        e.read()
        return False


def wait_files_text(rave, timeout):
    """Until Files has read the text of every example file (/api/status
    search.files_text: nothing pending)."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        st = rave.request("GET", "/status")
        t = (st.get("search") or {}).get("files_text")
        if t is None:
            print("  files text: not reported (no reader)", file=sys.stderr)
            return
        print(f"  files text: {t.get('files')} files, {t.get('pending')} pending")
        if not t.get("pending"):
            return
        time.sleep(5)
    print("files text still pending at the timeout; the snapshot is taken anyway", file=sys.stderr)


def warm(rave, timeout):
    """Files' text and the thumbnails of the example files and of the mail
    attachments, made now so the snapshot keeps them."""
    wait_files_text(rave, timeout)
    made = tried = 0
    folders = [None]
    while folders:
        parent = folders.pop()
        q = "?limit=500" + (f"&parent={parent}" if parent is not None else "")
        for f in rave.request("GET", "/files" + q)["items"]:
            if f["kind"] == "folder":
                folders.append(f["id"])
                continue
            tried += 1
            made += get_ok(rave, f"/files/{f['id']}/thumb?v={urllib.parse.quote(f['etag'])}")
    print(f"thumbnails of example files: {made} of {tried}")
    made = tried = 0
    offset = 0
    while offset is not None:
        page = rave.request("GET", f"/files/sources/mail-attachments?limit=500&offset={offset}")
        for a in page.get("items") or [x for g in page.get("groups", []) for x in g.get("attachments", [])]:
            if a.get("file_type") not in ("images", "pdf", "docs", "sheets", "slides"):
                continue
            tried += 1
            path = f"/messages/{urllib.parse.quote(a['folder_id'], safe='')}/{a['uid']}/attachments/{urllib.parse.quote(a['attachment_id'], safe='')}/thumb?size=grid"
            made += get_ok(rave, path)
        offset = page.get("next_offset")
    print(f"thumbnails of mail attachments: {made} of {tried}")


def seed_tasks(rave):
    """A few example tasks in Rave's own default list, due around today."""
    lists = rave.request("GET", "/tasks/lists")["lists"]
    home = lists[0]["id"]
    work = rave.request("POST", "/tasks/lists", {"name": "Work", "color": "green"})["id"]
    day = lambda n: (datetime.date.today() + datetime.timedelta(days=n)).isoformat()
    report = rave.request("POST", "/tasks", {"list_id": work, "title": "Quarterly report", "notes": "Figures from the budget mail; ask finance for Q3.", "due": day(3), "due_all_day": True, "priority": 1})
    for title in ("Collect the figures", "Draft the summary"):
        rave.request("POST", "/tasks", {"list_id": work, "title": title, "parent_id": report["id"]})
    rave.request("POST", "/tasks", {"list_id": work, "title": "Book the meeting room", "due": day(1) + "T10:00", "due_all_day": False, "due_zone": "Europe/Stockholm", "reminder_minutes": 15})
    rave.request("POST", "/tasks", {"list_id": home, "title": "Renew the library card", "due": day(-1), "due_all_day": True})
    rave.request("POST", "/tasks", {"list_id": home, "title": "Buy a birthday present", "due": day(6), "due_all_day": True, "priority": 5})
    done = rave.request("POST", "/tasks", {"list_id": home, "title": "Water the plants"})
    rave.request("PATCH", f"/tasks/{done['id']}", {"completed": True})
    print("created example tasks")
    seed_boards(rave)


def seed_boards(rave):
    """Two lists of Rave's own shown as boards: "Website relaunch" (its own
    columns, labels, a released milestone with its archive and an open one,
    links, checklists, priorities, comments) and a small "Garden project" on
    the default columns. Dates are relative to the seed day."""
    day = lambda n: (datetime.date.today() + datetime.timedelta(days=n)).isoformat()
    lid = rave.request("POST", "/tasks/lists", {"name": "Website relaunch", "color": "purple"})["id"]
    rave.request("PUT", f"/tasks/lists/{lid}", {"view": "board"})
    board = rave.request("PUT", f"/tasks/lists/{lid}/board", {"columns": [
        {"name": "Backlog", "role": "todo"},
        {"name": "Design"},
        {"name": "In progress", "role": "in_progress"},
        {"name": "Review"},
        {"name": "Done", "role": "done"},
    ]})
    col = {c["name"]: c["id"] for c in board["columns"]}
    rave.request("PUT", f"/tasks/lists/{lid}/labels", {"labels": [
        {"name": "design", "color": "purple"},
        {"name": "frontend", "color": "blue"},
        {"name": "content", "color": "green"},
        {"name": "bug", "color": "red"},
        {"name": "seo", "color": "orange"},
        {"name": "infra", "color": "teal"},
    ]})
    rave.request("PUT", f"/tasks/lists/{lid}/milestones", {"milestones": [{"name": "Launch", "date": day(16), "state": "open"}]})

    def card(column, title, labels=(), milestone=None, due=None, priority=None, me=False, notes=None):
        body = {"list_id": lid, "title": title, "labels": list(labels)}
        if milestone:
            body["milestone"] = milestone
        if due is not None:
            body.update({"due": day(due), "due_all_day": True})
        if priority:
            body["priority"] = priority
        if me:
            body["assignees"] = ["me"]
        if notes:
            body["notes"] = notes
        t = rave.request("POST", "/tasks", body)
        rave.request("PUT", f"/tasks/{t['id']}/place", {"column": col[column]})
        return t

    # The beta: done, then "Archive done as release" files them under "Beta"
    # (released 12 days ago) in the board's archive. Cards #1-#4.
    card("Done", "Pick the colour palette", ["design"])
    card("Done", "Wireframes for the home page", ["design"], notes="- [x] Desktop\n- [x] Tablet\n- [x] Phone")
    card("Done", "Set up the staging server", ["infra"], notes="staging.example.com, behind a password.")
    card("Done", "Migrate the blog posts", ["content"])
    rave.request("POST", f"/tasks/lists/{lid}/release", {"milestone": "Beta", "date": day(-12)})

    # The launch, under way (#5 on).
    nav = card("In progress", "Responsive navigation menu", ["frontend"], "Launch", 2, 1, True,
               "Collapse into a menu button below 768 px.\n\n- [x] Markup\n- [x] Keyboard focus order\n- [ ] Animation\n- [ ] Test on a phone")
    hero = card("Review", "Hero section for the home page", ["design", "frontend"], "Launch", -1, 5,
                notes="Photo from the shoot; the headline comes from the About page copy (#7).")
    about = card("In progress", "Write the About page", ["content"], "Launch", 4, me=True,
                 notes="- [x] Team bios\n- [x] History\n- [ ] Contact details\n- [ ] Proofread")
    card("Design", "Product page layout", ["design"], "Launch", 6)
    form = card("Backlog", "Contact form sends twice on double click", ["bug", "frontend"], "Launch", -3, 1,
                notes="Seen in Firefox and Safari. Disable the button while sending.")
    meta = card("Backlog", "Meta descriptions for all pages", ["seo", "content"], "Launch", 9, 9)
    redirects = card("Backlog", "Redirects from the old URLs", ["seo", "infra"], "Launch", 12, 5,
                     notes="- [ ] Export the old sitemap\n- [ ] Map old paths to new ones\n- [ ] Add the 301 rules\n- [ ] Check with a crawler")
    dns = card("Backlog", "Switch DNS to the new host", ["infra"], "Launch", 16, 1,
               notes="www.example.com and example.com; lower the TTL two days before.")
    card("Review", "Cookie banner text", ["content"], "Launch", 3)
    card("Done", "Favicon and app icons", ["design"], "Launch")
    card("Design", "Analytics without cookies", ["infra"], notes="Compare two self-hosted options.")
    card("Backlog", "Dark mode", ["design", "frontend"], priority=9)

    # Links by card number: the DNS switch waits for the redirects and the
    # contact form fix (so it shows as blocked); the meta descriptions block
    # the redirects; the menu and the hero are related.
    rave.request("PATCH", f"/tasks/{dns['id']}", {"links": [
        {"type": "blocked_by", "card": redirects["number"]},
        {"type": "blocked_by", "card": form["number"]},
    ]})
    rave.request("PATCH", f"/tasks/{meta['id']}", {"links": [{"type": "blocks", "card": redirects["number"]}]})
    rave.request("PATCH", f"/tasks/{nav['id']}", {"links": [{"type": "related", "card": hero["number"]}]})

    # Comments (a list of Rave's own keeps them in Rave).
    for task, text in (
        (hero, "The photo is cropped too tight on phones. Can we use the wider one?"),
        (hero, "Swapped it for the wider one, ready for another look."),
        (form, "Happens on slow connections too, not only on a double click."),
        (about, "Bios are in. The history needs one more photo."),
        (redirects, "The old sitemap has about 140 URLs; most blog paths map **one to one**."),
    ):
        rave.request("POST", f"/tasks/{task['id']}/comments", {"body": text})

    # A small board on the default columns (To do, In progress, Done).
    gid = rave.request("POST", "/tasks/lists", {"name": "Garden project", "color": "green"})["id"]
    rave.request("PUT", f"/tasks/lists/{gid}", {"view": "board"})
    role = {c.get("role"): c["id"] for c in rave.request("GET", f"/tasks/lists/{gid}/board")["columns"]}
    rave.request("PUT", f"/tasks/lists/{gid}/labels", {"labels": [
        {"name": "planting", "color": "green"},
        {"name": "shopping", "color": "yellow"},
        {"name": "tools", "color": "gray"},
    ]})
    for column, title, labels, due, notes in (
        ("todo", "Order seeds", ["shopping"], 5, "- [ ] Tomatoes\n- [ ] Runner beans\n- [ ] Sweet peas"),
        ("in_progress", "Build the raised bed", ["tools"], 8, "Two boards are still missing."),
        ("todo", "Sharpen the shears", ["tools"], None, None),
        ("todo", "Compost bin", ["shopping"], -2, "Ask the garden centre about delivery."),
        ("done", "Plant the bulbs", ["planting"], None, None),
    ):
        body = {"list_id": gid, "title": title, "labels": labels}
        if due is not None:
            body.update({"due": day(due), "due_all_day": True})
        if notes:
            body["notes"] = notes
        t = rave.request("POST", "/tasks", body)
        rave.request("PUT", f"/tasks/{t['id']}/place", {"column": role[column]})
    print("created example boards")


def seed_chat(rave, args):
    """Chat on for the demo login, chat_seed.py's rooms, then wait until Rave
    lists them (with their unread counts)."""
    # Next to this script (python -I leaves the script's directory off the path).
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import chat_seed

    # The homeserver may still be starting.
    for attempt in range(30):
        try:
            user_id = rave.request("POST", "/chat/connect/internal", {})["user_id"]
            break
        except RuntimeError as e:
            if attempt == 29:
                raise
            print(f"  chat: {e}; trying again", file=sys.stderr)
            time.sleep(3)
    print(f"chat on as {user_id}")
    # Rave's client signs in and makes its first sync in the background.
    for _ in range(60):
        state = rave.request("GET", "/chat/state")
        if state.get("connected"):
            break
        time.sleep(2)
    else:
        sys.exit("chat did not connect")
    argv = ["--hs", args.chat_hs, "--user", user_id, "--name", args.name, "--state", args.chat_state]
    if args.chat_admin_password_file:
        argv += ["--admin-password-file", args.chat_admin_password_file]
    if args.chat_end_date:
        argv += ["--end-date", args.chat_end_date]
    if chat_seed.main(argv) != 0:
        sys.exit("chat_seed failed")
    deadline = time.time() + args.timeout
    seen, stable = -1, 0
    while time.time() < deadline:
        rooms = rave.request("GET", "/chat/rooms").get("rooms", [])
        unread = sum(1 for r in rooms if r.get("unread"))
        print(f"  chat: {len(rooms)} rooms, {unread} unread")
        # The list has stopped growing for three looks in a row.
        stable = stable + 1 if len(rooms) == seen and rooms else 0
        seen = len(rooms)
        if stable >= 3:
            return
        time.sleep(5)
    print("chat rooms still changing at the timeout; the snapshot is taken anyway", file=sys.stderr)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--url", default="http://127.0.0.1:3011")
    ap.add_argument("--dir", help="generate.py's output (contacts.json, calendar.json); not with --warm")
    ap.add_argument("--warm", action="store_true", help="the second pass: wait for Files' text, make the thumbnails")
    ap.add_argument("--name", default="Alex Morgan")
    ap.add_argument("--timeout", type=int, default=900, help="seconds to wait for the first sync")
    ap.add_argument("--settle", type=int, default=60, help="seconds to let indexing finish after it")
    ap.add_argument("--chat-hs", help="the demo homeserver's client API (e.g. http://matrix:8008): seed chat too")
    ap.add_argument("--chat-admin-password-file", help="chat-config's secrets/admin_password (registers chat_seed's appservice)")
    ap.add_argument("--chat-state", default="/tmp/chat-seed-state", help="chat_seed.py's state directory")
    ap.add_argument("--chat-end-date", help="ISO time of the newest chat messages (default: now)")
    args = ap.parse_args()

    rave = Rave(args.url)
    for _ in range(60):
        try:
            health = rave.request("GET", "/health")
            break
        except Exception:
            time.sleep(2)
    else:
        sys.exit("Rave did not answer /api/health")
    if "demo" not in health.get("capabilities", []):
        sys.exit("Rave is not in DEMO_MODE; refusing to seed")

    acc = rave.request("POST", "/auth/demo", {})
    rave.account = acc["account"]["id"]
    print(f"signed in as {acc['account']['email']}")
    if args.warm:
        warm(rave, args.timeout)
        rave.request("POST", "/auth/logout", {})
        print("done")
        return
    if not args.dir:
        sys.exit("--dir is needed (or --warm)")

    stop = threading.Event()
    ws = threading.Thread(target=rave.websocket, args=(stop,), daemon=True)
    ws.start()

    # The identity is named by Rave from DEMO_NAME at the first sign-in
    # (visitors, and so this script, cannot rename it).
    ident = rave.request("GET", "/identities")["identities"]
    default = next((i for i in ident if i.get("is_default")), ident[0] if ident else None)
    if default and default.get("display_name") != args.name:
        print(f"  note: the identity is named {default.get('display_name')!r}, not {args.name!r} (DEMO_NAME)", file=sys.stderr)

    with open(os.path.join(args.dir, "contacts.json")) as f:
        contacts = json.load(f)
    for c in contacts:
        rave.request("POST", "/contacts", c)
    with open(os.path.join(args.dir, "calendar.json")) as f:
        events = json.load(f)
    for e in events:
        rave.request("POST", "/calendar/events", e)
    print(f"created {len(contacts)} contacts, {len(events)} events")
    seed_tasks(rave)
    if args.chat_hs:
        seed_chat(rave, args)

    # Open every folder once (the list fills Rave's cache), then wait until
    # a sync has run and the deep index (bodies) has had time to follow.
    # Rave may not report the index as complete yet (attachments still being
    # read), so: the first sync, then --settle seconds.
    folders = rave.request("GET", "/folders")
    folders = folders.get("folders", []) if isinstance(folders, dict) else folders
    deadline = time.time() + args.timeout
    synced_at = None
    while time.time() < deadline:
        for f in folders:
            try:
                rave.request("GET", f"/folders/{urllib.parse.quote(str(f['id']), safe='')}/messages?limit=50")
            except Exception as e:
                print(f"  {f.get('name')}: {e}", file=sys.stderr)
        status = rave.request("GET", "/status")
        last_sync = status.get("sync", {}).get("last_sync")
        complete = status.get("search", {}).get("index_complete")
        print(f"  last_sync={last_sync} index_complete={complete}")
        if complete:
            break
        if last_sync and synced_at is None:
            synced_at = time.time()
        if synced_at and time.time() - synced_at >= args.settle:
            break
        time.sleep(10)
    else:
        print("no sync before the timeout; the snapshot is taken anyway", file=sys.stderr)

    name_tags(rave, args.dir)
    seed_files(rave, args.dir)

    stop.set()
    rave.request("POST", "/auth/logout", {})
    print("done")


if __name__ == "__main__":
    main()
