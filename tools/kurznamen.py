r"""Short item names in the RO Zero client on this PC: the game draws every letter of a name
through Windows each picture (see the memory note on the text lag), so stores full of long names
cost frame rate. This writes the client's own files with short names:

- `System\iteminfo_enUS.lub` (Lua 5.1 bytecode, the English names of every item): each
  identified and unidentified name gets a short one ("[Costume] Black Witch Hat with Earflaps
  (Bound)" -> "C-BlacWitcHatEarf(B)"), unique among all names (see `shorten_all`). Can be written
  while clients run; a client takes it at its next start.
- `data\msgstringtable_ml.csv` in `data.grf`, English column: the star crumbs of forged weapons
  "Very Strong", "Very Very Strong", "Very Very Very Strong" -> "VS ", "VVS ", "VVVS ". The game
  holds data.grf locked while any client runs; the tool then waits (`--warten`) or leaves it for
  the next run.

Before anything is written the originals are kept in `%APPDATA%\Grindwatch\kurznamen\`, and
`kurznamen.tsv` there tells the tracker on this PC which short name is which item (the market and
the loot reader still send the game's full names). `--zurueck` puts the originals back.

    python tools/kurznamen.py                    preview only: kurznamen-vorschau.tsv, nothing written
    python tools/kurznamen.py --anwenden         shorten (data.grf too, if no client runs)
    python tools/kurznamen.py --anwenden --warten   ... and wait until data.grf is free
    python tools/kurznamen.py --zurueck          originals back (data.grf only if no client runs)
    [--spiel C:\Gravity\RagnarokZero]

A client patch writes the game's files anew (full names again): run `--anwenden` once more.
Grindwatch's market page does the same with a button (src/kurznamen_spiel.rs, same files and
state, `voll-lassen.txt` there for names that keep their full name); either may undo the other.
The other tools that read the client's item names (item_names.py and its kin) read the kept
original through `iteminfo_path`, never the short names.
"""
import argparse
import base64
import hashlib
import json
import os
import re
import struct
import sys
import time
import zlib

GAME = r"C:\Gravity\RagnarokZero"
ITEMINFO = os.path.join("System", "iteminfo_enUS.lub")
MSGTABLE = "data\\msgstringtable_ml.csv"
NAME_KEYS = (b"identifiedDisplayName", b"unidentifiedDisplayName")
# Star crumbs of a forged weapon (msgstringtable_ml.csv, column 2 = English): key, full, short.
# The client glues the maker's name to them ("Very Very Very StrongBonkjisSaber"); the short form
# ends in a space, which no character name starts with, so the tracker can tell them apart.
STARS = [("MSI_ONE_STARPIECE", "Very Strong", "VS "), ("MSI_TWO_STARPIECE", "Very Very Strong", "VVS "), ("MSI_THREE_STARPIECE", "Very Very Very Strong", "VVVS ")]
EN_COLUMN = 2


def data_dir():
    home = os.environ.get("GRINDWATCH_HOME")
    if home:
        return home
    return os.path.join(os.environ["APPDATA"], "Grindwatch")


def keep_dir():
    return os.path.join(data_dir(), "kurznamen")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def key(name):
    """As the tracker keys names (src/loot.rs `key`): lower-case letters and digits only."""
    return "".join(c.lower() for c in name if c.isalnum())


# ---------------------------------------------------------------------------------------------
# Lua 5.1 bytecode, read and written back byte for byte (the client's .lub files: 32-bit size_t,
# little endian, 8-byte numbers). No checksums or offsets: strings carry their length, so a name
# may get shorter.

HEADER = b"\x1bLuaQ\x00\x01\x04\x04\x04\x08\x00"


