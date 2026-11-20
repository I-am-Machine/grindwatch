# Neue Version veröffentlichen

Seit 14.10.2026 (GitHub-Konto gesperrt) kommen Versionen vom PC, der den Marktserver betreibt. Der Server bietet an:

- `GET /api/v1/update`: die angebotene Version in der Form eines GitHub-Releases (`tag_name`, `assets` mit `Grindwatch.exe` und `.sha256`). Der Tracker fragt beim Start und jede Stunde (bis 1.3.29 alle 6 Stunden) `https://vmd211150.contaboserver.net/api/v1/update` (die Linux-VM, seit 1.3.257; bis 1.3.256 `https://simulatedworlds.tail54f3fd.ts.net`, der PC über Tailscale Funnel), seit 1.3.31 außerdem sofort, wenn der Header `X-Grindwatch-Version` in einer Antwort des Marktservers eine neuere Version nennt (siehe unten).
- `GET /download`: die Downloadseite für neue Spieler, dazu `/download/Grindwatch.exe`, `/download/Grindwatch.exe.sha256`. Von 1.3.213 bis 1.3.298 lag dort auch der Quellcode genau dieser Version (`grindwatch-<Version>-source.zip`, `git archive` ihres Tags); seit 20.11.2026 wird er nicht mehr geteilt: die Release-Skripte legen keinen mehr an und löschen einen alten, und der Server verlinkt und liefert ihn nicht, auch wenn noch einer im Ordner liegt. Seit 1.3.214 spricht die Seite die Sprache des Browsers (`Accept-Language`: Deutsch, Englisch, Französisch, Spanisch, sonst Englisch); `/download?lang=en` wählt sie fest, die Links oben auf der Seite tun das. Die Texte stehen in `page_texts` (`src/market_server.rs`), nicht in `assets/i18n`, weil jede Anfrage ihre eigene Sprache hat; die Release-Notizen bleiben, wie sie sind.

Die Dateien liegen in `%APPDATA%\Grindwatch\release` (`Grindwatch.exe`, `Grindwatch.exe.sha256`, `notizen.md`, `version.txt`).

## Release auf diesem PC (der normale Weg)

```
powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3
```

### Erst die Tests (seit 1.3.168)

Das Skript setzt zuerst Version und Tag. Der Tag ist die Sperre, auf die die anderen Sessions warten: Bei den ersten Läufen mit Tests liefen diese vor dem Tag, und während ihrer rund 20 Minuten veröffentlichten andere Sessions dreimal die nächste Nummer (1.3.165 bis 1.3.167). Dann lässt es auf einer sauberen Kopie dieses Commits (`grindwatch-release`) alle Tests laufen: `cargo test --locked --no-fail-fast` über Bibliothek, Programm und den Ordner `tests`. Ist auch nur ein Test rot, nimmt es Tag und Versions-Commit zurück (der Branch steht wieder, wo er war, die Versionszeile in `Cargo.toml`/`Cargo.lock` des Ordners auch): kein Build, nichts angeboten, nichts installiert. Die Meldung nennt die roten Tests, die ganze Ausgabe steht in `Desktop\Grindwatch\tests-release.txt`. Wird das Skript während der Tests abgebrochen (Fenster zu), bleiben Tag und Versions-Commit stehen: dann `git tag -d v<N>` und den Branch auf den Commit vor „Version <N>“ zurück, solange nichts angeboten wurde.

