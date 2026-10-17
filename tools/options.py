"""Writes assets/roz_options.tsv: the random options of the Ragnarok Zero client, as its item
windows show them under a piece ("MHP +%d", "Variable Casting Time -%d%%", "Enchant Armor with
Fire-Property"), in every language of the client: number, language, text ("%d" stands for the
number, "%%" for "%").

    python tools/options.py [C:\\Gravity\\RagnarokZero]

Reads data\\luafiles514\\lua files\\datainfo\\addrandomoptionnametable_<ll><cc>.lub out of the
client's data.grf (tools/grfread.py), the names of its numbers from enumvar.lub there, with lub.py
from Documents\\roz-clientdata, so the list follows the game's patches.
"""
import os
import sys
import tempfile

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
sys.path.insert(0, os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata"))
import grfread  # noqa: E402
import lub  # noqa: E402

game = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
folder = "data\\luafiles514\\lua files\\datainfo\\"
# The client's languages; English first (the market keeps the options in English).
LANGS = ["enus", "dede", "eses", "frfr", "idid", "trtr", "thth", "kokr", "zhcn"]


def load(name, env):
    data = grfread.read(folder + name, game)
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, name)
        with open(path, "wb") as f:
            f.write(data)
        lub.run(lub.load(path), env)


rows = []
for lang in LANGS:
    env = {}
    load("enumvar.lub", env)
    load(f"addrandomoptionnametable_{lang}.lub", env)
    for num, text in sorted((env.get("NameTable_VAR") or {}).items(), key=lambda kv: (not isinstance(kv[0], int), kv[0])):
        if not isinstance(num, int) or not isinstance(text, str):
            continue
        text = " ".join(text.split())
        if text and text != "END":
            rows.append((num, lang[:2], text))
path = os.path.join(here, "..", "assets", "roz_options.tsv")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    f.write("# Random options of the Ragnarok Zero client (tools/options.py): number, language, text (%d the number, %% a %)\n")
    for num, lang, text in rows:
        f.write(f"{num}\t{lang}\t{text}\n")
print(len(rows), "Optionen nach", os.path.normpath(path))