class Chunk:
    def __init__(self, data):
        self.d = data
        self.p = 0

    def take(self, n):
        v = self.d[self.p:self.p + n]
        if len(v) != n:
            raise ValueError("lub ends early")
        self.p += n
        return v

    def int(self):
        return struct.unpack("<i", self.take(4))[0]

    def string(self):
        n = struct.unpack("<I", self.take(4))[0]
        if n == 0:
            return None
        s = self.take(n)
        if s[-1:] != b"\0":
            raise ValueError("lub string without its end")
        return s[:-1]


def read_function(c):
    f = {"source": c.string(), "lines": (c.int(), c.int()), "head": c.take(4)}
    n = c.int()
    f["code"] = list(struct.unpack("<%dI" % n, c.take(4 * n)))
    consts = []
    for _ in range(c.int()):
        t = c.take(1)[0]
        if t == 0:
            consts.append((0, None))
        elif t == 1:
            consts.append((1, c.take(1)))
        elif t == 3:
            consts.append((3, c.take(8)))
        elif t == 4:
            consts.append((4, c.string()))
        else:
            raise ValueError("lub constant of type %d" % t)
    f["k"] = consts
    f["protos"] = [read_function(c) for _ in range(c.int())]
    n = c.int()
    f["lineinfo"] = c.take(4 * n)
    f["nlines"] = n
    f["locvars"] = [(c.string(), c.int(), c.int()) for _ in range(c.int())]
    f["upvalues"] = [c.string() for _ in range(c.int())]
    return f


def put_string(out, s):
    if s is None:
        out.append(struct.pack("<I", 0))
    else:
        out.append(struct.pack("<I", len(s) + 1) + s + b"\0")


def write_function(f, out):
    put_string(out, f["source"])
    out.append(struct.pack("<ii", *f["lines"]) + f["head"])
    out.append(struct.pack("<i", len(f["code"])) + struct.pack("<%dI" % len(f["code"]), *f["code"]))
    out.append(struct.pack("<i", len(f["k"])))
    for t, v in f["k"]:
        out.append(bytes([t]))
        if t == 4:
            put_string(out, v)
        elif v is not None:
            out.append(v)
    out.append(struct.pack("<i", len(f["protos"])))
    for p in f["protos"]:
        write_function(p, out)
    out.append(struct.pack("<i", f["nlines"]) + f["lineinfo"])
    out.append(struct.pack("<i", len(f["locvars"])))
    for name, a, b in f["locvars"]:
        put_string(out, name)
        out.append(struct.pack("<ii", a, b))
    out.append(struct.pack("<i", len(f["upvalues"])))
    for u in f["upvalues"]:
        put_string(out, u)


def load_lub(data):
    if data[:12] != HEADER:
        raise ValueError("no Lua 5.1 file of the client's kind")
    c = Chunk(data)
    c.p = 12
    f = read_function(c)
    if c.p != len(data):
        raise ValueError("lub has %d bytes after its function" % (len(data) - c.p))
    return f


def dump_lub(f):
    out = [HEADER]
    write_function(f, out)
    return b"".join(out)


# Lua 5.1 opcodes this needs: which read a constant (Bx or RK operands) and which write R(A).
LOADK, GETGLOBAL, GETTABLE, SETGLOBAL, SETTABLE, NEWTABLE, SETLIST, RETURN = 1, 5, 6, 7, 9, 10, 34, 30
RK_B = {9, 12, 13, 14, 15, 16, 17, 23, 24, 25}
RK_C = {6, 9, 11, 12, 13, 14, 15, 16, 17, 23, 24, 25}
STRAIGHT = {0, LOADK, GETGLOBAL, GETTABLE, SETGLOBAL, SETTABLE, NEWTABLE, SETLIST, RETURN}


