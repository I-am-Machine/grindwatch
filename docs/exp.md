# EXP: gemessen, hochgerechnet, geprüft

Was der Tracker bei EXP zeigt, ist zum Teil gemessen und zum Teil hochgerechnet. Hier steht,
was was ist, und wo man am echten Spiel nachsehen kann, wie gut es stimmt.

## Gemessen

- **EXP/h**: die Base-EXP der Kampflog-Zeilen der letzten 15 Minuten, zusammengezählt
  (`engine.rs`, `Stats::chat_rate`), und wo die Kampfmeldung Zeilen verpasst, mit dem Balken über
  die EXP-Tabelle hochgerechnet (`Stats::exp_rate`, siehe unten). Zeilen, die das Fenster nur als
  Wiederholung zeigen konnte, zählen als geschätzt mit, soweit der Balken Platz für sie hat.
- **Share-Partner**: Chars, die sich die EXP teilen, bekommen jeden Kill beide, jeder mal seinem
  EXP-Bonus. Was die Kampfmeldung eines Partners las und die eigene verpasste, zählt mit
  (`killshare::missed`, `engine.rs` `partner_lines`): Zuerst der Faktor zwischen den beiden
  (`killshare::factor`: die dichteste Häufung der Verhältnisse zeitnaher Zeilen ab 200 EXP, auf
  ±0,5 %, dann genau über die Summe der damit gepaarten; näher als 0,3 % an 1 ist kein Bonus).
  Zeilen werden eins zu eins gepaart (gleicher Wert, mit Bonus der Wert mal Faktor auf 2 EXP und
  0,03 % genau, innerhalb 6 s, dann 15 s für eine spät gelesene; eine übrige Zeile auf jeder Seite
  innerhalb 6 s ist dieselbe, auf einer Seite anders gelesen). Übernommen wird eine Zeile erst nach
  90 s (eine Zeile kann über eine Minute im Fenster stehen, bevor sie fertig gelesen ist) und nur,
  wo sich beide davor und danach innerhalb 12 s Zeilen teilen, zum Wert dieses Chars (der des
  Partners mal Faktor). Gemessen an drei Chars der Party des Users (17.10.2026, 3 Minuten): gelesen
  615.066 / 585.891 / 629.675 EXP, mit den Zeilen der Partner 642.244 / 631.940 / 642.244; der Rest
  sind zwei Stellen, an denen Holycashcow in einem Schwall von Zeilen andere Werte las (Test
  `characters_sharing_exp_add_the_lines_a_partner_read`). Bis 1.3.303 galt das nur ohne EXP-Bonus:
  ein Char mit Bonus bekam keine Zeile von den Partnern und gab keine, seine verpassten Zeilen
  blieben verpasst, und der Char mit der meisten EXP zeigte in der Party das kleinste EXP/h. Mit
  Bonus übernimmt er jetzt dieselben Zeilen wie ohne (derselbe Test, Khabib mit +6,67 %).
  `debug/killprobe.flag` schreibt die übernommenen Zeilen nach `killprobe_partner.csv`.
- **Kampfmeldung verpasst Zeilen**: zeigt der Balken mehr als die Zeilen (`expratio.rs`, zwischen
  zwei Pixelschritten ist die EXP auf einen Pixel genau bekannt, mal der EXP des Levels laut
  Tabelle), steht das in der Statuszeile mit dem Anteil, und EXP/h ist die Summe der Zeilen mal
  diesem Faktor (`Share::factor`, über 1 erst jenseits der Toleranz und der Pixel-Unsicherheit).
  Chars im Share legen ihre Balken zusammen (`expratio::pool`, `engine.rs` `pooled_shares`, alle
  5 s): Ihre Kampflogs verpassen mit den Zeilen der Partner dieselben Kills, also gilt für alle
  derselbe Faktor, gemessen an allen Balken (mehr Pixelschritte, ein Balken weit neben dem Median
  der anderen zählt ab drei Chars nicht). So bekommen Partner dieselbe Zahl bis auf ihren Bonus; bis
  zum 17.10.2026 rechnete jeder Char mit seinem eigenen Balken hoch, was zwei Chars im Share
  verschiedene Zahlen gab, danach gar nicht mehr. Ein Char, dessen Kampfmeldung nicht gelesen wird
  oder der mit niemandem teilt, nimmt seinen eigenen Balken. In der nachgestellten Party-Jagd
  (Kampflog liest 78 %) zeigen die Zeilen allein im Mittel −21,7 %, EXP/h jetzt +0,2 % (im Schnitt
  2 % daneben, höchstens 7 %), auch mit dem Ende der Füllung 1,2 h unter dem Chatfenster.
  Level-Protokoll, Viertelstunden und Map-Werte bleiben die Summe der Zeilen.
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
  3 % bestätigt; darunter nicht bestätigt (Zeilen fehlen, oder die Tabelle ist zu groß). Gelernt
  wird daraus nichts: Die Zeilen zeigen nur das Mindeste (bis 1.3.341 lernte der Tracker Level 79
  so und sagte bei 72 % „Level-Up in 19 min“).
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
    (77 % der EXP), 5,7 h über zwei Level-Ups, Balken sichtbar und unter dem Chatfenster: die Zeilen
    allein im Mittel −22 % (nie mehr als das Spiel), EXP/h nach dem Balken im Mittel auf 2 % (erlaubt
    2 % Mittel, 4 % im Schnitt daneben, ±10 % höchstens), „Level-Up in“ mehr als 20 Minuten
    vorher im Mittel 3 % (erlaubt 10 %), Level 55 gezählt = Zeilen gelesen + geschätzt, Balken auf
    0,1 %, Tabelle vom Kampflog nicht bestätigt.
  - `a_short_session_leans_on_the_earlier_hunts`: 20 Minuten nach einem Neustart, die schneller
    liefen; mit Khabibs 24 echten Viertelstunden: allein die Sitzung 100 statt 121 min, mit
    früherer Jagd 122 min, Spanne 110 bis 138 (erlaubt 12 %, Wahrheit in der Spanne).
  - `the_last_pixel_of_a_slow_level_is_a_range_not_a_time`: der Fall Khabib unten.
  - `a_level_the_table_lacks_gets_no_forecast_from_the_lines`: ohne Tabellenwert keine Zeit.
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

