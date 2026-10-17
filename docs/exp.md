# EXP: gemessen, hochgerechnet, geprüft

Was der Tracker bei EXP zeigt, ist zum Teil gemessen und zum Teil hochgerechnet. Hier steht,
was was ist, und wo man am echten Spiel nachsehen kann, wie gut es stimmt.

## Gemessen

- **EXP/h**: die Base-EXP der Kampflog-Zeilen der letzten 15 Minuten, zusammengezählt, nie mit dem
  Balken hochgerechnet (`engine.rs`, `Stats::chat_rate`; seit dem 17.10.2026, vorher mal Faktor nach
  `expratio.rs`, was zwei Chars im Share verschiedene Zahlen gab). Zeilen, die das Fenster nur als
  Wiederholung zeigen konnte, zählen als geschätzt mit, soweit der Balken Platz für sie hat.
- **Share-Partner**: Chars, die sich die EXP teilen und dieselben Werte bekommen (kein EXP-Bonus
  auf einer Seite), bekommen jede Zeile beide. Was die Kampfmeldung eines Partners las und die
  eigene verpasste, zählt mit (`killshare::missed`, `engine.rs` `partner_lines`): Zeilen werden eins
  zu eins gepaart (gleicher Wert innerhalb 6 s, dann 15 s für eine spät gelesene; eine übrige Zeile
  auf jeder Seite innerhalb 6 s ist dieselbe, auf einer Seite anders gelesen). Übernommen wird eine
  Zeile erst nach 90 s (eine Zeile kann über eine Minute im Fenster stehen, bevor sie fertig gelesen
  ist) und nur, wo sich beide davor und danach innerhalb 12 s Zeilen teilen. Gemessen an drei Chars
  der Party des Users (17.10.2026, 3 Minuten): gelesen 615.066 / 585.891 / 629.675 EXP, mit den
  Zeilen der Partner 642.244 / 631.940 / 642.244; der Rest sind zwei Stellen, an denen Holycashcow
  in einem Schwall von Zeilen andere Werte las (Test
  `characters_sharing_exp_add_the_lines_a_partner_read`). `debug/killprobe.flag` schreibt die
  übernommenen Zeilen nach `killprobe_partner.csv`.
- **Kampfmeldung verpasst Zeilen**: zeigt der Balken mehr als die Zeilen (`expratio.rs`, zwischen
  zwei Pixelschritten ist die EXP auf einen Pixel genau bekannt), steht das in der Statuszeile mit
  dem Anteil; EXP/h bleibt die Summe der Zeilen, ein größeres Fenster der Kampfmeldung hilft. Nur
  „Level-Up in“ gleicht die Zeilen mit diesem Anteil ab.
- **Balken**: die Füllung des Base-Balkens in ganzen Pixeln (421 pro Level), im kurzen
  Charakterfenster in Zehntelprozent. Liegt das Ende der Füllung unter dem Chatfenster, rechnet der
  Tracker den letzten sichtbaren Stand mit der seitdem gezählten EXP weiter („≈“ vor dem Prozent).
- **Viertelstunden**: jede Viertelstunde Jagd eines Chars auf einer Map (Base-EXP, Zeit, Level)
  landet in `tempo-verlauf.json` (`pace.rs`), 120 Stunden pro Char und Map. Auf dem PC mit dem
  Marktserver übernimmt der Tracker beim ersten Blick auf einen Char dessen ältere Viertelstunden
  aus `markt.sqlite`, sonst stehen die Summen aus `maps-privat.json` vorläufig dafür. Gezählt wird
  pro Client-Fenster (`mapshare::Collector`): was der Zähler eines Fensters seit dem letzten Takt
  gewann, die Zeit eines Takts einmal, egal wie viele Fenster den Namen zeigen. Ein Stück, das der
  Server nicht nähme (mehr als 10 Mrd. EXP/h), behält auch der Tracker nicht; beim Start fliegen
  solche Stücke aus `tempo-verlauf.json`, ihre EXP aus `maps-privat.json`.

## Hochgerechnet

