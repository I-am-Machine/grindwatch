"""How well the trackers measure each level's base EXP, held against the game's EXP table.

    python tools/exptabelle.py
    python tools/exptabelle.py --seit "2026-10-23 18:00" --level 60-70

Every tracker that shares map values sends spans of its characters' EXP bar (src/needbook.rs,
mapshare::Stretch, table exp_stretches of the market database): at a level, the bar stepped from
one pixel to another, and the battle log's lines in between gave so much base EXP. A level's EXP
is then  lines / (pixels / pixels of the bar). Each span begins and ends where the bar stepped,
so it is off by at most one kill at either end, as likely too much as too little; added up over
hours of hunting that is a fraction of a percent.

The spans came in 1.3.236 to measure a new EXP table (22.10.2026), but the game had not changed
its table: src/exptable.rs holds the right one. So the table is the truth here, and the spans
show how well bar, level and battle log are read:
- "genau": within --tol of the table, the battle log saw every kill;
- "Zeilen fehlen": below, the battle log misses kills (a small chat window in a party, a leecher
  whose log shows only some lines, quest EXP at low levels);
- "zu viel": above, which a battle log alone cannot do: a reading error. About +20 % is the level
  shown one too low (each level needs 1.2 times the one before), as with a level-up shown late
  (one install up to 2 h 20 on 22./23.10.2026; fixed the next day, src/engine.rs
  `header_unchanged`, and the spans of a bar that started over wait for the new level).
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


def table():
    """`BASE_EXP` of src/exptable.rs (level -> EXP to the next level); only that block, the tests
    below it hold the guide's rows (EXP to reach a level) in the same form."""
    src = open(os.path.join(HERE, "..", "src", "exptable.rs"), encoding="utf-8").read()
    block = src.split("const BASE_EXP")[1].split("];")[0]
    return {int(l): int(v.replace("_", "")) for l, v in re.findall(r"\((\d+),\s*([\d_]+)\)", block)}


def mio(v):
    return f"{v / 1e6:,.2f} M".replace(",", "X").replace(".", ",").replace("X", ".")


def de(text):
    return text.replace(".", ",")


def pct(v):
    return de(f"{v:+.1%}")


