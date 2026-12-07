# Grindwatch

Farm-Monitor für **Ragnarok Zero Global**: EXP pro Stunde für jeden laufenden Client auf einen Blick: Zeit bis zum Level-Up, Kills, Zeny pro Stunde, Gewicht, Pots und ob der Autohunt läuft. Mehrere Clients gleichzeitig (erprobt mit 10). Auf Wunsch kommen Hinweise per Telegram oder WhatsApp aufs Handy.

## Nur Lesen, kein Eingriff ins Spiel

Der Tracker liest nur, was in den Spielfenstern zu sehen ist: Bildpunkte und die Texterkennung von Windows. Er drückt keine Tasten, klickt nichts an, liest keinen Spielspeicher und verändert nichts am Spiel oder an seinen Dateien. Einzige Ausnahme, nur auf deinen Klick: **Namen im Spiel kürzen** auf der Marktseite (siehe unten). Das Game-Overlay ist ein eigenes Fenster über dem Spiel und lässt jeden Klick ins Spiel durch, außer auf seine kleinen Knöpfe zum Ausblenden, Verschieben und Neustarten der Messung.

## Herunterladen und erster Start

1. Rechts unter **Releases** die neueste Version öffnen und **Grindwatch.exe** herunterladen.
2. Die Datei starten. Windows kennt das Programm nicht und zeigt vielleicht „Der Computer wurde durch Windows geschützt“: auf **Weitere Informationen** und dann **Trotzdem ausführen** klicken.
3. Der Tracker kopiert sich nach `%LOCALAPPDATA%\Programs\Grindwatch`, legt im Startmenü **Grindwatch** an und startet ab dann mit Windows (minimiert). Die heruntergeladene Datei kannst du danach löschen.

Er braucht Windows 10 oder 11 mit einer Windows-Sprache in lateinischer Schrift (Deutsch, Englisch …). Ist in der Windows-Sicherheit „Intelligente App-Steuerung“ eingeschaltet, blockiert Windows den Tracker; dafür gibt es keine Ausnahme.

Im Spiel: Fenstermodus, das Charakterfenster offen (kleine Zeile oder großes „Basic Information“, Alt+V), das Chatfenster mit den EXP-Meldungen, das Inventar offen (Alt+E). Alles Weitere steht im Tracker unter **?** oben rechts.

## Benachrichtigungen per Telegram

In Telegram bei **@BotFather** mit `/newbot` einen eigenen Bot anlegen und den Token, den BotFather schickt, im Tracker beim Papierflieger oben einfügen. Dann deinem Bot `/start` schicken und im Tracker auf **Verbinden** klicken; der Tracker führt dich Schritt für Schritt durch.

Auch Verkaufsstände (seit 1.3.258): Hat ein Char seinen Verkaufsstand eröffnet (der Tracker liest das Setup-Fenster und die Eröffnung), zeigt die Übersicht „Verkaufsstand offen seit …“, und bricht die Verbindung ab oder fliegt der Client aus dem Spiel, kommt die Meldung dazu, wie bei einem jagenden Char.

Woran ein Char gestorben ist (seit 1.3.263): Die Todesmeldung nennt unter „Wie:“ den HP-Verlust in Zahlen (wie viel pro Sekunde, der größte Einbruch zwischen zwei Blicken), einen Stun, Frozen, Stone, Sleep, Fear, Silence, Curse, Poison oder eine Confusion, wenn ihr Symbol kurz vor dem Tod unter der Minimap stand, und, wenn im Spiel die Kampfmeldungen über erhaltenen Schaden eingeschaltet sind, welche Monster in den letzten 10 Sekunden wie oft und wie hart getroffen haben, mit ihrem Namen aus dem Kampflog, und (seit 1.3.270) welche Monster der Char selbst angegriffen hat. So ist ein General Orc von den High Orcs zu unterscheiden: Im Spiel haben beide genau dasselbe Bild, nur der Kampflog nennt den Namen. Ein Kampflog mit solchen Zeilen wird jeden Tick gelesen, damit bei vielen Treffern keine Zeile durchrutscht. Spanische, portugiesische und türkische Clients schreiben erhaltenen und zugefügten Schaden mit demselben Text; dort fehlen die Namen.

