r"""Scores the market reading against the hand-checked truth of real captures.

    python tools/marketscore.py reads.jsonl [--fixtures DIR] [--fails N]

`reads.jsonl` holds one JSON line per capture as written by `examples/panelparse.rs` (or the
replay that also uses the picture): {"file": ".../X_panel.txt", "store": {...}, "item_window":
{...}, "enchant_window": "...", "search": {"rows": [...]}}. The truth is `X_truth.json` next to
the captures in grindwatch-data/fixtures/market (what each window really shows, labelled from
the pictures and checked a second time). Prints the hit rate per field and the captures that
went wrong. A store's rows count by item and price, forged and brewed pieces ("crafted") as their
plain item, with a wrong maker as a wrong row; the rows of other players' stores are given apart
(NPC shops and the player's own store go to no market). The rows of the Shop Search count by refine, item and price; one read with other
cards than the window shows, or where no Shop Search is, is a wrong one. Their stores' titles
count by the row's place on the page (truth "shop_name"); a row the pixels confirmed ("sure",
row and title letter by letter) under another title than the window shows is a wrong title.
"""
import argparse
import collections
import json
import os
import re
import sys

STORE_KINDS = {"vending", "npc_shop", "own_shop"}


def key(name):
    """Item name for comparing: lower case, letters and digits only."""
    return re.sub(r"[^a-z0-9]", "", (name or "").lower())


def split_refine(name):
    m = re.match(r"^\+(\d{1,2})\s+(.*)$", (name or "").strip())
    return (int(m.group(1)), m.group(2)) if m else (0, (name or "").strip())