def name_uses(f):
    """The display names a function sets: per constant index, the instructions that set a name
    from it ("loadk" pc or "rk" pc), and how often the constant is used in all. Only for straight
    table-building code (the item table); anything else raises."""
    K = f["k"]
    keys = {i for i, (t, v) in enumerate(K) if t == 4 and v in NAME_KEYS}
    used = {}
    names = {}
    if not keys:
        return names, used
    loaded = {}  # register -> pc of the LOADK that put a constant there
    code = f["code"]
    pc = 0
    while pc < len(code):
        ins = code[pc]
        op, A, C, B, Bx = ins & 0x3F, (ins >> 6) & 0xFF, (ins >> 14) & 0x1FF, (ins >> 23) & 0x1FF, ins >> 14
        if op not in STRAIGHT:
            raise ValueError("item table with opcode %d at %d: not plain table code" % (op, pc))
        if op in (LOADK, GETGLOBAL, SETGLOBAL):
            used[Bx] = used.get(Bx, 0) + 1
        for x, ops in ((B, RK_B), (C, RK_C)):
            if op in ops and x >= 256:
                used[x - 256] = used.get(x - 256, 0) + 1
        if op == SETTABLE and B >= 256 and (B - 256) in keys:
            if C >= 256:
                names.setdefault(C - 256, []).append(("rk", pc))
            elif C in loaded:
                k = code[loaded[C]] >> 14
                names.setdefault(k, []).append(("loadk", loaded[C]))
        # What the instruction writes into R(A).
        if op == LOADK:
            loaded[A] = pc
        elif op in (0, GETGLOBAL, GETTABLE, NEWTABLE):
            loaded.pop(A, None)
        if op == SETLIST and C == 0:
            pc += 1  # the next word is SETLIST's count, no instruction
        pc += 1
    return names, used


def rename(f, short):
    """Puts `short[name]` in place of every display name of the function tree `f` (in place).
    A constant used for names only is changed where it is; one also used otherwise (a name that
    is a line of some item's description too) gets a new constant for the names. Returns
    (names changed, constants added)."""
    changed = added = 0
    for p in f["protos"]:
        c, a = rename(p, short)
        changed += c
        added += a
    names, used = name_uses(f)
    K = f["k"]
    fresh = {}
    for k, sites in names.items():
        t, old = K[k]
        new = short.get(old)
        if t != 4 or new is None or new == old:
            continue
        if used.get(k, 0) == len(sites):
            K[k] = (4, new)
            changed += len(sites)
            continue
        for kind, pc in sites:
            if kind != "loadk":
                raise ValueError("name %r is shared and set directly at %d" % (old, pc))
            if new not in fresh:
                fresh[new] = len(K)
                K.append((4, new))
                added += 1
            j = fresh[new]
            if j > 0x3FFFF:
                raise ValueError("too many constants")
            f["code"][pc] = (f["code"][pc] & 0x3FFF) | (j << 14)
            changed += 1
    return changed, added


def item_table(data):
    """`tbl_string` of a client item file, as the client's own loader sees it (lub.py evaluates
    the bytecode): {id: {field: value}}."""
    sys.path.insert(0, os.path.join(os.path.expanduser("~"), "Documents", "roz-clientdata"))
    import lub  # noqa: E402
    import tempfile
    fd, tmp = tempfile.mkstemp(suffix=".lub")
    try:
        with os.fdopen(fd, "wb") as w:
            w.write(data)
        g = {}
        lub.run(lub.load(tmp), g, enc="utf-8")
        return g.get("tbl_string") or {}
    finally:
        os.unlink(tmp)


def display_names(table):
    out = set()
    for v in table.values():
        for f in ("identifiedDisplayName", "unidentifiedDisplayName"):
            n = v.get(f)
            if isinstance(n, str) and n.strip():
                out.add(n)
    return out


# ---------------------------------------------------------------------------------------------
# The short names

