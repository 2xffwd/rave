#!/usr/bin/env python3
"""Fill a Rave login's Notes with an example notebook through the API.

    python3 notes_seed.py --url http://127.0.0.1:3001 --email alex@example.com --password demo
    python3 notes_seed.py --url http://rave:3001 --demo

Makes a believable notebook for screenshots and, later, a demo with Notes:
a project tree a few levels deep with icons, a launch plan with headings, a
checklist, a table and a small Mermaid diagram, recipes and reading notes,
tags, a note in two places (a clone), two templates (one of them the day
notes' template), a journal of day notes up to today, and a few calendar
events today so the day note's agenda has something to show. Dates are
relative to the seed day. Only made-up names and example.com addresses.

Signs in with --email/--password (an ordinary Rave), or with --demo (POST
/api/auth/demo, a demo with Notes on). Refuses a login whose notebook is not
empty, so it never mixes its notes into real ones. Python standard library
only; uses seed_api.py's client.
"""

import argparse
import datetime
import json
import os
import sys
import time
import urllib.parse
import urllib.request
import zoneinfo

# The client of seed_api.py beside this file (also under `python3 -I`, which
# leaves the script's directory out of sys.path).
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from seed_api import Rave  # noqa: E402

TAGS = [
    ("project", "#3b82f6"),
    ("meeting", "#f97316"),
    ("idea", "#eab308"),
    ("recipe", "#22c55e"),
    ("reading", "#8b5cf6"),
]

LAUNCH_PLAN = """The new example.com goes live in three weeks. This note is the single place for what is
left, who owns it and how we decide to ship. Design decisions are in [[Design notes]].

## Timeline

```mermaid
flowchart LR
  A[Content freeze] --> B[Staging review]
  B --> C{Sign-off?}
  C -- yes --> D[Launch]
  C -- no --> B
  D --> E[Monitor for a week]
```

## Checklist

- [x] Pick the colour palette
- [x] Wireframes for every page
- [x] Migrate the blog posts
- [ ] Responsive navigation menu
- [ ] Proofread the About page
- [ ] Redirects from the old URLs
- [ ] Announcement mail to customers

## Owners

| Area | Owner | Status |
|---|---|---|
| Design | Sam Rivera | Done |
| Frontend | Jordan Lee | In progress |
| Content | Alex Morgan | In progress |
| Hosting | Priya Shah | Waiting for DNS |

## Open questions

1. Do we keep the old blog URLs or redirect them all to `/blog`?
2. Who writes the launch announcement?

> Staging: https://staging.example.com (password in the team vault).
"""

DESIGN_NOTES = """## Palette

- <span style="color:#3b82f6">Harbour blue</span> for links and buttons
- <span style="color:#f97316">Sunset orange</span> for highlights only
- Greys from the existing brand guide

## Type

Headings in a geometric sans, body text at 17 px with a line height of 1.6.

## Navigation

Collapse into a menu button below 768 px; keep the search icon visible.
"""

KICKOFF = """**Present:** Sam Rivera, Jordan Lee, Priya Shah, Alex Morgan

## Decisions

- Launch date three weeks from today
- One staging server, behind a password
- Weekly check-in on Mondays at 09:30

## Actions

- [x] Sam: first wireframes
- [x] Priya: staging server
- [ ] Jordan: navigation prototype
"""

DESIGN_REVIEW = """**Present:** Sam Rivera, Jordan Lee, Alex Morgan

The hero section works; the product page needs more white space. The navigation prototype
was tested on three phones without trouble.

- [ ] Jordan: animation for the menu button
- [ ] Sam: second version of the product page
"""

SHED_MATERIALS = """| Item | Amount | Price |
|---|---|---|
| Pressure-treated posts 95×95 | 6 | 84.00 |
| Floor boards 28×120 | 24 | 156.00 |
| Roofing felt | 2 rolls | 58.00 |
| Screws 5×60 | 500 | 19.50 |
| **Total** | | **317.50** |

Order from the timber yard on Friday; delivery takes a week.
"""

SHED_LOG = """## Weekend 1

Levelled the ground and set the six posts in concrete.

## Weekend 2

Floor frame done. The boards go on next, once the concrete has cured.
"""

CURRY = """Serves 4, about 30 minutes.

## Ingredients

- 1 onion, 2 cloves of garlic, a thumb of ginger
- 2 tbsp curry paste
- 400 ml coconut milk
- 1 can of chickpeas
- 200 g spinach

## Method

1. Soften the onion, garlic and ginger in a little oil.
2. Fry the curry paste for a minute, then add the coconut milk and chickpeas.
3. Simmer for 15 minutes; stir in the spinach at the end.
"""

SOURDOUGH = """## Schedule

| When | Step |
|---|---|
| 09:00 | Feed the starter |
| 13:00 | Mix the dough, autolyse 1 h |
| 14:00 | Stretch and fold every 30 min, four times |
| 20:00 | Shape, then into the fridge overnight |
| 08:00 | Bake at 250 °C, 20 min lid on, 25 min lid off |
"""