Todes-Clips (seit 1.3.295, beim Totenschädel oben, von selbst aus): Stirbt ein Char, speichert der Tracker die 15 Sekunden vor dem Tod als Clip, aus dem Fenster genau dieses Chars, auch wenn andere Fenster davor lagen, und spielt ihn gleich auf der Seite ab. Seit 1.3.296 nimmt Grindwatch dafür jedes Spielfenster selbst auf, solange der Schalter an ist (10 Bilder pro Sekunde über die Fensteraufnahme von Windows, die letzten 20 Sekunden im Speicher, ohne Ton); 1.3.295 nahm NVIDIA Instant Replay, das nur den Bildschirm oder ein Fenster seiner Wahl erwischte. Die letzten 100 Clips bleiben in `%APPDATA%\Grindwatch\todesclips`, nichts davon wird gesendet.

WoE-Clips (seit 1.3.297, beim Emperium oben, von selbst aus; seit 1.3.299 jeder Kampf): Macht einer deiner Chars auf einer WoE-Map einem Spieler Schaden (die Zeile „Sie haben [X] … Schaden zugefügt“ im Kampflog; dafür müssen im Spiel die Kampfmeldungen über zugefügten Schaden an sein), ist das ein Kampf. Trifft er ihn 10 Sekunden lang nicht mehr, speichert der Tracker einen Clip aus dem Fenster dieses Chars: die eingestellten Sekunden vor dem letzten Treffer und 5 danach, sodass ein Fall des Spielers im Clip zu sehen ist. Ob er wirklich fiel, schreibt das Spiel nicht zuverlässig (1.3.297 wartete auf „Du hast … kampfunfähig gemacht“, das im WoE nicht kommt). Treffer auf Emperium und Wächter zählen nicht. Auf beiden Seiten lässt sich einstellen, wie viele Sekunden vor dem Ereignis ein Clip zeigt (5 bis 60). Die WoE-Clips liegen in `%APPDATA%\Grindwatch\woeclips`, die letzten 200 bleiben.

## Kurze Itemnamen im Spiel

Oben auf der Marktseite (nur wenn das Spiel auf diesem PC ist) schreibt **Namen im Spiel kürzen** kurze Itemnamen in die Item-Datei des Spiels (`System\iteminfo_enUS.lub`, die englischen Namen): BluePot statt Blue Potion, HydraC statt Hydra Card, C-BlakWitchHatEarf(B) statt [Costume] Black Witch Hat with Earflaps (Bound). Weniger Buchstaben muss das Spiel in jedem Bild zeichnen, vor allem bei vielen Verkaufsständen. Das Original bleibt in `%APPDATA%\Grindwatch\kurznamen`; ein zweiter Klick auf **Originalnamen im Spiel zurückholen** stellt es wieder her. Das Spiel liest die Namen nur beim Start: **Jeder Client zeigt die neuen Namen erst, wenn du ihn neu startest.** Die Sterne geschmiedeter Waffen (VS, VVS, VVVS statt Very … Strong) stehen in der `data.grf`, die sich nur ändern lässt, wenn kein Client läuft; das macht Grindwatch von selbst, sobald alle Clients zu sind. In der Item-Liste des Markts steht grau neben jedem Item, wie es gekürzt heißt. Grindwatch erkennt kurze und volle Namen und schickt an den Markt immer die vollen. Bringt ein Patch des Spiels die vollen Namen zurück, kürzt Grindwatch sie von selbst neu, solange es läuft: die Itemnamen sofort (die Clients zeigen sie nach ihrem Neustart), die Sterne, sobald die `data.grf` frei ist, also gleich nach dem Patch, bevor der erste Client startet, oder sonst, sobald alle Clients zu sind. Items, die ihren vollen Namen behalten sollen, stehen je in einer Zeile in `%APPDATA%\Grindwatch\kurznamen\voll-lassen.txt`.

