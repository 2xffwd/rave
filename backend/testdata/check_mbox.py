#!/usr/bin/env python3
"""Test helper (not used at runtime): read an mbox file with Python's
`mailbox` module, a reference reader independent of Rave's code, and print
what it found as JSON, one entry per message:

- `from_line`: the envelope line without "From " (sender and date)
- `subject`, `message_id`
- `attachments`: [{"filename", "sha256"}] of the decoded payloads
- `source_sha256`: SHA-256 of the message as stored, with the mboxrd
  quoting undone (one ">" off each ">+From " line) and LF line ends made
  CRLF again, to compare with the source the IMAP server gave

Used by the mbox export test in backend/src/routes/tests/mbox_export.rs.
Usage: check_mbox.py FILE.mbox
"""

import email.policy
import hashlib
import json
import mailbox
import re
import sys


def main(path: str) -> None:
    out = []
    box = mailbox.mbox(path, create=False)
    for key in box.iterkeys():
        raw = box.get_bytes(key)
        msg = box.get_message(key)
        parsed = email.message_from_bytes(raw, policy=email.policy.default)
        attachments = []
        for part in parsed.iter_attachments():
            data = part.get_payload(decode=True) or b""
            attachments.append({"filename": part.get_filename(), "sha256": hashlib.sha256(data).hexdigest()})
        unquoted = re.sub(rb"(?m)^>(>*From )", rb"\1", raw)
        source = unquoted.replace(b"\r\n", b"\n").replace(b"\n", b"\r\n")
        out.append(
            {
                "from_line": msg.get_from(),
                "subject": str(parsed["subject"] or ""),
                "message_id": str(parsed["message-id"] or ""),
                "attachments": attachments,
                "source_sha256": hashlib.sha256(source).hexdigest(),
            }
        )
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    main(sys.argv[1])
