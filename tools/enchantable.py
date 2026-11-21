r"""Writes assets/roz_enchantable.txt: the gear the RO Zero client's enchant list lets an NPC
enchant (data\luafiles514\lua files\enchant\enchantlist_data.lub, every `AddTargetItem` and
`AddTargetItem_Duplicate` of it: the Taming Ring for the pets' eggs, the Poring Village
vegetables), one item name per line. Such a piece may carry an enchantment its item window
shows, so the market keeps its price only with the window read (see `gear::bare`).

    python tools/enchantable.py [C:\Gravity\RagnarokZero]

The list names items by their database names ("Z_Taiming_Ring"), which the client's
data\luafiles514\lua files\itemdbnametbl.lub turns into item numbers; System\iteminfo_enUS.lub
gives the names the client shows. Needs lub.py and grf.py from Documents\roz-clientdata.
"""
import os
import sys

game = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
sys.path.insert(0, os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata"))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lub  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import kurznamen  # noqa: E402  (the game's names, never this PC's short ones)
import grfread  # noqa: E402

LIST = r"data\luafiles514\lua files\enchant\enchantlist_data.lub"
NUMBERS = r"data\luafiles514\lua files\itemdbnametbl.lub"
TARGETS = {"AddTargetItem", "AddTargetItem_Duplicate"}
# Lua 5.1 opcodes read here.
LOADK, SELF, CALL = 1, 11, 28


def targets(func):
    """The string arguments of every `x:AddTargetItem(...)` call in a function and its inner ones."""
    k = [lub.dec(c, "utf-8") if isinstance(c, bytes) else c for c in func["k"]]
    found = []
    pending = None  # (register of the method, its string arguments so far)
    for ins in func["code"]:
        op, a = ins & 0x3F, (ins >> 6) & 0xFF
        c, bx = (ins >> 14) & 0x1FF, ins >> 14
        if op == SELF:
            name = k[c - 256] if c >= 256 else None
            pending = (a, []) if name in TARGETS else None
        elif op == LOADK and pending and a > pending[0] + 1:
            pending[1].append(k[bx])
        elif op == CALL and pending and a == pending[0]:
            found.extend(v for v in pending[1] if isinstance(v, str))
            pending = None
    for p in func["protos"]:
        found.extend(targets(p))
    return found


def grf_lub(name):
    """A .lub file of the GRF, loaded."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "scratch-" + name.split("\\")[-1])
    with open(path, "wb") as f:
        f.write(grfread.read(name, game))
    try:
        return lub.load(path)
    finally:
        os.remove(path)


resources = set(targets(grf_lub(LIST)))
numbers = {}
lub.run(grf_lub(NUMBERS), numbers)
ids = {r: (numbers.get("ItemDBNameTbl") or {}).get(r) for r in resources}
info = {}
lub.run(lub.load(kurznamen.iteminfo_path(game)), info)
names = set()
for r, iid in ids.items():
    name = ((info["tbl_string"].get(iid) or {}).get("identifiedDisplayName") or "").strip() if iid else ""
    if name:
        names.add(name)
    else:
        print("ohne Item:", r, iid)
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets", "roz_enchantable.txt")
with open(out, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Gear the client's enchant list lets an NPC enchant (tools/enchantable.py)\n")
    for n in sorted(names):
        f.write(n + "\n")
print(f"{len(names)} Items aus {len(resources)} Datenbanknamen: {sorted(names)}")