TAGS = {"Costume": "C", "Event": "E", "GetPoring": "GP"}
# Words written shorter than the general rule would: the ones the game uses most, each in a form
# players know or read at once (the user, 22.11.2026: "so kürzen, dass man es versteht").
WORDS = {
    "potion": "Pot", "yggdrasil": "Ygg", "refinement": "Ref", "package": "Pkg", "subjugation": "Subj",
    "enchantment": "Ench", "enchant": "Ench", "garment": "Garm", "weapon": "Wpn", "accessory": "Acc",
    "guarantee": "Guar", "achievement": "Achv", "celebration": "Celeb", "selection": "Sel",
    "advanced": "Adv", "premium": "Prem", "special": "Spec", "standard": "Std", "deluxe": "Dlx",
    "fragment": "Frag", "scroll": "Scrl", "costume": "Cos", "bound": "B", "middle": "Mid",
    "lower": "Low", "upper": "Up", "level": "Lv", "reward": "Rwd", "guild": "Gld", "device": "Dev",
    "black": "Blak", "white": "Whte", "green": "Gren", "yellow": "Yelo", "brown": "Brwn",
    "purple": "Purp", "golden": "Gold", "silver": "Silv", "essence": "Ess", "ticket": "Tkt",
    "knight": "Knght",
    "armor": "Armr", "battle": "Btl", "token": "Tok", "grade": "Gr", "event": "Evt", "first": "1st",
    "second": "2nd", "third": "3rd", "resist": "Res", "blessing": "Bless", "drooping": "Droop",
    "account": "Acct", "tolerance": "Tol", "footprint": "Foot", "coupon": "Cpn", "master": "Mstr",
    "exchange": "Exch", "stone": "Ston", "arrow": "Arw", "shoulder": "Shlder", "elemental": "Elem",
    "converter": "Conv", "experience": "Exp", "attack": "Atk", "defense": "Def", "magical": "Mag",
}
# The last word "Card" of a card ("Hydra Card" -> "HydraC", as players write "Hydra C"); "Day"
# or "Days" after a number ("7 Days" -> "7D").
CARD = ("card", "C")
DAYS = ("day", "days")
FILLERS = {"of", "the", "with", "and", "in", "a", "an", "for", "to", "on", "from"}
TOKEN = re.compile(r"[^\W\d_](?:[^\W\d_]|['’])*|\d+(?:[.,]\d+)*[^\W_]*|\S")
# How far each level shortens: (letters a long word keeps, drop fillers, words glued).
LEVELS = [(4, True, True), (6, False, True), (None, False, False)]


def short_word(w, keep):
    base = re.sub(r"['’]s$", "", w)
    base = base.replace("'", "").replace("’", "")
    if not base:
        return ""
    if base.isupper() and len(base) <= 4:
        return base
    hit = WORDS.get(base.lower())
    if hit is not None:
        return hit
    if len(base) > 5:
        base = base[:keep]
    return base[0].upper() + base[1:]


def short_body(text, level):
    keep, drop, _ = LEVELS[level]
    out = []
    tokens = TOKEN.findall(text)
    last_word = max((i for i, t in enumerate(tokens) if t[0].isalpha()), default=-1)
    for i, t in enumerate(tokens):
        if t[0].isalpha():
            if drop and t in FILLERS:
                continue
            if i == last_word and i > 0 and t.lower() == CARD[0]:
                out.append(("w", CARD[1]))
            elif t.lower() in DAYS and out and out[-1][0] == "n":
                out.append(("w", "D"))
            else:
                out.append(("w", short_word(t, keep)))
        elif t[0].isdigit():
            out.append(("n", t))
        else:
            out.append(("s", t))
    s = ""
    prev = None
    for kind, t in out:
        if not t:
            continue
        # Two numbers keep a space between them ("10 20"), else everything is glued.
        if prev == "n" and kind == "n":
            s += " "
        s += t
        prev = kind
    return s


def short_tag(tag):
    if tag in TAGS:
        return TAGS[tag] + "-"
    words = [w for w in re.findall(r"[^\W_]+", tag)]
    if len(words) > 1:
        return "".join(w[0].upper() for w in words) + "-"
    return words[0][:4] + "-" if words else ""