- Testbilder und Spiel sind Pflicht: `GRINDWATCH_REQUIRE_FIXTURES=1` macht aus jedem Test, der sonst mangels `grindwatch-data` oder `data.grf` übersprungen würde, einen roten. Ein Release, dessen Tests die Bilder nicht hatten, wäre nur dem Namen nach getestet.
- Die Tests schreiben nie in den Datenordner des Trackers, der hier läuft: `GRINDWATCH_HOME` zeigt auf einen leeren Ordner unter `%TEMP%`.
- Gebaut wird im Build-Ordner `target-release-tests` (für alle Sessions derselbe, damit er warm bleibt). Laufen zwei Releases gleichzeitig, könnte cargo das Testprogramm der anderen Kopie für frisch halten; das Skript prüft deshalb, dass `grindwatch` aus seiner Kopie neu gebaut wurde, und bricht sonst ab.
- Schnell (seit dem Abend des 17.10.2026): Die Testprogramme werden mit Optimierung gebaut (`profile.dev.opt-level=1`, Abhängigkeiten 2, nur in `target-release-tests`; die eigenen Builds der Sessions bleiben, wie sie sind; Überlaufprüfungen und Debug-Asserts bleiben an) und laufen alle gleichzeitig, jedes mit seinen Tests auf allen Kernen. Die Ausgabe jedes Testprogramms liegt in `tests-release\`, zusammen in `tests-release.txt` in der Form von cargo. Ein Testprogramm, das nach 15 Minuten nicht fertig ist, gilt als rot, ebenso eines, in dessen Ausgabe keine Ergebniszeile steht (beim Release von 1.3.176 fehlte die Ausgabe der Bibliothekstests im Protokoll, weil PowerShell die Datei nach dem Ende des Programms noch kurz offen hielt; die Tests waren grün, die Zählung meldete 137 statt 1.042; seitdem wird geteilt gelesen). Gemessen am 17.10.2026: Neubau des Crates 1 Minute (vorher 1,5 bis 2), alle Tests zusammen etwa 1 Minute (vorher nacheinander und unoptimiert rund 10: Bibliothek 220–250 s, `client_settings` 115–135 s, `market_exe` 125 s); das ganze Release mit Release-Build etwa 6 statt 18 Minuten. Der erste Lauf nach der Umstellung baut die Abhängigkeiten einmal optimiert (etwa 6 Minuten).
- Dabei ist `tests/market_exe.rs`: Er startet das Programm selbst (`grindwatch --testlauf <Sekunden>`) mit Spielbildern statt Spielfenstern (`GRINDWATCH_FAKE_WINDOWS`, ein Unterordner pro Fenster, die PNGs nacheinander), der echten Windows-Texterkennung, einem eigenen Datenordner und einem Marktserver des Tests auf diesem PC. Drei Fälle: ein offener Laden direkt nach dem Start (wie nach jedem Update), derselbe Laden in der klassischen Oberfläche mit einem Ladenschild über der Minimap (die Lage nach dem Update auf 1.3.154), und Zeilen, die ohne lesbare Map warten, über einen Neustart hinweg. Jedes Mal müssen die Karten des Ladens mit ihrer Map beim Server ankommen; sobald sie da sind, beendet der Test das Programm über die Datei `testlauf-ende` im Datenordner (wie beim Schließen, mit allem Sichern), statt die volle Zeit von 75 Sekunden zu warten. Mit der Minimap-Erkennung von 1.3.154 (vor den verdeckten Zellen, `maptex::COVERED`, seit 1.3.155) schlägt der zweite Fall an wie am 17.10. („Map nicht frisch gelesen: 8 Zeilen warten auf sie“, nichts angekommen).
- Seit dem Abend des 17.10.2026 hat `tests/market_exe.rs` neun Fälle (inzwischen elf), alle auf echten Aufnahmen (wo ein Zustand fehlt, liegt ein Stück einer anderen echten Aufnahme an seiner Stelle darüber), jeder einmal mit absichtlich eingebautem Fehler rot gesehen: das echte Bild vom Vorfall (Mafioso 15:17, SwiftSteels Laden, Schild über der Minimap; 7 Zeilen kommen an, Jur, Composite Bow, Coat, Gladius und Crossbow ohne Itemfenster nicht), ein Ankauf-Laden (als Ankauf, mit Mengen), drei Fenster zugleich (zwei Läden mit eigenem Händler, der dritte ohne lesbare Map wartet und nimmt nie die Map eines anderen Fensters), ein Ausrüstungsteil mit Itemfenster (kommt mit dessen Affixen, die vier anderen Arc Wands ohne Fenster nicht), die Shop-Suche (Angebote unter den Ladentiteln, ohne Map, keins erfunden) und ein jagender Char (OnlySage in Sograt: Name, Level 38, HP, SP, „Sograt Desert (moc_fild13)“, Autohunt an; fremde Fund-Meldungen im zweiten Chat-Reiter zählen nicht). Am Ende schreibt `--testlauf` `testlauf-ergebnis.json` (je Fenster Char, Level, Map, Autohunt, EXP-Zeilen, Kills, Funde, HP, SP, Gewicht). Dazu kam am 17.10. um 23 Uhr EXP aus dem Kampflog über die Zeit: Knechtus_Maximus in Nordfeld Cave 2F, aufgenommen mit `debug/killprobe.flag` (`Knechtus_Maximus|voll`, ganze Fenster über die Fensteraufnahme, nie mit einem fremden Fenster davor), ein Vollbild als Grundlage und 16 Stände des Kampflogs, jeder an seiner Stelle (0, 940): nach dem ersten Stand 15 Kills, vom Bild abgelesen 93.790 Base- und 18.760 Job-EXP, dreimal derselbe Wert 12.523 und zweimal 5.074. Der Tracker zählt sie genau; mit absichtlich eingebautem Fehler (gleicher Wert zählt nur einmal) meldet er 63.670. Die Bilder dieses Falls blättern nicht nach der Uhr weiter, sondern nach den Lesungen des Kampflogs (`GRINDWATCH_FAKE_LOOKS` Lesungen je Bild, gezählt an einer Stelle `GRINDWATCH_FAKE_LOOK_AT`; ohne sie zählen Blicke aufs ganze Fenster), und der Lauf endet, sobald das letzte Bild seine Lesungen hatte (`testlauf-bilder-gezeigt` im Datenordner): Der Tracker lernt den Kampflog erst über seine ersten Lesungen, und wie lange das dauert, hängt von der Auslastung ab (nach der Uhr fehlten unter Last die ersten 4 bis 5 Kills, nach Blicken aufs ganze Fenster die letzten 2). Seitdem beginnt auch die Uhr der Bilder erst mit dem ersten Blick des Programms.
- Nach dem Bauen läuft derselbe Markt-Test noch einmal mit der fertigen Release-exe (`GRINDWATCH_TEST_EXE`, Schritt 2b, etwa 20 Sekunden, Ausgabe in `tests-release-exe.txt`). Fällt er durch (oder schon der Build), nimmt das Skript Version und Tag ebenso zurück; angeboten und installiert wird nichts.
- `--testlauf` läuft nur mit `GRINDWATCH_HOME`, `GRINDWATCH_FAKE_WINDOWS` und einem Marktserver auf diesem PC (`market.server_url` auf 127.0.0.1): kein Fenster, kein Telegram, kein Update, kein eigener Marktserver (also kein Funnel), kein Schließen des laufenden Trackers, kein Blick auf die Fenster dieses PCs. Er läuft also gefahrlos neben dem Tracker hier.
- Bis 1.3.167 lief bei keinem Release ein Test. Sechs Tests waren seit Tagen rot, einer davon wegen eines echten Fehlers: Unter Windows las der Tracker den `Retry-After` des Marktservers nie, ein gebremster Tracker wartete 300 statt der genannten Sekunden. Die anderen fünf hingen an der Last des PCs, an einem nie eingecheckten Testbild oder an einer falschen Annahme des Tests. Und den Weg vom Spielbild bis zum Marktserver prüfte gar kein Test: Nach dem Neustart für 1.3.154 warteten am 17.10.2026 12 Ladenzeilen 18 Minuten auf die Map, weil ein Ladenschild über der Minimap lag.

Das Skript läuft auch direkt aus einem Worktree unter `.claude\worktrees` (es findet den Ordner `Desktop\Grindwatch` über das gemeinsame Git-Verzeichnis); eine private Kopie des Skripts ist nicht mehr nötig und würde die Tests überspringen. Mit `-Name <kurz>` bekommen saubere Kopie und Build-Ordner eigene Namen (`grindwatch-release-<kurz>`, `target-release-<kurz>`).

### Danach

Das Skript setzt die Version, committet und taggt nur `Cargo.toml`/`Cargo.lock`, baut aus einer sauberen Kopie dieses Commits (was andere Sessions im Ordner noch nicht committet haben, geht nicht mit raus), legt exe, Prüfsumme, Notizen (Commit-Titel seit dem letzten Tag) und zuletzt `version.txt` nach `release`, installiert die exe hier (`-NoInstall` lässt das weg) und sichert beide Repos als Bundle nach `OneDrive\Grindwatch-Sicherung`. Vorher also alles committen, was rausgehen soll.

Umlaute in den Notizen: Bis 1.3.57 kamen die Notizen bei den Spielern als „H├ñnger“ statt „Hänger“ an. PowerShell 5.1 liest die Ausgabe von `git log` in der Codepage der Konsole (850) und schrieb das Ergebnis als UTF-8. Seit 1.3.58 schreibt git die Titel in eine Datei, die das Skript als UTF-8 liest, und das Skript bricht vor dem Versions-Commit ab, wenn die Notizen trotzdem Rahmenzeichen, „Ã“ vor einem zweiten Zeichen oder das Ersatzzeichen enthalten. Eine private Kopie des Skripts von vorher macht den Fehler weiter. Der Marktserver repariert solche Zeilen beim Ausliefern (`textfile::unmangle`) und liest `notizen.md` und `version.txt` auch mit BOM, als UTF-16 (`>` in PowerShell) oder ANSI (`Set-Content`). Notizen von Hand also am besten als UTF-8 schreiben (`[IO.File]::WriteAllText(..., New-Object System.Text.UTF8Encoding($false))`).

Zwei Läufe gleichzeitig: Am 17.10.2026 starteten drei Sessions innerhalb von 18 Sekunden 1.3.158. Alle Läufe teilten sich die Temp-Datei für den eigenen Git-Index (`%TEMP%\grindwatch-release-index`); das Ende des einen löschte sie mitten im anderen, der committete einen leeren Stand als „Version 1.3.158“, und `git tag -f` setzte das Tag darauf (ausgeliefert wurde nichts, die Builds scheiterten). Seit 1.3.163 hat jeder Lauf eigene Temp-Dateien (`grindwatch-release-<PID>-…`), der Versions-Commit darf nur `Cargo.toml` und `Cargo.lock` ändern (sonst Abbruch vor dem Commit), und das Tag wird angelegt, bevor sich Zweig oder Ordner ändern, nie über ein vorhandenes: Gibt es `v<Version>` schon, bricht der zweite Lauf mit „gibt es schon“ ab, ohne etwas zu ändern. Bricht ein Lauf nach dem Tag ab (Build fehlgeschlagen), bleibt das Tag stehen: die nächste Nummer nehmen, oder das Tag löschen, solange `version.txt` die Nummer noch nicht nennt.

## Release auf der VM (seit 3.11.2026)

Seit der Marktserver auf der Linux-VM läuft (docs/marktserver.md, „Auf der Linux-VM“), wird dort auch gebaut und getestet, nichts mehr auf dem Spiele-PC (Builds neben den Clients ließen sie abstürzen):

```
ssh grindwatch-vm 'cd /root/grindwatch && tools/vm/release.sh 1.3.255'
```

Das Skript tut, was `release-local.ps1` am PC tut: Versions-Commit (nur `Cargo.toml`/`Cargo.lock`) und Tag (die Sperre, nie über ein vorhandenes), dann das Test-Gate `tools/vm/vm-gate.sh` (alle Testprogramme mit Bildern und `data.grf`, etwa 5 Minuten warm; vorher löscht es Build-Zwischenstände in `/root/target-tests`, die seit 20 Stunden unbenutzt sind, weil der Ordner sonst um rund 30 GB am Tag wächst, und es baut nicht, wenn auf der Platte des Marktservers weniger als 10 GB frei sind), dann der Windows-Build (`--target x86_64-pc-windows-gnu`, rund 7 Minuten), dann die Dateien nach `/srv/grindwatch/release` (exe, Prüfsumme, Notizen, zuletzt `version.txt`; seit 20.11.2026 kein Quell-Zip mehr); der Server dort bietet die Version binnen 2 Sekunden an. Rot nimmt Version und Tag zurück. Vorher den Stand per Bundle zur VM bringen (`git bundle create …`, `scp`, dort `git fetch`/`merge --ff-only`; die VM hat kein GitHub).

Was dort nicht läuft: `tests/market_exe.rs` (echte Windows-OCR auf der gebauten exe). An seine Stelle tritt der Tracker des Betreibers auf dem PC: Er installiert die Version zuerst (Download von der VM, gedrosselt, dann wie `release-local.ps1` Schritt 4: alte exe nach `Grindwatch.alt.exe`, neue an ihre Stelle, starten), und läuft sein Fenster sie eine Minute ohne Programmfehler, meldet seine Update-Leitung das der VM (`window=`, `betreiber.json`), und erst dann geht sie an die Spieler mit automatischem Update (`X-Grindwatch-Tested`). Für die erste Version von der VM, die noch kein Tracker so meldet, `release/getestet.txt` von Hand.

## Früher: GitHub (gesperrt)

`version` in `Cargo.toml` (und `Cargo.lock`) erhöhen, committen, auf `main` pushen. Der Workflow `.github/workflows/release.yml` sieht, dass es zu dieser Version noch kein Release gibt, baut die exe, legt das Release `v<version>` mit `Grindwatch.exe` und `.sha256` an (Notizen: Commit-Titel seit dem letzten Tag) und legt dieselben zwei Dateien auf `gh-pages` für die Downloadseite. Ab dann zeigt jeder laufende Tracker den Update-Knopf (spätestens nach 6 Stunden oder sofort mit „Nach Updates suchen“ bzw. Neustart). Pushes ohne neue Version bauen nichts.

Ohne Versionssprung gibt es keinen Knopf: Der Tracker bietet nur Versionen an, die höher sind als seine eigene.

## Von Hand mit `tools/release.sh`

### Einmalig

- `gh auth login` mit einem Token, das Releases in `grindwatch` schreiben darf (Fine-grained Token: nur `grindwatch`, Contents: Read and write).
- Den Versions-Commit vor dem Release pushen: Das Release setzt seinen Tag auf den aktuellen Stand von `main` auf GitHub.

### Release

```
tools/release.sh --dry-run 1.2.0        # nur bauen und Prüfsumme, nichts wird gesendet
tools/release.sh 1.2.0 notizen.md       # veröffentlichen
```

Das Skript

1. bricht ab, wenn die Version nicht neuer ist als `Cargo.toml` und das letzte Release,
2. setzt die Version in `Cargo.toml` und baut `cargo build --release --target x86_64-pc-windows-gnu`,
3. legt `dist/v1.2.0/Grindwatch.exe` und die `.sha256` daneben an,
4. legt das Release als Entwurf an, lädt beide Dateien über `uploads.github.com` hoch, vergleicht Größe und GitHubs eigene Prüfsumme und veröffentlicht erst dann (ein Entwurf ist für den Tracker unsichtbar; geht etwas schief, löscht das Skript den Entwurf),
5. committet `Cargo.toml`/`Cargo.lock` als „Version 1.2.0“ und setzt den Tag `v1.2.0`, beides nur lokal.

Es pusht keinen Code; den Versions-Commit danach selbst pushen. Ohne `notizen.md` werden die Commit-Titel seit dem letzten Tag die Notizen. Die Notizen (Markdown) sehen die Spieler im Update-Fenster als Text; nachträglich auf GitHub ändern geht jederzeit.

## Was beim Spieler passiert

1. Neue Version gefunden: oben erscheint „Update 1.2.0“. Ohne Klick passiert nichts, außer der Spieler hat „Auto-Update“ eingeschaltet (seit 1.3.103, siehe unten).
2. „Jetzt aktualisieren“: Download nach `Grindwatch.download` neben der exe, Prüfung gegen die SHA-256 (aus der `.sha256`, sonst aus dem Release-Text, sonst GitHubs `digest`).
3. Tausch: die laufende exe wird zu `Grindwatch.alt.exe` umbenannt (das erlaubt Windows), die neue bekommt ihren Namen. Startmenü und Autostart zeigen weiter auf denselben Pfad.
4. Die neue exe startet mit `--nach-update`, schließt das alte Fenster wie bei jedem neueren Start, zeigt „Aktualisiert auf 1.2.0“ und löscht die `.alt.exe`.
5. Startet die neue nicht oder endet sofort, bekommt die alte exe ihren Namen zurück und läuft weiter, mit einer Meldung.

Spieler mit dem alten RO EXP Tracker (1.0 und 1.1 fragen ein Repo ab, das es nicht gibt) laden Grindwatch einmal von Hand und starten ihn. Er schließt den alten Tracker, zieht `%APPDATA%\RO-EXP-Tracker` nach `%APPDATA%\Grindwatch` um und entfernt altes Programm, Autostart, Startmenü-Eintrag und den Eintrag unter Apps (`src/legacy.rs`).

## Wenn etwas schiefgeht

- Fehlerhafte Version veröffentlicht: eine neue, höhere Version mit dem Fix veröffentlichen. Der Knopf bietet nur neuere Versionen an, ein Zurück gibt es nicht.
- Tracker startet nach einem Update nicht mehr: im Ordner `%LOCALAPPDATA%\Programs\Grindwatch` die `Grindwatch.exe` löschen und `Grindwatch.alt.exe` in `Grindwatch.exe` umbenennen, oder die exe neu herunterladen.

## „Der Update-Knopf geht nicht“

Was der Tracker beim Spieler tut, steht in `%APPDATA%\Grindwatch\update-verlauf.txt` (seit 1.3.28): jede Prüfung mit Ergebnis, „Installation angefordert“, Download mit Bytes, Tausch, Start der neuen Version, jeder Fehler mit der Ursache und ob noch mal versucht wird. Diese Datei zuerst anfordern.

Was Tracker und Server selbst abfangen (1.3.28, 1.3.30, 1.3.31 und 1.3.33):

- Bis 1.3.27 lud „Jetzt aktualisieren“ die Datei zu dem Release, das die letzte Prüfung gefunden hatte. Kam zwischen Prüfung und Klick eine neuere Version raus (am 15.10.2026 alle paar Minuten), lieferte `/download/Grindwatch.exe` die neue Datei, die Größe passte nicht zum alten Release, und jeder Versuch endete mit „Der Download ist unvollständig“, auch „Noch mal versuchen“, bis zur nächsten Prüfung sechs Stunden später. Seit 1.3.28 prüft die Installation erst, was gerade angeboten wird.
- Alte Tracker behalten ihren Code. Am 15.10.2026 traf es einen echten Spieler: 1.3.29 kam 15 Minuten nach 1.3.28, sein alter Tracker lud um 14:49 und 14:50 zweimal die ganze exe und verwarf sie. Seit 1.3.30 gibt der Server Trackern bis 1.3.27 (am User-Agent `Grindwatch/1.3.x` erkannt) keine Größe mehr (`size` 0). Sie prüfen dann nur gegen die frisch geholte Prüfsumme, ein Release zwischen Prüfung und Klick schadet nicht mehr. Wer schon vorher ein Release mit Größe gemerkt hat, braucht einmal eine frische Prüfung: Klick auf die Versionsnummer unten rechts oder Tracker neu starten.
- Seit 1.3.30 prüft der Tracker jede Stunde statt alle sechs Stunden, damit der Knopf am Release-Tag zeitnah erscheint.
- Seit 1.3.31 nennt der Marktserver in jeder Antwort die angebotene Version im Header `X-Grindwatch-Version` (aus `version.txt` im `release`-Ordner, höchstens alle 30 Sekunden neu gelesen; ohne vollständiges Release kein Header). Der Tracker liest ihn bei jedem Upload von Preisen (bis alle 2 Minuten) oder Map-Werten und bei jeder Abfrage der Markt-Seite mit. Nennt er eine neuere Version als die eigene und als die schon gefundene, prüft der Tracker sofort, der Knopf erscheint also wenige Minuten nach dem Release statt bis zu einer Stunde später. Was angeboten wird, entscheidet weiter die Prüfung, nicht der Header: Höchstens eine solche Prüfung alle 5 Minuten, und eine Version, die die Prüfung nicht findet (veralteter Header, anderer Marktserver), löst keine weitere aus. Im `update-verlauf.txt` steht dann „Hinweis vom Marktserver: Version … im Angebot“ vor der Prüfung. Das hilft nur Trackern, die selbst schon 1.3.31 oder neuer haben, und nur solange sie Marktverkehr haben (Läden ansehen, jagen mit geteilten Map-Werten, Markt-Seite); ein Tracker ohne Marktverkehr bleibt bei der stündlichen Prüfung. Ältere Tracker ignorieren den Header.
- Seit 1.3.85 hält jeder Tracker eine Leitung zum Marktserver offen: `GET /api/v1/update/wait?have=<Version>`. Der Server antwortet erst, wenn eine andere Version als `have` angeboten wird (`version.txt` höchstens alle 2 Sekunden neu gelesen), sonst nach 55 Sekunden mit „nichts Neues“ (204), und der Tracker öffnet sofort die nächste (kürzer als die Zeit, nach der Proxys und Tunnel eine stille Verbindung oft schließen). Nennt die Antwort eine neuere Version, sucht der Tracker sofort nach dem Update, der Knopf erscheint Sekunden nach dem Release, auch bei einem Tracker ohne Marktverkehr. Schlägt diese Suche fehl (der Server startet gerade für das Release neu), fragt die Leitung nach 5, 10, 20 … Sekunden wieder. Offene Leitungen zählen nicht zu den 32 gleichzeitigen Verbindungen für Uploads (eigene Grenze 1000). Im `update-verlauf.txt` steht „Leitung zum Marktserver: Version … im Angebot“. Die stündliche Prüfung bleibt als Rückfall; Tracker vor 1.3.85 haben die Leitung nicht.
- Seit 1.3.103 gibt es automatische Updates, seit 1.3.105 als Toggle „Auto-Update“ neben der Versionsnummer unten rechts (`auto_install` in `config.json`, aus, bis der Spieler ihn einschaltet; in 1.3.103 hieß er `auto_update`, stand im Update-Fenster und war von selbst an, ein gespeichertes `auto_update` gilt deshalb nicht). Dann installiert der Tracker selbst, wie nach dem Klick, aber nur, während kein Laden und keine Shop-Suche offen ist und keine Ladenzeile auf ihre Map wartet (der Neustart würde sie verlieren). Seit 1.3.127 nimmt er nur eine Version, die auf diesem PC getestet ist: der Tracker hier (der Marktserver) läuft genau diese Version, und sein Fenster läuft seit `market_server::TEST_TIME` (seit 1.3.129 1 Minute, davor 2) ohne Aussetzer (`market_server::window_alive`, jeder Frame), und seit 1.3.129 gab es in diesem Lauf keinen Programmfehler (Panic, in `fehler.txt`; `update::note_panic`). Dann nennt der Server sie in jeder Antwort im Header `X-Grindwatch-Tested`, die Update-Leitung der Tracker (`tested=` in der Anfrage) hört es sofort, und sie installieren sofort (bis 1.3.128 innerhalb von 20 Sekunden). Seit 1.3.129 nimmt auch ein Wiederholversuch nach einer fehlgeschlagenen automatischen Installation nur die getestete Version: schlug sie fehl, weil der Marktserver gerade für das nächste Release neu startete, wartet dieses, bis es selbst getestet ist (im `update-verlauf.txt`: „automatisch: Version … ist auf dem Server-PC noch nicht getestet, sie wartet“). Hängt das Fenster hier (wie 1.3.109), geht die Version nie von selbst raus; mit `-NoInstall` releast, auch nicht, bis sie hier läuft. Bis 1.3.126 wartete der Tracker, bis eine Version 30 Minuten angeboten wurde (der Nutzer am 17.10.2026: höchstens 2 Minuten, nachdem sie bei ihm ohne Probleme lief); Tracker bis 1.3.126 tun das weiter, bis sie einmal auf 1.3.127 oder neuer sind. Auf dem PC mit dem Marktserver (`market.server_on`) installiert nie der Tracker, dort tut es `tools\release-local.ps1`. Im `update-verlauf.txt` steht „automatisch: Version … wird installiert“.
- Kein Netz, Server nicht erreichbar, Funnel gerade weg: der Tracker versucht es nach 5, 15, 30, 60, 120 und 240 Sekunden von selbst noch mal, jedes Mal mit frischer Prüfung; „Später“ beendet das. Nach jedem anderen Prüffehler (auch Zertifikat, HTTP-Fehler) kommt die nächste Prüfung nach 15 Minuten statt nach sechs Stunden.
- Seit 1.3.33 bewacht der Tracker auf diesem PC (der mit dem Marktserver hinter Funnel) den öffentlichen Weg selbst: alle 10 Minuten holt er die Ingress-Adressen aus dem öffentlichen DNS und fragt über jede `/api/v1/health` unter dem öffentlichen Namen, wie `curl --resolve` (Einzelheiten in `docs/marktserver.md`, „Tailscale Funnel“). Antwortet zweimal hintereinander kein Ingress, führt er `tailscale funnel reset` und das `funnel --bg` vom Start aus, prüft nach 1 und 3 Minuten wieder und versucht es von selbst höchstens alle 30 Minuten. Am 15.10.2026 war der Funnel dreimal für alle weg, ohne dass es hier jemand merkte; jetzt steht jede Änderung mit Uhrzeit in `%APPDATA%\Grindwatch\funnel-verlauf.txt`, und die Markt-Seite zeigt „öffentlich erreichbar (geprüft HH:MM)“ oder „Öffentlich gestört seit HH:MM“ mit dem Knopf „Jetzt neu einrichten“. Was die Wache nicht abfängt: Grindwatch läuft hier gar nicht (Funnel antwortet dann 502, siehe unten).

Was von hier aus zu prüfen ist:

1. Der öffentliche Weg, nicht der von diesem PC: MagicDNS löst `simulatedworlds.tail54f3fd.ts.net` hier auf die Tailscale-Adresse des Knotens auf, ein Ausfall des Funnel ist von hier unsichtbar (am 15.10.2026 war er 09:20 bis etwa 12:50 für alle weg, von hier ging alles). Die Ingress-Adressen holen und über sie fragen:

   ```
   nslookup simulatedworlds.tail54f3fd.ts.net 1.1.1.1
   curl --resolve simulatedworlds.tail54f3fd.ts.net:443:<Ingress-IP> https://simulatedworlds.tail54f3fd.ts.net/api/v1/update
   curl --resolve simulatedworlds.tail54f3fd.ts.net:443:<Ingress-IP> -o nul -w "%{http_code} %{size_download}" https://simulatedworlds.tail54f3fd.ts.net/download/Grindwatch.exe
   ```

   Dasselbe mit dem Code der Wache (öffentliches DNS über HTTPS, WinHTTP über jede Ingress-Adresse, ändert nichts): `cargo run --example funnelprobe`. Hängt der TLS-Handshake oder schließt der Ingress sofort: zuerst `funnel-verlauf.txt` ansehen (seit 1.3.33 versucht die Wache selbst, Funnel neu einzurichten), sonst von Hand `tailscale funnel reset`, dann `tailscale funnel --bg --https=443 http://127.0.0.1:8787`. Das brachte am 15.10.2026 um 18:38 den Ausfall seit etwa 17:02 zurück (zwei Ingress-Adressen nach 30 Sekunden, die dritte nach 2 Minuten), `tailscale down`/`up` hatte nicht geholfen. Antwortet Funnel mit 502, läuft Grindwatch hier nicht (nichts auf `127.0.0.1:8787`): Grindwatch starten. Ob Spieler ankommen, zeigt `%APPDATA%\Grindwatch\zugriffe\<Jahr-Monat>.csv` (nur exe-Downloads, Aufrufer „Grindwatch 1.3.x“ ist der Knopf) und in `markt.sqlite` die `received_at` fremder `install`-IDs.

