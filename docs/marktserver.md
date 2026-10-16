# Marktserver

Ein PC sammelt die Marktpreise aller Tracker. Der Server steckt im Tracker selbst, eine eigene Installation braucht es nicht. Er lauscht nur lokal auf `127.0.0.1:8787`, ins Internet kommt er über einen Cloudflare Tunnel auf einer Subdomain.

## Server einschalten

1. Im Tracker oben auf das Stand-Symbol (Markt), dann **Einstellungen**.
2. **Marktserver auf diesem PC betreiben** anhaken. Adresse `127.0.0.1:8787` so lassen.
3. Optional einen **Schlüssel** setzen: Dann nimmt der Server nur Preise von Trackern an, die ihn mitschicken. Lesen (Suche, Preise, Verlauf) bleibt öffentlich.
4. Der Status zeigt „Läuft auf 127.0.0.1:8787“. Test im Browser: `http://127.0.0.1:8787/api/v1/health`.

Der Tracker auf diesem PC sendet seine Preise direkt an den eigenen Server, eine Adresse muss dafür nicht eingetragen werden.

Daten: `%APPDATA%\Grindwatch\markt.sqlite`.

## Cloudflare Tunnel

Voraussetzung: Die Domain liegt bei Cloudflare.

1. Cloudflare-Dashboard, **Networking** > **Tunnels** > **Create a tunnel**, Name z. B. `ro-markt`.
2. Betriebssystem **Windows** wählen und den angezeigten Befehl (`cloudflared.exe service install <Token>`) in einer Eingabeaufforderung als Administrator ausführen. `cloudflared` läuft dann als Windows-Dienst und startet mit dem PC.
3. Im Tunnel unter **Routes** > **Add route** > **Published application**: Subdomain `markt`, Domain wählen, **Service URL** `http://127.0.0.1:8787`.
4. Test: `https://markt.<domain>/api/v1/health` liefert `{"ok":true,…}`.

Der Server liest die echte Adresse der Besucher aus `CF-Connecting-IP` (nur bei Verbindungen von 127.0.0.1, also vom Tunnel). Die Begrenzungen gelten damit pro Besucher und pro Tracker-Installation: 120 Anfragen pro Minute und Adresse, 10 Uploads pro Minute und 3000 Preise pro Stunde und Installation.

## Tailscale Funnel

So erreichen die Spieler den Server heute: unter `https://simulatedworlds.tail54f3fd.ts.net` (der eingebaute Marktserver, `market::BUILTIN_SERVER`). Bei jedem Start des Servers auf `127.0.0.1` führt der Tracker `tailscale funnel --bg --https=443 http://127.0.0.1:8787` aus; was dabei herauskam, steht in `markt-adresse.txt` im Datenordner. Funnel muss einmal im Tailscale-Konto erlaubt sein, die Markt-Seite zeigt den Link dazu.

Von diesem PC aus sieht ein Ausfall des Funnel nach nichts aus: MagicDNS löst den Namen hier auf die Tailscale-Adresse des Knotens auf, am Ingress vorbei. Am 15.10.2026 war der Funnel so dreimal für alle weg, und es fiel erst an den Fehlern der Spieler auf. Seit 1.3.33 hat der Tracker deshalb eine Wache, sobald Funnel läuft (nur auf dem PC mit dem Server, nur unter Windows):

