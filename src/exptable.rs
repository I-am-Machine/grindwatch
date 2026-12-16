use std::collections::BTreeMap;

/// Base EXP a level needs to reach the next one, as RO Zero Global asks it since the patch of
/// 12.11.2026, which raised the highest level from 70 to 80 and lowered the EXP of every level
/// (the old table: 2,500 for level 1, 1.2 times per level, 568,722,300 for 69; it came with 1.2.0
/// and, for 1 to 49, in 1.3.217 from the official guide's "Character Level" table).
///
/// The new table is roztoday.com's "Base EXP table, Lv 1–80" ("revised on 12 Nov 2026"; the
/// official guide on roz.mygnjoy.com answers 403, and data.grf holds no EXP table: the server
/// sends the EXP to the next level). Its rows stand two levels off: the source's row N + 2 is
/// what level N needs here. The trackers measured it so (the EXP bar's spans against the battle
/// log, `needbook::Span`, table `exp_stretches` of the market server, 12. to 15.11.2026, without
/// the PC whose log reads a few percent high): level 36 took 0.283 M (source row 38: 281,800),
/// 55 13.90 M (row 57: 13,945,900), 66 143.4 M (row 68: 144,685,800), 70 577.1 to 577.3 M (row
/// 72: 577,729,800, and the player saw 577 M), 71 605.2 M, 72 634.7 M, 73 667.5 M (six
/// characters, row 75: 668,794,300): each within 1 % of its value, most a few tenths of a percent
/// below it (lines a battle log misses). Taken as the source labels them, level 70 would need
/// 192,576,600, a third of what it takes. Its first row (2,100) belongs to no level. Levels 1 to
/// 33 were not measured since the patch; they are the same table, two rows up as well.
///
/// Level 79 (to reach 80) is not in the source. Its value is the rule's, 1.05 times level 78,
/// put in once the trackers had measured it (16.12.2026, the same spans, over some 40 characters
/// of 15 players): the middle span of a character gives 886 to 898 M, at level 78 843 to 863 M
/// against the table's 853.6 M. A level without an entry gets no number: the battle log shows at
/// most what a level takes and often far less, so nothing is learnt from it (until 1.3.341 the
/// tracker did, and a level 79 character was told "Level-Up in 19 min" at 72 %).
///
/// The rule the table follows (`each_level_follows_the_rule`): each level 1.15 times the one
/// before up to 49, 1.1 times from 51 to 69, 1.05 times from 71 on, rounded down to hundreds; on
/// the levels that were the highest before (50, 60, 70) five, four and three times the one
/// before.
const BASE_EXP: &[(u32, u64)] = &[
    (1, 2_400),
    (2, 2_700),
    (3, 3_100),
    (4, 3_500),
    (5, 4_000),
    (6, 4_600),
    (7, 5_200),
    (8, 5_900),
    (9, 6_700),
    (10, 7_700),
    (11, 8_800),
    (12, 10_100),
    (13, 11_600),
    (14, 13_300),
    (15, 15_200),
    (16, 17_400),
    (17, 20_000),
    (18, 23_000),
    (19, 26_400),
    (20, 30_300),
    (21, 34_800),
    (22, 40_000),
    (23, 46_000),
    (24, 52_900),
    (25, 60_800),
    (26, 69_900),
    (27, 80_300),
    (28, 92_300),
    (29, 106_100),
    (30, 122_000),
    (31, 140_300),
    (32, 161_300),
    (33, 185_400),
    (34, 213_200),
    (35, 245_100),
    (36, 281_800),
    (37, 324_000),
    (38, 372_600),
    (39, 428_400),
    (40, 492_600),
    (41, 566_400),
    (42, 651_300),
    (43, 748_900),
    (44, 861_200),
    (45, 990_300),
    (46, 1_138_800),
    (47, 1_309_600),
    (48, 1_506_000),
    (49, 1_731_900),
    (50, 8_659_500),
    (51, 9_525_400),
    (52, 10_477_900),
    (53, 11_525_600),
    (54, 12_678_100),
    (55, 13_945_900),
    (56, 15_340_400),
    (57, 16_874_400),
    (58, 18_561_800),
    (59, 20_417_900),
    (60, 81_671_600),
    (61, 89_838_700),
    (62, 98_822_500),
    (63, 108_704_700),
    (64, 119_575_100),
    (65, 131_532_600),
    (66, 144_685_800),
    (67, 159_154_300),
    (68, 175_069_700),
    (69, 192_576_600),
    (70, 577_729_800),
    (71, 606_616_200),
    (72, 636_947_000),
    (73, 668_794_300),
    (74, 702_234_000),
    (75, 737_345_700),
    (76, 774_212_900),
    (77, 812_923_500),
    (78, 853_569_600),
    (79, 896_248_000),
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
        assert_eq!(t.keys().copied().collect::<Vec<_>>(), (1..=79).collect::<Vec<_>>());
        assert_eq!(need(&t, 1), Some(2_400));
        assert_eq!(need(&t, 69), Some(192_576_600));
        assert_eq!(need(&t, 70), Some(577_729_800));
        assert_eq!(need(&t, 78), Some(853_569_600));
        assert_eq!(need(&t, 0), None);
        assert_eq!(need(&t, 79), Some(896_248_000));
        // The highest level needs nothing.
        for l in TOP_LEVEL..=TOP_LEVEL + 29 {
            assert_eq!(need(&t, l), None, "Lv {l}");
        }
        let v: Vec<u64> = t.values().copied().collect();
        assert!(v.windows(2).all(|w| w[1] > w[0]));
    }

    /// The rule the whole table follows, and the source's sum for "Lv 60 – 80" (its rows 60 to
    /// 80, two levels up: 58 to 78 here).
    #[test]
    fn each_level_follows_the_rule() {
        let t = default_base_table();
        for l in 2..=79 {
            let (times, per) = match l {
                50 => (5, 1),
                60 => (4, 1),
                70 => (3, 1),
                ..=49 => (115, 100),
                ..=69 => (11, 10),
                _ => (105, 100),
            };
            let before = need(&t, l - 1).unwrap();
            assert_eq!(need(&t, l), Some(before * times / per / 100 * 100), "Lv {l}");
        }
        assert_eq!((58..=78).map(|l| need(&t, l).unwrap()).sum::<u64>(), 7_710_984_300);
    }

    /// What the trackers measured since the patch lies within 1 % of each level's value, and far
    /// from the source's rows as it labels them (the level below's value).
    #[test]
    fn the_measured_levels_fit_two_rows_up() {
        let t = default_base_table();
        let measured = [(36, 283_000), (55, 13_895_000), (66, 143_446_000), (70, 577_200_000), (71, 605_198_000), (72, 634_729_000), (73, 667_479_000), (78, 851_000_000), (79, 893_000_000)];
        for (level, exp) in measured {
            let table = need(&t, level).unwrap() as f64;
            let below = need(&t, level - 1).unwrap() as f64;
            let dev = exp as f64 / table - 1.0;
            assert!(dev.abs() < 0.01, "Lv {level}: {dev}");
            assert!(exp as f64 > below * 1.04, "Lv {level}");
        }
    }
}
