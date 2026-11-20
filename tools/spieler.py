"""Everything the market server has of a player, by a character name.

    python tools/spieler.py Zantetzu
    python tools/spieler.py zan --tage 3

Finds the installations whose trackers named that character (case ignored, part of a name is
enough) in what they sent to the market server, and lists per installation: its version and
auto-update (database), the characters it named, and its newest debug data: the logs
(protokoll-meldungen), the diagnostic pictures with their sheets (diagnose-meldungen), the name,
market, map and loot reports, and the store rows its characters read. Reads only.

Since 3.11.2026 the market server runs on the Linux VM (`ssh grindwatch-vm`, data in
/srv/grindwatch, docs/marktserver.md "Auf der Linux-VM"), so the data lives there: this script
first fetches what the last `--tage` days brought into a cache on this PC
(%APPDATA%\\Grindwatch\\vm-cache: only files missing or changed, through one `tar` over ssh; a
fresh copy of the database every run, 20 MB) and then reads the cache like the folders before.
`--lokal` reads this PC's own folders instead (what the server here collected up to 29.10.2026).

When the user names a player with a problem, this is the first look: what the player's own
tracker saw, before any theory.

Since 1.3.226 the trackers send their debug data (logs, diagnostic pictures, reports, records of
the market reading) only while the operator asks for them (src/debugreq.rs): ask first, the
tracker hears it on its update line within seconds, sends what waits (its logs, its newest
pictures and reports) and keeps sending until the end. Since 1.3.227 slowly: all asked trackers
together get 40 KB/s (debugreq::BUDGET), packed with gzip, so a tracker's twelve waiting
pictures take about a quarter of an hour, several trackers asked at once longer:

    python tools/spieler.py Zantetzu --anfordern        (2 hours)
    python tools/spieler.py Zantetzu --anfordern 6
    python tools/spieler.py Zantetzu --beenden
    python tools/spieler.py alle --anfordern 1          (every tracker, sparingly)

The wishes live in fehlersuche.json next to the database (installation -> end, local time): on
the VM, written there over ssh (the server reads the file again as soon as it changes).

Since 1.3.280 the operator can also ask a tracker to update: it installs the version tested on
the server PC even with Auto-Update off (never while a store or the Shop Search is open). The
requests live in update-anfordern.json, same form; a tracker older than 1.3.280 ignores them:

    python tools/spieler.py Pandaemonium --update       (24 hours)
    python tools/spieler.py alle --update 6

Since 1.3.299 the operator can hold a tracker at the version it runs, without the player being
told (src/updateblock.rs): its update line hears of no release, its check finds its own version
the newest, and the download page gives its address that version too. The blocks live in
update-sperre.json, same form; one installation at a time, never "alle":

    python tools/spieler.py Zantetzu --sperren          (until further notice)
    python tools/spieler.py Zantetzu --sperren 14       (14 days)
    python tools/spieler.py Zantetzu --entsperren
"""

import argparse
import datetime
import io
import json
import os
import re
import sqlite3
import subprocess
import sys
import tarfile

PC_ROOT = os.path.join(os.environ.get("APPDATA", ""), "Grindwatch")
CACHE = os.path.join(PC_ROOT, "vm-cache")
VM = "grindwatch-vm"
VM_HOME = "/srv/grindwatch"
REPORT_DIRS = ["namen-meldungen", "markt-meldungen", "map-meldungen", "loot-meldungen"]
DAY_DIRS = ["protokoll-meldungen", "diagnose-meldungen"]
TIME = "%Y-%m-%d %H:%M"

# Set by main: the folder read (the cache, or this PC's own folder with --lokal), and whether
# the wishes live on the VM.
ROOT = CACHE
ON_VM = True