def opt_key(text):
    return re.sub(r"\s+", " ", (text or "").strip().lower())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("reads")
    ap.add_argument("--fixtures", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "grindwatch-data", "fixtures", "market"))
    ap.add_argument("--fails", type=int, default=25)
    a = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")

    reads = {}
    for line in open(a.reads, encoding="utf-8"):
        line = line.strip()
        if line:
            d = json.loads(line)
            reads[os.path.basename(d["file"]).replace("_panel.txt", "")] = d

    c = collections.Counter()
    fails = collections.defaultdict(list)

    def fail(field, stem, what):
        fails[field].append(f"{stem}: {what}")

    for name in sorted(os.listdir(a.fixtures)):
        if not name.endswith("_truth.json"):
            continue
        stem = name[: -len("_truth.json")]
        truth = json.load(open(os.path.join(a.fixtures, name), encoding="utf-8"))
        r = reads.get(stem)
        if r is None:
            c["no_read"] += 1
            continue
        store = r.get("store") or {}
        info = r.get("item_window") or None
        wins = truth["windows"]

        # Store windows.
        stores = [w for w in wins if w["kind"] in STORE_KINDS and w["rows"]]
        if not stores:
            if store.get("usable") and store.get("rows"):
                c["store_false"] += 1
                fail("store_false", stem, f"store read where none is: {len(store['rows'])} rows")
        for w in stores[:1]:
            c["store_total"] += 1
            if store.get("usable"):
                c["store_found"] += 1
            else:
                fail("store_found", stem, f"{w['kind']} {w['merchant']!r} not read as store")
            if w["kind"] == "vending" and w["merchant"]:
                c["merchant_total"] += 1
                if key(store.get("merchant")) == key(w["merchant"]):
                    c["merchant_ok"] += 1
                else:
                    fail("merchant", stem, f"{w['merchant']!r} read {store.get('merchant')!r}")
            # Rows: pieces per (item, price).
            want = collections.Counter()
            for row in w["rows"]:
                if row["price"] > 0 and row["base_item"]:
                    want[(key(row["base_item"]), row["price"])] += max(row["amount"], 1) if row["amount"] > 1 else 1
            got = collections.Counter()
            got_names = {}
            for row in store.get("rows") or [] if store.get("usable") else []:
                ref, base = split_refine(row["item"])
                k = (key(base), row["price"])
                got[k] += row.get("amount") or 1
                got_names[k] = row["item"]
            # Forged and brewed pieces ("crafted" of panelparse): the tracker sends each as the
            # plain item with its maker, a row like the others. A maker other than the one the
            # window shows is a wrong row.
            makers = {}
            for row in r.get("crafted") or []:
                ref, base = split_refine(row["item"])
                k = (key(base), row["price"])
                got[k] += row.get("amount") or 1
                got_names[k] = f"{row['item']} von {row['maker']}"
                makers.setdefault(k, []).append(row["maker"])
            shown = {}
            for row in w["rows"]:
                m = re.search(r"maker=([^;]+)", row.get("forged") or "")
                if row["price"] > 0 and row["base_item"] and row.get("forged"):
                    shown[(key(row["base_item"]), row["price"])] = (m.group(1) if m else row["forged"]).strip()
            for k, ms in makers.items():
                c["crafted_read"] += 1
                if all(x == shown.get(k) for x in ms):
                    c["crafted_maker_ok"] += 1
                else:
                    c["crafted_maker_wrong"] += 1
                    fail("crafted_maker", stem, f"{k[0]} {k[1]}: maker read {ms}, the window shows {shown.get(k)!r}")
            player = w["kind"] == "vending"
            for k, n in want.items():
                c["rows_total"] += 1
                c["pieces_total"] += n
                c["prows_total"] += player
                c["crafted_total"] += k in shown
                if k in got:
                    c["rows_found"] += 1
                    c["prows_found"] += player
                    c["crafted_found"] += k in shown
                    if got[k] == n:
                        c["pieces_ok"] += 1
                        c["ppieces_ok"] += player
                    else:
                        fail("amount", stem, f"{k[0]} {k[1]}: {n} pieces, read {got[k]}")
                else:
                    near = [g for g in got if g[0] == k[0]]
                    fail("rows", stem, f"missing {k[0]} {k[1]}" + (f" (read price {[g[1] for g in near]})" if near else ""))
            for k in got:
                c["rows_read"] += 1
                if k not in want:
                    c["rows_wrong"] += 1
                    fail("rows_wrong", stem, f"read {got_names[k]!r} {k[1]} which the window does not show")

        # Item windows (the offered piece; the "Equipped" comparison must not count).
        items = [w for w in wins if w["kind"] == "item_info" and w["item_base"]]
        for w in items[:1]:
            c["item_total"] += 1
            if not info:
                fail("item_found", stem, f"item window {w['item_title']!r} not read")
                continue
            c["item_found"] += 1
            ref, base = split_refine(info.get("item"))
            if key(base) == key(w["item_base"]):
                c["item_name_ok"] += 1
            else:
                fail("item_name", stem, f"{w['item_base']!r} read {info.get('item')!r}")
            if w["item_refine"]:
                c["item_refine_total"] += 1
                if ref == w["item_refine"]:
                    c["item_refine_ok"] += 1
                else:
                    fail("item_refine", stem, f"+{w['item_refine']} read +{ref}")
            want_o = [opt_key(o) for o in w["options"]]
            got_o = [opt_key(o) for o in info.get("affixes") or []]
            for o in want_o:
                c["opt_total"] += 1
                if o in got_o:
                    c["opt_ok"] += 1
                else:
                    fail("options", stem, f"missing {o!r} (read {got_o})")
            for o in got_o:
                c["opt_read"] += 1
                if o not in want_o:
                    c["opt_wrong"] += 1
                    fail("options_wrong", stem, f"read {o!r} which is not an option of {w['item_title']!r}")
            if w["item_forged"]:
                c["forged_total"] += 1
                # "maker=Name; stars=...", or the maker alone (179119, 179437).
                maker = re.search(r"maker=([^;]+)", w["item_forged"])
                want_m = (maker.group(1) if maker else w["item_forged"]).strip()
                got_m = info.get("maker") or ""
                # A title the window cut shows the maker in part ("Bon..."; "Sellroys..." may
                # hold the genitive s already): right when the maker starts so.
                if got_m.endswith("..."):
                    ok = len(key(got_m)) >= 2 and (key(want_m) + "s").startswith(key(got_m))
                else:
                    ok = key(got_m) == key(want_m)
                if ok:
                    c["forged_ok"] += 1
                else:
                    fail("forged", stem, f"{w['item_forged']!r} read maker {info.get('maker')!r}")
        if not items and info and info.get("item"):
            c["item_false"] += 1
            fail("item_false", stem, f"item window {info.get('item')!r} read where none is")

        # The Shop Search's result rows: refine, item and price; the cards and the amount of each.
        searches = [w for w in wins if w["kind"] == "shop_search" and w["rows"]]
        if not searches:
            for g in (r.get("search") or {}).get("rows") or []:
                c["search_read"] += 1
                c["search_wrong"] += 1
                fail("search_wrong", stem, f"read {g['item']!r} {g['price']} where no Shop Search rows are")
        for w in searches[:1]:
            want = [row for row in w["rows"] if row["price"] > 0 and row["base_item"]]
            got = list((r.get("search") or {}).get("rows") or [])
            c["search_total"] += len(want)
            left = list(want)
            for g in got:
                ref, base = split_refine(g["item"])
                k = (ref, key(base), g["price"])
                same = [t for t in left if (t["refine"], key(t["base_item"]), t["price"]) == k]
                c["search_read"] += 1
                # The same piece with the same cards and amount first.
                hit = next((t for t in same if sorted(t["cards"]) == sorted(g.get("cards") or []) and t["amount"] == g.get("amount")), None)
                hit = hit or next((t for t in same if sorted(t["cards"]) == sorted(g.get("cards") or [])), None)
                if hit is None:
                    c["search_wrong"] += 1
                    why = f" (cards {[t['cards'] for t in same]})" if same else ""
                    fail("search_wrong", stem, f"read {g['item']!r} {g['price']} cards {g.get('cards')} which the search does not show{why}")
                    continue
                left.remove(hit)
                c["search_found"] += 1
                if hit["amount"] == g.get("amount"):
                    c["search_amount_ok"] += 1
                else:
                    fail("search_amount", stem, f"{g['item']} {g['price']}: {hit['amount']} pieces, read {g.get('amount')}")
            for t in left:
                fail("search_rows", stem, f"missing {'+%d ' % t['refine'] if t['refine'] else ''}{t['base_item']} {t['price']} ({t['name_shown']!r})")
            # The stores' titles (truth "shop_name"; empty where a tooltip covers it), by the row's
            # place on the page: as read, and those the pixels confirmed letter by letter ("sure",
            # only with the picture). A sure row under a title other than the window's would go out
            # under a wrong store.
            for g in got:
                k = g.get("index")
                if k is None or not (0 <= k < len(w["rows"])):
                    continue
                t = w["rows"][k]
                shown = t.get("shop_name")
                if shown is None:
                    continue
                if shown:
                    c["search_title_total"] += 1
                    if g.get("shop") == shown:
                        c["search_title_ok"] += 1
                    else:
                        fail("search_title", stem, f"row {k}: {shown!r} read {g.get('shop')!r}")
                if g.get("sure") is not None:
                    c["search_pictured"] += 1
                if g.get("sure"):
                    c["search_sure"] += 1
                    if g.get("shop") != shown:
                        c["search_title_wrong"] += 1
                        fail("search_title_wrong", stem, f"row {k}: {g.get('shop')!r} confirmed, the window shows {shown!r}")

        # Enchant description windows.
        for w in [w for w in wins if w["kind"] == "enchant_desc"][:1]:
            c["enchant_total"] += 1
            if key(r.get("enchant_window")) == key(w["item_title"]):
                c["enchant_ok"] += 1
            else:
                fail("enchant", stem, f"{w['item_title']!r} read {r.get('enchant_window')!r}")

    def rate(ok, total):
        return f"{c[ok]:>4} / {c[total]:<4} {100.0 * c[ok] / c[total]:5.1f} %" if c[total] else "   - /    -"

    print("Läden erkannt          ", rate("store_found", "store_total"))
    print("Händlername            ", rate("merchant_ok", "merchant_total"))
    print("Zeilen (Item + Preis)  ", rate("rows_found", "rows_total"))
    print("Stückzahl je Zeile     ", rate("pieces_ok", "rows_total"))
    print("  Läden von Spielern   ", rate("prows_found", "prows_total"), "(ohne NPC-Läden und eigenen Laden)")
    print("  Stückzahl dort       ", rate("ppieces_ok", "prows_total"))
    print("  davon geschmiedet    ", rate("crafted_found", "crafted_total"))
    print(f"  falsche Hersteller    {c['crafted_maker_wrong']:>4} von {c['crafted_read']} gelesenen")
    print(f"Falsche Zeilen          {c['rows_wrong']:>4} von {c['rows_read']} gelesenen")
    print(f"Läden, wo keiner ist    {c['store_false']:>4}")
    print("Itemfenster erkannt    ", rate("item_found", "item_total"))
    print("Itemname               ", rate("item_name_ok", "item_total"))
    print("Refine im Itemfenster  ", rate("item_refine_ok", "item_refine_total"))
    print("Optionen               ", rate("opt_ok", "opt_total"))
    print(f"Falsche Optionen        {c['opt_wrong']:>4} von {c['opt_read']} gelesenen")
    print(f"Itemfenster, wo keins   {c['item_false']:>4}")
    print("Geschmiedet (Hersteller)", rate("forged_ok", "forged_total"))
    print("Enchant-Fenster        ", rate("enchant_ok", "enchant_total"))
    print("Shop-Suche: Zeilen     ", rate("search_found", "search_total"))
    print("Shop-Suche: Stückzahl  ", rate("search_amount_ok", "search_found"))
    print(f"Shop-Suche: falsche     {c['search_wrong']:>4} von {c['search_read']} gelesenen")
    print("Shop-Suche: Ladentitel ", rate("search_title_ok", "search_title_total"))
    print("Shop-Suche: sicher     ", rate("search_sure", "search_pictured"))
    print(f"Shop-Suche: falsche Titel{c['search_title_wrong']:>3} von {c['search_sure']} sicheren")
    if c["no_read"]:
        print(f"Ohne Auswertung        {c['no_read']}")
    if a.fails:
        for field, items in fails.items():
            print(f"\n## {field} ({len(items)})")
            for f in items[: a.fails]:
                print("  " + f)


if __name__ == "__main__":
    main()
