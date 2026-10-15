# EXP: gemessen, hochgerechnet, geprüft

Was der Tracker bei EXP zeigt, ist zum Teil gemessen und zum Teil hochgerechnet. Hier steht,
was was ist, und wo man am echten Spiel nachsehen kann, wie gut es stimmt.

## Gemessen

- **EXP/h**: die Base-EXP der Kampflog-Zeilen der letzten 15 Minuten (`engine.rs`,
  `Stats::chat_rate`). Ein kleiner Kampflog in einer Party verpasst Zeilen; dann wird die Menge am
  Balken gemessen: zwischen zwei Pixelschritten des Balkens ist die EXP auf einen Pixel genau
  bekannt, und Kampflog-Zeilen mal Faktor ergeben die EXP (`expratio.rs`). Zeilen, die das Fenster
  nur als Wiederholung zeigen konnte, zählen als geschätzt mit, soweit der Balken Platz für sie hat.
- **Balken**: die Füllung des Base-Balkens in ganzen Pixeln (421 pro Level), im kurzen
  Charakterfenster in Zehntelprozent. Liegt das Ende der Füllung unter dem Chatfenster, rechnet der
  Tracker den letzten sichtbaren Stand mit der seitdem gezählten EXP weiter („≈“ vor dem Prozent).

## Hochgerechnet

- **Level-Up in** = was vom Level fehlt (Balken × EXP-Tabelle) / Tempo der letzten Stunde
  Jagdzeit (`Stats::level_eta`, `Stats::hour_rate`); vor der ersten Stunde die ganze Jagdzeit seit
  Messbeginn, ab einer Viertelstunde. Das ist eine Annahme über die kommenden Stunden: gleiches
  Tempo, keine Pause.
- Was vom Level fehlt, ist nur auf einen Pixel genau bekannt, unter dem Chatfenster nur so genau
  wie die seitdem gezählte EXP. Auf Level 67 ist ein Pixel 938.000 EXP, bei 7,2 M EXP/h acht
  Minuten. Kurz vor dem Level ist diese Unschärfe größer als die Zeit selbst: dann zeigt der Tracker
  „< 16 min“ statt einer Minutenzahl, sonst „≈“ mit der Spanne im Tooltip.

## Geprüft

- **`levelup-protokoll.csv`** (`%APPDATA%\Grindwatch`, `levelrun.rs`): eine Zeile pro Level-Up und
  Char. Ein Level ist eine feste Menge EXP; die Spalte *Gezählt* ist, was EXP/h für das ganze Level
  gezählt hat, *Abweichung* ihr Abstand zur Tabelle. Daneben Kampflog gelesen und geschätzt, der
  Balken, Wand- und Jagdzeit, *Nicht beobachtet* (Tracker aus, Fenster minimiert, Charauswahl)
  und wie lange das Ende der Füllung verdeckt war. *Ganz gesehen* heißt: Level-Up hinein und
  hinaus gesehen. *Prüfung* = ganz gesehen und höchstens 5 Minuten (oder 1 %) nicht beobachtet:
  nur diese Zeilen sind der Echtdaten-Check der EXP-Zählung. Offene Level überstehen Neustarts
  (`level-laeufe.json`). Der Tooltip auf „Level-Up in“ nennt das letzte ganz gesehene Level.
- **`prognose-protokoll.csv`**: jede „Level-Up in“-Prognose (alle zehn Minuten notiert) gegen die
  Zeit, die das Level wirklich brauchte, mit der Spalte *Grundlage* (Füllung in Pixeln oder
  verdeckt, Tempo über wie viele Minuten). Prognosen, die nur als Spanne gezeigt werden, werden
  nicht bewertet. Ab fünf Ereignissen korrigiert der Median die nächsten Prognosen.
- **Tests**: `engine::tests::a_replayed_party_hunt_through_two_level_ups_meets_the_truth` spielt eine
  Party-Jagd (Kill alle 1,9 s, Kampflog mit vier Zeilen, der gut drei Viertel der EXP zeigt) über zwei
  Level-Ups durch die echte Pipeline (Chatfenster-Leser, `Stats::tick_exp`, Level-Läufe): EXP/h im
  Mittel 2 % daneben (höchstens 15 % erlaubt), „Level-Up in“ mehr als 20 Minuten vorher im Mittel
  3 % (10 % erlaubt), das ganz gesehene Level 55 innerhalb von 3 % der Tabelle, mit Balken in Sicht
  und mit Füllung unter dem Chatfenster. Gezählt: `cargo test --bin grindwatch replayed`.

## Der Fall Khabib (15.10.2026)

Die eine bisher bewertete Level-Up-Prognose: Level 67, 18:15:45 „6,4 min“, das Level kam nach
14,3 min. Der Unterschied, 7,9 min, ist bei dem Tempo des Chars (etwa 7,2 M EXP/h laut den
Markt-Stücken) genau ein Pixel des Balkens. Das Tempo lag in allen Viertelstunden vorher bei 6,5
bis 8,5 M/h und ohne Pause bis zum Level; es erklärt höchstens 20 %. Der Rest ist die
Pixel-Auflösung: wird die Füllung aufgerundet gezeichnet, zeigt der Balken bei 1,75 Pixeln Rest nur
einen (`engine::tests::the_last_pixel_of_a_slow_level_is_a_range_not_a_time`). Ob das Spiel auf-
oder abrundet, ist offen; die Prognosen mit ihrer *Grundlage* im Protokoll zeigen es über die
nächsten Level-Ups.

Dass nur diese eine, die kürzeste und ungenaueste Notiz bewertet wurde, war ein eigener Fehler:
jeder Ladebildschirm eines Teleports verwarf alle Notizen des Chars, übrig blieb nur die nach dem
letzten Teleport. Seit dieser Version gilt eine Jagd erst nach zwei Minuten ohne Jagen als beendet
(`prognose::VOID_AFTER`).
