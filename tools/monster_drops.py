"""Writes assets/roz_monsters.tsv from midgardhub.com, the Ragnarok Zero Global database: every
monster with its level, the maps it spawns on (map codes as in assets/roz_maps.tsv) and what it
drops (item name as the game's item list gives it, rate in percent, "?" when the site gives none).

Grindwatch tells by it where loot was picked up (src/lootmap.rs): the map box names a town while
the character farms Mantis Scythes, or names "Geffen Field" for several fields.

    py tools/monster_drops.py [cache folder]

One request at a time with a pause; pages kept in the cache folder are not fetched again.
"""
import json
import os
import re
import sys
import time
import urllib.request

SITE = "https://midgardhub.com"
UA = {"User-Agent": "Mozilla/5.0 (Grindwatch monster table; one request at a time)"}
cache = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.environ.get("TEMP", "."), "midgardhub")
os.makedirs(os.path.join(cache, "mon"), exist_ok=True)


def get(url):
    for attempt in range(4):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=30) as r:
                return r.read().decode("utf8")
        except Exception as e:  # noqa: BLE001
            print("noch einmal:", url, e, flush=True)
            time.sleep(3 + attempt * 5)
    raise SystemExit(f"nicht zu laden: {url}")


def page_data(html):
    """The data the page was rendered from (Next.js pushes it in script chunks)."""
    parts = re.findall(r'self\.__next_f\.push\(\[1,(".*?")\]\)</script>', html, re.S)
    return "".join(json.loads(p) for p in parts)


def array_after(text, key):
    """The JSON array right after `key` in `text`."""
    i = text.find(key)
    if i < 0:
        return []
    j = text.find("[", i)
    depth, in_str, esc = 0, False, False
    for k in range(j, len(text)):
        c = text[k]
        if in_str:
            if esc:
                esc = False
            elif c == "\\":
                esc = True
            elif c == '"':
                in_str = False
        elif c == '"':
            in_str = True
        elif c == "[":
            depth += 1
        elif c == "]":
            depth -= 1
            if depth == 0:
                return json.loads(text[j:k + 1])
    return []


monsters = json.loads(get(f"{SITE}/data/monsters.json"))
rows = []
for m in monsters:
    path = os.path.join(cache, "mon", f"{m['id']}.json")
    if not os.path.exists(path):
        data = page_data(get(f"{SITE}/database/monsters/{m['id']}"))
        rec = {
            "id": m["id"],
            "name": m.get("name_en"),
            "level": m.get("level"),
            "drops": [{"item_id": d.get("item_id"), "name": d.get("name"), "rate": d.get("rate")} for d in array_after(data, '"drops":')],
            "spawns": [s.get("map_name") for s in array_after(data, '"spawns":')],
        }
        with open(path, "w", encoding="utf8") as f:
            json.dump(rec, f, ensure_ascii=False)
        print(m["id"], rec["name"], len(rec["drops"]), "Drops,", len(rec["spawns"]), "Maps", flush=True)
        time.sleep(0.4)
    with open(path, encoding="utf8") as f:
        rec = json.load(f)
    spawns = sorted({s.strip() for s in rec["spawns"] if s and s.strip()})
    if not spawns:
        continue
    drops = []
    for d in rec["drops"]:
        name = (d.get("name") or "").strip()
        if not name or "|" in name or "\t" in name:
            continue
        rate = d.get("rate")
        drops.append(f"{name}={rate if isinstance(rate, (int, float)) else '?'}")
    name = (rec.get("name") or "").strip().replace("\t", " ")
    rows.append((int(rec["id"]), name, str(rec.get("level") or ""), " ".join(spawns), "|".join(drops)))

assets = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
with open(os.path.join(assets, "roz_monsters.tsv"), "w", encoding="utf-8", newline="\n") as f:
    f.write("# Monsters of Ragnarok Zero Global (midgardhub.com, tools/monster_drops.py): id, name, level, map codes it spawns on, drops (item=rate %, ? unknown)\n")
    for r in sorted(rows):
        f.write("\t".join(map(str, r)) + "\n")
print(len(rows), "Monster mit Spawn-Maps geschrieben")
