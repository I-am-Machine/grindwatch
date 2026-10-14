"""Writes assets/roz_items.txt: every item name of the RO Zero client, one per line, as the
market and the loot reader know the items of the game (src/loot.rs).

    python tools/item_names.py [C:\\Gravity\\RagnarokZero]

Reads the client's System\\iteminfo_enUS.lub itself (with lub.py from Documents\\roz-clientdata),
so new items of a patch come in when this runs again.
"""
import os
import sys

game = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
sys.path.insert(0, os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata"))
import lub  # noqa: E402

info = {}
lub.run(lub.load(os.path.join(game, "System", "iteminfo_enUS.lub")), info)
names = set()
for v in info["tbl_string"].values():
    name = (v.get("identifiedDisplayName") or "").strip()
    if name:
        names.add(name)
here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
path = os.path.join(here, "assets", "roz_items.txt")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    for n in sorted(names):
        f.write(n + "\n")
print(len(names), "Items nach", path)