def short_name(name, level):
    """`name` shortened at `level` (0 shortest; past the last level: the name itself)."""
    if level >= len(LEVELS):
        return name
    text = name.strip()
    tag = ""
    m = re.match(r"\[([^\]]+)\]\s*", text)
    if m:
        tag, text = short_tag(m.group(1)), text[m.end():]
    if not LEVELS[level][2]:
        # Last level: the game's words, only the tag and "(Bound)" shorter.
        body = text.replace("(Bound)", "(B)")
        return (tag + body).strip() if tag else body
    # A group in brackets ("(Bound)", "(Mid Grade)") is shortened on its own.
    parts = re.split(r"(\([^)]*\))", text)
    body = ""
    for part in parts:
        if part.startswith("(") and part.endswith(")"):
            body += "(" + short_body(part[1:-1], level) + ")"
        else:
            body += short_body(part, level)
    return tag + body


def letters(s):
    return sum(c.isalnum() for c in s)


def keep_full():
    """The keys of the names that keep their full name: `voll-lassen.txt` in the keep folder, a
    game name a line ("#" a remark). Grindwatch's button reads the same file."""
    try:
        with open(os.path.join(keep_dir(), "voll-lassen.txt"), encoding="utf-8-sig") as r:
            return {key(l.strip()) for l in r if l.strip() and not l.strip().startswith("#")}
    except OSError:
        return set()


def shorten_all(names, keep=frozenset()):
    """A short name for each of `names`, as {name: short}; a name kept as it is maps to itself,
    so does each whose key is in `keep`.
    Two names the tracker keys alike are one item to it (`key`), so one short name serves both.
    A short name is never what the tracker keys another item as, nor another item's short
    name, and has four letters or digits at least: a name whose short form would clash takes the
    next longer level (LEVELS), at last its own name."""
    groups = {}
    for n in names:
        groups.setdefault(key(n), []).append(n)
    level = {n: len(LEVELS) if key(n) in keep else 0 for n in names}
    while True:
        short = {n: short_name(n, level[n]) for n in names}
        by_key = {}
        for n, s in short.items():
            by_key.setdefault(key(s), set()).add(key(n))
        bump = set()
        for n, s in short.items():
            ks = key(s)
            if level[n] >= len(LEVELS):
                continue
            # Shares its key with another item's short name or full name, or too short to tell.
            other_item = (by_key[ks] - {key(n)}) or (ks in groups and ks != key(n))
            if other_item or letters(s) < min(4, letters(n)) or not ks:
                bump.add(n)
        if not bump:
            return short
        for n in bump:
            level[n] += 1


# ---------------------------------------------------------------------------------------------
# data.grf (version 0x300 "Event Horizon", as this client has it): one file replaced by
# appending its new contents and a new file table at the end and pointing the header at the
# table. Nothing that was there is overwritten except the table's 8-byte offset in the header.

def grf_read_table(f):
    f.seek(0)
    h = f.read(46)
    if h[:13] != b"Event Horizon" or struct.unpack_from("<I", h, 42)[0] != 0x300:
        raise ValueError("data.grf of another version")
    toff = struct.unpack_from("<Q", h, 30)[0]
    f.seek(46 + toff)
    pre = f.read(4)
    csize, usize = struct.unpack("<II", f.read(8))
    tbl = zlib.decompress(f.read(csize))
    if len(tbl) != usize:
        raise ValueError("file table of data.grf unreadable")
    entries = []
    p = 0
    while p < len(tbl):
        e = tbl.index(b"\0", p)
        name = tbl[p:e]
        cs, cas, us, fl, off = struct.unpack_from("<IIIBQ", tbl, e + 1)
        entries.append([name, cs, cas, us, fl, off])
        p = e + 1 + 21
    return toff, pre, entries


def grf_find(entries, name):
    want = name.lower().encode("cp949")
    for e in entries:
        if e[0].lower() == want:
            return e
    raise KeyError(name)


def grf_get(f, entries, name):
    e = grf_find(entries, name)
    cs, cas, us, fl, off = e[1:]
    if fl & 6 or not fl & 1:
        raise ValueError("%s is scrambled in data.grf" % name)
    f.seek(46 + off)
    return zlib.decompress(f.read(cas)[:cs])


