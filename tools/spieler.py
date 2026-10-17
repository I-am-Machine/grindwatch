"""Everything the market server has of a player, by a character name.

    python tools/spieler.py Zantetzu
    python tools/spieler.py zan --tage 3

Finds the installations whose trackers named that character (case ignored, part of a name is
enough) in what they sent to this PC's market server, and lists per installation: its version
and auto-update (database), the characters it named, and its newest debug data: the logs
(protokoll-meldungen), the diagnostic pictures with their sheets (diagnose-meldungen), the name,
market, map and loot reports, and the store rows its characters read. Reads only; the database
is opened read-only while the server runs.

When the user names a player with a problem, this is the first look: what the player's own
tracker saw, before any theory.
"""

import argparse
import datetime
import os
import re
import sqlite3
import sys

ROOT = os.path.join(os.environ.get("APPDATA", ""), "Grindwatch")
REPORT_DIRS = ["namen-meldungen", "markt-meldungen", "map-meldungen", "loot-meldungen"]


def read(path, limit=None):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read() if limit is None else f.read(limit)
    except OSError:
        return ""


def day_dirs(base, days):
    """(install, day folder) of `base/<install>/<YYYY-MM-DD>` of the last `days` days, newest first."""
    out = []
    cut = (datetime.date.today() - datetime.timedelta(days=days - 1)).isoformat()
    if not os.path.isdir(base):
        return out
    for install in os.listdir(base):
        d = os.path.join(base, install)
        if not os.path.isdir(d):
            continue
        for day in os.listdir(d):
            if day >= cut and os.path.isdir(os.path.join(d, day)):
                out.append((install, os.path.join(d, day)))
    out.sort(key=lambda x: x[1], reverse=True)
    return out


def names_in_logs(day_dir):
    """Character names in a day folder of logs: weight log (third column), market log ("Name (Map)")."""
    names = set()
    for f in os.listdir(day_dir):
        p = os.path.join(day_dir, f)
        if f.endswith("_gewicht-protokoll.csv"):
            for line in read(p).splitlines():
                cols = line.split(";")
                if len(cols) > 3 and cols[2] and cols[0][:1].isdigit():
                    names.add(cols[2])
        elif f.endswith("_autohunt-protokoll.csv"):
            for line in read(p).splitlines():
                cols = line.split(";")
                if len(cols) > 2 and cols[1] and cols[0][:1].isdigit():
                    names.add(cols[1])
    return names


def main():
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("name", help="Charaktername (oder ein Teil davon)")
    ap.add_argument("--tage", type=int, default=2, help="wie viele Tage zurück (Standard 2)")
    a = ap.parse_args()
    want = a.name.lower()

    installs = {}  # install -> set of names

    def note(install, name):
        installs.setdefault(install, set()).add(name)

    logs = os.path.join(ROOT, "protokoll-meldungen")
    for install, day in day_dirs(logs, a.tage):
        for n in names_in_logs(day):
            if want in n.lower():
                note(install, n)
    diag = os.path.join(ROOT, "diagnose-meldungen")
    for install, day in day_dirs(diag, a.tage):
        for f in os.listdir(day):
            if f.endswith(".txt"):
                m = re.search(r"Char: ([^,\r\n]+)", read(os.path.join(day, f), 4000))
                if m and want in m.group(1).lower():
                    note(install, m.group(1))
    db_path = os.path.join(ROOT, "markt.sqlite")
    db = None
    if os.path.exists(db_path):
        db = sqlite3.connect("file:" + db_path.replace("\\", "/") + "?mode=ro", uri=True)
        for reader, install in db.execute("SELECT reader, install FROM obs WHERE lower(reader) LIKE ? GROUP BY reader, install", ("%" + want + "%",)):
            note(install, reader)
    # Reports name the installation inside; the characters only in their text.
    reports = {}
    for d in REPORT_DIRS:
        base = os.path.join(ROOT, d)
        if not os.path.isdir(base):
            continue
        for f in sorted(os.listdir(base), reverse=True)[:2000]:
            if not f.endswith(".txt"):
                continue
            text = read(os.path.join(base, f), 20000)
            m = re.search(r"Installation: (\S+)", text)
            if not m:
                continue
            reports.setdefault(m.group(1), []).append((d, f))
            if want in text.lower():
                for n in re.findall(r"[„\"]([^“\"]{2,24})[“\"]", text):
                    if want in n.lower():
                        note(m.group(1), n)

    if not installs:
        print(f"Kein Tracker hat in den letzten {a.tage} Tagen einen Char „{a.name}“ genannt.")
        return
    for install, names in sorted(installs.items()):
        print("=" * 100)
        print(f"Installation {install}: {', '.join(sorted(names))}")
        if db:
            row = db.execute("SELECT version, auto, last_seen FROM installs WHERE install = ?", (install,)).fetchone()
            if row:
                seen = datetime.datetime.fromtimestamp(row[2]).strftime("%d.%m. %H:%M")
                print(f"  Version {row[0]}, Auto-Update {'an' if row[1] else 'aus' if row[1] is not None else '?'}, zuletzt gemeldet {seen}")
            every = sorted({r for (r,) in db.execute("SELECT DISTINCT reader FROM obs WHERE install = ? AND reader <> ''", (install,))})
            if every:
                print(f"  Alle Chars dieser Installation (Marktzeilen): {', '.join(every)}")
            n = db.execute("SELECT count(*), max(seen_at) FROM obs WHERE install = ?", (install,)).fetchone()
            if n and n[0]:
                print(f"  Marktzeilen: {n[0]}, neueste {datetime.datetime.fromtimestamp(n[1]).strftime('%d.%m. %H:%M')}")
        days = [d for i, d in day_dirs(logs, a.tage) if i == install]
        in_logs = set().union(*(names_in_logs(d) for d in days)) if days else set()
        if in_logs:
            print(f"  Chars in den Logs: {', '.join(sorted(in_logs))}")
        if days:
            newest = sorted(os.listdir(days[0]))
            stamps = sorted({f.split("_")[0] for f in newest})
            print(f"  Logs: {os.path.join(days[0], stamps[-1] + '_*')}  ({sum(len(os.listdir(d)) for d in days) // 7} Sendungen in {len(days)} Tagen)")
            ver = read(os.path.join(days[0], stamps[-1] + "_version.txt"))
            m = re.search(r"Version: (\S+)", ver)
            if m:
                print(f"  Version im neuesten Log: {m.group(1)}")
        pics = [(d, f) for i, d in day_dirs(diag, a.tage) if i == install for f in sorted(os.listdir(d), reverse=True) if f.endswith(".txt")]
        if pics:
            print(f"  Diagnosebilder: {len(pics)}")
            for d, f in pics[:12]:
                text = read(os.path.join(d, f), 3000)
                why = re.search(r"Anlass: (.*)", text)
                char = re.search(r"Char: ([^,\r\n]+)", text)
                png = os.path.join(d, f[:-4] + ".png")
                print(f"    {os.path.join(d, f)}  [{char.group(1) if char else '?'}] {why.group(1)[:70] if why else ''}{'' if os.path.exists(png) else ' (ohne Bild)'}")
        mine = reports.get(install, [])
        for d in REPORT_DIRS:
            hits = [f for (k, f) in mine if k == d]
            if hits:
                print(f"  {d}: {len(hits)}, neueste {os.path.join(ROOT, d, hits[0])}")


if __name__ == "__main__":
    main()