- **Level-Up in** = was vom Level fehlt (Balken × EXP-Tabelle) / Tempo (`Stats::level_eta`).
  Das Tempo ist die letzte Stunde Jagdzeit dieser Sitzung, die Zeilen nach dem Balken abgeglichen,
  wo die Kampfmeldung Zeilen verpasst (vor der ersten Stunde die ganze
  Jagdzeit seit Messbeginn, ab einer Viertelstunde), gemischt mit dem Tempo früherer Jagd des
  Chars auf dieser Map (`pace::blend`): die frühere Jagd zählt wie höchstens eine Stunde der
  Sitzung, also nach 20 Minuten Sitzung zu drei Vierteln, nach einer Stunde zur Hälfte, nach drei
  zu einem Viertel. Vorrang haben Viertelstunden des aktuellen Levels; sind es weniger als zwei
  Stunden, zählen alle Level auf der Map (ein Monster gibt jedem Level dieselbe EXP).
- **Die Spanne** („1:40–2:05 h“) hat zwei Teile: Was vom Level fehlt, ist nur auf einen Pixel genau
  bekannt (Level 67: 938.000 EXP, bei 7,2 M EXP/h acht Minuten), unter dem Chatfenster nur so genau
  wie die seitdem gezählte EXP. Und das Tempo der kommenden Zeit schwankt: 10. bis 90. Perzentil
  der Mittel so vieler aufeinanderfolgender früherer Viertelstunden, wie in die Zeit passen
  (`Prior::spread`); zwei Stunden voraus schwankt das Mittel weniger als eine Viertelstunde.
  Kurz vor dem Level steht nur das obere Ende („< 16 min“). Das Overlay zeigt eine Zeit, die
  Übersicht die Zeit mit der Spanne daneben, der Tooltip, womit gerechnet wurde.

## Geprüft

- **`levelup-protokoll.csv`** (`levelrun.rs`): eine Zeile pro Level-Up und Char, mit Wand- und
  Jagdzeit, *Nicht beobachtet* und wie lange das Ende der Füllung verdeckt war. *Prüfung* = Level-Up
  hinein und hinaus gesehen und höchstens 5 Minuten (oder 1 %) nicht beobachtet. Zwei Abweichungen
  zur Tabelle, die Verschiedenes prüfen:
  - *Abweichung* (Gezählt): was EXP/h für das Level gezählt hat, seit dem 17.10.2026 die Zeilen
    zusammengezählt (gelesen, von Share-Partnern übernommen, geschätzt), nichts hochgerechnet; bis
    dahin waren verpasste Zeilen mit dem Balken hochgerechnet. Zeigt, wie viel der Level-EXP die
    Kampfmeldung erfasst hat.
  - *Kampflog Abweichung*: die Zeilen allein, gelesen (auch die eines Share-Partners) und geschätzt.
    Unabhängig von der Tabelle, kann aber nur zu wenig zeigen (verpasste Zeilen), nie zu viel.
- **`exp-tabelle-gelernt.json`** (`needbook.rs`): die EXP-Tabelle am Kampflog. Von einem
  Pixelschritt des Balkens zum nächsten, mindestens 40 Pixel ohne Unterbrechung und ohne geschätzte
  Zeilen, ergibt die Base-EXP der Zeilen geteilt durch den gewonnenen Anteil die EXP des Levels.
  Pro Level zählt der Char, dessen Zeilen am meisten zeigen (mindestens ein Zehntel des Levels
  beobachtet): mehr als 3 % über der Tabelle heißt, die Tabelle widerspricht dem Spiel; innerhalb
  3 % bestätigt; darunter nicht bestätigt (Zeilen fehlen, oder die Tabelle ist zu groß). Level
  ohne Eintrag (unter 50) lernt der Tracker, sobald ein Char ein Fünftel davon beobachtet hat, und
  rechnet „Level-Up in“ damit.
- **`prognose-protokoll.csv`**: jede „Level-Up in“-Prognose (alle zehn Minuten notiert) gegen die
  Zeit, die das Level wirklich brauchte, mit der Spalte *Grundlage* (Füllung, Tempo und woraus).
  Prognosen, deren Rest nur auf einen Pixel genau bekannt ist, werden nicht bewertet. Ab fünf
  Ereignissen korrigiert der Median die nächsten Prognosen des Chars.
- **Tooltip auf „Level-Up in“**: womit gerechnet wurde, die Spanne und woher sie kommt, wie die
  Prognosen dieses Chars und aller Chars bisher lagen (Median), was der Kampflog zur Tabelle des
  aktuellen Levels sagt und die letzten drei ganz gesehenen Level.