def when(u):
    return datetime.datetime.fromtimestamp(u).strftime("%d.%m. %H:%M")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--db", default=os.path.join(ROOT, "markt.sqlite"))
    ap.add_argument("--seit", default="", help="Ortszeit, ab der Strecken zählen, z. B. \"2026-10-23 18:00\"")
    ap.add_argument("--min", type=float, default=0.02, help="Anteil eines Levels, den ein Char gesehen haben muss")
    ap.add_argument("--tol", type=float, default=0.03, help="so weit von der Tabelle gilt noch als genau")
    ap.add_argument("--level", default="", help="z. B. 60-70")
    a = ap.parse_args()
    since = int(datetime.datetime.strptime(a.seit, "%Y-%m-%d %H:%M").timestamp()) if a.seit else 0
    lo, hi = 1, 1000
    if a.level:
        parts = a.level.split("-")
        lo, hi = int(parts[0]), int(parts[-1])
    db = sqlite3.connect(f"file:{a.db}?mode=ro", uri=True)
    try:
        rows = db.execute(
            "SELECT install, client, char_key, level, len, from_px, to_px, lines, from_at, to_at FROM exp_stretches WHERE from_at >= ? AND level BETWEEN ? AND ?",
            (since, lo, hi),
        ).fetchall()
    except sqlite3.OperationalError as e:
        sys.exit(f"Keine Strecken in {a.db} ({e}): der Marktserver ist älter als die Messung.")
    need = table()
    chars = {}
    for install, key, level, length, f, t, lines, fa, ta in ((r[0], r[2], r[3], r[4], r[5], r[6], r[7], r[8], r[9]) for r in rows):
        c = chars.setdefault((level, install, key), {"lines": 0.0, "frac": 0.0, "n": 0, "first": fa, "last": ta, "ratios": [], "clients": set()})
        c["lines"] += lines
        c["frac"] += (t - f) / length
        c["n"] += 1
        c["first"], c["last"] = min(c["first"], fa), max(c["last"], ta)
        if level in need:
            c["ratios"].append(lines / (need[level] * (t - f) / length))
    for r in rows:
        chars[(r[3], r[0], r[2])]["clients"].add(r[1])
    for (level, _, _), c in chars.items():
        c["dev"] = c["lines"] / c["frac"] / need[level] - 1.0 if level in need else None
        c["kind"] = None if c["dev"] is None or c["frac"] < a.min else "genau" if abs(c["dev"]) <= a.tol else "zu viel" if c["dev"] > 0 else "Zeilen fehlen"
    seit = f"seit {a.seit}" if a.seit else "insgesamt"
    print(f"Strecken {seit}: {len(rows)} von {len({(i, k) for _, i, k in chars})} Chars auf {len({i for _, i, _ in chars})} PCs, "
          f"gegen die EXP-Tabelle (src/exptable.rs). Ein Char zählt ab {de(f'{a.min:.0%}')} gesehenem Level, genau = ±{de(f'{a.tol:.0%}')}.\n")
    print(f"{'Lv':>3}  {'Tabelle':>12}  {'vollständigster':>15}  {'Abw.':>7}  {'gesehen':>8}  {'Chars':>5}  {'genau':>5}  {'fehlen':>6}  {'zu viel':>7}")
    for level in sorted({l for l, _, _ in chars}):
        cs = [c for (l, _, _), c in chars.items() if l == level]
        ok = [c for c in cs if c["kind"]]
        if level not in need or not ok:
            seen = sum(c["frac"] for c in cs)
            print(f"{level:>3}  {mio(need[level]) if level in need else '–':>12}  {'–':>15}  {'':>7}  {de(f'{seen:.1%}'):>8}  {len(cs):>5}  (zu wenig gesehen)")
            continue
        # The most complete battle log that is not above the table (above is a reading error).
        honest = [c for c in ok if c["kind"] != "zu viel"] or ok
        best = max(honest, key=lambda c: c["dev"])
        count = lambda k: sum(c["kind"] == k for c in ok)
        seen = de(f"{best['frac']:.1%}")
        print(f"{level:>3}  {mio(need[level]):>12}  {mio(need[level] * (1 + best['dev'])):>15}  {pct(best['dev']):>7}  {seen:>8}  "
              f"{len(ok):>5}  {count('genau'):>5}  {count('Zeilen fehlen'):>6}  {count('zu viel'):>7}")
    judged = [c for c in chars.values() if c["kind"]]
    exact = [c for c in judged if c["kind"] == "genau"]
    if judged:
        print(f"\nChar-Level mit genug gesehen: {len(judged)}; genau {len(exact)}, Zeilen fehlen {sum(c['kind'] == 'Zeilen fehlen' for c in judged)}, "
              f"zu viel {sum(c['kind'] == 'zu viel' for c in judged)}.")
    if exact:
        devs = sorted(c["dev"] for c in exact)
        spans = sorted(r for c in exact for r in c["ratios"])
        n = len(spans)
        print(f"Die genauen: Abweichung im Median {pct(statistics.median(devs))}, von {pct(devs[0])} bis {pct(devs[-1])}. "
              f"Ihre {n} einzelnen Strecken: Median {pct(statistics.median(spans) - 1)}, 80 % zwischen {pct(spans[n // 10] - 1)} und {pct(spans[n * 9 // 10] - 1)} "
              f"(je ein Kill an jedem Ende einer kurzen Strecke).")
    # Too much, and also where a character saw too little of the level to be judged but its spans
    # lie far above the table (more than one kill at each end of a span can explain).
    over = [(k, c) for k, c in sorted(chars.items(), key=lambda kv: kv[1]["first"])
            if c["kind"] == "zu viel" or (c["kind"] is None and c["dev"] is not None and c["dev"] > 0.1)]
    if over:
        print("\nZu viel (Lesefehler, nicht der Kampflog):")
        for (level, install, key), c in over:
            hint = "  ← Level eins zu tief gezeigt?" if 0.15 <= c["dev"] <= 0.25 else ""
            seen = de(f"{c['frac']:.1%}")
            little = "" if c["kind"] else f" (nur {seen} gesehen)"
            print(f"  Lv {level:>3}  {pct(c['dev']):>7}  PC {install[:8]} Char {key[:8]}  {c['n']:>3} Strecken {when(c['first'])}–{when(c['last'])}{little}  "
                  f"Version {', '.join(sorted(c['clients']))}{hint}")


if __name__ == "__main__":
    main()