## Der Fall Mafioso (21.11.2026)

„Der Charakter mit sehr viel Bonus-EXP hat angeblich am wenigsten EXP, obwohl jeder Kill geteilt
wird.“ Fünf Chars des Users im Share auf Clock Tower B4F, vier Stunden seit dem Start des
Trackers (`debug/dump.flag`): gelesen Khabib 107,7 M, Knechtus 106,4 M, -Sandra- 108,2 M,
Holycashcow 105,2 M, Mafioso 100,7 M. Mafioso bekommt aber +31,08 % (24.431, wo die anderen
18.638 bekommen), Holycashcow +4,35 % (19.448); Mafiosos Kampfmeldung zeigt pro Kill noch eine
Job-Zeile und läuft doppelt so schnell durch. Die Partner-Zeilen gingen bis 1.3.303 nur zwischen
Chars ohne Bonus (`killprobe_partner.csv` derselben Minuten: Khabib und Knechtus übernahmen Zeilen
von -Sandra-, die beiden mit Bonus keine). Eine Sonde von 141 s mit 40 Kills
(`a_party_with_two_exp_bonuses_gets_every_line_at_each_ones_factor`): die drei ohne Bonus lasen
dieselben 40 Zeilen, Holycashcow alle 40, Mafioso 37 (5,9 % zu wenig); jetzt bekommt er die drei
zu seinem Wert. Fiese_Hexe auf derselben Map jagte allein (andere Werte, andere Beute) und ist
zu Recht kein Partner.

Dabei gefunden: Das angezeigte Level sprang bei drei Chars Stunden zu spät um. Summe der
Viertelstunden je angezeigtem Level gegen die Tabelle: Khabib Lv 72 158 %, Knechtus Lv 72 154 %,
Holycashcow Lv 73 141 % (-Sandra- Lv 75 und 76 je 101 %); nach der Summe war Khabib gegen
20.11. 11:10 voll, umgesprungen ist das Level um 23:29, Holycashcow gegen 21.11. 04:14 statt
13:56. Knechtus' Viertelstunden wechseln zwischen 71 und 72 hin und her. EXP/h betrifft das nicht
(Zeilen), wohl aber „Level-Up in“ (die Tabelle des falschen Levels, 5 % je Level) und das Lernen
der Prognosen: Ein Level-Wechsel mitten im neuen Level wurde als Level-Up gewertet, die Prognose
davor („noch Stunden“) bekam das Verhältnis 0,0 (Knechtus 0,786 / 0,0 / 0,0, -Sandra- 0,513 /
0,00006 / 1,137; ab fünf Werten hätte der Median „Level-Up in“ korrigiert). Seit 1.3.304 zählt ein
Level-Wechsel dort nur, wenn der Balken am Anfang des Levels steht (`prognose::LEVEL_UP_FILL`,
10 %), und Werte unter 0,05 fliegen beim Laden raus (`prognose::LEVEL_IMPLAUSIBLE`). Warum das
Level so spät umspringt, ist noch offen (Kandidat: die Übernahme des Chars nach einem Neustart
des Trackers, `namen-protokoll.txt` „Nach dem Neustart: … übernommen“, und der Fingerabdruck des
Fensters, `Client::header_unchanged`).

Mafioso läuft von Hand mit (Autohunt aus): Map-Werte und Viertelstunden zählen nur mit Autohunt
(`Client::hunts_for_map`), darum hat er dort seit dem 19.11. nichts, auch keine frühere Jagd für
„Level-Up in“.
