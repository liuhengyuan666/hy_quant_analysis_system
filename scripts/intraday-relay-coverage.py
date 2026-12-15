#!/usr/bin/env python3
"""Report how many one-time relays are armed for a given day (ASCII only).

Read-only peek at the WorkBuddy desktop app's local sqlite, used by the 14:00
preflight to answer: "is today's 14:37 relay in place, and is the old weekly
recurring one still switched off?" Prints one line:

    once=<n> recurring=<m>

Exit codes: 0 ok, 2 cannot read (missing file, missing table, ...).
"""
import sqlite3
import sys


def main():
    if len(sys.argv) != 3:
        sys.stderr.write("usage: intraday-relay-coverage.py <workbuddy.db> <yyyy-mm-dd>\n")
        return 2
    db, day = sys.argv[1], sys.argv[2]
    try:
        con = sqlite3.connect("file:" + db + "?mode=ro", uri=True)
        once = con.execute(
            "select count(*) from automations where deleted_at is null"
            " and schedule_type=? and status=? and scheduled_at like ?",
            ("once", "ACTIVE", day + "T14:37%"),
        ).fetchone()[0]
        rec = con.execute(
            "select count(*) from automations where deleted_at is null"
            " and schedule_type=? and status=?",
            ("recurring", "ACTIVE"),
        ).fetchone()[0]
    except Exception as exc:  # schema drift after an app update lands here
        sys.stderr.write("error: %s\n" % exc)
        return 2
    print("once=%d recurring=%d" % (once, rec))
    return 0


if __name__ == "__main__":
    sys.exit(main())