- **Tests** mit nachgebauten Jagden durch die echte Pipeline (Chatfenster-Leser, `Stats::tick_exp`,
  Level-Läufe, Tabellenprüfung), `cargo test --bin grindwatch`:
  - `a_replayed_party_hunt_through_two_level_ups_meets_the_truth`: Party, Kampflog mit vier Zeilen
    (77 % der EXP), 5,7 h über zwei Level-Ups, Balken sichtbar und unter dem Chatfenster: EXP/h zeigt
    die gelesenen Zeilen (im Mittel −23 %, nie mehr als das Spiel), „Level-Up in“ mehr als 20 Minuten
    vorher im Mittel 3 % (erlaubt 10 %), Level 55 gezählt = Zeilen gelesen + geschätzt, Balken auf
    0,1 %, Tabelle vom Kampflog nicht bestätigt.
  - `a_short_session_leans_on_the_earlier_hunts`: 20 Minuten nach einem Neustart, die schneller
    liefen; mit Khabibs 24 echten Viertelstunden: allein die Sitzung 100 statt 121 min, mit
    früherer Jagd 122 min, Spanne 110 bis 138 (erlaubt 12 %, Wahrheit in der Spanne).
  - `the_last_pixel_of_a_slow_level_is_a_range_not_a_time`: der Fall Khabib unten.
  - `a_level_below_the_table_is_learnt_on_the_way`: Lv 48 ohne Tabelle, gelernt auf 0,6 %.
  - `a_battle_log_that_keeps_up_confirms_the_table`: ein Kampflog, der mitkommt, bestätigt Lv 52
    auf 1 % und meldet einen 5 % zu kleinen Eintrag.

## Der Fall Khabib (15.10.2026)

Die eine bisher bewertete Level-Up-Prognose: Level 67, 18:15:45 „6,4 min“, das Level kam nach
14,3 min. Der Unterschied, 7,9 min, ist bei dem Tempo des Chars (etwa 7,2 M EXP/h laut den
Markt-Stücken) genau ein Pixel des Balkens. Die Sitzung lief da schon 69 Minuten (Neustart 17:06),
die Stunden-Rate stand also aller Wahrscheinlichkeit nach schon, und das Tempo lag in allen Viertelstunden vorher bei 6,5 bis 8,5 M/h
und ohne Pause bis zum Level; es erklärt höchstens 20 %. Der Rest ist die Pixel-Auflösung: wird die
Füllung aufgerundet gezeichnet, zeigt der Balken bei 1,75 Pixeln Rest nur einen. Ob das Spiel auf-
oder abrundet, ist offen; die Prognosen mit ihrer *Grundlage* im Protokoll zeigen es über die
nächsten Level-Ups.

Dass nur diese eine, die kürzeste und ungenaueste Notiz bewertet wurde, war ein eigener Fehler:
jeder Ladebildschirm eines Teleports verwarf alle Notizen des Chars, übrig blieb nur die nach dem
letzten Teleport. Seit 1.3.34 gilt eine Jagd erst nach zwei Minuten ohne Jagen als beendet
(`prognose::VOID_AFTER`).

## Der Fall OnlyAutoHunt (16.10.2026)

„Level-Up in 17 min“ bei Level 63 und 53,9 %: Es fehlten 88 Mio. EXP, bei 6,5 M EXP/h gut 13
Stunden. Die Zählung des Chars war richtig (Level-Lauf 83,7 Mio. gezählt, 88,7 Mio. am Balken), falsch
war seine frühere Jagd: Die Viertelstunde bis 08:03:54 hatte 4.395.408.750 EXP, damit kamen die 61
Viertelstunden von Level 63 auf 314 M EXP/h statt 6,5.

Um 07:55 zeigten zwei Fenster den Namen OnlyAutoHunt (`debug/fps-protokoll.csv`, die einzige Minute
mit einem Namen doppelt): Der Char war in einem zweiten Fenster eingeloggt, das alte zeigte ihn noch,
mit dem Sitzungszähler der Nacht. Der Collector merkte sich den letzten Zählerstand pro Name; die
Engine geht die Fenster jeden Takt in anderer Reihenfolge durch, und jedes Mal, wenn das alte nach
dem neuen drankam, zählte der Unterschied der beiden Zähler als neue EXP. Seitdem merkt er sich den
Stand pro Fenster (`two_windows_under_one_name_count_only_what_each_gained`); die Viertelstunde
fliegt beim Start raus (`a_quarter_hour_the_server_would_not_take_goes`). In `markt.sqlite` ist sie
nicht gelandet (der Server nimmt keine EXP über 10 Mrd./h).