def grf_put(f, old_toff, entries, pre, name, content):
    """Replaces `name` in the open (r+b) data.grf `f` with `content`, then reads the table and
    the file back; anything amiss puts the header back on the old table (`old_toff`) and raises."""
    e = grf_find(entries, name)
    f.seek(0, 2)
    end = f.tell()
    packed = zlib.compress(content, 9)
    f.write(packed)
    e[1:] = [len(packed), len(packed), len(content), 1, end - 46]
    tbl = b"".join(n + b"\0" + struct.pack("<IIIBQ", *rest) for n, *rest in entries)
    ctbl = zlib.compress(tbl, 6)
    toff = end + len(packed) - 46
    f.write(pre + struct.pack("<II", len(ctbl), len(tbl)) + ctbl)
    f.flush()
    os.fsync(f.fileno())
    # Only now the header points at the new table: stopped before this, the file is as it was.
    f.seek(30)
    f.write(struct.pack("<Q", toff))
    f.flush()
    os.fsync(f.fileno())
    try:
        _, _, back = grf_read_table(f)
        ok = len(back) == len(entries) and grf_get(f, back, name) == content
    except Exception:
        ok = False
    if not ok:
        f.seek(30)
        f.write(struct.pack("<Q", old_toff))
        f.flush()
        os.fsync(f.fileno())
        raise ValueError("data.grf nach dem Schreiben nicht wie gewollt: alte Tabelle zurück")


def open_grf(game):
    """data.grf for writing, or None while the game (a client, the patcher) holds it."""
    try:
        return open(os.path.join(game, "data.grf"), "r+b")
    except PermissionError:
        return None


def with_stars(csv, short):
    """msgstringtable_ml.csv with the English star crumbs short (`short`) or full."""
    lines = csv.split(b"\n")
    done = 0
    for i, l in enumerate(lines):
        cr = l.endswith(b"\r")
        fields = (l[:-1] if cr else l).split(b",")
        try:
            k = base64.b64decode(fields[0]).decode()
        except Exception:
            continue
        for skey, full, sh in STARS:
            if k == skey and len(fields) > EN_COLUMN:
                fields[EN_COLUMN] = base64.b64encode((sh if short else full).encode())
                lines[i] = b",".join(fields) + (b"\r" if cr else b"")
                done += 1
    if done != len(STARS):
        raise ValueError("star crumb texts not found in msgstringtable_ml.csv (%d)" % done)
    return b"\n".join(lines)


def stars_now(csv):
    """The English star crumb texts the table holds, by key."""
    out = {}
    for l in csv.split(b"\n"):
        fields = l.rstrip(b"\r").split(b",")
        try:
            k = base64.b64decode(fields[0]).decode()
        except Exception:
            continue
        if any(k == s[0] for s in STARS):
            out[k] = base64.b64decode(fields[EN_COLUMN]).decode()
    return out


# ---------------------------------------------------------------------------------------------
# State: what was kept and written, in %APPDATA%\Grindwatch\kurznamen\zustand.json

def load_state():
    try:
        with open(os.path.join(keep_dir(), "zustand.json"), encoding="utf-8") as r:
            return json.load(r)
    except (OSError, ValueError):
        return {}


def save_state(st):
    os.makedirs(keep_dir(), exist_ok=True)
    tmp = os.path.join(keep_dir(), "zustand.json.tmp")
    with open(tmp, "w", encoding="utf-8") as w:
        json.dump(st, w, indent=1, ensure_ascii=False)
    os.replace(tmp, os.path.join(keep_dir(), "zustand.json"))


def write_atomic(path, data):
    tmp = path + ".kurznamen-tmp"
    with open(tmp, "wb") as w:
        w.write(data)
    os.replace(tmp, path)