- Alle 10 Minuten (die erste 2 Minuten nach dem Einrichten) holt er die Adressen des Namens aus dem öffentlichen DNS, per DNS über HTTPS bei `dns.google`, sonst `cloudflare-dns.com` (nur IPv4), und fragt über jede Ingress-Adresse zugleich `/api/v1/health` mit WinHTTP, mit dem öffentlichen Namen im TLS-Handshake und im Host-Header (`WINHTTP_OPTION_RESOLUTION_HOSTNAME`, wie `curl --resolve`). Erreichbar heißt: mindestens eine Adresse bringt die Antwort dieses Servers.
- Antwortet keine, fragt er nach 30 Sekunden noch einmal. Bleibt es dabei, führt er `tailscale funnel reset` aus und richtet Funnel mit demselben `funnel --bg` wie beim Start neu ein (das half am 15.10.2026, als `tailscale down`/`up` nicht half), und prüft 1 und 3 Minuten danach. Von selbst höchstens ein Versuch alle 30 Minuten; dazwischen weiter alle 10 Minuten eine Prüfung.
- Kein öffentliches DNS erreichbar (kein Netz): „nicht prüfbar“, kein Neueinrichten. Kennt das öffentliche DNS den Namen nicht (Funnel aus), zählt das als gestört.
- Jede Änderung des Ergebnisses, jeder Versuch und sein Ausgang stehen mit Uhrzeit in `funnel-verlauf.txt` im Datenordner. Die Markt-Seite nennt im Status „öffentlich erreichbar (geprüft HH:MM)“; ist der Weg gestört, wird der Punkt rot, und ein Hinweis „Öffentlich gestört seit HH:MM“ sagt, wann Funnel neu eingerichtet wurde, mit dem Knopf „Jetzt neu einrichten“ (sofort, ohne die 30 Minuten abzuwarten).

Von Hand dasselbe ansehen, ohne etwas zu ändern: `cargo run --example funnelprobe` (Adressen aus dem öffentlichen DNS, jede einzeln) oder `cargo run --example funnelprobe -- https://simulatedworlds.tail54f3fd.ts.net 185.40.234.37` für eine bestimmte Adresse.

## Tracker der Freunde

Im Tracker: Markt > **Einstellungen** > **Marktserver** `https://markt.<domain>` eintragen, bei gesetztem Schlüssel diesen unter **Schlüssel**. Alternativ in `config.json` unter `market.server_url` (und `market.upload_key`) oder per Umgebungsvariable `GRINDWATCH_MARKET_URL`.

„Marktpreise teilen“ ist von Haus aus an. Bis eine Adresse eingetragen ist, warten gelesene Preise in `markt-warteschlange.json` (bis 14 Tage, höchstens 5000) und gehen danach raus.

## Sicherung

- Der Server legt einmal am Tag eine vollständige Kopie an: `%APPDATA%\Grindwatch\markt-sicherung\markt-JJJJ-MM-TT.sqlite`, die letzten 7 bleiben.
- Für eine Sicherung außerhalb des PCs diesen Ordner mitsichern (NAS, Cloud-Ordner). Die Kopien sind in sich stimmig; `markt.sqlite` selbst nur bei ausgeschaltetem Server kopieren.
- Zurückspielen: Server ausschalten (Haken weg), `markt.sqlite` durch eine Kopie ersetzen, Server wieder einschalten.

## API

Alles JSON, optional `server=` für ein Server-Label.