def ssh(command, stdin=None, timeout=600):
    """Runs `command` on the VM; stdout as bytes. Raises on a failure with the VM's words."""
    r = subprocess.run(["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=20", VM, command],
                       input=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    if r.returncode != 0:
        raise RuntimeError(f"ssh {VM}: {r.stderr.decode('utf-8', 'replace').strip() or 'Fehler ' + str(r.returncode)}")
    return r.stdout


def sync_from_vm(days):
    """Fetches the last `days` days of the server's folders from the VM into the cache (files
    missing here or changed there), and a fresh copy of the database."""
    cut = (datetime.date.today() - datetime.timedelta(days=days - 1)).isoformat()
    dirs = " ".join(DAY_DIRS + REPORT_DIRS)
    listing = ssh(f"cd {VM_HOME} && find {dirs} -type f -newermt '{cut} 00:00' -printf '%p\\t%s\\t%T@\\n' 2>/dev/null; true")
    need = []
    seen = 0
    for line in listing.decode("utf-8", "replace").splitlines():
        parts = line.split("\t")
        if len(parts) != 3 or ".." in parts[0].split("/"):
            continue
        path, size, mtime = parts[0], int(parts[1]), float(parts[2])
        seen += 1
        local = os.path.join(ROOT, *path.split("/"))
        try:
            st = os.stat(local)
            if st.st_size == size and abs(st.st_mtime - mtime) < 2:
                continue
        except OSError:
            pass
        need.append(path)
    got = 0
    if need:
        data = ssh(f"cd {VM_HOME} && tar cf - --null -T -", stdin=b"\0".join(p.encode("utf-8") for p in need) + b"\0", timeout=3600)
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as tar:
            members = [m for m in tar.getmembers() if m.isfile() and not m.name.startswith(("/", "..")) and ".." not in m.name.split("/")]
            os.makedirs(ROOT, exist_ok=True)
            tar.extractall(ROOT, members=members, filter="data")
            got = sum(m.size for m in members)
    # The database as it is now, through a consistent copy made on the VM.
    db = ssh("python3 -c \"import sqlite3; s=sqlite3.connect('file:" + VM_HOME + "/markt.sqlite?mode=ro', uri=True); "
             "d=sqlite3.connect('/tmp/markt-spieler.sqlite'); s.backup(d); d.close(); s.close()\" && cat /tmp/markt-spieler.sqlite && rm -f /tmp/markt-spieler.sqlite")
    os.makedirs(ROOT, exist_ok=True)
    tmp = os.path.join(ROOT, "markt.sqlite.neu")
    with open(tmp, "wb") as f:
        f.write(db)
    os.replace(tmp, os.path.join(ROOT, "markt.sqlite"))
    print(f"Von der VM: {len(need)} von {seen} Dateien der letzten {days} Tage geholt ({got / 1e6:.1f} MB), Datenbank {len(db) / 1e6:.1f} MB, Cache {ROOT}")


WISHES = "fehlersuche.json"
UPDATES = "update-anfordern.json"
BLOCKS = "update-sperre.json"
# What the server keeps of the blocked installations: their version, salted marks of their
# addresses (src/updateblock.rs).
BLOCK_STATE = "update-sperre-stand.json"
# A block without an end: far ahead (the server reads only a time).
FOR_GOOD = "2099-12-31 23:59"


def load_block_state():
    """update-sperre-stand.json as the server wrote it, {} without one."""
    try:
        if ON_VM:
            text = ssh(f"cat {VM_HOME}/{BLOCK_STATE} 2>/dev/null; true").decode("utf-8-sig", "replace")
        else:
            with open(wishes_path(BLOCK_STATE), encoding="utf-8-sig") as f:
                text = f.read()
        return json.loads(text) if text.strip() else {}
    except (OSError, ValueError):
        return {}


def wishes_path(name=WISHES):
    return os.path.join(ROOT, name)


def load_wishes(name=WISHES):
    """fehlersuche.json (or update-anfordern.json) without the requests that are over."""
    try:
        if ON_VM:
            text = ssh(f"cat {VM_HOME}/{name} 2>/dev/null; true").decode("utf-8-sig", "replace")
        else:
            with open(wishes_path(name), encoding="utf-8-sig") as f:
                text = f.read()
        wishes = json.loads(text) if text.strip() else {}
    except (OSError, ValueError):
        return {}
    now = datetime.datetime.now()
    out = {}
    for k, v in wishes.items():
        try:
            if datetime.datetime.strptime(v[:16], TIME) > now:
                out[k] = v
        except (TypeError, ValueError):
            pass
    return out


def save_wishes(wishes, name=WISHES):
    text = json.dumps(wishes, indent=2) + "\n"
    if ON_VM:
        # Written whole and then put in place, so the server never reads half a file; the file
        # stays the server user's.
        ssh("python3 -c \"import os,sys; p='" + VM_HOME + "/" + name + "'; t=p+'.neu'; d=sys.stdin.buffer.read(); "
            "open(t,'wb').write(d); os.replace(t,p)\" && chown grindwatch:grindwatch " + VM_HOME + "/" + name + " && chmod 644 " + VM_HOME + "/" + name,
            stdin=text.encode("utf-8"))
        return
    tmp = wishes_path(name) + ".neu"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, wishes_path(name))


def wish_of(wishes, install):
    """The end of the search the operator asked of `install` (also by "alle" or its start)."""
    ends = [v for k, v in wishes.items() if k == "alle" or install.lower().startswith(k.lower())]
    return max(ends) if ends else None