def iteminfo_path(game=GAME):
    """The client's English item file with the game's own names: the kept original while the
    client holds the short names of this tool, else the client's file. For the tools that make
    the tracker's item lists (item_names.py and its kin): a short name must never get into them."""
    live = os.path.join(game, ITEMINFO)
    st = load_state()
    kept = os.path.join(keep_dir(), "iteminfo_enUS.lub")
    try:
        with open(live, "rb") as r:
            now = sha(r.read())
    except OSError:
        return live
    if st.get("iteminfo_short") == now and os.path.isfile(kept):
        return kept
    return live


def write_mapping(short):
    """kurznamen.tsv for the tracker: short name, tab, the game's name; star crumbs too."""
    os.makedirs(keep_dir(), exist_ok=True)
    lines = ["# Kurznamen dieses PCs (tools/kurznamen.py): Kurzname, Tab, Name des Spiels"]
    for full, s in sorted(short.items(), key=lambda x: x[0].lower()):
        if s != full:
            lines.append("%s\t%s" % (s, full))
    write_atomic(os.path.join(keep_dir(), "kurznamen.tsv"), ("\n".join(lines) + "\n").encode("utf-8"))


def drop_mapping():
    try:
        os.remove(os.path.join(keep_dir(), "kurznamen.tsv"))
    except FileNotFoundError:
        pass


# ---------------------------------------------------------------------------------------------

def looks_short(data):
    """Whether a client item file holds short names (of this tool, its state lost): the game's
    has some thousand "[Costume]" names, a short one none."""
    return data.count(b"[Costume]") < 50


def shortened_lub(original):
    """(short bytecode, {name: short}, names changed) for the client's original item file, checked:
    read back, every item is as before but its two display names."""
    if looks_short(original):
        raise ValueError("iteminfo_enUS.lub hat schon kurze Namen und kein Original ist da")
    before = item_table(original)
    names = display_names(before)
    short = shorten_all(names, keep_full())
    f = load_lub(original)
    if dump_lub(f) != original:
        raise ValueError("lub not written back byte for byte, nothing changed")
    by_bytes = {n.encode("utf-8"): s.encode("utf-8") for n, s in short.items() if s != n}
    changed, added = rename(f, by_bytes)
    new = dump_lub(f)
    after = item_table(new)
    if set(before) != set(after):
        raise ValueError("item ids differ after shortening")
    for i, v in before.items():
        w = after[i]
        for fld in set(v) | set(w):
            want = v.get(fld)
            if fld in ("identifiedDisplayName", "unidentifiedDisplayName") and isinstance(want, str) and want.strip():
                want = short[want]
            if w.get(fld) != want:
                raise ValueError("item %s field %s: %r instead of %r" % (i, fld, w.get(fld), want))
    return new, short, changed, added


def preview(game, out):
    with open(os.path.join(game, ITEMINFO), "rb") as r:
        live = r.read()
    original = live
    st = load_state()
    if st.get("iteminfo_short") == sha(live):
        with open(os.path.join(keep_dir(), "iteminfo_enUS.lub"), "rb") as r:
            original = r.read()
    new, short, changed, added = shortened_lub(original)
    with open(out, "w", encoding="utf-8-sig", newline="\n") as w:
        w.write("Name im Spiel\tKurzname\n")
        for n in sorted(short, key=str.lower):
            w.write("%s\t%s\n" % (n, short[n]))
    total = sum(len(n) for n in short)
    after = sum(len(s) for s in short.values())
    kept = sum(1 for n, s in short.items() if n == s)
    print("%d Namen: %d Zeichen -> %d (%.0f %%), %d bleiben wie sie sind" % (len(short), total, after, 100.0 * after / total, kept))
    print("Vorschau:", out)
    return new, short, original