2. Der Weg des Trackers mit dem echten Client-Code (WinHTTP, Prüfung, Prüfsummen-Datei, Download, Prüfung, Tausch) in einen Temp-Ordner, ohne dass sich auf diesem PC etwas ändert:

   ```
   cargo run --example updateprobe -- https://simulatedworlds.tail54f3fd.ts.net/api/v1/update 1.3.10
   ```

   Das geht von hier über MagicDNS, prüft also den Code, nicht den Funnel.

3. Beim Spieler, solange er eine Version vor 1.3.28 hat: Klick auf die Versionsnummer unten rechts (frische Prüfung), dann „Jetzt aktualisieren“ oder „Noch mal versuchen“; oder die exe von der Downloadseite neu starten, sie ersetzt die installierte.

## Testen ohne GitHub

`GRINDWATCH_UPDATE_URL` ersetzt die Adresse der Release-JSON (auch unter Windows), z. B. ein Ordner mit `latest.json` und der exe hinter `python -m http.server 8123`:

```
set GRINDWATCH_UPDATE_URL=http://127.0.0.1:8123/latest.json
```

In `latest.json` dann `tag_name` und unter `assets` die `browser_download_url` auf denselben Server. Linux-Entwicklungsbuilds prüfen nur, wenn die Variable gesetzt ist.
