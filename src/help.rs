//! The short guide for players: shown in the app ("?" at the top, opened by itself on the very
//! first start) and shipped as `Anleitung.txt` (see the test below, which keeps both the same).

pub struct Section {
    pub title: &'static str,
    pub items: &'static [&'static str],
}

pub const TITLE: &str = "Grindwatch: Kurzanleitung";

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Was das Programm macht",
        items: &[
            "Es zeigt für jeden laufenden Ragnarok-Zero-Client EXP pro Stunde, Zeit bis zum Level-Up, Kills, Zeny pro Stunde, Gewicht und ob der Autohunt läuft. Mehrere Clients gleichzeitig (erprobt mit 10).",
            "Es liest nur, was in den Spielfenstern zu sehen ist (Bildpunkte und die Texterkennung von Windows). Es drückt keine Tasten, klickt nichts an, liest keinen Spielspeicher und verändert nichts am Spiel oder an Windows.",
        ],
    },
    Section {
        title: "Erster Start",
        items: &[
            "Windows kennt das Programm nicht und zeigt vielleicht „Der Computer wurde durch Windows geschützt“. Wenn du die Datei von jemandem hast, dem du vertraust: auf „Weitere Informationen“ und dann auf „Trotzdem ausführen“ klicken.",
            "Der Tracker kopiert sich nach %LOCALAPPDATA%\\Programs\\Grindwatch, legt einen Eintrag im Startmenü an und startet ab dann mit Windows (minimiert). Die heruntergeladene Datei kannst du danach löschen. Eine neuere Version startest du einfach genauso, sie ersetzt die alte.",
            "Updates: Gibt es eine neue Version, erscheint oben ein grüner Pfeil mit Punkt; sonst ist dort kein Knopf. Ein Klick zeigt, was neu ist; „Jetzt aktualisieren“ lädt sie, prüft sie und startet den Tracker neu. Einstellungen und Protokolle bleiben erhalten. Selbst nachsehen: Klick auf die Versionsnummer unten rechts. Klappt das Update nicht (kein Netz, Update-Server gerade nicht erreichbar), versucht der Tracker es ein paar Minuten lang von selbst noch mal; „Später“ beendet das. Was dabei passiert ist, steht in update-verlauf.txt im Datenordner. Neben der Versionsnummer unten rechts steht „Auto-Update“ (aus, bis du es einschaltest): Dann aktualisiert sich der Tracker selbst, sobald eine neue Version auf dem PC des Marktservers 2 Minuten ohne Hänger gelaufen ist (meist wenige Minuten nach dem Erscheinen), und nie, während ein Laden oder die Shop-Suche offen ist.",
            "Ist in der Windows-Sicherheit „Intelligente App-Steuerung“ (Smart App Control) eingeschaltet, blockiert Windows das Programm, und es gibt dafür keine Ausnahme. Dann läuft der Tracker auf diesem PC nicht.",
        ],
    },
    Section {
        title: "Einstellungen im Spiel",
        items: &[
            "Fenstermodus statt Vollbild.",
            "Das Charakterfenster offen lassen: die kleine Zeile mit Lv, Name, HP und SP oder das große Fenster „Basic Information“ (Alt+V schaltet um), egal wo, auch im deutschen, französischen, spanischen, portugiesischen, indonesischen oder türkischen Spiel („Grundinformationen“ und so weiter). Daran erkennt der Tracker den Char; Name und Stufe liest er Buchstabe für Buchstabe aus dem Bild, im großen Fenster auch HP, SP und Gewicht. Liegt die Skill-Leiste über der Stufenzeile, reicht der Name, die Stufe kommt, sobald sie zu sehen ist. Das Gewicht steht im großen Fenster ganz unten: liegt die Skill-Leiste (oder ein anderes Fenster) über dieser Zeile, fehlt es, und beim Char steht „Skill-Leiste über Gewicht“ bzw. „Gewicht verdeckt“. Nach einem Update oder Neustart des Trackers behält jedes Spielfenster seinen Char, wenn dasselbe Spiel noch läuft und Karte und EXP-Leiste unten noch passen; sonst muss das Charakterfenster kurz offen sein.",
            "Einen neuen Char übernimmt der Tracker erst, wenn er dessen Namen etwa 10 Sekunden lang gleich gelesen hat. Leicht verlesene Namen bekannter Chars ordnet er dem richtigen Char zu. Sollte doch ein falscher Name auftauchen: auf der Telegram- oder WhatsApp-Seite (Papierflieger oder grüne Sprechblase oben) unter „Charaktere“ auf „Entfernen“ klicken.",
            "Namen mit Umlauten, ß, Akzenten und anderen Sonderzeichen (Hödr, Señor, Şükrü) liest der Tracker Buchstabe für Buchstabe aus dem Bild. Bleibt ein Char trotzdem drei Minuten bei „Name wird erkannt…“, schickt der Tracker einmal, was er gelesen hat, an den Marktserver: die Zeilen zu diesem Char aus der Datei namen-protokoll.txt im Ordner debug und ein Bild des Charakterfensters (nur dieses Fenster, nicht das ganze Spielbild). Damit lässt sich die Erkennung verbessern, ohne dass du Dateien schicken musst. Muss der Tracker ein Spielfenster vom Bildschirm ablesen, weil Windows auf diesem PC keine Fensteraufnahme anbietet, geht nie ein Bild mit, nur die Zeilen: auf dem Bildschirm könnte an der Stelle ein anderes Programm liegen.",
            "Das Chatfenster offen lassen, mit dem ersten Tab vorn (deutscher Client: „Kampfmeldung“), und dort die EXP-Meldungen und die Item-Meldungen („You got …“) einschalten. Größe und Platz sind egal: eine Zeile Höhe reicht, es darf auch das ganze Spielfenster füllen. Der Kampflog darf auch als eigenes Fenster neben dem Chat stehen: dann liest der Tracker beide, die EXP aus dem Kampflog und die Items aus dem Chat. Deutscher oder englischer Spiel-Client ist egal: die Kampfmeldungen sind in beiden englisch, und der Tracker erkennt das Chatfenster an seinen Pixeln, nicht am Namen des Tabs.",
            "Das Inventar offen lassen (Alt+E): daraus kommen Gewicht und „Inventar voll in“. Aber nicht direkt unter den Char schieben: dort verdeckt es die HP-Leisten der Monster, über die die Kills gezählt werden. Mit dem großen Fenster „Basic Information“ kommt das Gewicht von dort, dann braucht es das Inventar nur für die Pots (Tab mit den Tränken).",
            "Die Minimap oben rechts eingeblendet lassen: darunter stehen Kartenname und Autohunt-Symbol. Fehlt das Namensfeld (klassischer Look), erkennt der Tracker die Karte an der Minimap selbst: er vergleicht sie mit den Minimap-Bildern aus der data.grf des Spiels auf diesem PC (einmal im Hintergrund gelesen, nichts wird am Spiel verändert). Tragen mehrere Felder denselben Namen (Prontera Field, Geffen Field, Sograt Desert, Payon Forest, Mt. Mjolnir), sagt die Minimap, welches es ist, und der Tracker schreibt das Feld dazu: „Prontera Field (prt_fild08)“. Ist die Minimap verdeckt, bleibt das zuletzt erkannte Feld bis zum nächsten Ladebildschirm stehen; war sie es von Anfang an, steht nur der Name. Nach einem Ladebildschirm (Warp, Teleport, Relog) warten Loot, Kills und EXP, bis der Name der Map dahinter gelesen ist, und zählen dann für sie. Gelingt das eine Minute lang nicht, zählen sie für keine Map statt für die verlassene, und der Char zeigt den Hinweis „Map nach dem Teleport nicht gelesen“.",
            "Charakterbild: bei jedem Char einmal das Ausrüstungsfenster öffnen (Alt+Q) und etwa 10 Sekunden offen lassen. Der Tracker übernimmt das Bild automatisch, auch bei neuen Chars. Nur das eigene Fenster („Equipped Items“) zählt: die Ausrüstung eines anderen Spielers, aus der Party-Liste geöffnet, zeigt denselben Rahmen mit dem anderen Char darin und wird nicht übernommen.",
            "Spielfenster dürfen von anderen Fenstern verdeckt sein, aber nicht minimiert. Fehlt etwas, steht beim Char ein gelber Hinweis.",
        ],
    },
    Section {
        title: "Windows",
        items: &[
            "Anzeigeskalierung: Steht Windows auf 125 % oder mehr, vergrößert es das Spielfenster unscharf, dann kann der Tracker nichts lesen. Er meldet das beim Char und sagt, was hilft.",
            "Windows 10 zeichnet um jedes Spielfenster, das der Tracker liest, einen gelben Rahmen. Das ist ein Hinweis von Windows und harmlos; unter Windows 11 schaltet der Tracker ihn ab.",
            "Die Texterkennung braucht eine Windows-Sprache mit lateinischer Schrift (Deutsch, Englisch, Französisch, Polnisch …). Fehlt sie, erscheint oben ein Hinweis mit den Schritten.",
        ],
    },
    Section {
        title: "Die Werte",
        items: &[
            "EXP/h: Base-EXP pro Stunde aus der Kampfmeldung. Die erste Zahl kommt nach etwa 2 Minuten. Ein kleiner Kampflog kommt in einer Party nicht mit allen Zeilen mit: dann richtet sich die Menge nach dem EXP-Balken, sobald der sich ein paar Pixel bewegt hat (bei hohem Level kann das eine halbe Stunde dauern), und in der Statuszeile steht „Kampflog zeigt zu wenige Zeilen“. Mit „≈“ ist die Zahl grob über den EXP-Balken geschätzt, weil kein Chatfenster EXP zeigt.",
            "Level-Up in: wann der nächste Base-Level kommt, als Spanne (etwa „1:40–2:05 h“). Sie rechnet mit der Base-EXP der letzten Stunde Jagdzeit, nicht mit den 15 Minuten von EXP/h: eine Party-Pause, ein Teleport oder eine Minute ohne Mobs würde die Zeit sonst um ein Vielfaches verschieben. Pausen, in denen die Messung ruht, zählen nicht zur Jagdzeit. Solange die Sitzung kurz ist, zählt dazu, wie schnell der Char früher auf dieser Map gelevelt hat (der Tracker merkt sich jede Viertelstunde Jagd), nach einer Stunde Sitzung zur Hälfte, nach drei zu einem Viertel. Die Spanne kommt daher, wie stark diese Viertelstunden schwankten, und dass der Tracker den Rest des Levels nur auf einen Pixel des Balkens genau sieht (auf Level 67 sind das etwa acht Minuten Party-Jagd). Kurz vor dem Level steht darum „< 14 min“. Im Overlay steht eine Zeit, der Tooltip in der Übersicht sagt, womit gerechnet wurde. Ohne EXP-Zeilen im Kampflog gilt die grobe Schätzung über den Balken. Kills: eigene Kills seit Beginn der Messung (neu bei jedem Mapwechsel), Kills der Party zählen nicht mit.",
            "Zeny/h: Wert der aufgehobenen Items beim NPC-Händler, nur bei eingeschaltetem Autohunt. Eigene Verkaufspreise trägst du über den Beutel oben ein.",
            "Inventar voll in: Zeit, bis das Gewicht die Grenze des Autohunts (68 %) erreicht. Hebt ein Char beim Farmen nichts auf (das Gewicht steigt über 10 Minuten und 100 Kills nicht), steht dort „lootet nicht“: sein Inventar wird nicht voll, der Storage Plan lässt ihn aus. Für Chars, die nie looten (etwa Leecher), gibt es in der Übersicht neben dem Namen den Schalter „Loot“: aus, und der Char bekommt keine Hinweise mehr zu Item-Meldungen, geschlossenem Inventar oder unlesbarem Gewicht. Pots und Converter zählen weiter.",
            "Pots-Modus: der Tracker erkennt bei jedem Char selbst, welche Pots der Autopot für SP und für HP nimmt, auch mehrere zusammen, etwa Blue Herb und Blue Potion. Bekannte SP-Pots, die der Autopot erst nimmt, wenn die ersten alle sind (etwa Blue Herbs hinter Cheese), zählen gleich mit. Ein Item zählt als Pot, wenn der Autopot es beim Farmen nimmt und die SP- oder HP-Leiste dabei immer wieder deutlich steigt, bei Items, die der Tracker nicht kennt, bei den meisten Malen. Dafür das Inventar beim Farmen im Tab mit den Tränken offen lassen. Fly Wings und Items, die der Char findet (Blue Herbs, Honey), zählen nicht. Sobald Pots erkannt sind, ist der Pots-Modus an: der Tracker zählt sie, zeigt, wie lange sie noch reichen, und meldet, wenn sie knapp werden oder das Inventar nicht im Tab mit den Tränken steht. Ohne Pots-Modus gibt es keine Pots und keine Nachrichten über Pots.",
            "In der Ansicht eines Chars lässt sich der Pots-Modus auch fest an- oder ausschalten (Automatisch, An, Aus). An sagt der Tracker, was ihm zum Erkennen noch fehlt. Ein Item lässt sich dort auch selbst zuordnen oder herausnehmen.",
            "Converter: genauso erkennt der Tracker die Elemental Converter (Fire, Water, Earth, Wind), die der Autohunt nimmt. Er zählt sie im selben Tab, zeigt, wie lange sie reichen, und meldet sich, bevor sie alle sind. Wie lange sie reichen, steht fest: ein Converter hält 20 Minuten (Item-Text des Spiels), beim Farmen nimmt der Autohunt also 3 pro Stunde, 49 Converter reichen 16 Stunden 20 Minuten.",
            "Pfeile: Pfeile stehen nicht im Tab mit den Tränken, darum zählt der Tracker sie auf der Skillleiste. Dafür die Pfeile in einen Platz der Skillleiste (oder der Item-Schnellplätze darunter) legen und die Leiste nicht mit anderen Fenstern verdecken. Der Tracker erkennt den Platz am Pfeil-Bild, liest die Zahl darin, zeigt beim Char und im Overlay, wie lange die Pfeile beim Farmen noch reichen, und meldet sich wie bei den Pots, wenn sie nur noch etwa eine Stunde reichen und wenn sie alle sind.",
            "Viel-Potter: im Pots-Modus ist das Inventar erst voll, wenn das Gewicht ohne die Pots des Autopots die Grenze erreicht. Was er trinkt, füllt das Inventar nicht. Danach richten sich Farbe, Warnungen, „Inventar voll in“, der Storage Plan und die Nachrichten (Telegram, WhatsApp) zum Gewicht. Auch die Zunahme pro Stunde lernt der Tracker dann am Gewicht ohne Pots: Pots, die er aus dem Lager holt oder kauft, während der Autohunt läuft, zählen nicht als Beute, und was er trinkt, drückt die Werte der Map für die anderen Chars nicht. Liegt das ganze Gewicht nur wegen der Pots über der Grenze (zu viele Pots dabei), hebt der Autohunt trotzdem nichts auf: dann steht dort „voll · durch Pots“, bis der Autopot genug getrunken hat. Steigt das Gewicht nicht, steht dort, wie viel ohne Pots noch frei ist. Die Pots wiegen ihre Anzahl mal ihr festes Stückgewicht aus den Item-Daten des Spiels (Blue Herb 7, Cheese 5, Red Potion 7, Blue Potion 15 und die anderen Heil- und SP-Items). Nur bei einem Item, das der Tracker nicht kennt, misst er das Stückgewicht am Gewicht im Inventar; bis dahin zählt das ganze Gewicht.",
            "Die Zeiten lernen dazu: Der Tracker merkt sich bei jedem Char, wie viele Pots er pro Stunde beim Farmen verbraucht (verbrauch.json im Datenordner), auch über Neustarts hinweg; nach einem Start steht „reicht ~“ darum sofort da und nicht erst nach den ersten Pots. Und er vergleicht jede Vorhersage („Inventar voll in“, „reicht ~“ der Pots, „Level-Up in“) mit dem, was dann wirklich eintrat: jede landet als Zeile in prognose-protokoll.csv (%APPDATA%\\Grindwatch), und ab fünf eingetretenen Ereignissen korrigiert er die Zeiten dieser Art bei diesem Char um den gemessenen Unterschied, höchstens auf die Hälfte oder das Doppelte. Der Tooltip auf der Zeit sagt, wie gut die bisherigen Prognosen lagen und ob korrigiert wird.",
            "Die EXP-Zählung prüft sich am Spiel: Ein Level ist eine feste Menge Base-EXP. Bei jedem Level-Up schreibt der Tracker eine Zeile nach levelup-protokoll.csv (%APPDATA%\\Grindwatch): wie viel EXP er für das ganze Level gezählt hat, wie viel davon der Kampflog allein zeigte, wie lange das Level dauerte und wie viel davon er nicht gesehen hat (Tracker aus, Fenster minimiert). Nur ein Level, das er vom Level-Up bis zum nächsten fast ganz beobachtet hat, ist eine Prüfung. Die EXP-Tabelle selbst prüft er am Kampflog: was dessen Zeilen pro Pixel des Balkens zeigen, ergibt die EXP eines Levels. Zeigt ein vollständiger Kampflog mehr, als die Tabelle sagt, meldet er das; Level unter 50, die in der Tabelle fehlen, lernt er so (exp-tabelle-gelernt.json), dann gibt es auch dort „Level-Up in“. Der Tooltip auf „Level-Up in“ nennt die letzten ganz gesehenen Level, was der Kampflog zur Tabelle sagt und wie weit die bisherigen Level-Up-Prognosen aller Chars danebenlagen.",
            "Glocke oben neben dem Namen: der Storage Plan. Er sagt dir, bis wann du welche Inventare entleeren solltest, damit du so selten wie möglich an den PC musst. Das nächste Mal steht oben in der Übersicht. Ein Klick auf die Glocke zeigt die Zeiten, in denen er nichts plant: Nachtruhe, Zeiten ohne PC (z. B. die Arbeit) und die WoE. Dort schaltest du auch ab, dass das Grindwatch-Symbol in der Taskleiste bei einer Warnung blinkt. Chars mit niedrigem Gewichtslimit bekommen einen Tipp zum Gym Pass. Per Telegram oder WhatsApp kommt eine Nachricht, wenn das nächste Entleeren ansteht, und morgens der Plan für den Tag (auf der Telegram- oder WhatsApp-Seite abschaltbar).",
            "Der farbige Punkt vor der Statuszeile: grün läuft, gelb Hinweis, rot Problem. Ein Klick auf einen Char zeigt alle Einzelheiten. Ein Char, der bei laufendem Autohunt Beute aufhebt, aber keine EXP bekommt (etwa Event-Items auf einer Map ohne EXP), läuft auch: „Läuft, sammelt ohne EXP“. Rot wird er erst, wenn außerdem 5 Minuten keine Beute mehr kommt.",
            "Bildschirm-Symbol oben: das Game-Overlay. Auf jedem Spielfenster sitzt dann ein Feld mit EXP/h, Level-Up, Zeny/h und Kills/h, dem Gewicht mit „voll in“, dem nächsten Entleeren des Chars und seinen SP- und Heal-Pots und Convertern samt Icons und wie lange sie reichen, darunter Warnungen. HP und SP zeigt das Spiel selbst. „Kompakt“ macht daraus eine Zeile mit EXP/h, Gewicht, Pots und der wichtigsten Warnung. Das Feld wandert mit dem Fenster mit, lässt Klicks ins Spiel durch und verschwindet, solange das Spielfenster minimiert oder an der Stelle verdeckt ist. Den Platz wählst du dort: oben Mitte, unten Mitte oder oben rechts unter der Minimap. Neben jedem Feld sitzen drei kleine Knöpfe: das Auge blendet das Overlay aus, dann bleiben nur die Knöpfe stehen, und ein Klick darauf holt es zurück. Der Kreispfeil startet die Messung dieses Chars neu, wie „Messung neu starten“ in seiner Ansicht: einmal klicken, dann leuchtet er, und ein zweiter Klick innerhalb von 10 Sekunden bestätigt. Am Kreuz ziehst du das Feld an eine andere Stelle, in allen Spielfenstern gleich. Ist im Spiel das Ausrüstungsfenster offen (Alt+Q), sitzt neben seiner Titelleiste ein kleiner Knopf „Rechner“: er öffnet den Char im Landgris Rechner, das Spielfenster behält dabei den Fokus. Wahlweise gibt es auch eine Übersicht aller Chars in einem eigenen Fenster, oben mit dem nächsten Entleeren und ebenfalls mit Auge und Kreuz; mit „Übersicht durchklicken“ gehen Klicks durch sie ins Spiel. Das Overlay greift nicht ins Spiel ein und braucht den Fenstermodus.",
            "Landgris Rechner: in der Ansicht eines Chars auf „Im Rechner öffnen“ klicken oder, bei eingeschaltetem Overlay, im Spiel auf den Knopf „Rechner“ am Ausrüstungsfenster (Alt+Q). Der Tracker öffnet den Landgris RO Calculator (von Landgris, GPL-3.0) in einem eigenen Edge-Fenster über dem Spiel und trägt Level, Job-Level, Stats und Ausrüstung des Chars ein. Dafür im Spiel einmal das Ausrüstungsfenster (Alt+Q) und das Statusfenster (Alt+A) öffnen; fehlt eins davon, verlangt es der Rechner und übernimmt den Char von selbst, sobald beides gelesen ist. Namen und Werte liest der Tracker Pixel für Pixel aus den Fenstern; steht der Mauszeiger darauf, liest er erst, wenn er weg ist. Kostüme und Schattenausrüstung kommen vom Reiter „Special Eq…“ des Ausrüstungsfensters; der Rechner hat für alle Kostüme einen Platz und für die Schattenausrüstung einen, dort stehen ihre Namen hintereinander. Teile, die im Rechner noch keine Werte haben, trägst du dort einmal ein und speicherst sie. Wunschsets speichert und lädt der Rechner selbst; der Tracker hält eine Kopie davon und spielt sie zurück, wenn das Rechner-Profil leer ist (neuer PC, gelöschter Ordner). Der Rechner rechnet auf der Seite seines Autors und braucht Internet.",
        ],
    },
    Section {
        title: "Markt",
        items: &[
            "Stand-Symbol oben: der Markt, mit den Reitern Preise und Maps. Links suchst du nach dem Item, rechts nach Affixen (etwa „MATK“ oder „Demon“), beides geht auch zusammen, etwa eine Arc Wand mit MATK. Mehrere Affixe mit Mindestwert gehen auch, bis zu allen 4 eines Stücks: „ATK 30 CRIT 5“ (oder „30atk 5 crit“) findet Stücke mit ATK +30 oder mehr und CRIT +5 oder mehr; „ATK“ findet dabei nicht MATK, und mit „%“ zählen nur Prozentwerte. Unter dem Feld steht, wie Grindwatch deine Eingabe verstanden hat. Such ein Item und sieh, was es in Verkaufsständen und Kauf-Shops anderer Spieler kostet: groß der günstigste Preis der letzten 7 Tage (bei Kauf-Shops der höchste Ankaufspreis, so auch in der Trefferliste), darunter Median und Spanne der letzten 24 Stunden und 7 Tage, den Verlauf der letzten 30 Tage und die Händler der letzten 7 Tage mit Map, Menge, Preis und Affixen. Hinter der Map steht, wo der Char stand, der den Laden geöffnet hat („Prontera Market Street bei 152, 87“, die Koordinaten unter seiner Minimap): Der Händler steht in Sichtweite davon. Bei Treffern der Shop-Suche gibt es keine Koordinaten, ihr Laden steht woanders. „Sortiert nach“ über den Angeboten und über den Treffern der Affix-Suche wählt die Reihenfolge: neueste zuerst, Preis aufsteigend oder Preis absteigend. „Zeigen“ unter dem Suchfeld beschränkt Suche, Affix-Suche und Angebote auf Verkaufsstände (dort kaufst du, Preise in Orange) oder Kauf-Shops (dort verkaufst du, Zeilen türkis hinterlegt, „kauft an“); mit einem Filter zählen die Preise der Suche nur die letzten 7 Tage dieser Läden.",
            "Die Preise kommen von allen Grindwatch-Nutzern: Öffnest du im Spiel einen Verkaufsstand oder Kauf-Shop, deinen eigenen oder den eines anderen Spielers, liest der Tracker Item, Preis und Menge. Gesendet werden Item, Preis, Menge, Art des Shops, Map, wo dein Char beim Öffnen des Shops stand (die Koordinaten unter der Minimap), Zeit, der Name des Händlers (aus der Titelzeile seines Shops) und der Name deines Chars, der den Shop geöffnet hat. Den Namen deines Chars sieht nur der Betreiber des Marktservers, zur Fehlersuche, andere Spieler nie. Ausrüstung (Waffen, Rüstung, Kopfbedeckung, Accessoires, Kostüme) zählt nur vollständig erkannt, mit ihren Affixen und jedem Enchant: Klick im Shop oder in der Shop-Suche die Zeile an und öffne das Item-Fenster des Stücks, dann kommen seine Affixe mit. Zeigt ein Slot einen Enchant, fahr mit der Maus darüber, bis sein Name erscheint (oder öffne sein Fenster aus dem Slot): am Bild allein ist ein Enchant meist nicht eindeutig, AGI +1 bis +10 haben zum Beispiel dasselbe. Class-Essences erkennt Grindwatch am Bild, weil es im Spiel bisher nur die Lv.1 der ersten Klassen gibt (Swordsman's, Merchant's, Thief's, Acolyte's, Archer's, Mage's Essence). In der Stück-Karte unter den Angeboten siehst du das Stück dann wie im Spiel: Beschreibung, Affixe in Kästchen und die Slots mit Karten und Enchants. Dein eigener Shop bleibt bei dir. Einstellen musst du nichts: Den Marktserver findet Grindwatch von selbst.",
            "Unter „Maps“ steht, was deine Chars pro Stunde auf jeder Map machen: Zeny (wie auf der Zeny-Seite), Gewicht, Base-EXP und Kills, aus den Daten auf diesem PC. „Sortiert nach“ wählt die Reihenfolge, ein Klick auf die Map zeigt, was dort droppt. Die Werte deiner Chars gehen ohne Charnamen an den Marktserver (Items und Menge, Gewicht, EXP, Kills, Level, ob in einer Party); abschalten kannst du das ganz unten auf der Maps-Seite.",
            "In der Item-Preisliste (Beutel oben) steht der Marktpreis neben dem NPC-Preis. Mit „Marktpreise verwenden“ zählt er auch in Zeny/h, wo du keinen eigenen Preis eingetragen hast.",
        ],
    },
    Section {
        title: "Daten und Entfernen",
        items: &[
            "Einstellungen, Preise und Protokolle (CSV-Dateien für Excel) liegen in %APPDATA%\\Grindwatch.",
            "Autostart abschalten: Task-Manager (Strg+Umschalt+Esc), „Autostart-Apps“ (Windows 10: „Autostart“), Grindwatch, „Deaktivieren“.",
            "Entfernen: Einstellungen, Apps, „Installierte Apps“ (Windows 10: „Apps & Features“), Grindwatch, „Deinstallieren“. Der Datenordner bleibt dabei erhalten; du kannst ihn danach selbst löschen.",
        ],
    },
];