| Anfrage | Inhalt |
|---|---|
| `POST /api/v1/observations` | `{"install": "<id>", "client": "1.0.0", "observations": [{"item", "price", "amount", "kind": "vending"/"buying", "map", "pos": [x, y], "seen_at"}]}`, Schlüssel im Header `X-Market-Key`; `pos` (seit 1.3.48, darf fehlen) ist, wo der Char beim Lesen des Ladens stand |
| `GET /api/v1/prices?item=Elunium` | Median, Min, Max, Anzahl für 24 Std. und 7 Tage, zuletzt gesehen; Verkaufsstände und Kauf-Shops getrennt |
| `GET /api/v1/prices/batch?item=A&item=B` | dasselbe für bis zu 100 Items |
| `GET /api/v1/history?item=Elunium&days=30` | Tagesmediane (UTC) |
| `GET /api/v1/items?q=elu` | Items mit Preisen |
| `POST /api/v1/name-report` | `{"install", "client", "window": [w, h], "what": "fenster"/"zeile", "log": [...], "png": "<base64>"}`, Schlüssel wie bei Preisen: Meldung eines Trackers, bei dem ein Char drei Minuten ohne lesbaren Namen blieb (seit 1.3.80). Abgelegt als Bild und Text in `namen-meldungen\` neben der Datenbank, höchstens 500, höchstens 10 pro Installation und Stunde |
| `POST /api/v1/market-report` | `{"install", "client", "window": [w, h], "state": [...], "log": [...], "png": "<base64>" oder ""}`, Schlüssel wie bei Preisen: Meldung eines Trackers, dessen Markt-Lesen drei Minuten lang Einträge im Markt-Protokoll hatte, ohne dass eine einzige Ladenzeile rausging (seit 1.3.94). `state` sagt, welche Map der Tracker kannte und wie viele Zeilen er gelesen hat und wie viele auf die Map warten, `log` sind die Zeilen dieses Clients aus `debug\markt-protokoll.txt`, `png` sein neuestes Abstimmungsbild eines Ladenfensters, oder solange keine frische Map gelesen ist die rechte obere Ecke des Spielfensters (Minimap, Map-Kasten, Koordinaten; `"picture": "ecke"`, seit 1.3.99). Die drei Minuten zählen seit 1.3.99 erst ab dem ersten gelesenen Laden. Abgelegt als Text (und Bild) in `markt-meldungen\` neben der Datenbank, höchstens 500, höchstens 10 pro Installation und Stunde, je Tracker-Lauf höchstens 2 |
| `GET /api/v1/health` | Status, Anzahl gespeicherter Preise und Map-Stücke, unter `since_start` seit dem Start angenommene, bereits bekannte und abgelehnte Einträge |

Jede Antwort nennt im Header `X-Grindwatch-Version` die Version, die der Server als Update anbietet (fehlt, solange keine angeboten wird). Tracker ab 1.3.31 prüfen damit sofort auf das Update statt erst zur stündlichen Prüfung (`docs/RELEASE.md`). Tracker ab 1.3.85 halten dafür `GET /api/v1/update/wait?have=<Version>` offen: die Antwort (204, Version im Header) kommt, sobald eine andere Version angeboten wird, sonst nach 55 Sekunden.

Gespeichert werden Item, Preis, Menge, Art des Shops, Map, wo der Char beim Lesen des Ladens stand (Spalten `pos_x`, `pos_y`, die Koordinaten unter seiner Minimap; leer bei Treffern der Shop-Suche und von Trackern vor 1.3.48), welche der Affixe Enchants aus den Slots sind (Spalte `enchants`, seit 1.3.52; leer heißt unbekannt, dann trennt die Markt-Seite nach dem Namen), Server-Label, Zeit, der Titel fremder Shops und die zufällige Installations-ID des Trackers. Keine IP-Adressen, keine Spielernamen. Die Shop-Titel sind für einen späteren Verlauf nach Händler gedacht; die API gibt sie noch nicht aus. Derselbe Shop-Eintrag (gleicher Titel) von mehreren Trackern in derselben Stunde zählt einmal.

## Map-Werte

Tracker mit „Map-Werte meiner Chars teilen“ (Markt > Maps, ganz unten, an ohne Zutun) senden alle Viertelstunde pro Char und Map, was im Autohunt gemessen wurde: aufgehobene Items mit Menge, Gewichtszunahme, Base-EXP und Kills, jeweils mit der Zeit, in der sie gemessen wurden, dazu Base-Level und ob der Char EXP mit einer Party geteilt hat (`POST /api/v1/maps`, gleicher Schlüssel wie bei den Preisen). Charnamen gehen nicht raus: ein Char ist ein Hash aus Name und einem Geheimnis, das nur in der `config.json` des Spielers steht.

Die Rangliste aller Spieler („Shared“) zeigt nur der Tracker, in dem der Marktserver läuft; alle anderen sehen unter Maps nur ihre eigenen Chars („Privat“, aus `loot-maps.json`, `gewicht-maps.json` und `maps-privat.json`, nie mit den geteilten Werten vermischt).

Der Server prüft jedes Stück (Zeitraum, Zahlen, bekannte Items) und rechnet die Rangliste pro Map aus dem Median der Chars: `GET /api/v1/maps?days=30&level_min=&level_max=&solo=1`, die Items einer Map mit `GET /api/v1/maps/detail?map=…`. Zeny gibt es zum NPC-Preis und zum Marktpreis (Median der Verkaufsstände der letzten 7 Tage, sonst NPC). Gespeichert in den Tabellen `hunts` und `hunt_items` derselben `markt.sqlite`.

## Was ankommt und was nicht

Der Tracker schickt nur, was der Server auch nimmt:

- Ausrüstung (Waffen, Rüstung, Kopfbedeckung, Accessoires, Kostüme, siehe `assets/roz_equipment.txt`) geht aus einem Verkaufsstand nur vollständig erkannt raus (`checked`): Itemfenster gelesen (Affixe, auch keine), die vier Slots unter dem Fenster gelesen und jeder Slot mit Enchant benannt (seit 1.3.34). Das Bild im Slot ist pixelgenau das Itembild des Clients (`itemicons`), aber 37 von 42 Enchant-Bildern teilen sich mehrere Enchants (Merchant's, Blacksmith's und Alchemist Essence Lv.1 und Lv.2 dasselbe); den Namen gibt der Tooltip über dem Slot (schwarze Tahoma 12 mit Schatten auf Grau, `uifont::shadowed_text`), das Fenster des Enchants (Rechtsklick auf den Slot, nur an das Stück, dessen Slot sein Bild zeigt) oder ein Bild, das nur ein Enchant hat oder nur einer, den das Spiel heute vergibt (seit 1.3.41, `in_game`: von den Class-Essences nur die Lv.1 der ersten Klassen, Angabe des Spielers vom 16.10.2026; das Bild von Thief's, Rogue's und Assassin Essence Lv.1 und Lv.2 ist damit Thief's Essence Lv.1). Itemfenster, deren Beschreibung länger ist als das Fenster (Set-Boni, Scrollbalken, keine „Type“-Zeile zu sehen), erkennt der Tracker am Titel und am Anfang des Client-Textes (`itemdesc::shows_start`). Stücke, die nicht vollständig erkannt sind, verfallen mit dem Laden („verworfen … nicht vollständig erkannt“ im Protokoll, mit dem, was fehlte: Item-Fenster, Slots, Enchant); die App zeigt dazu keine Meldung (seit 1.3.43, Wunsch des Spielers). Ohne `checked` lehnt der Server Ausrüstung ab. Bis 1.3.33 gingen Stücke, die beim Schließen des Ladens freigegeben wurden, ohne `checked` raus und wurden abgelehnt (der Subjugation Team's Ring von Eitr am 15.10.2026). Für die Shop-Suche gilt dasselbe (seit 1.3.39): ein Stück der markierten Zeile geht erst raus, wenn sein Itemfenster gelesen ist, die Slots darunter gelesen sind und jeder Slot mit Enchant benannt ist (Tooltip, Enchant-Fenster, das nach dem Itemfenster aufging und dessen Bild ein Slot zeigt, oder eindeutiges Bild); ein Itemfenster, das vor der Suche gelesen wurde, liest der Tracker dafür noch einmal. Was nicht vollständig erkannt ist, verfällt beim Schließen der Suche („verworfen: … Ausrüstung der Shop-Suche nicht vollständig erkannt“) und steht mit dem Ladentitel unter „Ausrüstung nicht gespeichert“. Bis 1.3.38 ging ein Stück der Shop-Suche mit dem Itemfenster allein raus und mit jedem Enchant-Fenster erneut; der Server behält in seiner Stunde, womit ein Angebot zuerst kam, also oft das Stück ohne Enchant.
- Die Affixe eines Itemfensters stehen in weißen Kästchen unter der Beschreibung (eine Zeile 21 px hoch, zwei Zeilen 36 px). Seit 1.3.53 liest der Tracker sie zuerst pixelgenau (`exact_box`: schwarze Tahoma 12, `uifont::read_line`, jede gelesene Zeile wird weiß übermalt, bevor die nächste kommt, weil die Unterlängen der ersten Zeile in die zweite reichen; bleibt danach Tinte im Kästchen, gilt es als nicht gelesen) und nur, was die Pixel nicht hergeben (Mauszeiger darüber, andere Farbe), per OCR. Vorher las die OCR „MHP +5%“ als „MHP +506“ (158245_panel.png) und verlor bei zweizeiligen Kästchen das „%“. Gemessen an den 336 geprüften Marktaufnahmen: 102 von 102 Affixen, 0 falsch (vorher 99, 1 falsch). Auch Itemfenster mit Scrollbalken (ohne „Type“-Zeile) bekommen ihre Kästchen jetzt unter dem Ende der Beschreibung gelesen.
- Ist die Map nicht frisch gelesen (nach Umloggen oder Ladebildschirm, bis der Namenskasten zweimal gelesen ist), warten die Zeilen bis zu 30 Minuten auf sie und gehen dann mit ihr raus. Verlässt der Char die Map vorher (Ladebildschirm, Lobby, anderer Char, andere Map bestätigt), verfallen sie. Tracker vor 1.3.18 kannten dieses Warten nicht und schickten die Zeilen ohne Map; so kamen am 16.10.2026 die 154 Preise der Installation `cbedea42` (Lady_Maria, cherpas, Picotto, Retrosdila …) ohne Map an und wurden abgelehnt (dazu 338 Stücke Ausrüstung ohne Itemfenster, ebenfalls ein Zeichen eines alten Trackers). Der Server rät die Map nicht: von den 47 Händlern dieser Zeilen standen 8 je mit Map in der Datenbank, keiner in derselben Stunde.
- Nur Maps des Spiels gehen raus und werden gespeichert, immer unter ihrem vollen englischen Namen (`mapnames::canonical`). Der Tracker liest den Namenskasten auch in den anderen Sprachen des Clients (`assets/roz_maps_lang.tsv`, aus `System\mapInfo_deDE.lub` usw., `tools/map_names.py`): „Sograt-W ste“ eines deutschen Clients (die Lesung behält nur ASCII) ist Sograt Desert, „Nordfeld-H hle 2“ ist Nordfeld Cave 2F. Englische Namen gehen vor und lesen sich wie bisher. Eine Lesung, die keine Map des Spiels ist („Proht a Market S“, 15.10.2026) oder zu mehreren passt („Nordfeld Cave“, „Nordfeld-H hle“ ohne Ebene, „Westh hle Karu“ für West und Western Cave Karu), zählt beim Lesen der Läden wie keine Map: Die Zeilen warten. Map-Stücke mit so einem Namen gehen nicht raus. Der Server lehnt beides mit „keine Map des Spiels“ ab. Was ältere Versionen unter so einem Namen gespeichert haben, benennt der Server beim Start um, wo es eindeutig ist, und nimmt den Rest heraus, vorher mit einer Kopie `markt-vor-mapnamen-JJJJ-MM-TT.sqlite`; was wohin ging, steht in `markt-mapnamen.txt` neben der Datenbank. Trockenlauf gegen eine Kopie: `cargo run --release --example mapnamen -- "%APPDATA%\Grindwatch\markt.sqlite" "%APPDATA%\Grindwatch\debug\markt-test"`.
- Zeilen eines fremden Ladens, dessen Händler aus der Titelleiste nicht gelesen wurde, und Zeilen des eigenen Ladens (kein Händler im Titel) lehnt der Server ab.
- Läden werden auch gelesen, während der Char im Autohunt ist (seit 1.3.27; bis 1.3.26 ruhte das Lesen im Autohunt ganz, und Läden am Jagdplatz blieben ungelesen). Im Autohunt bekommt nur ein Fenster die OCR, dessen Titelleiste pixelgenau „Merchant Shop - “, „Buying Store - “ oder „Shop Search“ zeigt; ist ein Laden offen, auch die Itemfenster daneben. Inventar, Ausrüstung und Statusfenster kosten im Autohunt keine OCR.

Was der Server ablehnt, steht mit Grund in `markt-abgelehnt.txt` neben der Datenbank (Zeit in UTC, Installation gekürzt, Preis oder Map-Stück, Item, Art, Preis, Map, Händler, Grund, Version des Trackers, wie er sie beim Hochladen nennt; die Version steht erst seit 1.3.62 darin; ab 256 KB geht die ältere Hälfte). Im Tracker zeigt der Markt-Status („Von dir seit dem Start …“) die vom Server abgelehnten Preise mit, und `debug/markt-protokoll.txt` sagt, was das Lesen der Läden entschieden hat („zurückgehalten“, „verworfen“, „warten auf sie“ für die Map).

## Unvollständige Preise

Preise ohne Händler oder ohne Map nimmt der Server nicht an und entfernt sie beim Start aus einer Datenbank von vor Version 4. Einzelne Einträge (etwa Ausrüstung ohne Affixe) lassen sich über `markt-bereinigung.json` neben der Datenbank herausnehmen: `[{"id": 15, "item": "Matyr's Leash"}]`. Vorher legt der Server eine Kopie als `markt-vor-bereinigung.sqlite` an, was herausging steht in `markt-bereinigung.txt`.

## Händlernamen

Seit 1.3.22 liest der Tracker den Händlernamen aus der Titelleiste des Ladens Pixel für Pixel in der Schrift des Clients. Davor las ihn die OCR, und der Farbverlauf der Leiste machte aus „Omar“ ein „örnar-“ und aus „MerchiDerchi“ ein „MerchiÖerchi“; solche Lesungen standen in der Datenbank und damit in der Markt-Ansicht unter „Händler · Shop“.

Beim ersten Start mit Datenbankversion 5 nimmt der Server einmalig jeden Händlernamen heraus, den der Pixel-Leser damals nicht liefern konnte: einen mit weniger als 2 oder mehr als 23 Zeichen, ohne Buchstaben, mit doppeltem Leerzeichen oder Steuerzeichen, oder mit einem Zeichen außerhalb von ASCII. Diese Zeilen stammen alle aus der OCR von vor 1.3.22, und Umlaute, Akzente, `<` oder fremde Schriften darin sind Lesefehler („örnar-“ für Omar, „Monéi171iheBÅni<--“ für MoneyInTheBank). Echte Namen können dagegen Umlaute haben (ein Spieler heißt „Hödr“, 16.10.2026), obwohl der Client bei der Namenswahl „Es sind nur englische Buchstaben und Zahlen erlaubt.“ sagt: Seit 1.3.61 liest der Pixel-Leser auch Umlaute, ß, Akzente, die übrigen Zeichen von Latin-1 und der Codepage 1252 sowie die Buchstaben von Latin Extended-A (ş, ğ, ł, č …). Version 5 betrifft nur die alten OCR-Zeilen und bleibt bei ASCII. Der Preis bleibt, und der Tracker zeigt die Zeile als „Händler unbekannt“. Nichts wird auf einen ähnlichen Namen umgeschrieben, nichts gelöscht: Eine Zeile, die so einen Eintrag desselben Angebots ohne Händler in derselben Stunde doppeln würde, bleibt, wie sie gelesen wurde. Lesungen in ASCII („OePhiltns“ für DePhiltris) lassen sich der Datenbank nicht ansehen und bleiben stehen. Die geleerten Zeilen nimmt der Server bei späteren Starts nicht heraus (das gilt nur für Datenbanken von vor Version 4); neue Preise ohne Händler nimmt er weiterhin nicht an. Auf dem Server-PC lief Version 5 am 15.10.2026 und leerte 9 Namen; danach wurden alle Namen der Datenbank von Hand gegen die geprüften Marktaufnahmen gesetzt.

Seit derselben Version bleibt der Händler auch beim Lesen leer, wenn der Tracker die Titelleiste in den Pixeln findet, den Namen dahinter aber nicht genau lesen kann (ein Tooltip oder der Mauszeiger darüber, ein Zeichen, das kein Name haben kann, etwa kyrillisch): dann fragt er nicht mehr die OCR, die solche Namen verstümmelt. Ladentitel (Shop-Suche, Schilder) sind dagegen freier Text und werden mit allen Zeichen der Schrift gelesen („★Silk“).

Vorher legt der Server eine Kopie als `markt-vor-haendlernamen.sqlite` an; was geleert wurde, steht mit dem alten Namen in `markt-haendlernamen.txt` neben der Datenbank. Trockenlauf gegen eine Kopie, ohne die Datenbank anzufassen: `cargo run --release --example haendlernamen -- "%APPDATA%\Grindwatch\markt.sqlite"`.

## Ladenname, Händler und Koordinaten

Das Ladenfenster im Spiel zeigt nur den Händler („Merchant Shop - Petrov“), nicht den Namen des Ladens (das Schild über dem Händler). Die Shop-Suche zeigt umgekehrt den Ladennamen, aber keinen Händler, keine Map und keine Stelle. Der Server führt beides zusammen, wenn derselbe Laden innerhalb von 24 Stunden auf beiden Wegen ankommt: Ein Ladenname, dessen Treffer alle in genau einem gelesenen Laden stehen und mit ihm mindestens zwei Stücke (Item und Preis) teilen, oder eines mit denselben Optionen, ist dieser Laden. Die gemeinsamen Zeilen bekommen Ladenname, Händler, Map und Koordinaten (`source` = `search+store`), der doppelte Eintrag geht.

Seit 1.3.59 bekommen auch die übrigen Zeilen des Händlers, die beim selben Blick in den Laden gelesen wurden (bis 10 Minuten neben einer zusammengeführten Zeile, auch aus einem anderen Upload), den Ladennamen: Ein Laden zeigt, solange er offen ist, ein Schild. Ist ein Ladenname schon genau einem Händler zugeordnet und hatte der Händler keinen anderen, reicht für einen späteren Treffer der Shop-Suche ein gemeinsames Stück. Ein späteres Öffnen desselben Händlers ohne gemeinsames Stück mit einem Treffer bekommt keinen Namen, er kann den Laden inzwischen unter anderem Namen neu aufgemacht haben; zwei Händler mit demselben Ladennamen („Cards“) werden über ein Stück nicht zusammengeführt. Beim ersten Start mit Datenbankversion 6 wendet der Server das einmal auf die vorhandenen Zeilen an (Kopie vorher in `markt-vor-ladentitel.sqlite`). Auf dem Server-PC waren das am 16.10.2026 vier weitere Zeilen von Alabasta („Nordfeldshop b...“) und ein Treffer der Shop-Suche, der in Alabastas Token-Zeile aufging: 7 statt 3 von 144 Ladenzeilen mit Ladenname und Händler. Alle anderen Läden hat keine Shop-Suche getroffen.

Den Ladennamen vom Schild liest der Tracker noch nicht: Auf dem Bild stehen Dutzende Schilder, und welches zum geöffneten Laden gehört, sagt nur die Stelle des Klicks (der Mauszeiger, den das Spiel ins Bild zeichnet). Im Testmodus behält der Tracker dafür seit 1.3.59 vom ersten Scan jedes neu geöffneten Ladens das ganze Bild (`<stem>_bild.png` in `debug/markt-test`, im Meta `whole`, höchstens 300 je Lauf, etwa 4 MB je Bild).

Koordinaten (`pos_x`, `pos_y`) liest der Tracker seit 1.3.48. Alle Ladenzeilen vom 14. bis 16.10.2026 kamen von älteren Versionen, auch der Gang um 10:14 bis 10:16 am 16.10. (1.3.47 lief von 10:05 bis 10:24); deshalb hat keine von ihnen eine Stelle, nachträglich lässt sie sich nicht bestimmen. Seit 1.3.48 trugen bis 11:40 desselben Tages 5502 von 5509 Scans mit gelesener Map die Koordinaten, in allen neun Fenstern (1920×1440); einen Laden hat seitdem niemand geöffnet.
