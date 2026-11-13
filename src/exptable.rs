use std::collections::BTreeMap;

/// Base EXP a level needs to reach the next one: RO Zero Global's official table (the guide's
/// "Character Level" table on roz.mygnjoy.com/en/intro/guide/21 lists for each level the EXP to
/// reach it, so its row 50, 14,834,800, is the need of level 49 here). Levels 1 to 49 came in
/// 1.3.217, as the guide gives them (taken from rozerodb.com's EXP calculator, which uses that
/// table: its rows 47 to 50 are the guide's, and they add up to its 89,006,400 for Lv. 1 → 50);
/// before, the table began at 50, and a character below it got no check against its bar and
/// "Keine EXP-Tabelle für Lv 47" (NinaAckermann, 19.10.2026). Each level needs 1.2 times the one
/// before, rounded down to hundreds, from level 2 up to 69 (`each_level_is_a_fifth_more`).
///
/// The patch of 12.11.2026 raised the highest level from 70 to 80 and changed the EXP from level
/// 70 on: the old table went on with 1.2 times (682,466,700 for 70, 818,960,000 for 71), but
/// characters whose battle log matched the table within 1 % on level 60 to 69 took about 15 % less
/// for 70 and 26 % less for 71. No official table for the new levels was reachable (the guide
/// answers 403, and data.grf holds no EXP table: the server sends the EXP to the next level), so
/// 70 and 71 are the trackers' measurement of 13.11.2026 (the EXP bar's spans against the battle
/// log, `needbook::Span`, table `exp_stretches` of the market server): level 70 from 795 spans of
/// 17 characters on 8 PCs, median 577.4 M (each character's own median 576.2 to 578.5 M, but for
/// a log missing most lines and one PC whose log reads a few percent high); level 71 from 365
/// spans of 10 characters, median 606.9 M, 605.8 M without that PC (the others' own medians
/// 600.6 to 606.7 M). Each within about half a percent. The player confirmed 577 M for level 70.
/// Level 72 from the first 10 spans (one character, 9 % of the level): 636.9 M, which is 71 times
/// 1.05 as 71 is 70 times 1.05; it is in because a character counted by its bar alone gets no EXP
/// at all on a level without a value (-Sandra- on 72, 13.11.2026). Levels 73 to 80 stay out until
/// they are measured: no number rather than a guessed one.
const BASE_EXP: &[(u32, u64)] = &[
    (1, 2_500),
    (2, 3_000),
    (3, 3_600),
    (4, 4_300),
    (5, 5_100),
    (6, 6_100),
    (7, 7_300),
    (8, 8_700),
    (9, 10_400),
    (10, 12_400),
    (11, 14_800),
    (12, 17_700),
    (13, 21_200),
    (14, 25_400),
    (15, 30_400),
    (16, 36_400),
    (17, 43_600),
    (18, 52_300),
    (19, 62_700),
    (20, 75_200),
    (21, 90_200),
    (22, 108_200),
    (23, 129_800),
    (24, 155_700),
    (25, 186_800),
    (26, 224_100),
    (27, 268_900),
    (28, 322_600),
    (29, 387_100),
    (30, 464_500),
    (31, 557_400),
    (32, 668_800),
    (33, 802_500),
    (34, 963_000),
    (35, 1_155_600),
    (36, 1_386_700),
    (37, 1_664_000),
    (38, 1_996_800),
    (39, 2_396_100),
    (40, 2_875_300),
    (41, 3_450_300),
    (42, 4_140_300),
    (43, 4_968_300),
    (44, 5_961_900),
    (45, 7_154_200),
    (46, 8_585_000),
    (47, 10_302_000),
    (48, 12_362_400),
    (49, 14_834_800),
    (50, 17_801_700),
    (51, 21_362_000),
    (52, 25_634_400),
    (53, 30_761_200),
    (54, 36_913_400),
    (55, 44_296_000),
    (56, 53_155_200),
    (57, 63_786_200),
    (58, 76_543_400),
    (59, 91_852_000),
    (60, 110_222_400),
    (61, 132_266_800),
    (62, 158_720_100),
    (63, 190_464_100),
    (64, 228_556_900),
    (65, 274_268_200),
    (66, 329_121_800),
    (67, 394_946_100),
    (68, 473_935_300),
    (69, 568_722_300),
    // From here on the patch of 12.11.2026, measured (see above): no longer 1.2 times the level before.
    (70, 577_400_000),
    (71, 606_500_000),
    (72, 636_900_000),
];

/// The game's highest base level: RO Zero Global raised it from 70 to 80 with the patch of
/// 12.11.2026. On it the character window draws no EXP bar and no EXP comes any more
/// (`basicinfo::base_bar_left_out`); a window without a bar below it is not on the highest level.
/// The job level is read up to it as well.
pub const TOP_LEVEL: u32 = 80;

/// The first level whose EXP the patch of 12.11.2026 changed: a table saved before holds the old
/// values from here on (`config::AppConfig::load` drops them).
pub const PATCHED_FROM: u32 = 70;

pub type ExpTable = BTreeMap<u32, u64>;

pub fn default_base_table() -> ExpTable {
    BASE_EXP.iter().copied().collect()
}

pub fn need(table: &ExpTable, level: u32) -> Option<u64> {
    table.get(&level).copied().filter(|v| *v > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_complete_and_increasing() {
        let t = default_base_table();
        assert_eq!(t.len(), 72);
        assert_eq!(t.keys().copied().collect::<Vec<_>>(), (1..=72).collect::<Vec<_>>());
        assert_eq!(need(&t, 1), Some(2_500));
        assert_eq!(need(&t, 47), Some(10_302_000));
        assert_eq!(need(&t, 50), Some(17_801_700));
        assert_eq!(need(&t, 69), Some(568_722_300));
        assert_eq!(need(&t, 0), None);
        // Levels not measured yet after the patch: none rather than the old, wrong ones.
        for l in 73..=TOP_LEVEL + 29 {
            assert_eq!(need(&t, l), None, "Lv {l}");
        }
        let v: Vec<u64> = t.values().copied().collect();
        assert!(v.windows(2).all(|w| w[1] > w[0]));
    }

    /// The guide's rows 47 to 50 (EXP to reach the level) and the calculator's sum for
    /// Lv. 1 → 50, and the rule the whole table follows.
    #[test]
    fn each_level_is_a_fifth_more() {
        let t = default_base_table();
        let guide = [(47, 8_585_000), (48, 10_302_000), (49, 12_362_400), (50, 14_834_800)];
        for (row, exp) in guide {
            assert_eq!(need(&t, row - 1), Some(exp), "Zeile {row} der Anleitung");
        }
        assert_eq!((1..50).map(|l| need(&t, l).unwrap()).sum::<u64>(), 89_006_400);
        for l in 2..=69 {
            let before = need(&t, l - 1).unwrap();
            assert_eq!(need(&t, l), Some(before * 12 / 10 / 100 * 100), "Lv {l}");
        }
    }

    /// The patch of 12.11.2026: level 70 and 71 as measured, far below the old 1.2 times
    /// (682,466,700 and 818,960,000), and no longer a fifth more than the level before.
    #[test]
    fn levels_from_70_on_are_the_patched_ones() {
        let t = default_base_table();
        assert_eq!(need(&t, 70), Some(577_400_000));
        assert_eq!(need(&t, 71), Some(606_500_000));
        assert_eq!(need(&t, 72), Some(636_900_000));
        assert!(need(&t, 70).unwrap() < need(&t, 69).unwrap() * 12 / 10);
    }
}
