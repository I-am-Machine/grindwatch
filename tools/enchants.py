"""Writes assets/roz_enchants.txt: the names of the enchantments of the RO Zero client (the
card-like items of the enchant ranges that are no cards: "Fighting Spirit Lv.4", "STR +3",
"Force: Storm Gust Lv.1"; every other item that only describes a bonus, with no "Type :"
and no "Weight :" in its text, like the eggs of the Taming Ring "Isis Egg Lv.2" or footprint
effects; and the costume enchant stones, "AGI Stone (Upper)" in a costume's 4th slot). The
market keeps them with a piece when its item window shows them,
and the piece card tells them from random options by this list.

    python tools/enchants.py [C:\\Gravity\\RagnarokZero]

Reads the client's System\\iteminfo_enUS.lub itself (with lub.py from Documents\\roz-clientdata),
so the list follows the game's patches (2026-10-08: "HP +100" became "MHP +100").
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
data = {}
lub.run(lub.load(os.path.join(game, "System", "itemInfo_data.lub")), data)
table = data.get("tbl_data") or {}
ranges = [(4700, 4999), (29000, 29999), (310000, 311999)]
# Not enchantments although their text has no Type or Weight: boxes, buffs, test items.
NOT_ENCHANT = re.compile(r"\bbox\b|\bbuff\b|^naqsi$|^angra manyu$|^ahura mazdah$|^asha vahishta$", re.I)
# What a costume enchant stone's text says it goes into ("Grants the following effect to the
# costume Upper slot.", "when slotted into a Middle costume").
COSTUME_SLOT = re.compile(r"costume\s+(upper|middle|lower|garment)\s+slot|slotted into an?\s+(upper|middle|lower|garment)\s+costume", re.I)
names = set()
for iid, v in info["tbl_string"].items():
    name = (v.get("identifiedDisplayName") or "").strip()
    if not name or name.endswith("Card") or NOT_ENCHANT.search(name):
        continue
    if any(a <= int(iid) <= b for a, b in ranges):
        names.add(name)
        continue
    desc = v.get("identifiedDescriptionName") or {}
    lines = desc.values() if isinstance(desc, dict) else [desc]
    text = " ".join(re.sub(r"\^[0-9A-Fa-f]{6}", "", str(x)) for x in lines)
    d = table.get(iid) or table.get(int(iid)) or {}
    # The costume enchant stones of the Costume Enchant Master ("AGI Stone (Upper)", "Variable
    # Casting Stone (Garment)"): their text has a weight, but they go into a costume's 4th slot.
    if COSTUME_SLOT.search(text) and not re.search(r"Type\s*:", text):
        names.add(name)
        continue
    if (
        text.strip()
        and not re.search(r"Type\s*:|Weight\s*:", text)
        and not d.get("ClassNum")
        and not d.get("costume")
        and not d.get("slotCount")
        and len(text) < 200
        and not NOT_ENCHANT.search(name)
    ):
        names.add(name)
here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
path = os.path.join(here, "assets", "roz_enchants.txt")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Enchantments of the Ragnarok Zero client (tools/enchants.py)\n")
    for n in sorted(names, key=str.lower):
        f.write(n + "\n")
print(len(names), "Enchants nach", path)