def read(path, limit=None):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read() if limit is None else f.read(limit)
    except OSError:
        return ""


def day_dirs(base, days):
    """(install, day folder) of `base/<install>/<YYYY-MM-DD>` of the last `days` days, newest first."""
    out = []
    cut = (datetime.date.today() - datetime.timedelta(days=days - 1)).isoformat()
    if not os.path.isdir(base):
        return out
    for install in os.listdir(base):
        d = os.path.join(base, install)
        if not os.path.isdir(d):
            continue
        for day in os.listdir(d):
            if day >= cut and os.path.isdir(os.path.join(d, day)):
                out.append((install, os.path.join(d, day)))
    out.sort(key=lambda x: x[1], reverse=True)
    return out


def names_in_logs(day_dir):
    """Character names in a day folder of logs: weight log (third column), market log ("Name (Map)")."""
    names = set()
    for f in os.listdir(day_dir):
        p = os.path.join(day_dir, f)
        if f.endswith("_gewicht-protokoll.csv"):
            for line in read(p).splitlines():
                cols = line.split(";")
                if len(cols) > 3 and cols[2] and cols[0][:1].isdigit():
                    names.add(cols[2])
        elif f.endswith("_autohunt-protokoll.csv"):
            for line in read(p).splitlines():
                cols = line.split(";")
                if len(cols) > 2 and cols[1] and cols[0][:1].isdigit():
                    names.add(cols[1])
    return names


