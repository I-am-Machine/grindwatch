"""Writes assets/roz_enchants.txt: the names of the enchantments of the RO Zero client (the
card-like items of the enchant ranges that are no cards: "Fighting Spirit Lv.4", "STR +3",
"Force: Storm Gust Lv.1"). The market keeps them with a piece when its item window shows them.

    python tools/enchants.py

Reads Documents\\roz-clientdata\\items_enUS.json (made by dump_items.py from the client).
"""
import json
import os

src = os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata", "items_enUS.json")
items = json.load(open(src, encoding="utf-8"))
ranges = [(4700, 4999), (29000, 29999), (310000, 311999)]
names = set()
for iid, v in items.items():
    name = (v.get("name") or "").strip()
    if name and not name.endswith("Card") and any(a <= int(iid) <= b for a, b in ranges):
        names.add(name)
here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
path = os.path.join(here, "assets", "roz_enchants.txt")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Enchantments of the Ragnarok Zero client (tools/enchants.py)\n")
    for n in sorted(names, key=str.lower):
        f.write(n + "\n")
print(len(names), "Enchants nach", path)
