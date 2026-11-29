r"""Writes assets/roz_channels.tsv: the channel copies of the maps of Ragnarok Zero Global, from
the client's data\resnametable.txt (a channel copy is drawn with its map's files:
"alde_d04_b.gat#alde_dun04.gat#") and the map table (assets/roz_maps.tsv). The game's /navi takes
the channel's own code ("/navi alde_d04_b 243/192"), never the map's ("alde_dun04") for a
character on a channel (the user, 29.11.2026: "erkennt er die channels falsch das nav klappt
nicht").

    py tools/channels.py [C:\Gravity\RagnarokZero]

Run it again after a client patch, like tools/navi_maps.py.
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import grfread  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def main():
    game = sys.argv[1] if len(sys.argv) > 1 else r"C:\Gravity\RagnarokZero"
    codes = set()
    with open(os.path.join(ROOT, "assets", "roz_maps.tsv"), encoding="utf-8") as f:
        for line in f:
            if line.startswith("#") or not line.strip():
                continue
            codes.add(line.split("\t")[0].strip())
    table = grfread.read("data\\resnametable.txt", game).decode("cp949", "replace")
    of = {}
    for line in table.splitlines():
        parts = line.split("#")
        if len(parts) < 2:
            continue
        a, b = parts[0].strip().lower(), parts[1].strip().lower()
        m, n = re.fullmatch(r"([a-z0-9_]+)\.gat", a), re.fullmatch(r"([a-z0-9_]+)\.gat", b)
        if not (m and n) or m.group(1) == n.group(1):
            continue
        chan, base = m.group(1), n.group(1)
        # A channel copy ends in its letter; the map it copies is a map of the game.
        if chan in codes and base in codes and re.fullmatch(r".+_[a-z]", chan):
            of.setdefault(base, set()).add(chan)
    # Other copies are drawn with a map's files too: the tutorial's (tu_fild_a to _j) and single
    # event copies (b_maz_d03_z). The channels are the one group of codes that differ only in
    # their last letter, all of a, b, c, d, y, z.
    for base, chans in list(of.items()):
        groups = {}
        for c in chans:
            groups.setdefault(c[:-2], set()).add(c)
        good = [g for g in groups.values() if all(c[-1] in "abcdyz" for c in g)]
        if good:
            of[base] = max(good, key=lambda g: (len(g), sorted(g)))
        else:
            del of[base]
    out = os.path.join(ROOT, "assets", "roz_channels.tsv")
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("# Channel copies of the maps of Ragnarok Zero Global (tools/channels.py, from the client's\n")
        f.write("# resnametable.txt): map code, then its channel codes. /navi takes a channel's own code.\n")
        for base in sorted(of):
            f.write(base + "\t" + " ".join(sorted(of[base])) + "\n")
    print(len(of), "maps with channels ->", out)


if __name__ == "__main__":
    main()