def main():
    global ROOT, ON_VM
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("name", help="Charaktername (oder ein Teil davon)")
    ap.add_argument("--tage", type=int, default=2, help="wie viele Tage zurück (Standard 2)")
    ap.add_argument("--anfordern", type=float, nargs="?", const=2.0, metavar="STUNDEN",
                    help="Diagnose-Daten dieser Installationen anfordern (Standard 2 Stunden)")
    ap.add_argument("--beenden", action="store_true", help="die Fehlersuche bei ihnen beenden")
    ap.add_argument("--update", type=float, nargs="?", const=24.0, metavar="STUNDEN",
                    help="ein Update dieser Installationen anfordern: die getestete Version kommt auch ohne Auto-Update (Standard 24 Stunden, ab 1.3.280)")
    ap.add_argument("--sperren", type=float, nargs="?", const=0.0, metavar="TAGE",
                    help="Updatesperre: diese Installationen bleiben unbemerkt auf ihrer Version, auch über den Download-Link (ohne TAGE bis auf Weiteres, ab Server 1.3.299)")
    ap.add_argument("--entsperren", action="store_true", help="die Updatesperre dieser Installationen aufheben")
    ap.add_argument("--lokal", action="store_true", help="die Ordner dieses PCs lesen (Server bis 29.10.2026), nicht die VM")
    a = ap.parse_args()
    if a.lokal:
        ROOT, ON_VM = PC_ROOT, False
    want = a.name.lower()
    if want == "alle" and (a.sperren is not None or a.entsperren):
        print("Eine Updatesperre gilt nur für einzelne Installationen, nicht für „alle“.")
        sys.exit(1)
    if want == "alle" and a.update:
        updates = load_wishes(UPDATES)
        updates["alle"] = (datetime.datetime.now() + datetime.timedelta(hours=a.update)).strftime(TIME)
        save_wishes(updates, UPDATES)
        print(f"Alle Tracker ab 1.3.280 installieren die getestete Version bis {updates['alle']} auch ohne Auto-Update.")
        return
    if want == "alle" and (a.anfordern or a.beenden):
        wishes = load_wishes()
        if a.beenden:
            wishes.pop("alle", None)
            print("Fehlersuche bei allen Trackern beendet (einzeln angefragte laufen weiter).")
        else:
            wishes["alle"] = (datetime.datetime.now() + datetime.timedelta(hours=a.anfordern)).strftime(TIME)
            print(f"Alle Tracker senden ihre Diagnose-Daten bis {wishes['alle']}.")
        save_wishes(wishes)
        return
    if ON_VM:
        try:
            sync_from_vm(a.tage)
        except (RuntimeError, subprocess.TimeoutExpired, OSError) as e:
            print(f"Die VM ist nicht erreichbar ({e}); mit --lokal liest das Skript die Ordner dieses PCs.")
            sys.exit(1)

    installs = {}  # install -> set of names

    def note(install, name):
        installs.setdefault(install, set()).add(name)

    logs = os.path.join(ROOT, "protokoll-meldungen")
    for install, day in day_dirs(logs, a.tage):
        for n in names_in_logs(day):
            if want in n.lower():
                note(install, n)
    diag = os.path.join(ROOT, "diagnose-meldungen")
    for install, day in day_dirs(diag, a.tage):
        for f in os.listdir(day):
            if f.endswith(".txt"):
                m = re.search(r"Char: ([^,\r\n]+)", read(os.path.join(day, f), 4000))
                if m and want in m.group(1).lower():
                    note(install, m.group(1))
    db_path = os.path.join(ROOT, "markt.sqlite")
    db = None
    if os.path.exists(db_path):
        db = sqlite3.connect("file:" + db_path.replace("\\", "/") + "?mode=ro", uri=True)
        for reader, install in db.execute("SELECT reader, install FROM obs WHERE lower(reader) LIKE ? GROUP BY reader, install", ("%" + want + "%",)):
            note(install, reader)
    # Reports name the installation inside; the characters only in their text.
    reports = {}
    for d in REPORT_DIRS:
        base = os.path.join(ROOT, d)
        if not os.path.isdir(base):
            continue
        for f in sorted(os.listdir(base), reverse=True)[:2000]:
            if not f.endswith(".txt"):
                continue
            text = read(os.path.join(base, f), 20000)
            m = re.search(r"Installation: (\S+)", text)
            if not m:
                continue
            reports.setdefault(m.group(1), []).append((d, f))
            if want in text.lower():
                for n in re.findall(r"[„\"]([^“\"]{2,24})[“\"]", text):
                    if want in n.lower():
                        note(m.group(1), n)

    if not installs:
        print(f"Kein Tracker hat in den letzten {a.tage} Tagen einen Char „{a.name}“ genannt.")
        if a.anfordern:
            print("Nichts angefordert. Ohne Marktzeilen und alte Meldungen ist die Installation unbekannt:"
                  " kurz alle anfragen (python tools/spieler.py alle --anfordern 1) und dann erneut suchen.")
        if a.sperren is not None or a.entsperren:
            print("Nichts gesperrt oder entsperrt: ohne die Installation geht es nicht. Mit mehr --tage suchen,"
                  " oder die Installation (ihre ersten 8 Zeichen reichen) selbst in update-sperre.json eintragen.")
        return
    wishes = load_wishes()
    if a.anfordern or a.beenden:
        end = (datetime.datetime.now() + datetime.timedelta(hours=a.anfordern or 0)).strftime(TIME)
        for install in installs:
            if a.beenden:
                wishes.pop(install, None)
            else:
                wishes[install] = end
        save_wishes(wishes)
        if a.beenden:
            print(f"Fehlersuche beendet bei {len(installs)} Installation(en); sie senden nichts mehr.")
        else:
            print(f"Angefordert bis {end} bei {len(installs)} Installation(en). Der Tracker hört es auf seiner"
                  " Update-Leitung binnen Sekunden und schickt dann Protokolle, die letzten Bilder und Meldungen,"
                  " langsam (alle angefragten Tracker zusammen 40 KB/s, die Bilder eines Trackers etwa eine"
                  " Viertelstunde); danach dieses Skript erneut aufrufen.")
    updates = load_wishes(UPDATES)
    if a.update:
        end = (datetime.datetime.now() + datetime.timedelta(hours=a.update)).strftime(TIME)
        for install in installs:
            updates[install] = end
        save_wishes(updates, UPDATES)
        print(f"Update angefordert bis {end} bei {len(installs)} Installation(en): ein Tracker ab 1.3.280 hört es"
              " auf seiner Update-Leitung binnen Sekunden und installiert die auf dem Server-PC getestete Version"
              " auch ohne Auto-Update, sobald kein Laden und keine Shop-Suche offen ist.")
    blocks = load_wishes(BLOCKS)
    if a.sperren is not None or a.entsperren:
        end = FOR_GOOD if not a.sperren else (datetime.datetime.now() + datetime.timedelta(days=a.sperren)).strftime(TIME)
        for install in installs:
            if a.entsperren:
                blocks.pop(install, None)
            else:
                blocks[install] = end
        save_wishes(blocks, BLOCKS)
        if a.entsperren:
            print(f"Updatesperre aufgehoben bei {len(installs)} Installation(en): die Update-Leitung hört die"
                  " angebotene Version beim nächsten Mal (spätestens nach einer Minute).")
        else:
            print(f"Updatesperre {'bis auf Weiteres' if end == FOR_GOOD else 'bis ' + end} bei {len(installs)}"
                  " Installation(en): sie bleiben auf ihrer Version, ohne Hinweis. Ein Knopf, der schon da ist,"
                  " geht mit der nächsten Prüfung weg (spätestens nach einer Stunde); ein Klick darauf"
                  " installiert nichts mehr.")
            if len(installs) > 1:
                print("  Achtung: mehr als eine Installation passt zu diesem Namen, alle sind gesperrt."
                      " Mit --entsperren und einem genaueren Namen lässt sich das zurücknehmen.")
    block_state = None  # read at the first blocked installation
    for install, names in sorted(installs.items()):
        print("=" * 100)
        print(f"Installation {install}: {', '.join(sorted(names))}")
        until = wish_of(wishes, install)
        print(f"  Fehlersuche: angefordert bis {until}" if until else
              "  Fehlersuche: nicht angefordert, der Tracker sendet keine Diagnose-Daten (--anfordern)")
        up = wish_of(updates, install)
        if up:
            print(f"  Update: angefordert bis {up} (kommt ab 1.3.280 auch ohne Auto-Update)")
        held = [v for k, v in blocks.items() if k != "alle" and install.lower().startswith(k.lower())]
        if held:
            print(f"  Updatesperre: {'bis auf Weiteres' if max(held) == FOR_GOOD else 'bis ' + max(held)} (bleibt auf seiner Version, --entsperren)")
            if block_state is None:
                block_state = load_block_state()
            version = block_state.get("versions", {}).get(install.lower())
            seen = [s.get("at", 0) for s in block_state.get("addresses", {}).values() if s.get("install") == install.lower()]
            if seen:
                at = datetime.datetime.fromtimestamp(max(seen)).strftime("%d.%m. %H:%M")
                print(f"    Der Server kennt ihn: Version {version or '?'}, {len(seen)} Adresse(n), zuletzt dort {at}"
                      " (auf 6 Stunden genau); der Download-Link gibt diesen Adressen seine Version.")
            else:
                print("    Seine Update-Leitung kam seit der Sperre noch nicht an (oder der Server ist älter als 1.3.299):"
                      " bis dahin bekäme er über den Download-Link im Browser noch die angebotene Version.")
        if db:
            row = db.execute("SELECT version, auto, last_seen FROM installs WHERE install = ?", (install,)).fetchone()
            if row:
                seen = datetime.datetime.fromtimestamp(row[2]).strftime("%d.%m. %H:%M")
                print(f"  Version {row[0]}, Auto-Update {'an' if row[1] else 'aus' if row[1] is not None else '?'}, zuletzt gemeldet {seen}")
            every = sorted({r for (r,) in db.execute("SELECT DISTINCT reader FROM obs WHERE install = ? AND reader <> ''", (install,))})
            if every:
                print(f"  Alle Chars dieser Installation (Marktzeilen): {', '.join(every)}")
            n = db.execute("SELECT count(*), max(seen_at) FROM obs WHERE install = ?", (install,)).fetchone()
            if n and n[0]:
                print(f"  Marktzeilen: {n[0]}, neueste {datetime.datetime.fromtimestamp(n[1]).strftime('%d.%m. %H:%M')}")
        days = [d for i, d in day_dirs(logs, a.tage) if i == install]
        in_logs = set().union(*(names_in_logs(d) for d in days)) if days else set()
        if in_logs:
            print(f"  Chars in den Logs: {', '.join(sorted(in_logs))}")
        if days:
            newest = sorted(os.listdir(days[0]))
            stamps = sorted({f.split("_")[0] for f in newest})
            print(f"  Logs: {os.path.join(days[0], stamps[-1] + '_*')}  ({sum(len(os.listdir(d)) for d in days) // 7} Sendungen in {len(days)} Tagen)")
            ver = read(os.path.join(days[0], stamps[-1] + "_version.txt"))
            m = re.search(r"Version: (\S+)", ver)
            if m:
                print(f"  Version im neuesten Log: {m.group(1)}")
        pics = [(d, f) for i, d in day_dirs(diag, a.tage) if i == install for f in sorted(os.listdir(d), reverse=True) if f.endswith(".txt")]
        if pics:
            print(f"  Diagnosebilder: {len(pics)}")
            for d, f in pics[:12]:
                text = read(os.path.join(d, f), 3000)
                why = re.search(r"Anlass: (.*)", text)
                char = re.search(r"Char: ([^,\r\n]+)", text)
                png = os.path.join(d, f[:-4] + ".png")
                print(f"    {os.path.join(d, f)}  [{char.group(1) if char else '?'}] {why.group(1)[:70] if why else ''}{'' if os.path.exists(png) else ' (ohne Bild)'}")
        mine = reports.get(install, [])
        for d in REPORT_DIRS:
            hits = [f for (k, f) in mine if k == d]
            if hits:
                print(f"  {d}: {len(hits)}, neueste {os.path.join(ROOT, d, hits[0])}")


if __name__ == "__main__":
    main()