/// The guide as plain text for `Anleitung.txt`: UTF-8 with byte order mark and Windows line
/// breaks, so every Notepad version shows the umlauts.
pub fn as_text() -> String {
    let mut out = format!("\u{feff}{}\r\n{}\r\n", TITLE, "=".repeat(TITLE.chars().count()));
    for s in SECTIONS {
        out.push_str(&format!("\r\n{}\r\n", s.title));
        for item in s.items {
            out.push_str(&format!("- {}\r\n", item));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Anleitung.txt` next to `Cargo.toml` is the in-app guide. After changing the guide, run
    /// this test once with GRINDWATCH_WRITE_ANLEITUNG=1 to rewrite the file.
    #[test]
    fn anleitung_txt_is_the_in_app_guide() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Anleitung.txt");
        if std::env::var_os("GRINDWATCH_WRITE_ANLEITUNG").is_some() {
            std::fs::write(&path, as_text()).unwrap();
        }
        let file = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(file == as_text(), "Anleitung.txt weicht von der Hilfe im Programm ab");
    }

    #[test]
    fn guide_avoids_programmer_words() {
        let text = as_text().to_lowercase();
        for word in ["config.json", "ocr-engine", "wgc", "opengl", "registry"] {
            assert!(!text.contains(word), "{word}");
        }
    }
}