def apply_grf(game, short, wait):
    """The star crumbs in data.grf; True when done (or already so)."""
    told = False
    while True:
        f = open_grf(game)
        if f is not None:
            break
        if wait and not told:
            print("Warte auf data.grf: die Sterne werden gekürzt, sobald alle Clients zu sind ...", flush=True)
            told = True
        if not wait:
            print("data.grf ist gesperrt (ein Client oder der Patcher läuft): die Sterne bleiben ausgeschrieben.")
            print("Wenn alle Clients zu sind: python tools/kurznamen.py --anwenden  (oder mit --warten vorher starten)")
            return False
        time.sleep(3)
    with f:
        toff, pre, entries = grf_read_table(f)
        csv = grf_get(f, entries, MSGTABLE)
        now = stars_now(csv)
        if all(now.get(k) == (s if short else full) for k, full, s in STARS):
            print("data.grf: Sterne schon", "kurz" if short else "ausgeschrieben")
            return True
        st = load_state()
        if short:
            if all(now.get(k) == full for k, full, _ in STARS):
                os.makedirs(keep_dir(), exist_ok=True)
                write_atomic(os.path.join(keep_dir(), "msgstringtable_ml.csv"), csv)
                st["grf_tabelle_vorher"] = toff
            new = with_stars(csv, True)
        else:
            new = with_stars(csv, False)
        grf_put(f, toff, entries, pre, MSGTABLE, new)
        st["grf_short"] = short
        save_state(st)
    print("data.grf: Sterne jetzt", "VS / VVS / VVVS" if short else "wieder ausgeschrieben")
    return True


def main():
    ap = argparse.ArgumentParser(description="Kurze Itemnamen im RO-Zero-Client")
    ap.add_argument("--spiel", default=GAME)
    ap.add_argument("--anwenden", action="store_true")
    ap.add_argument("--zurueck", action="store_true")
    ap.add_argument("--warten", action="store_true", help="auf data.grf warten, bis kein Client mehr läuft")
    a = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    game = a.spiel
    live_path = os.path.join(game, ITEMINFO)
    st = load_state()

    if a.zurueck:
        kept = os.path.join(keep_dir(), "iteminfo_enUS.lub")
        with open(live_path, "rb") as r:
            live = r.read()
        if st.get("iteminfo_short") == sha(live) and os.path.isfile(kept):
            with open(kept, "rb") as r:
                write_atomic(live_path, r.read())
            print("iteminfo_enUS.lub: Original zurück (wirkt beim nächsten Start eines Clients)")
        else:
            print("iteminfo_enUS.lub: hat schon die Namen des Spiels")
        st = load_state()
        st.pop("iteminfo_short", None)
        # What was asked last, as Grindwatch keeps it: no short names again after a patch.
        st["ziel_kurz"] = False
        save_state(st)
        drop_mapping()
        apply_grf(game, False, a.warten)
        return

    os.makedirs(keep_dir(), exist_ok=True)
    new, short, original = preview(game, os.path.join(keep_dir(), "vorschau.tsv"))
    if not a.anwenden:
        print("Nichts geändert. Zum Kürzen: python tools/kurznamen.py --anwenden")
        return
    with open(live_path, "rb") as r:
        live = r.read()
    if st.get("iteminfo_short") != sha(live):
        if looks_short(live):
            raise SystemExit("iteminfo_enUS.lub hat schon kurze Namen, aber nicht die dieses Werkzeugs: nichts geändert")
        # The client's own file (new after a patch, or never shortened): kept before anything.
        write_atomic(os.path.join(keep_dir(), "iteminfo_enUS.lub"), live)
        st["iteminfo_original"] = sha(live)
    st["iteminfo_short"] = sha(new)
    # What was asked last, as Grindwatch keeps it: while it runs, it shortens again after a patch.
    st["ziel_kurz"] = True
    save_state(st)
    # The tracker's list first, then the game's file: the tracker never sees a short name it
    # does not know.
    write_mapping(short)
    write_atomic(live_path, new)
    print("iteminfo_enUS.lub: kurze Namen geschrieben (jeder Client hat sie ab seinem nächsten Start)")
    apply_grf(game, True, a.warten)


if __name__ == "__main__":
    main()