RUST_NOTES = """## Ownership in one page

- Every value has one owner; when the owner goes out of scope the value is dropped.
- Borrow with `&T` (many readers) or `&mut T` (one writer), never both at once.

```rust
fn longest<'a>(a: &'a str, b: &'a str) -> &'a str {
    if a.len() >= b.len() { a } else { b }
}
```
"""

IDEAS = """- A shared shopping list for the allotment group
- Photo wall of the shed build, one picture a weekend
- Try the bakery on Harbour Street for the launch party
"""

MEETING_TEMPLATE = """**Present:**

## Agenda

1.

## Decisions

-

## Actions

- [ ]
"""

DAY_TEMPLATE = """## Plan

- [ ]

## Notes

"""


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--url", required=True, help="Rave's address, e.g. http://127.0.0.1:3001")
    ap.add_argument("--email", help="the login to fill (an ordinary Rave)")
    ap.add_argument("--password", help="its password")
    ap.add_argument("--demo", action="store_true", help="sign in to the demo login instead")
    ap.add_argument("--zone", default="Europe/Stockholm", help="time zone of today's events")
    args = ap.parse_args()
    if not args.demo and not (args.email and args.password):
        sys.exit("give --email and --password, or --demo")

    rave = Rave(args.url)
    for _ in range(60):
        try:
            health = rave.request("GET", "/health")
            break
        except Exception:
            time.sleep(2)
    else:
        sys.exit("Rave did not answer /api/health")
    if "notebook" not in health.get("capabilities", []):
        sys.exit("Notes are off on this Rave (NOTES_ENABLED, never in DEMO_MODE)")

    if args.demo:
        acc = rave.request("POST", "/auth/demo", {})
    else:
        acc = rave.request("POST", "/auth/login", {"email": args.email, "password": args.password})
    rave.account = (acc.get("account") or {}).get("id")
    print(f"signed in as {(acc.get('account') or {}).get('email', args.email)}")

    if rave.request("GET", "/notebook/tree")["children"]:
        sys.exit("this notebook already has notes; refusing to seed")

    tags = {t["name"]: t["id"] for t in rave.request("GET", "/tags")["tags"]}
    for name, color in TAGS:
        if name not in tags:
            tags[name] = rave.request("POST", "/tags", {"name": name, "color": color})["id"]

    def note(parent, title, body="", icon=None, tag=(), expanded=False, kind=None, lang=None):
        b = {"parent_id": parent["id"] if parent else None, "title": title, "body": body,
             "tags": [tags[t] for t in tag]}
        if kind:
            b.update({"kind": kind, "lang": lang})
        n = rave.request("POST", "/notebook/notes", b)
        if icon:
            n = rave.request("PATCH", f"/notebook/notes/{n['id']}", {"icon": icon})
        if expanded:
            rave.request("PATCH", f"/notebook/entries/{n['places'][0]['entry_id']}", {"expanded": True})
        return n

    def write(n, body):
        """A note's text, saved with the etag it was read at (as the editor saves)."""
        req = urllib.request.Request(f"{rave.url}/api/notebook/notes/{n['id']}",
                                     data=json.dumps({"body": body}).encode(), method="PATCH")
        req.add_header("Content-Type", "application/json")
        req.add_header("X-Requested-With", "XMLHttpRequest")
        req.add_header("If-Match", f'"{n["etag"]}"')
        req.add_header("Cookie", "; ".join(f"{k}={v}" for k, v in rave.cookies.items()))
        if rave.account:
            req.add_header("X-Active-Account", rave.account)
        with urllib.request.urlopen(req, timeout=60) as resp:
            return json.loads(resp.read())

    # The tree, top to bottom; notes are appended, so this is their order.
    projects = note(None, "Projects", icon="📁", expanded=True)
    web = note(projects, "Website relaunch", "Everything about the new example.com.", icon="🌐", tag=["project"], expanded=True)
    design = note(web, "Design notes", DESIGN_NOTES, icon="🎨", tag=["project"])
    plan = note(web, "Launch plan", LAUNCH_PLAN.replace("[[Design notes]]", f"[Design notes](note:{design['id']})"),
                icon="🚀", tag=["project"])
    meetings = note(web, "Meeting notes", icon="🗓️", expanded=True)
    note(meetings, "Kickoff", KICKOFF, tag=["meeting"])
    note(meetings, "Design review", DESIGN_REVIEW, tag=["meeting"])
    shed = note(projects, "Garden shed", "A 2 × 3 m shed at the bottom of the garden.", icon="🏡", tag=["project"])
    note(shed, "Materials list", SHED_MATERIALS, icon="🧾")
    note(shed, "Build log", SHED_LOG, icon="🔨")
    recipes = note(None, "Recipes", icon="🍳")
    note(recipes, "Weeknight curry", CURRY, tag=["recipe"])
    note(recipes, "Sourdough schedule", SOURDOUGH, tag=["recipe"])
    reading = note(None, "Reading", icon="📚")
    note(reading, "Rust ownership", RUST_NOTES, icon="🦀", tag=["reading"])
    note(None, "Ideas", IDEAS, icon="💡", tag=["idea"])
    favourites = note(None, "Favourites", icon="⭐")
    rave.request("POST", f"/notebook/notes/{plan['id']}/clone", {"parent_id": favourites["id"]})

    templates = note(None, "Templates", icon="🗂️")
    meeting_tpl = note(templates, "Meeting notes", MEETING_TEMPLATE, icon="📝", tag=["meeting"])
    rave.request("PATCH", f"/notebook/notes/{meeting_tpl['id']}", {"template": True})
    day_tpl = note(templates, "Day note", DAY_TEMPLATE, icon="📅")
    rave.request("PATCH", f"/notebook/notes/{day_tpl['id']}", {"day_template": True})

    # The journal: today and a few working days before it, from the day
    # notes' template, then written in.
    zone = zoneinfo.ZoneInfo(args.zone)
    today = datetime.datetime.now(zone).date()
    days = {
        0: f"""## Plan

- [x] Stand-up
- [ ] Go through the [launch plan](note:{plan['id']}) with Jordan
- [ ] Send Priya the DNS details
- [ ] Order the shed materials

## Launch walk-through

```mermaid
flowchart LR
  A[Content freeze] --> B[Staging review]
  B --> C{{Sign-off?}}
  C -- yes --> D[Launch]
  C -- no --> B
```

| Who | Before Friday |
|---|---|
| Jordan Lee | Menu animation |
| Priya Shah | DNS for the new host |
| Alex Morgan | Proofread the About page |

The design review went well: only the product page needs another round.
""",
        -1: """## Plan

- [x] Proofread the About page (first half)
- [x] Call the timber yard about delivery

## Notes

Delivery takes a week, so order by Friday.
""",
        -2: """## Plan

- [x] Kickoff follow-up mail
- [x] Wireframes feedback to Sam
""",
        -5: """## Notes

Started the sourdough starter again; it needs about five days.
""",
    }
    made = []
    for offset, body in sorted(days.items()):
        d = today + datetime.timedelta(days=offset)
        n = rave.request("POST", f"/notebook/day/{d.isoformat()}?journal=Journal")
        write(n, body)
        if offset == 0:
            rave.request("PUT", f"/notebook/notes/{n['id']}/tags/{urllib.parse.quote(tags['meeting'], safe='')}")
        made.append(d.isoformat())
    # The journal's year and month open in the tree.
    journal = next(c for c in rave.request("GET", "/notebook/tree")["children"] if c["title"] == "Journal")
    rave.request("PATCH", f"/notebook/entries/{journal['entry_id']}", {"expanded": True})
    for c in rave.request("GET", f"/notebook/tree?parent={urllib.parse.quote(journal['note_id'])}")["children"]:
        rave.request("PATCH", f"/notebook/entries/{c['entry_id']}", {"expanded": True})
        for m in rave.request("GET", f"/notebook/tree?parent={urllib.parse.quote(c['note_id'])}")["children"]:
            rave.request("PATCH", f"/notebook/entries/{m['entry_id']}", {"expanded": True})
    print(f"day notes: {', '.join(made)}")

    # Today's events, for the day note's agenda.
    def at(hhmm, minutes):
        hh, mm = map(int, hhmm.split(":"))
        start = datetime.datetime(today.year, today.month, today.day, hh, mm, tzinfo=zone)
        fmt = "%Y-%m-%dT%H:%M:%SZ"
        utc = datetime.timezone.utc
        return start.astimezone(utc).strftime(fmt), (start + datetime.timedelta(minutes=minutes)).astimezone(utc).strftime(fmt)

    events = [
        ("Sprint 12", None, 0, "green", ""),
        ("Stand-up", "09:15", 15, "blue", "Video call"),
        ("Launch plan walk-through", "11:00", 60, "purple", "Room 2"),
        ("Lunch with Sam", "12:30", 60, "orange", "Harbour Street Bakery"),
        ("Dentist", "16:00", 45, "red", "Example Dental, Main Street 4"),
    ]
    for title, hhmm, minutes, color, location in events:
        if hhmm is None:
            body = {"title": title, "start_time": today.strftime("%Y-%m-%dT00:00:00"),
                    "end_time": today.strftime("%Y-%m-%dT23:59:59"), "all_day": True}
        else:
            s, e = at(hhmm, minutes)
            body = {"title": title, "start_time": s, "end_time": e, "all_day": False}
        body.update({"location": location, "color": color, "recurrence_rule": None, "attendees": "[]"})
        rave.request("POST", "/calendar/events", body)
    print(f"created {len(events)} events today")

    rave.request("POST", "/auth/logout", {})
    print("done")


if __name__ == "__main__":
    main()
