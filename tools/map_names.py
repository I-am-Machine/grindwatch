"""Writes assets/roz_maps.tsv from the Ragnarok Zero client: every map's code, its English name
as the game shows it (System/mapInfo_enUS.lub, `displayName`) and its kind (System/mapInfo_data.lub,
`backgroundBmp`: village, field, dungeon, siege, ...).

Also writes assets/roz_maps_lang.tsv: the name of every map in the client's other languages
(System/mapInfo_deDE.lub, _frFR, _esES, _trTR, ...), where it differs from the English one and is
written in Latin letters (the OCR reads no other script): a German client shows "Sograt-Wüste"
for Sograt Desert under the minimap.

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
english = {}
rows = []
for code, v in names.get("mapTbl_string", {}).items():
    name = ((v or {}).get("displayName") or "").strip()
    if not name:
        continue
    kind = (kinds.get(code) or "").split("_")[0]
    english[code] = name
    rows.append((code.removesuffix(".rsw"), name, kind))
assets = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
with open(os.path.join(assets, "roz_maps.tsv"), "w", encoding="utf-8", newline="\n") as f:
    f.write("# Maps of the Ragnarok Zero client (tools/map_names.py): code, English name, kind\n")
    for r in sorted(rows):
        f.write("\t".join(r) + "\n")
print(len(rows), "maps")


def latin(name):
    """Whether every letter of the name is a Latin one (ASCII, Latin-1, Latin Extended)."""
    return all(not c.isalpha() or ord(c) < 0x250 or 0x1E00 <= ord(c) < 0x1F00 for c in name)


other = []
for f in sorted(os.listdir(system)):
    lang = f.removeprefix("mapInfo_").removesuffix(".lub")
    # mapInfo_<ll><CC>.lub: one per language of the client.
    if not (f.startswith("mapInfo_") and f.endswith(".lub") and len(lang) == 4 and lang != "enUS"):
        continue
    t = {}
    lub.run(lub.load(os.path.join(system, f)), t)
    for code, v in (t.get("mapTbl_string") or {}).items():
        name = " ".join(((v or {}).get("displayName") or "").split())
        if code in english and name and name != english[code] and latin(name):
            other.append((code.removesuffix(".rsw"), lang[:2], name))
with open(os.path.join(assets, "roz_maps_lang.tsv"), "w", encoding="utf-8", newline="\n") as f:
    f.write("# Map names of the Ragnarok Zero client in its other languages (tools/map_names.py): code, language, name\n")
    for r in sorted(set(other)):
        f.write("\t".join(r) + "\n")
print(len(set(other)), "names in other languages")
