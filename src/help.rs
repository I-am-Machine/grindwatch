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
            "Updates: Gibt es eine neue Version, erscheint oben ein grüner Knopf „Update“ mit der Versionsnummer. Ein Klick zeigt, was neu ist; „Jetzt aktualisieren“ lädt sie, prüft sie und startet den Tracker neu. Einstellungen und Protokolle bleiben erhalten. Selbst nachsehen: ganz unten in der Hilfe „Nach Updates suchen“.",
            "Ist in der Windows-Sicherheit „Intelligente App-Steuerung“ (Smart App Control) eingeschaltet, blockiert Windows das Programm, und es gibt dafür keine Ausnahme. Dann läuft der Tracker auf diesem PC nicht.",
        ],
    },
    Section {
        title: "Einstellungen im Spiel",
        items: &[
            "Fenstermodus statt Vollbild.",
            "Das Charakterfenster offen lassen: die kleine Zeile mit Lv, Name, HP und SP oder das große Fenster „Basic Information“ (Alt+V schaltet um), egal wo. Daran erkennt der Tracker den Char.",
            "Einen neuen Char übernimmt der Tracker erst, wenn er dessen Namen etwa 10 Sekunden lang gleich gelesen hat. Leicht verlesene Namen bekannter Chars ordnet er dem richtigen Char zu. Sollte doch ein falscher Name auftauchen: bei den Telegram-Benachrichtigungen unter „Charaktere“ auf „Entfernen“ klicken.",
            "Das Chatfenster unten links offen lassen, mit dem ersten Tab vorn (deutscher Client: „Kampfmeldung“), und dort die EXP-Meldungen und die Item-Meldungen („You got …“) einschalten. Deutscher oder englischer Spiel-Client ist egal: die Kampfmeldungen sind in beiden englisch, und der Tracker erkennt das Chatfenster an seinen Pixeln, nicht am Namen des Tabs. Hast du für die Kampfmeldungen ein eigenes kleines Chatfenster, liest er die EXP dort.",
            "Das Inventar offen lassen (Alt+E): daraus kommen Gewicht und „Inventar voll in“. Aber nicht direkt unter den Char schieben: dort verdeckt es die HP-Leisten der Monster, über die die Kills gezählt werden.",
            "Die Minimap oben rechts eingeblendet lassen: darunter stehen Kartenname und Autohunt-Symbol.",
            "Charakterbild: bei jedem Char einmal das Ausrüstungsfenster öffnen (Alt+Q) und etwa 10 Sekunden offen lassen. Der Tracker übernimmt das Bild automatisch, auch bei neuen Chars.",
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
            "EXP/h: Base-EXP pro Stunde aus der Kampfmeldung. Die erste Zahl kommt nach etwa 2 Minuten. Mit „≈“ ist sie grob über den EXP-Balken geschätzt, weil die Kampfmeldung keine EXP zeigt.",
            "Level-Up in: Zeit bis zum nächsten Base-Level beim aktuellen Tempo. Kills: eigene Kills seit Beginn der Messung (neu bei jedem Mapwechsel), Kills der Party zählen nicht mit.",
            "Zeny/h: Wert der aufgehobenen Items beim NPC-Händler, nur bei eingeschaltetem Autohunt. Eigene Verkaufspreise trägst du über den Beutel oben ein.",
            "Inventar voll in: Zeit, bis das Gewicht die Grenze des Autohunts (68 %) erreicht.",
            "Pots: der Tracker erkennt bei jedem Char selbst, welche Pots der Autopot für SP und für HP nimmt (an der SP- und HP-Leiste), auch mehrere zusammen, etwa Blue Herb und Blue Potion. Er zählt sie im offenen Inventar (Tab mit den Tränken) und zeigt, wie lange sie beim Farmen noch reichen. Ist das Inventar zu oder steht es auf einem anderen Tab, steht das beim Char. In seiner Ansicht lässt sich ein Item auch selbst zuordnen oder herausnehmen. Dort steht auch der Pots-Modus: Automatisch (an, sobald die Pots erkannt sind), An oder Aus. Bei Aus zählt, lernt und meldet er für diesen Char nichts zu Pots, etwa bei einem Char, der keine nimmt.",
            "Converter: genauso erkennt der Tracker die Elemental Converter (Fire, Water, Earth, Wind), die der Autohunt nimmt. Er zählt sie im selben Tab, zeigt, wie lange sie reichen, und meldet sich, bevor sie alle sind. Ein Converter hält 20 Minuten, darum steht die erste Zeit nach dem zweiten verbrauchten da.",
            "Viel-Potter: die Pots, die der Autopot noch trinkt, machen beim Farmen Gewicht frei. „Inventar voll in“ rechnet das mit ein, bis sie alle sind.",
            "Glocke oben neben dem Namen: der Storage Plan. Er sagt dir, bis wann du welche Inventare entleeren solltest, damit du so selten wie möglich an den PC musst. Das nächste Mal steht oben in der Übersicht. Ein Klick auf die Glocke zeigt die Zeiten, in denen er nichts plant: Nachtruhe, Zeiten ohne PC (z. B. die Arbeit) und die WoE. Chars mit niedrigem Gewichtslimit bekommen einen Tipp zum Gym Pass. Per Telegram kommt eine Nachricht, wenn das nächste Entleeren ansteht, und morgens der Plan für den Tag (bei den Telegram-Benachrichtigungen abschaltbar).",
            "Der farbige Punkt vor der Statuszeile: grün läuft, gelb Hinweis, rot Problem. Ein Klick auf einen Char zeigt alle Einzelheiten.",
            "Bildschirm-Symbol oben: das Game-Overlay. Auf jedem Spielfenster sitzt dann ein kleines Feld mit dem, was das Spiel selbst nicht zeigt: EXP/h, Level-Up in, Kills, Zeny/h, Inventar voll in, die SP- und Heal-Pots und die Converter (bei Chars ohne beides das Gewicht), darunter Warnungen. Es wandert mit dem Fenster mit, lässt Klicks immer ins Spiel durch und verschwindet, solange das Spielfenster minimiert oder an der Stelle verdeckt ist. Den Platz wählst du dort: oben Mitte, unten Mitte oder oben rechts unter der Minimap. Neben jedem Feld sitzen zwei kleine Knöpfe: das Auge blendet das Overlay aus, dann bleiben nur die Knöpfe stehen, und ein Klick darauf holt es zurück. Am Kreuz ziehst du das Feld an eine andere Stelle, in allen Spielfenstern gleich. Wahlweise gibt es auch eine Übersicht aller Chars in einem eigenen Fenster, ebenfalls mit den zwei Knöpfen; mit „Übersicht durchklicken“ gehen Klicks durch sie ins Spiel. Das Overlay greift nicht ins Spiel ein und braucht den Fenstermodus.",
            "Landgris Rechner: in der Ansicht eines Chars auf „Im Rechner öffnen“ klicken. Der Tracker öffnet den Landgris RO Calculator (von Landgris, GPL-3.0) in einem eigenen Edge-Fenster über dem Spiel und trägt Level, Stats und Ausrüstung des Chars ein. Dafür im Spiel einmal das Ausrüstungsfenster öffnen (Alt+Q) und, während der Rechner offen ist, das Statusfenster (Alt+A). Teile, die im Rechner noch keine Werte haben, trägst du dort einmal ein und speicherst sie. Wunschsets speichert und lädt der Rechner selbst. Er rechnet auf der Seite seines Autors und braucht Internet.",
        ],
    },
    Section {
        title: "Markt",
        items: &[
            "Stand-Symbol oben: der Markt. Such ein Item und sieh, was es in Verkaufsständen und Kauf-Shops anderer Spieler kostet: Median, günstigster und teuerster Preis der letzten 24 Stunden und 7 Tage, den Verlauf der letzten 30 Tage und die Händler der letzten 7 Tage mit Map, Menge, Preis und Affixen.",
            "Die Preise kommen von allen Grindwatch-Nutzern: Öffnest du im Spiel einen Verkaufsstand oder Kauf-Shop, deinen eigenen oder den eines anderen Spielers, liest der Tracker Item, Preis und Menge. Gesendet werden Item, Preis, Menge, Art des Shops, Map, Zeit und der Name des Händlers (aus der Titelzeile seines Shops). Öffnest du im Shop ein Item, kommen seine Affixe dazu. Dein eigener Shop bleibt bei dir. Abschalten kannst du das ganz unten auf der Markt-Seite. Einstellen musst du nichts: Den Marktserver findet Grindwatch von selbst.",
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
