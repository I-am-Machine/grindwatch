"""Writes assets/roz_enchants.txt: the names of the enchantments of the RO Zero client (the
card-like items of the enchant ranges that are no cards: "Fighting Spirit Lv.4", "STR +3",
"Force: Storm Gust Lv.1"). The market keeps them with a piece when its item window shows them,
and the piece card tells them from random options by this list.

    python tools/enchants.py [C:\\Gravity\\RagnarokZero]

Reads the client's System\\iteminfo_enUS.lub itself (with lub.py from Documents\\roz-clientdata),
so the list follows the game's patches (2026-10-08: "HP +100" became "MHP +100").
"""
import os
import sys

game = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
sys.path.insert(0, os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata"))
import lub  # noqa: E402

info = {}
lub.run(lub.load(os.path.join(game, "System", "iteminfo_enUS.lub")), info)
ranges = [(4700, 4999), (29000, 29999), (310000, 311999)]
names = set()
for iid, v in info["tbl_string"].items():
    name = (v.get("identifiedDisplayName") or "").strip()
    if name and not name.endswith("Card") and any(a <= int(iid) <= b for a, b in ranges):
        names.add(name)
here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
path = os.path.join(here, "assets", "roz_enchants.txt")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Enchantments of the Ragnarok Zero client (tools/enchants.py)\n")
    for n in sorted(names, key=str.lower):
        f.write(n + "\n")
print(len(names), "Enchants nach", path)
