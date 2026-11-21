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
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import kurznamen  # noqa: E402  (the game's names, never this PC's short ones)

info = {}
lub.run(lub.load(kurznamen.iteminfo_path(game)), info)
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


# assets/roz_items_lang.tsv: every item's name in the client's other languages
# (System\iteminfo_deDE.lub, _esES, _frFR, _idID), where it differs from the English one and is
# written in Latin letters: a German client's store shows "Nordfeld-Bier" for Nordfeld Beer
# (17.10.2026). The market keeps items under their English names (src/loot.rs, foreign_item).
def latin(name):
    """Whether every letter of the name is a Latin one (ASCII, Latin-1, Latin Extended)."""
    return all(not c.isalpha() or ord(c) < 0x250 or 0x1E00 <= ord(c) < 0x1F00 for c in name)


system = os.path.join(game, "System")
english = {k: (v.get("identifiedDisplayName") or "").strip() for k, v in info["tbl_string"].items()}
other = set()
for f in sorted(os.listdir(system)):
    lang = f[len("iteminfo_"):-len(".lub")] if f.lower().startswith("iteminfo_") and f.endswith(".lub") else ""
    if len(lang) != 4 or lang == "enUS" or not lang[:2].islower() or not lang[2:].isupper():
        continue
    t = {}
    lub.run(lub.load(os.path.join(system, f)), t)
    for k, v in (t.get("tbl_string") or {}).items():
        name = " ".join(((v or {}).get("identifiedDisplayName") or "").split())
        en = english.get(k, "")
        if en and name and name != en and latin(name):
            other.add((en, lang[:2], name))
path = os.path.join(here, "assets", "roz_items_lang.tsv")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Item names of the Ragnarok Zero client in its other languages (tools/item_names.py): English name, language, name\n")
    for r in sorted(other):
        f.write("\t".join(r) + "\n")
print(len(other), "Namen in anderen Sprachen nach", path)


# assets/roz_item_ids.tsv: the client's item ids of every English name, for the market server's
# feed to other sites (src/partnerfeed.rs), which list items by id. A name can stand for several
# ids (Blade: 1107, 500085, 500099, the same weapon with other slots); all of them are listed,
# the smallest first.
ids = {}
for k, name in english.items():
    if name:
        ids.setdefault(name, []).append(int(k))
path = os.path.join(here, "assets", "roz_item_ids.tsv")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Item ids of the Ragnarok Zero client by English name (tools/item_names.py): name, ids (comma separated, smallest first)\n")
    for name in sorted(ids):
        f.write(name + "\t" + ",".join(str(i) for i in sorted(ids[name])) + "\n")
print(len(ids), "Namen mit Item-IDs nach", path)
