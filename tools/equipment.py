r"""Writes assets/roz_equipment.txt: every item of the RO Zero client that is gear and so may
carry random options or enchants ("Type : Sword", "Armor", "Headgear", "Costume", ...), one
`name<TAB>type` per line. The market server stores a price of such an item only when the
tracker read its item window (see market_server), so no piece is listed with options unknown.

    python tools/equipment.py [C:\Gravity\RagnarokZero]

Reads the client's System\iteminfo_enUS.lub itself (with lub.py from Documents\roz-clientdata),
like tools/enchants.py.
"""
import os
import re
import sys

game = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
sys.path.insert(0, os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata"))
import lub  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import kurznamen  # noqa: E402  (the game's names, never this PC's short ones)

info = {}
lub.run(lub.load(kurznamen.iteminfo_path(game)), info)
# "Type :" values that are no gear: they never carry options or enchants.
NOT_GEAR = {"card", "arrow", "monster egg", "taming item", "pet equipment", "getporing", "bullet", "shell", "kunai", "shuriken", "cannon ball", "throwing weapon", "ammunition"}
rows = {}
for iid, v in info["tbl_string"].items():
    name = (v.get("identifiedDisplayName") or "").strip()
    if not name:
        continue
    desc = v.get("identifiedDescriptionName") or {}
    lines = desc.values() if isinstance(desc, dict) else [desc]
    for line in lines:
        text = re.sub(r"\^[0-9A-Fa-f]{6}", "", str(line)).strip()
        m = re.match(r"^Type\s*:\s*(.+)$", text)
        if not m:
            continue
        # The type up to the next field a glitchy text glues on ("Costume DEF : 0").
        kind = re.split(r"\s+(?:DEF|ATK|MATK|Position|Weight)\b", m.group(1))[0].strip()
        kind = re.sub(r"\s*\(.*\)$", "", kind)  # "Accessory (Right)"
        if kind.lower() in NOT_GEAR:
            break
        rows[name] = kind
        break
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets", "roz_equipment.txt")
with open(out, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Gear of the Ragnarok Zero client (tools/equipment.py): name, type\n")
    for name in sorted(rows):
        f.write(f"{name}\t{rows[name]}\n")
kinds = {}
for k in rows.values():
    kinds[k] = kinds.get(k, 0) + 1
print(len(rows), "gear items;", sorted(kinds.items(), key=lambda x: -x[1]))
