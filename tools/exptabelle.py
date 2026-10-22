"""How much base EXP each level of the game needs, measured by all trackers.

    python tools/exptabelle.py
    python tools/exptabelle.py --seit "2026-10-22 07:54" --level 60-70

Every tracker that shares map values sends spans of its characters' EXP bar (src/needbook.rs,
mapshare::Stretch, table exp_stretches of the market database): at a level, the bar stepped from
one pixel to another, and the battle log's lines in between gave so much base EXP. A level's EXP
is then  lines / (pixels / pixels of the bar). Each span begins and ends where the bar stepped,
so it is off by at most one kill at either end, as likely too much as too little; added up over
hours of hunting that is a fraction of a percent.

A battle log that misses kills (a small chat window in a party, lines covered) shows too little,
never too much. So per level the most a character's lines show counts ("gemessen"), once that
character covered at least --min of the level; the median of all characters beside it shows how
far the others lag.

The game changed its EXP table on 22.10.2026 (client patched 07:54); only spans after --seit count.
Reads only; the database is opened read-only while the server runs.
"""

import argparse
import datetime
import os
import re
import sqlite3
import statistics
import sys

ROOT = os.path.join(os.environ.get("APPDATA", ""), "Grindwatch")
HERE = os.path.dirname(os.path.abspath(__file__))


def old_table():
    """The table in src/exptable.rs (level -> EXP to the next level)."""
    src = open(os.path.join(HERE, "..", "src", "exptable.rs"), encoding="utf-8").read()
    return {int(l): int(v.replace("_", "")) for l, v in re.findall(r"\((\d+),\s*([\d_]+)\)", src)}


def mio(v):
    return f"{v / 1e6:,.2f} M".replace(",", "X").replace(".", ",").replace("X", ".")


def de(text):
    return text.replace(".", ",")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--db", default=os.path.join(ROOT, "markt.sqlite"))
    ap.add_argument("--seit", default="2026-10-22 07:54", help="Ortszeit, ab der Strecken zählen")
    ap.add_argument("--min", type=float, default=0.02, help="Anteil eines Levels, den ein Char gesehen haben muss")
    ap.add_argument("--level", default="", help="z. B. 60-70")
    a = ap.parse_args()
    since = int(datetime.datetime.strptime(a.seit, "%Y-%m-%d %H:%M").timestamp())
    lo, hi = 1, 1000
    if a.level:
        parts = a.level.split("-")
        lo, hi = int(parts[0]), int(parts[-1])
    db = sqlite3.connect(f"file:{a.db}?mode=ro", uri=True)
    try:
        rows = db.execute(
            "SELECT install, char_key, level, len, from_px, to_px, lines, from_at, to_at FROM exp_stretches WHERE from_at >= ? AND level BETWEEN ? AND ?",
            (since, lo, hi),
        ).fetchall()
    except sqlite3.OperationalError as e:
        sys.exit(f"Keine Strecken in {a.db} ({e}): der Marktserver ist älter als die Messung.")
    chars = {}
    for install, key, level, length, f, t, lines, fa, ta in rows:
        c = chars.setdefault((level, install, key), {"lines": 0.0, "frac": 0.0, "n": 0, "first": fa, "last": ta})
        c["lines"] += lines
        c["frac"] += (t - f) / length
        c["n"] += 1
        c["first"], c["last"] = min(c["first"], fa), max(c["last"], ta)
    table = old_table()
    print(f"Strecken seit {a.seit}: {len(rows)} von {len({(i, k) for _, i, k in chars})} Chars "
          f"auf {len({i for _, i, _ in chars})} PCs. Ein Char zählt ab {de(f'{a.min:.0%}')} gesehenem Level.\n")
    print(f"{'Lv':>3}  {'gemessen':>12}  {'gesehen':>8}  {'Strecken':>8}  {'Chars':>5}  {'Median':>12}  {'alte Tabelle':>14}  {'Abw.':>7}  {'zum Lv davor':>12}")
    measured = {}
    for level in sorted({l for l, _, _ in chars}):
        cs = [c for (l, _, _), c in chars.items() if l == level]
        ok = [c for c in cs if c["frac"] >= a.min]
        if not ok:
            seen = sum(c["frac"] for c in cs)
            print(f"{level:>3}  {'–':>12}  {de(f'{seen:.1%}'):>8}  {sum(c['n'] for c in cs):>8}  {len(cs):>5}  (noch zu wenig gesehen)")
            continue
        best = max(ok, key=lambda c: c["lines"] / c["frac"])
        need = best["lines"] / best["frac"]
        measured[level] = need
        med = statistics.median(c["lines"] / c["frac"] for c in ok)
        old = table.get(level)
        dev = de(f"{need / old - 1:+.1%}") if old else ""
        step = de(f"× {need / measured[level - 1]:.3f}") if level - 1 in measured else ""
        seen = de(f"{best['frac']:.1%}")
        print(f"{level:>3}  {mio(need):>12}  {seen:>8}  {best['n']:>8}  {len(ok):>5}  {mio(med):>12}  {mio(old) if old else '–':>14}  {dev:>7}  {step:>12}")
    print("\ngemessen = Kampflog-EXP ÷ Balkenanteil des Chars mit dem vollständigsten Kampflog;"
          " gesehen = wie viel des Levels seine Strecken abdecken; zum Lv davor = Verhältnis zum gemessenen Level darunter"
          " (die alte Tabelle stieg je Level um × 1,2).")


if __name__ == "__main__":
    main()
