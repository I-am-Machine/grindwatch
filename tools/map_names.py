"""Writes assets/roz_maps.tsv from the Ragnarok Zero client: every map's code, its English name
as the game shows it (System/mapInfo_enUS.lub, `displayName`) and its kind (System/mapInfo_data.lub,
`backgroundBmp`: village, field, dungeon, siege, ...).

    py tools/map_names.py [client folder]

Needs lub.py (a small Lua table reader) next to this file or in Documents/roz-clientdata.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.expanduser(r"~\Documents\roz-clientdata"))
import lub  # noqa: E402

client = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
system = os.path.join(client, "System")
names, data = {}, {}
lub.run(lub.load(os.path.join(system, "mapInfo_enUS.lub")), names)
lub.run(lub.load(os.path.join(system, "mapInfo_data.lub")), data)
kinds = {code: (v or {}).get("backgroundBmp", "") for code, v in data.get("mapTbl_data", {}).items()}
rows = []
for code, v in names.get("mapTbl_string", {}).items():
    name = ((v or {}).get("displayName") or "").strip()
    if not name:
        continue
    kind = (kinds.get(code) or "").split("_")[0]
    rows.append((code.removesuffix(".rsw"), name, kind))
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets", "roz_maps.tsv")
with open(out, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Maps of the Ragnarok Zero client (tools/map_names.py): code, English name, kind\n")
    for r in sorted(rows):
        f.write("\t".join(r) + "\n")
print(len(rows), "maps")
