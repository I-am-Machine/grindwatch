"""Writes assets/roz_item_icons.tsv: for every item name of the RO Zero client (English names, as
the market reads them) the resource name of its icon in the client's data.grf, as hex of the
cp949 bytes the GRF stores ("Gakkung Bow<TAB>b0a1c4c9..."). Grindwatch reads the icon itself at
run time from the player's own data.grf (see src/itemicons.rs); no picture is shipped.

    python tools/item_icons.py [C:\\Gravity\\RagnarokZero]

Needs lub.py and grf.py from Documents\\roz-clientdata (the readers of the client's files).
"""
import os
import sys

game = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
tools = os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata")
sys.path.insert(0, tools)
import grf  # noqa: E402
import lub  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import kurznamen  # noqa: E402  (the game's names, never this PC's short ones)

grf.PATH = os.path.join(game, "data.grf")
system = os.path.join(game, "System")
names = {}
lub.run(lub.load(kurznamen.iteminfo_path(os.path.dirname(system))), names)
data = {}
lub.run(lub.load(os.path.join(system, "itemInfo_data.lub")), data)
strings, table = names["tbl_string"], data.get("tbl_data") or {}

_, _, entries = grf.index()
prefix = "data\\texture\\유저인터페이스\\item\\"
out = {}
for iid in sorted(strings, key=lambda i: int(i)):
    name = (strings[iid].get("identifiedDisplayName") or "").strip()
    res = (table.get(iid) or table.get(int(iid)) or {}).get("identifiedResourceName")
    if not name or not res or name in out:
        continue
    if (prefix + res + ".bmp").lower() not in entries:
        continue
    out[name] = res.lower().encode("cp949").hex()

here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
path = os.path.join(here, "assets", "roz_item_icons.tsv")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    for name in sorted(out, key=str.lower):
        f.write(f"{name}\t{out[name]}\n")
print(len(out), "Icons nach", path)
