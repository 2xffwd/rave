#!/usr/bin/env python3
"""Pre-convert the seed's office documents into Rave's preview cache.

    python3 warm_previews.py --maildir OUT/Maildir --files OUT/files --files OUT/chat-files \\
        --data /data --user alex@example.com --converter http://gotenberg:3000

The demo runs with OFFICE_PREVIEW_CACHE_ONLY=true and no converter: Rave only
serves the PDFs already in DATA_DIR/<user>/office-preview/. `demo.sh seed`
runs this once, against a Gotenberg that lives only while seeding, after Rave
has made the user's data directory; the snapshot then holds the cache.

Each office attachment of the mailbox (the same rule as Rave's
`office_extension`: content type and file name agree, and the bytes start
like the format), and each office document under the `--files` directories
(the example files of Files and the document posted in the chat, by their
names, as Rave takes an upload's), is sent to Gotenberg like Rave sends it
(`document.<ext>`) and stored under Rave's cache key,
sha256(ext + NUL + bytes). Files' previews, their thumbnails (page 1 of
the PDF) and the previews of chat files read that same cache, so one
conversion serves all of them. Python standard library only.
"""

import argparse
import email
import email.policy
import hashlib
import itertools
import os
import sys
import time
import urllib.error
import urllib.request

# Keep in step with backend/src/office_preview.rs (FORMATS, GENERIC_TYPES, looks_like).
FORMATS = [
    ("doc", ["application/msword"]),
    ("docx", ["application/vnd.openxmlformats-officedocument.wordprocessingml.document"]),
    ("odt", ["application/vnd.oasis.opendocument.text"]),
    ("rtf", ["application/rtf", "text/rtf", "application/x-rtf", "text/richtext"]),
    ("xls", ["application/vnd.ms-excel"]),
    ("xlsx", ["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"]),
    ("ods", ["application/vnd.oasis.opendocument.spreadsheet"]),
    ("ppt", ["application/vnd.ms-powerpoint"]),
    ("pptx", ["application/vnd.openxmlformats-officedocument.presentationml.presentation"]),
    ("odp", ["application/vnd.oasis.opendocument.presentation"]),
]
GENERIC_TYPES = {"application/octet-stream", "binary/octet-stream", "application/binary", "application/unknown",
                 "application/x-unknown", "application/zip", "application/x-zip-compressed"}
ZIP, OLE, RTF = b"PK\x03\x04", bytes([0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]), b"{\\rtf"


def office_extension(content_type, filename):
    ct = content_type.split(";")[0].strip().lower()
    by_type = next((ext for ext, types in FORMATS if ct in types), None)
    ext = None
    if filename:
        name = filename.replace("\\", "/").rsplit("/", 1)[-1]
        stem, dot, e = name.rpartition(".")
        if dot and stem and e:
            ext = e.lower()
    by_name = next((x for x, _ in FORMATS if x == ext), None)
    if by_type and by_name:
        return by_name
    if by_type and ext is None:
        return by_type
    if by_type:
        return None
    if by_name and ct in GENERIC_TYPES:
        return by_name
    return None


def looks_like(ext, data):
    if ext in ("docx", "xlsx", "pptx", "odt", "ods", "odp"):
        return data.startswith(ZIP)
    if ext == "doc":
        return data.startswith(OLE) or data.startswith(RTF)
    if ext in ("xls", "ppt"):
        return data.startswith(OLE)
    return ext == "rtf" and data.startswith(RTF)


def office_attachments(maildir):
    """(ext, bytes, name) of every office attachment in the Maildir tree."""
    for root, _, files in sorted(os.walk(maildir)):
        if os.path.basename(root) not in ("cur", "new"):
            continue
        for f in sorted(files):
            with open(os.path.join(root, f), "rb") as fh:
                msg = email.message_from_binary_file(fh, policy=email.policy.compat32)
            for part in msg.walk():
                if part.is_multipart():
                    continue
                name = part.get_filename()
                ext = office_extension(part.get_content_type(), name)
                if not ext:
                    continue
                data = part.get_payload(decode=True) or b""
                if data and looks_like(ext, data):
                    yield ext, data, name


