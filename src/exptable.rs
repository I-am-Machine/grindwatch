use std::collections::BTreeMap;

/// Base EXP a level needs to reach the next one: RO Zero Global's official table (the guide's
/// "Character Level" table on roz.mygnjoy.com/en/intro/guide/21 lists for each level the EXP to
/// reach it, so its row 50, 14,834,800, is the need of level 49 here). Levels 1 to 49 came in
/// 1.3.217, as the guide gives them (taken from rozerodb.com's EXP calculator, which uses that
/// table: its rows 47 to 50 are the guide's, and they add up to its 89,006,400 for Lv. 1 → 50);
/// before, the table began at 50, and a character below it got no check against its bar and
/// "Keine EXP-Tabelle für Lv 47" (NinaAckermann, 19.10.2026). Each level needs 1.2 times the one
/// before, rounded down to hundreds, from level 2 up to 109 (`each_level_is_a_fifth_more`).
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
    (70, 682_466_700),
    (71, 818_960_000),
    (72, 982_752_000),
    (73, 1_179_302_400),
    (74, 1_415_162_800),
    (75, 1_698_195_300),
    (76, 2_037_834_300),
    (77, 2_445_401_100),
    (78, 2_934_481_300),
    (79, 3_521_377_500),
    (80, 4_225_653_000),
    (81, 5_070_783_600),
    (82, 6_084_940_300),
    (83, 7_301_928_300),
    (84, 8_762_313_900),
    (85, 10_514_776_600),
    (86, 12_617_731_900),
    (87, 15_141_278_200),
    (88, 18_169_533_800),
    (89, 21_803_440_500),
    (90, 26_164_128_600),
    (91, 31_396_954_300),
    (92, 37_676_345_100),
    (93, 45_211_614_100),
    (94, 54_253_936_900),
    (95, 65_104_724_200),
    (96, 78_125_669_000),
    (97, 93_750_802_800),
    (98, 112_500_963_300),
    (99, 135_001_155_900),
    (100, 162_001_387_000),
    (101, 194_401_664_400),
    (102, 233_281_997_200),
    (103, 279_938_396_600),
    (104, 335_926_075_900),
    (105, 403_111_291_000),
    (106, 483_733_549_200),
    (107, 580_480_259_000),
    (108, 696_576_310_800),
    (109, 835_891_572_900),
];

/// The game's highest base level: RO Zero Global raised it from 70 to 80 with the patch of
/// 12.11.2026. On it the character window draws no EXP bar and no EXP comes any more
/// (`basicinfo::base_bar_left_out`); a window without a bar below it is not on the highest level.
/// The job level is read up to it as well.
pub const TOP_LEVEL: u32 = 80;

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
        assert_eq!(t.len(), 109);
        assert_eq!(t.keys().copied().collect::<Vec<_>>(), (1..=109).collect::<Vec<_>>());
        assert_eq!(need(&t, 1), Some(2_500));
        assert_eq!(need(&t, 47), Some(10_302_000));
        assert_eq!(need(&t, 50), Some(17_801_700));
        assert_eq!(need(&t, 109), Some(835_891_572_900));
        assert_eq!(need(&t, 0), None);
        assert_eq!(need(&t, 110), None);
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
        for l in 2..=109 {
            let before = need(&t, l - 1).unwrap();
            assert_eq!(need(&t, l), Some(before * 12 / 10 / 100 * 100), "Lv {l}");
        }
    }
}