## Benachrichtigungen per WhatsApp

Geht über den kostenlosen Dienst CallMeBot (nur für den privaten Gebrauch, nur Text): die Nummer **+34 644 26 33 77** im Handy speichern und ihr in WhatsApp `I allow callmebot to send me messages` schicken. Die Antwort enthält deinen Key. Im Tracker bei der grünen WhatsApp-Sprechblase oben (neben dem Papierflieger) deine eigene Nummer mit Ländervorwahl (`+49 …`) und den Key eintragen und auf **Verbinden** klicken; es kommt eine Testnachricht. Telegram und WhatsApp gehen auch gleichzeitig.

## Updates

Gibt es eine neue Version, erscheint oben im Tracker ein grüner Pfeil mit Punkt (sonst ist dort kein Knopf). Ein Klick zeigt, was neu ist, und **Jetzt aktualisieren** lädt die neue Version, prüft sie (SHA-256) und startet den Tracker neu. Einstellungen, Preise und Protokolle bleiben erhalten. Ohne deinen Klick wird nie etwas installiert. Selbst nachsehen kannst du mit einem Klick auf die Versionsnummer unten rechts. Klappt das Update nicht (kein Netz, Update-Server gerade nicht erreichbar), versucht der Tracker es ein paar Minuten lang von selbst noch mal; **Später** beendet das. Was dabei passiert ist, steht in `update-verlauf.txt` im Datenordner (`%APPDATA%\Grindwatch`).

Wer noch den **RO EXP Tracker** (1.0 oder 1.1) hat, lädt Grindwatch einmal hier herunter und startet ihn. Grindwatch schließt den alten Tracker, übernimmt Einstellungen, Preise, Telegram-Bot und Protokolle aus `%APPDATA%\RO-EXP-Tracker` und entfernt die alte Version samt Autostart und Startmenü-Eintrag. Ab dann geht es per Knopf.

Die Prüfsumme einer heruntergeladenen Datei kannst du selbst vergleichen: in PowerShell `Get-FileHash Grindwatch.exe` ausführen und mit **Grindwatch.exe.sha256** im Release vergleichen.

## Wo deine Daten liegen

Einstellungen, Item-Preise und Protokolle (CSV-Dateien für Excel) liegen in `%APPDATA%\Grindwatch`. Im Tracker unter **?** führt **Datenordner öffnen** direkt dorthin. Läuft etwas schief, steht der Grund in `fehler.txt` in diesem Ordner.

Wie genau EXP/h und „Level-Up in“ sind, was gemessen und was hochgerechnet ist, und wo `levelup-protokoll.csv` die EXP-Zählung an jedem ganz gesehenen Level prüft: [docs/exp.md](docs/exp.md).

## Entfernen

Windows-Einstellungen, **Apps**, **Installierte Apps** (Windows 10: „Apps & Features“), **Grindwatch**, **Deinstallieren**. Das entfernt Programm, Startmenü-Eintrag und Autostart. Der Datenordner `%APPDATA%\Grindwatch` bleibt; den kannst du danach selbst löschen.

Nur den Autostart abschalten: Task-Manager (Strg+Umschalt+Esc), **Autostart-Apps**, **Grindwatch**, **Deaktivieren**.

## Entwicklung

Rust, gebaut wird die Windows-exe mit MinGW:

```
cargo test --release
cargo build --release --target x86_64-pc-windows-gnu
```

Die Tests mit echten Spielaufnahmen brauchen das private Repository `grindwatch-data` neben diesem (oder `GRINDWATCH_FIXTURES`); ohne es werden sie übersprungen. Veröffentlichen: [docs/RELEASE.md](docs/RELEASE.md).

Grindwatch ist ein Fanprojekt und steht in keiner Verbindung zu Gravity oder Gravity Game Unite. Ragnarok ist eine Marke von Gravity Co., Ltd.