def office_files(dirs):
    """(ext, bytes, name) of every office document under `dirs`, by its
    name (an upload has no content type of its own) and its first bytes."""
    for top in dirs:
        for root, _, files in sorted(os.walk(top)):
            for f in sorted(files):
                ext = office_extension("application/octet-stream", f)
                if not ext:
                    continue
                with open(os.path.join(root, f), "rb") as fh:
                    data = fh.read()
                if data and looks_like(ext, data):
                    yield ext, data, f


def wait_for(converter, timeout=120):
    deadline = time.time() + timeout
    while True:
        try:
            with urllib.request.urlopen(converter + "/health", timeout=5) as r:
                if r.status == 200:
                    return
        except (urllib.error.URLError, OSError):
            pass
        if time.time() > deadline:
            sys.exit("warm_previews: the converter at %s did not come up" % converter)
        time.sleep(2)


def convert(converter, ext, data):
    boundary = "rave-demo-seed-" + hashlib.sha256(data).hexdigest()[:24]
    body = (("--%s\r\nContent-Disposition: form-data; name=\"files\"; filename=\"document.%s\"\r\n"
             "Content-Type: application/octet-stream\r\n\r\n") % (boundary, ext)).encode() + data \
        + ("\r\n--%s--\r\n" % boundary).encode()
    req = urllib.request.Request(converter + "/forms/libreoffice/convert", data=body, method="POST")
    req.add_header("Content-Type", "multipart/form-data; boundary=" + boundary)
    req.add_header("Accept", "application/pdf")
    for attempt in range(3):
        try:
            with urllib.request.urlopen(req, timeout=120) as r:
                pdf = r.read()
            if not pdf.startswith(b"%PDF-"):
                raise RuntimeError("the reply is not a PDF")
            return pdf
        except (urllib.error.URLError, OSError, RuntimeError) as e:
            if attempt == 2:
                raise
            print("warm_previews: retrying after %s" % e, file=sys.stderr)
            time.sleep(3)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--maildir", required=True)
    ap.add_argument("--files", action="append", default=[], help="a directory of documents (repeatable)")
    ap.add_argument("--data", required=True, help="Rave's DATA_DIR")
    ap.add_argument("--user", required=True, help="the demo login (DEMO_USER)")
    ap.add_argument("--converter", required=True, help="Gotenberg's URL")
    a = ap.parse_args(argv)

    # Rave's user directory: sha256 of the login as typed, or lower-cased
    # (LOGIN_CASE=lower). seed_api.py has signed in, so it exists.
    user_dir = None
    for login in dict.fromkeys([a.user, a.user.lower()]):
        d = os.path.join(a.data, hashlib.sha256(login.encode()).hexdigest())
        if os.path.isdir(d):
            user_dir = d
            break
    if not user_dir:
        sys.exit("warm_previews: no data directory for %s under %s (sign in first)" % (a.user, a.data))
    st = os.stat(user_dir)
    cache = os.path.join(user_dir, "office-preview")
    os.makedirs(cache, exist_ok=True)
    os.chown(cache, st.st_uid, st.st_gid)
    os.chmod(cache, 0o700)

    wait_for(a.converter.rstrip("/"))
    seen, total = set(), 0
    for ext, data, name in itertools.chain(office_attachments(a.maildir), office_files(a.files)):
        key = hashlib.sha256(ext.encode() + b"\0" + data).hexdigest()
        if key in seen:
            continue
        seen.add(key)
        pdf = convert(a.converter.rstrip("/"), ext, data)
        path = os.path.join(cache, key + ".pdf")
        tmp = path + ".tmp"
        with open(tmp, "wb") as fh:
            fh.write(pdf)
        os.chown(tmp, st.st_uid, st.st_gid)
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)
        total += len(pdf)
        print("  %-48s %6d bytes of PDF" % ((name or "document." + ext)[:48], len(pdf)))
    if not seen:
        sys.exit("warm_previews: no office attachments in %s" % a.maildir)
    print("Office previews cached: %d (%d KB)" % (len(seen), total // 1024))


if __name__ == "__main__":
    main()
