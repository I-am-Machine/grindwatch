"""Writes assets/roz_navi_maps.tsv from the Ragnarok Zero client: every map its navigation knows,
with its size in cells. The game's /navi command ("/navi prt_mk 152/87") takes a map by its code;
the market page offers it for the place a store was read at.

The client has two lists of the navigation's maps in data.grf (luafiles514/lua files/navigation):
navi_map.lub (`Navi_Map`: code, Korean name, type, width, height; 856 maps in the patch of
15.10.2026, the market's copies prt_mk_g1 and prt_mk_g2 among them) and one per language,
navi_map_enus.lub and the others alike (`Navi_Map_strings`: code and name; 432 maps, prt_mk but
not its copies). Only a map in both counts, with its size from navi_map.lub, except where the
server runs a copy instead (SERVER_COPIES): its market is prt_mk_g1, "/navi prt_mk ..." leads
nowhere there (the user, 23.10.2026).

    py tools/navi_maps.py [client folder]

Needs grfread.py (next to this file) and lub.py (a small Lua table reader, here or in
Documents/roz-clientdata).
"""
import os
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.expanduser(r"~\Documents\roz-clientdata"))
import grfread  # noqa: E402
import lub  # noqa: E402

client = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"

# Maps the server runs under a copy's code: the map of the English list -> the copy.
SERVER_COPIES = {"prt_mk": "prt_mk_g1"}


def table(name, key):
    """The Lua table `key` of the navigation file `name` (lub reads a file: through a temporary one)."""
    raw = grfread.read("data\\luafiles514\\lua files\\navigation\\%s.lub" % name, client)
    fd, path = tempfile.mkstemp(suffix=".lub")
    with os.fdopen(fd, "wb") as f:
        f.write(raw)
    try:
        env = {}
        lub.run(lub.load(path), env)
    finally:
        os.remove(path)
    return env[key].values()


sizes = {}
for v in table("navi_map", "Navi_Map"):
    code, width, height = v.get(1), v.get(4), v.get(5)
    # The table ends with an empty entry ("NULL", 0 x 0).
    if isinstance(code, str) and code.strip() and isinstance(width, int) and isinstance(height, int) and width > 0 and height > 0:
        sizes[code.strip()] = (width, height)
english = {v.get(1).strip() for v in table("navi_map_enus", "Navi_Map_strings") if isinstance(v.get(1), str)}
rows = {SERVER_COPIES.get(code, code): sizes[SERVER_COPIES.get(code, code)] for code in sizes if code in english}
assets = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
with open(os.path.join(assets, "roz_navi_maps.tsv"), "w", encoding="utf-8", newline="\n") as f:
    f.write("# Maps the Ragnarok Zero client's /navi knows (tools/navi_maps.py): code, width, height in cells\n")
    for code in sorted(rows):
        f.write("%s\t%d\t%d\n" % (code, *rows[code]))
print(len(rows), "Maps,", len(sizes), "in navi_map.lub,", len(english), "in navi_map_enus.lub")
