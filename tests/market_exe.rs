//! The program itself, as it goes out: `grindwatch --testlauf` with game pictures instead of game
//! windows (`grabber::use_pictures`), the real OCR of Windows, a data folder of its own, and a
//! market server of the test on this PC. What the tracker reads in a store must arrive at the
//! server with its map, merchant and kind; it must after a start in front of an open store (every
//! update restarts the tracker), rows still waiting for the map must survive a restart, and a
//! hunting character must be read without inventing loot. Every picture is a real capture of a
//! client (`grindwatch-data`); where a case needs a state no capture shows, a part of another real
//! capture is put over it at its place.
//!
//! On 17.10.2026 the update to 1.3.154 restarted the tracker of the server's PC while its
//! character stood in the market, in the game's classic look, a store's sign over the minimap:
//! the map was not read for 18 minutes, and no store row reached the server meanwhile. No test
//! looked at the way from the picture through the engine to the server, and no release ran the
//! tests; since then every release does (`tools/release-local.ps1`).
//!
//! The program is the one cargo built for the tests, or the one in `GRINDWATCH_TEST_EXE` (the
//! release script asks the built release exe the same before offering it).
#![cfg(windows)]

use grindwatch::config::AppConfig;
use grindwatch::imageops::{load_png_rgba, save_png_rgba, Rgba};
use grindwatch::market_server::{Options, Server};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const KEY: &str = "testlauf";
const MARKET: &str = "Prontera Market Street";

fn exe() -> PathBuf {
    std::env::var_os("GRINDWATCH_TEST_EXE").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_grindwatch")))
}

fn fixture(name: &str) -> Rgba {
    load_png_rgba(&grindwatch::testdata::path().join(name)).unwrap()
}

fn real(stand_in: &str) -> String {
    grindwatch::testdata::real(stand_in)
}

/// The store picture of a player's client (Zero look, Prontera Market Street): a vending window
/// with cards and Arc Wands, the item window of the picked Arc Wand open.
fn store() -> Rgba {
    fixture("shop_frame_affixes.png")
}

/// The store picture with the top right corner of Mafioso's client after the restart for 1.3.154
/// over its own: the classic look (no map name box), a store's sign over the minimap.
fn store_sign_over_minimap() -> Rgba {
    let mut f = store();
    let corner = fixture("minimap_classic_market_e.png");
    let x = f.w - corner.w;
    paste(&mut f, &corner, x, 0);
    f
}

/// The store picture with nothing of the map to read: the top right corner (minimap, name box,
/// coordinates) painted over, as a window lying there would.
fn store_without_map() -> Rgba {
    let mut f = store();
    let cover = Rgba { w: 480, h: 300, data: [60u8, 60, 60, 255].repeat(480 * 300) };
    let x = f.w - cover.w;
    paste(&mut f, &cover, x, 0);
    f
}

/// The market without the store: its vending window painted over (the character's own windows
/// at the top left stay), the map readable.
fn market_without_store() -> Rgba {
    let mut f = store();
    let cover = Rgba { w: 600, h: 600, data: [60u8, 60, 60, 255].repeat(600 * 600) };
    paste(&mut f, &cover, 0, 100);
    f
}

/// Mafioso's classic picture (17.10.2026) as a client hunting in a dark cave, as Zantetzu's was on
/// 17.10.2026 22:44 in Mjolnir Dead Pit: of it only the Basic Information window (top left) and
/// the minimap (top right), the rest cave floor, and the autohunt toggles where Zantetzu had his,
/// under the hotkey bar a third of the way in from the left: the blue ones (autohunt on) of a Zero
/// look client (`hud_win0.png`).
fn classic_cave_toggles_moved() -> Rgba {
    let classic = fixture("markt_vollbild_klassisch.png");
    let mut f = Rgba { w: classic.w, h: classic.h, data: [58u8, 40, 30, 255].repeat((classic.w * classic.h) as usize) };
    paste(&mut f, &classic.crop(0, 0, 220, 120), 0, 0);
    paste(&mut f, &classic.crop(classic.w as i32 - 150, 0, 150, 165), classic.w - 150, 0);
    let zero = fixture("hud_win0.png");
    let blue = grindwatch::hud::find_autohunt_icon(&zero).expect("Knöpfe von hud_win0");
    paste(&mut f, &zero.crop(blue.x as i32 - 4, blue.y as i32 - 4, blue.size * 3, blue.size + 8), 550, 40);
    f
}

/// `frame` as a client shows it with the game's UI scaling at `percent` %: drawn at the
/// capture's size and stretched as the game does it (`uiscale::as_the_game`, measured on
/// OnlyAutoHunt's client at 117 %), the columns `shifted` of the capture (a window of the
/// interface) sampled with a shift of their own, as the game puts each window on whole pixels.
fn scaled(frame: &Rgba, percent: u32, shifted: std::ops::Range<u32>, shift: f64) -> Rgba {
    let (w, h) = (frame.w * percent / 100, frame.h * percent / 100);
    let outer = |x: u32| x * w / frame.w;
    grindwatch::uiscale::as_the_game(frame, w, h, outer(shifted.start)..outer(shifted.end), shift)
}

/// `frame` with every colour times `k`, as the fade around a teleport lays it over the picture.
fn dimmed(frame: &Rgba, k: f32) -> Rgba {
    let mut out = frame.clone();
    for p in out.data.chunks_exact_mut(4) {
        for c in &mut p[..3] {
            *c = (*c as f32 * k).round() as u8;
        }
    }
    out
}

fn paste(dst: &mut Rgba, src: &Rgba, x: u32, y: u32) {
    for row in 0..src.h {
        let s = (row * src.w * 4) as usize;
        let d = (((y + row) * dst.w + x) * 4) as usize;
        dst.data[d..d + (src.w * 4) as usize].copy_from_slice(&src.data[s..s + (src.w * 4) as usize]);
    }
}

/// A row as the server keeps it.
#[derive(Debug)]
struct Row {
    item: String,
    price: u64,
    amount: Option<u64>,
    map: String,
    merchant: String,
    /// 0 a vending store, 1 a buying store.
    kind: i64,
    /// The character whose tracker read it.
    reader: String,
    affixes: String,
    seen_at: i64,
    /// The store's title (the Shop Search names it).
    shop: String,
    /// "search" for an offer of the game's Shop Search.
    source: String,
}

/// A data folder for the program, its settings pointing at the server of the test, the client's
/// minimap pictures in place (as on a PC where the tracker ran before).
struct Place {
    home: PathBuf,
    server: Option<Server>,
    db: PathBuf,
    /// The test window in front (`GRINDWATCH_FAKE_FRONT`), as the player's is: the program looks
    /// at it five times a second, at the others every few seconds.
    front: Option<u32>,
}

impl Place {
    fn new(tag: &str) -> Place {
        let home = std::env::temp_dir().join(format!("grindwatch_testlauf_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let db = home.join("server").join("markt.sqlite");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let mut opts = Options::new("127.0.0.1:0", db.clone(), KEY);
        // The debug data packed and in pieces as live, at a pace that keeps the cases short (live:
        // `debugreq::BUDGET`).
        opts.limits.debug_budget = 20_000_000;
        let server = Server::start(opts).unwrap();
        let mut cfg = AppConfig::default();
        cfg.market.server_url = format!("http://{}", server.addr());
        cfg.market.upload_key = KEY.into();
        cfg.save(&home.join("config.json")).unwrap();
        let bank = grindwatch::maptex::read_bank().expect("Minimap-Bilder des Spiels");
        bank.save(&home.join(grindwatch::maptex::CACHE_FILE)).unwrap();
        Place { home, server: Some(server), db, front: None }
    }

    /// One game window showing `frames`, each for `each` seconds, the last one to the end.
    fn window(&self, frames: &[Rgba], each: f64) -> PathBuf {
        self.windows(&[frames], each)
    }

    /// One game window per entry, each showing its frames as `window` does.
    fn windows(&self, windows: &[&[Rgba]], each: f64) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = self.home.join(format!("fenster-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&root);
        for (w, frames) in windows.iter().enumerate() {
            let dir = root.join(format!("{}", w + 1));
            std::fs::create_dir_all(&dir).unwrap();
            for (i, f) in frames.iter().enumerate() {
                save_png_rgba(&dir.join(format!("{i:04}.png")), f).unwrap();
            }
        }
        std::fs::write(root.join("sekunden.txt"), each.to_string()).unwrap();
        root
    }

    /// The program on the pictures under `root` until `seen` says the test has what it waits
    /// for (then it closes as a real close does), at most `secs` seconds; its exit code. Before,
    /// every run took its full time, 75 s, though the rows arrive within seconds.
    fn run(&self, root: &Path, secs: u32, seen: impl Fn(&Place) -> bool) -> i32 {
        let each = std::fs::read_to_string(root.join("sekunden.txt")).unwrap();
        let looks = std::fs::read_to_string(root.join("blicke.txt")).unwrap_or_default();
        let look_at = std::fs::read_to_string(root.join("blick-auf.txt")).unwrap_or_default();
        let end = self.home.join("testlauf-ende");
        let _ = std::fs::remove_file(&end);
        let _ = std::fs::remove_file(self.home.join("testlauf-bilder-gezeigt"));
        let _ = std::fs::remove_file(self.home.join("testlauf-ergebnis.json"));
        let mut child = Command::new(exe())
            .args(["--testlauf", &secs.to_string()])
            .env("GRINDWATCH_HOME", &self.home)
            .env("GRINDWATCH_FAKE_WINDOWS", root)
            .env("GRINDWATCH_FAKE_SECS", each.trim())
            .env("GRINDWATCH_FAKE_LOOKS", looks.trim())
            .env("GRINDWATCH_FAKE_LOOK_AT", look_at.trim())
            .envs(self.front.map(|n| ("GRINDWATCH_FAKE_FRONT", n.to_string())))
            .env_remove("GRINDWATCH_MARKET_URL")
            .spawn()
            .expect("Programm startet");
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                let _ = std::fs::remove_file(&end);
                return status.code().unwrap_or(-1);
            }
            if !end.exists() && seen(self) {
                std::fs::write(&end, b"").unwrap();
            }
            if started.elapsed().as_secs() > secs as u64 + 90 {
                let _ = child.kill();
                panic!("Das Programm endet nicht ({} s nach dem Start)", started.elapsed().as_secs());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// The rows the server keeps.
    fn rows(&self) -> Vec<Row> {
        let c = rusqlite::Connection::open(&self.db).unwrap();
        let mut q = c.prepare("SELECT item, price, amount, map, merchant, kind, reader, affixes, seen_at, shop, source FROM obs ORDER BY id").unwrap();
        q.query_map([], |r| {
            Ok(Row {
                item: r.get(0)?,
                price: r.get::<_, i64>(1)? as u64,
                amount: r.get::<_, Option<i64>>(2)?.map(|a| a as u64),
                map: r.get(3)?,
                merchant: r.get(4)?,
                kind: r.get(5)?,
                reader: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                affixes: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                seen_at: r.get(8)?,
                shop: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
                source: r.get::<_, Option<String>>(10)?.unwrap_or_default(),
            })
        })
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
    }

    /// Of `want` (item, price), those not at the server on `map` (the Shop Search's: "").
    fn missing(&self, want: &[(&str, u64)], map: &str) -> Vec<String> {
        let rows = self.rows();
        want.iter().filter(|(item, price)| !rows.iter().any(|r| r.item == *item && r.price == *price && r.map.eq_ignore_ascii_case(map))).map(|(item, price)| format!("{item} {price}")).collect()
    }

    /// Of the Shop Search's offers `want` (shop title, item, price), those not at the server.
    fn missing_offers(&self, want: &[(&str, &str, u64)]) -> Vec<String> {
        let rows = self.rows();
        want.iter().filter(|(shop, item, price)| !rows.iter().any(|r| r.source == "search" && r.shop == *shop && r.item == *item && r.price == *price)).map(|(shop, item, price)| format!("{shop}: {item} {price}")).collect()
    }

    /// Whether the program has read the first window's character as `want` (field and value)
    /// so far (`testlauf-ergebnis.json`, written every second while it runs); false while the
    /// file is missing or half written.
    fn reads(&self, want: &[(&str, serde_json::Value)]) -> bool {
        let now: Option<Vec<serde_json::Value>> = std::fs::read_to_string(self.home.join("testlauf-ergebnis.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        now.and_then(|r| r.into_iter().next()).map_or(false, |c| want.iter().all(|(k, v)| c[*k] == *v))
    }

    /// What the program made of each window (`testlauf-ergebnis.json`, written at its end).
    fn result(&self) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(self.home.join("testlauf-ergebnis.json")).expect("testlauf-ergebnis.json");
        serde_json::from_str(&text).unwrap()
    }

    fn errors(&self) -> String {
        std::fs::read_to_string(self.home.join("fehler.txt")).unwrap_or_default()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.home.join("debug").join("markt-protokoll.txt")).unwrap_or_default()
    }

    /// The program on `root` until `want` is at the server with `map`, then the checks every
    /// case makes: no program error, everything arrived.
    fn run_until_arrived(&self, root: &Path, want: &[(&str, u64)], map: &str) -> Vec<Row> {
        let code = self.run(root, 75, |p| p.missing(want, map).is_empty());
        assert_eq!((code, self.errors()), (0, String::new()), "Programmfehler");
        let missing = self.missing(want, map);
        assert!(missing.is_empty(), "nicht angekommen: {missing:?}\nangekommen: {:?}\nMarkt-Protokoll:\n{}", self.rows(), self.log());
        self.rows()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(s) = self.server.take() {
            s.stop();
        }
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }
}

/// The character a row was read by: the one of its window, or none while its name is not confirmed
/// yet (rows read in the first seconds after a start go out without it); never another one.
fn reader_ok(r: &Row, stand_in: &str) -> bool {
    r.reader.is_empty() || r.reader == real(stand_in)
}

/// The cards of the store go out at once (no item window needed); they must arrive.
const CARDS: [(&str, u64); 3] = [("Isis Card", 189_999), ("Driller Card", 148_888), ("Mummy Card", 144_999)];

/// Started in front of an open store, as after every update: the map is read from the name box,
/// the store's rows reach the server with it and the merchant.
#[test]
fn a_store_read_after_the_start_reaches_the_server() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("laden");
    let rows = p.run_until_arrived(&p.window(&[store()], 1.0), &CARDS, MARKET);
    let merchant = real("Haendler_1");
    assert!(rows.iter().filter(|r| r.item.ends_with("Card")).all(|r| r.merchant == merchant && r.kind == 0), "{rows:?}");
}

/// The restart for 1.3.154 (17.10.2026): the classic look, a store's sign over the minimap (its
/// corner put over the store picture above). The map is read from the minimap all the same, and
/// the store's rows arrive.
#[test]
fn a_sign_over_the_minimap_after_an_update_keeps_no_row_waiting() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("schild");
    p.run_until_arrived(&p.window(&[store_sign_over_minimap()], 1.0), &CARDS, MARKET);
}

/// The very picture of 17.10.2026 15:17, Mafioso's client after the restart for 1.3.154 (classic
/// look): SwiftSteel's store open, the sign "…ence" over the minimap. Everything that needs no item
/// window arrives with the market's map (shields and plain hats are such, since 1.3.147); the
/// weapons and the armour wait for theirs and go nowhere without (the user's rule).
#[test]
fn the_store_of_the_restart_on_17_10_arrives() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("vorfall");
    let want = [
        ("Weapon +7 Refinement Guarantee Ticket", 10_600_000),
        ("Crystal Blue", 5_500),
        ("Silver Guard", 49_000),
        ("Shield", 39_000),
        ("Guard", 19_000),
        ("Poo Poo Hat", 49_000),
        ("Buckler", 29_000),
    ];
    let rows = p.run_until_arrived(&p.window(&[fixture("markt_vollbild_klassisch_schild.png")], 1.0), &want, MARKET);
    let merchant = real("Laden_Schild");
    assert!(rows.iter().all(|r| r.merchant == merchant && r.kind == 0 && reader_ok(r, "Bandito")), "{rows:?}");
    assert_eq!(rows.iter().find(|r| r.item == "Crystal Blue").and_then(|r| r.amount), Some(102));
    for gear in ["Jur", "Composite Bow", "Coat", "Gladius", "Crossbow"] {
        assert!(!rows.iter().any(|r| r.item == gear), "{gear} ohne Itemfenster: {rows:?}");
    }
}

/// A buying store (Mafioso, classic look, 17.10.2026 14:21): its rows arrive as buying offers,
/// with the amounts it buys.
#[test]
fn a_buying_store_arrives_as_buying() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("ankauf");
    let want = [("Amethyst", 10_000), ("Star Crumb", 3_000), ("Iron Ore", 400)];
    let rows = p.run_until_arrived(&p.window(&[fixture("markt_vollbild_ankauf.png")], 1.0), &want, MARKET);
    let merchant = real("Laden_Ankauf");
    assert!(rows.iter().all(|r| r.kind == 1 && r.merchant == merchant), "alle als Ankauf von {merchant}: {rows:?}");
    let amount = |item: &str| rows.iter().find(|r| r.item == item).and_then(|r| r.amount);
    assert_eq!((amount("Amethyst"), amount("Iron Ore")), (Some(46), Some(280)), "{rows:?}");
}

/// Three clients at once: one in the Zero look (ThisIsSeller!, Hayz's store, 16.10.2026), one in
/// the classic look (Mafioso, babyoo's store, 17.10.2026), and one whose map cannot be read (the
/// store picture above, its corner covered). Each store arrives with its own merchant and the
/// character that read it; the third store's rows wait for their own window's map and never take
/// the map another window shows.
#[test]
fn windows_at_once_each_with_its_own_store_and_map() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("fenster");
    let zero = [("Earth Petite Card", 449_997), ("Sidewinder Card", 850_000), ("Verit Card", 99_999)];
    let classic = [("Dryad Card", 100_000), ("Isis Card", 50_000), ("Verit Card", 100_000)];
    let both: Vec<(&str, u64)> = zero.iter().chain(classic.iter()).copied().collect();
    let root = p.windows(&[&[fixture("markt_vollbild_zero.png")], &[fixture("markt_vollbild_klassisch.png")], &[store_without_map()]], 1.0);
    // A few seconds more than the two stores need: time for the third to go out wrongly.
    let arrived: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None);
    let code = p.run(&root, 75, |p| {
        if arrived.get().is_none() && p.missing(&both, MARKET).is_empty() {
            arrived.set(Some(Instant::now()));
        }
        arrived.get().is_some_and(|t| t.elapsed() > Duration::from_secs(8))
    });
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let rows = p.rows();
    let missing = p.missing(&both, MARKET);
    assert!(missing.is_empty(), "nicht angekommen: {missing:?}\nangekommen: {rows:?}\nMarkt-Protokoll:\n{}", p.log());
    assert!(!rows.iter().any(|r| r.merchant == real("Haendler_1")), "ohne eigene Map rausgegangen: {rows:?}");
    let waiting = std::fs::read_to_string(p.home.join(grindwatch::market::HELD_FILE)).unwrap_or_default();
    assert!(CARDS.iter().all(|(item, _)| waiting.contains(item)), "wartet auf die eigene Map:\n{waiting}");
    let of = |want: &[(&str, u64)]| -> Vec<&Row> { rows.iter().filter(|r| want.iter().any(|(i, pr)| r.item == *i && r.price == *pr)).collect() };
    assert!(of(&zero).iter().all(|r| r.merchant == real("Laden_Zero") && reader_ok(r, "ThisIsTrader!")), "{rows:?}");
    assert!(of(&classic).iter().all(|r| r.merchant == real("Laden_Klassik") && reader_ok(r, "Bandito")), "{rows:?}");
    // The two Nordfeld Platinum Helms of babyoo wait for their item windows.
    assert!(!rows.iter().any(|r| r.item.contains("Nordfeld")), "{rows:?}");
}

/// Rows read while the map could not be read wait for it, also over a restart (an update): the
/// tracker closes, starts again within seconds, reads the map, and the rows of before arrive
/// with it (the store is closed by then: only they can bring its cards).
#[test]
fn rows_waiting_for_the_map_survive_a_restart() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("neustart");
    let first = p.window(&[store_without_map()], 1.0);
    let held = |p: &Place| {
        let waiting = std::fs::read_to_string(p.home.join(grindwatch::market::HELD_FILE)).unwrap_or_default();
        CARDS.iter().all(|(item, _)| waiting.contains(item))
    };
    let code = p.run(&first, 30, held);
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler im ersten Lauf");
    assert!(p.rows().is_empty(), "ohne Map geht nichts raus: {:?}", p.rows());
    let waiting = std::fs::read_to_string(p.home.join(grindwatch::market::HELD_FILE)).unwrap_or_default();
    assert!(CARDS.iter().all(|(item, _)| waiting.contains(item)), "für den Neustart gesichert:\n{waiting}\nMarkt-Protokoll:\n{}", p.log());
    let restarted = Instant::now();
    let rows = p.run_until_arrived(&p.window(&[market_without_store()], 1.0), &CARDS, MARKET);
    // Read in the first run: before the second started.
    let before = chrono::Utc::now().timestamp() - restarted.elapsed().as_secs() as i64 + 1;
    assert!(rows.iter().all(|r| r.seen_at <= before), "die Zeilen von vor dem Neustart: {rows:?}");
}

/// A character hunting with autohunt (OnlySage in Sograt Desert, 17.10.2026 06:37): name, level,
/// HP, SP, map and its field (moc_fild13, by the minimap), autohunt on, as the window shows them.
/// Its chat shows the second tab ("Allgemeine Nachricht"), not the battle log: the tracker reads
/// none of it, so the server's lines about other players' finds there ("[Father**] has obtained …
/// from [Isis]") are no loot and no kills of its own, and its loot log stays empty. (No capture
/// with the battle log over time exists yet: a case for EXP from its lines needs one.)
#[test]
fn a_hunting_character_is_read_and_others_finds_are_not_its_loot() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("jagd");
    let root = p.window(&[fixture("jagd_autohunt_sograt_1.png"), fixture("jagd_autohunt_sograt_2.png")], 5.0);
    let started = Instant::now();
    // At least 20 s, so others' finds had time to be (wrongly) taken as its loot, and until the
    // second picture's SP and the map (two reads to confirm it) are read: on a busy PC (all tests
    // of a release at once) that can take longer.
    let want = [("name", serde_json::json!(real("JustSage"))), ("sp", serde_json::json!([73, 260])), ("map", serde_json::json!("Sograt Desert (moc_fild13)"))];
    let code = p.run(&root, 60, |p| started.elapsed() > Duration::from_secs(20) && p.reads(&want));
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    assert_eq!(c["name"], serde_json::json!(real("JustSage")), "{c}");
    assert_eq!((c["level"].as_u64(), c["map"].as_str(), c["autohunt"].as_bool()), (Some(38), Some("Sograt Desert (moc_fild13)"), Some(true)), "{c}");
    // The second picture (06:38:38) shows SP 73 / 260: it cast since the first (125 / 260).
    assert_eq!((c["hp"].clone(), c["sp"].clone()), (serde_json::json!([332, 332]), serde_json::json!([73, 260])), "{c}");
    assert_eq!((c["kills"].as_u64(), c["exp_lines"].as_u64()), (Some(0), Some(0)), "{c}");
    assert_eq!(c["loot"], serde_json::json!([]), "{c}");
    let loot_log = std::fs::read_to_string(p.home.join("loot-protokoll.csv")).unwrap_or_default();
    assert!(!loot_log.lines().any(|l| l.contains(&real("JustSage"))), "{loot_log}");
}

/// The game's own UI scaling (Game Settings, "UI-Skalierung"): OnlyAutoHunt's client at 117 % on
/// 18.10.2026 00:27, the whole picture drawn at 1640 x 1230 and stretched to its 1920 x 1440
/// window, a message box ("The connection to the server has been lost") in the middle. The
/// program tells the scaling from the pixels and reads the undone pictures like any other:
/// name, level, HP, SP and weight of its Basic Information window, as the window shows them.
/// Before, not one of them was read (Helly at 130 %, 17.10.2026).
#[test]
fn the_games_ui_scaling_is_undone_before_anything_is_read() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("uiskalierung");
    let root = p.window(&[fixture("uiskalierung_117.png")], 1.0);
    let started = Instant::now();
    // The name is taken after three equal reads over ten seconds; the window is searched for
    // first.
    let code = p.run(&root, 60, |_| started.elapsed() > Duration::from_secs(40));
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    let names = std::fs::read_to_string(p.home.join("debug").join("namen-protokoll.txt"))
        .unwrap_or_default();
    assert!(
        names.contains("UI-Skalierung des Spiels 117 %: es zeichnet 1640 x 1230"),
        "{names}"
    );
    assert_eq!(c["name"], serde_json::json!("OnlyAutoHunt"), "{c}\n{names}");
    assert_eq!(c["level"].as_u64(), Some(65), "{c}");
    assert_eq!(
        (c["hp"].clone(), c["sp"].clone(), c["weight"].clone()),
        (
            serde_json::json!([2651, 2651]),
            serde_json::json!([927, 927]),
            serde_json::json!([2265, 5300])
        ),
        "{c}"
    );
}

/// The classic look has neither the Zero look's HP lines nor a map box; the autohunt toggles tell
/// the character is in the game, wherever the player put them. Zantetzu's hunting character
/// showed "Nicht im Spiel" on 17.10.2026 22:44 in a dark cave, his toggles a third of the way in
/// from the left (picture above): it must be in the game, named from its Basic Information window,
/// its map read from the minimap, autohunt on.
#[test]
fn the_classic_look_with_the_toggles_moved_is_in_the_game() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("klassisch_knoepfe");
    let root = p.window(&[classic_cave_toggles_moved()], 1.0);
    // Until name, map and autohunt are read, at most the run's 60 s: after a fixed 20 s, as
    // before, the name was not read yet once in a release with all tests at once (18.10.2026).
    let want = [("name", serde_json::json!(real("Bandito"))), ("map", serde_json::json!(MARKET)), ("autohunt", serde_json::json!(true))];
    let code = p.run(&root, 60, |p| p.reads(&want));
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    assert_eq!(c["out_of_game"], serde_json::json!(false), "{c}");
    assert_eq!(c["name"], serde_json::json!(real("Bandito")), "{c}");
    assert_eq!((c["map"].as_str(), c["autohunt"].as_bool()), (Some(MARKET), Some(true)), "{c}");
}

/// Autohunt teleports all the time, and the fade around each teleport dims the whole picture, the
/// HUD with it, on its way to black. Each such picture counted as a lobby screen: Zantetzu's
/// hunting characters (classic look, caves) had to be confirmed again every few minutes on
/// 17.10.2026 (the market log: "Markt-Lesen aus: Name nach einem Lobby-Bild noch nicht
/// bestätigt"), and a character whose full scans keep catching the fade is never named at all.
/// The cave picture above, dimmed to 0.7 and 0.5 of its light for two seconds in every six (a
/// real fade is shorter; two seconds the program's looks at the window cannot miss), from the
/// first seconds to the end of the run: the character must be in the game with its name, map and
/// autohunt, and no picture may count as a lobby screen. Without the fade told apart the market
/// log shows Zantetzu's lines.
#[test]
fn the_fade_of_autohunts_teleports_is_no_lobby() {
    grindwatch::skip_without_fixtures!();
    let mut p = Place::new("teleport_blende");
    // In front, as the player's window is: looked at five times a second, and each picture that
    // looks like a lobby screen gets a full scan at once.
    p.front = Some(1);
    let cave = classic_cave_toggles_moved();
    // 2 s of the plain cave, then the fade's cycle beyond the run's end: each picture encoded once
    // and copied (a hundred full PNGs take minutes to write in a test build). The picture changes
    // every half second, the program looks at a window in its ticks of 0.75 s.
    let root = p.home.join("fenster-blende");
    let dir = root.join("1");
    std::fs::create_dir_all(&dir).unwrap();
    let kinds = [cave.clone(), dimmed(&cave, 0.7), dimmed(&cave, 0.5)];
    for (k, f) in kinds.iter().enumerate() {
        save_png_rgba(&root.join(format!("art{k}.png")), f).unwrap();
    }
    let order = [0, 0, 0, 0].into_iter().chain((0..30).flat_map(|_| [1, 1, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0]));
    for (i, k) in order.enumerate() {
        std::fs::copy(root.join(format!("art{k}.png")), dir.join(format!("{i:04}.png"))).unwrap();
    }
    std::fs::write(root.join("sekunden.txt"), "0.5").unwrap();
    let started = Instant::now();
    let want = [("name", serde_json::json!(real("Bandito"))), ("map", serde_json::json!(MARKET)), ("autohunt", serde_json::json!(true)), ("out_of_game", serde_json::json!(false))];
    let code = p.run(&root, 60, |p| started.elapsed() > Duration::from_secs(20) && p.reads(&want));
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let log = p.log();
    assert!(!log.contains("Lobby"), "Markt-Protokoll:\n{log}");
    let result = p.result();
    let c = &result[0];
    assert_eq!(c["lobby_pictures"], serde_json::json!(0), "{c}");
    assert_eq!(c["out_of_game"], serde_json::json!(false), "{c}");
    assert_eq!(c["name"], serde_json::json!(real("Bandito")), "{c}");
    assert_eq!((c["map"].as_str(), c["autohunt"].as_bool()), (Some(MARKET), Some(true)), "{c}");
}

/// Zantetzu's client in the Zero look (his daily picture of 18.10.2026 01:06, Geffen Field,
/// 1920 x 993), the autohunt toggles next to his hotkey bar instead of beside the minimap, autohunt
/// on: the tracker must read it hunting. Until then it looked for toggles away from the minimap
/// only while no other part of the HUD showed, and his trackers said "Autohunt: nicht gesehen".
#[test]
fn toggles_moved_in_the_zero_look_tell_autohunt() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("knoepfe_zero");
    let root = p.window(&[fixture("jagd_knoepfe_verschoben_zero.png")], 1.0);
    let want = [("name", serde_json::json!(real("Zackenbart"))), ("map", serde_json::json!("Geffen Field (gef_fild06)")), ("autohunt", serde_json::json!(true))];
    let code = p.run(&root, 60, |p| p.reads(&want));
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    let c = &result[0];
    assert_eq!(c["out_of_game"], serde_json::json!(false), "{c}");
    assert_eq!((&c["name"], c["autohunt"].as_bool()), (&serde_json::json!(real("Zackenbart")), Some(true)), "{c}");
    assert_eq!(c["map"], serde_json::json!("Geffen Field (gef_fild06)"), "{c}");
}

/// A playing character's window taken for a lobby screen for a moment (the dark cave above, its
/// toggles hidden for three seconds, again and again: a busy PC looks at a window only every few
/// seconds; never long enough for a lobby state): the tracker sends that very picture, with what each reader saw
/// in it, to the server's `diagnose-meldungen` by itself (`diagreport`), as Zantetzu's should
/// have on 17.10.2026 instead of a screenshot by hand. Only while the server's operator asks for
/// the debug data (`debugreq`): here every tracker, as `fehlersuche.json` beside the database says.
#[test]
fn a_moment_taken_for_a_lobby_screen_comes_as_a_diagnostic_picture() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("diagnose");
    std::fs::write(p.db.parent().unwrap().join(grindwatch::debugreq::FILE), r#"{"alle": "2099-01-01 00:00"}"#).unwrap();
    let game = classic_cave_toggles_moved();
    let mut hidden = game.clone();
    let cover = Rgba { w: 140, h: 60, data: [58u8, 40, 30, 255].repeat(140 * 60) };
    paste(&mut hidden, &cover, 540, 30);
    let mut frames = vec![game.clone(); 20];
    for _ in 0..8 {
        frames.extend(std::iter::repeat(hidden.clone()).take(3));
        frames.extend(std::iter::repeat(game.clone()).take(6));
    }
    let root = p.window(&frames, 1.0);
    let dir = p.home.join("server").join(grindwatch::diagreport::DIR);
    let sheets = |dir: &Path| -> Vec<PathBuf> {
        let mut out = Vec::new();
        for install in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            for day in std::fs::read_dir(install.path()).into_iter().flatten().flatten() {
                out.extend(std::fs::read_dir(day.path()).into_iter().flatten().flatten().map(|e| e.path()).filter(|f| f.to_string_lossy().ends_with("_lobby-kurz.txt")));
            }
        }
        out
    };
    let code = p.run(&root, 90, |_| !sheets(&dir).is_empty());
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let found = sheets(&dir);
    assert_eq!(found.len(), 1, "eine Meldung: {found:?}
Markt-Protokoll:
{}", p.log());
    let sheet = std::fs::read_to_string(&found[0]).unwrap();
    for want in [format!("Char: {}", real("Bandito")), "Autohunt-Knöpfe irgendwo im Bild: nicht gefunden".to_string(), "Klassisches Basic-Information-Fenster: bei x ".to_string(), "Wieder im Spiel nach".to_string()] {
        assert!(sheet.contains(&want), "{want}
{sheet}");
    }
    let picture = load_png_rgba(&found[0].with_extension("png")).expect("das ganze Spielfenster");
    assert_eq!((picture.w, picture.h), (1920, 1440));
}

/// A piece of gear with its item window (the picked Arc Wand, the store picture above): it goes
/// out with the options its window shows once the store is closed, the four other Arc Wands of the
/// store, whose windows were not opened, do not (the user's rule).
#[test]
fn a_piece_of_gear_arrives_with_the_options_of_its_window() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("itemfenster");
    let root = p.window(&[store(), store(), store(), market_without_store()], 4.0);
    let rows = p.run_until_arrived(&root, &[("Arc Wand", 2_599_999)], MARKET);
    let wand = rows.iter().find(|r| r.item == "Arc Wand").unwrap();
    for option in ["MATK +23", "Variable Casting Time -10%", "Magical Damage to Demon Monsters +10%"] {
        assert!(wand.affixes.contains(option), "{option}: {wand:?}");
    }
    assert_eq!(rows.iter().filter(|r| r.item == "Arc Wand").count(), 1, "nur das Stück mit Itemfenster: {rows:?}");
}

/// The character's own vending shop, set up with the Vending Part Timer: Mafioso's "Vend a Shop"
/// of 17.10.2026 19:11:54 (a Shark Family Card for 8,500,000, a Baby Shark Card for 9,999,999,
/// both green) and the Part Timer's question where the shop stands (19:12:01), each put over his
/// picture of 14:59 where it stood (babyoo's store there painted over), then the market alone.
/// The rows arrive as his own: vending, with the market's map, his character as their merchant
/// and as their reader. His window is in front, as where a shop is set up: behind, the program
/// looks at a window every 4.5 s and reads one of its windows then, and the question, shown for
/// a moment beside the inventory moved, went unread. Up to 1.3.177 the star the OCR gives the window's icon in its title
/// ("*Vend a Shop") was taken for the note under the list: the reading lost the rows' places, the
/// Shark Family Card came out as 500,000 z for 8, the Baby Shark Card not at all.
#[test]
fn the_characters_own_vending_shop_arrives_as_his() {
    grindwatch::skip_without_fixtures!();
    let mut p = Place::new("eigenladen");
    p.front = Some(1);
    let mut market = fixture("markt_vollbild_klassisch.png");
    let cover = Rgba { w: 565, h: 415, data: [60u8, 60, 60, 255].repeat(565 * 415) };
    paste(&mut market, &cover, 0, 116);
    let mut setup = market.clone();
    paste(&mut setup, &fixture("market/1017-1911541-w0_panel.png"), 0, 184);
    let mut question = market.clone();
    paste(&mut question, &fixture("market/1017-1912012-w0_panel.png"), 762, 656);
    // First the market alone for a while: the character's name is read and confirmed, as it is
    // long before a player sets up a shop (his rows go only with his name for sure).
    let mut frames = vec![market.clone(); 10];
    frames.extend([setup.clone(), setup.clone(), setup, question.clone(), question, market]);
    let root = p.window(&frames, 2.0);
    let want = [("Shark Family Card", 8_500_000), ("Baby Shark Card", 9_999_999)];
    let rows = p.run_until_arrived(&root, &want, MARKET);
    let me = real("Bandito");
    assert!(rows.iter().all(|r| r.merchant == me && r.reader == me && r.kind == 0), "{rows:?}");
    assert_eq!(rows.len(), 2, "nur die beiden Karten: {rows:?}");
}

/// The game's Shop Search (Mafioso, classic look, 17.10.2026 14:50:26, the window put over his
/// picture of 14:59 where it stood): its offers arrive under their shops' titles, without a map
/// (a store found by the search stands wherever it stands), and not one is made up. The row under
/// the mouse's tooltip ("Fire Converter …", 133 for 20,000 z) cannot be read and goes nowhere.
#[test]
fn offers_of_the_shop_search_arrive_with_their_shops() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("suche");
    let mut frame = fixture("markt_vollbild_klassisch.png");
    paste(&mut frame, &fixture("markt_suche_fenster.png"), 554, 176);
    let want = [
        ("Ele Converter!!", "Elemental Converter (Earth)", 16_000),
        ("+7 GODLIKE IT...", "Elemental Converter (Earth)", 16_500),
        ("Nord", "Elemental Converter (Earth)", 19_000),
        ("Nord", "Elemental Converter (Wind)", 19_000),
        ("ELE CONVERTE...", "Elemental Converter (Earth)", 20_000),
        ("Nordfeld Beer", "Elemental Converter (Fire)", 22_990),
        ("Fire Converter ...", "Elemental Converter (Fire)", 24_900),
        ("+7 for All", "Elemental Converter (Fire)", 24_999),
    ];
    let root = p.window(&[frame], 1.0);
    let code = p.run(&root, 75, |p| p.missing_offers(&want).is_empty());
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let missing = p.missing_offers(&want);
    let rows = p.rows();
    assert!(missing.is_empty(), "nicht angekommen: {missing:?}\nangekommen: {rows:?}\nMarkt-Protokoll:\n{}", p.log());
    let offers: Vec<&Row> = rows.iter().filter(|r| r.source == "search").collect();
    assert!(offers.iter().all(|r| r.map.is_empty() && r.merchant.is_empty()), "{offers:?}");
    // Every offer is one of the ten the window shows; the tenth, "Ele Converter!!" with Fire
    // Converters for 23,000 z, may come too.
    let shown = |r: &&Row| want.iter().any(|(s, i, pr)| r.shop == *s && r.item == *i && r.price == *pr) || (r.shop == "Ele Converter!!" && r.item == "Elemental Converter (Fire)" && r.price == 23_000);
    assert!(offers.iter().all(shown), "nicht im Fenster: {:?}", offers.iter().filter(|r| !shown(r)).collect::<Vec<_>>());
}

/// EXP from the battle log over time (Knechtus_Maximus in Nordfeld Cave 2F, autohunt in a party,
/// 17.10.2026 23:04, classic look; `debug/killprobe.flag`). The client's frame of 23:04:25 with
/// its battle log ("Kampfmeldung", six lines) as it stood in 16 frames of the next 26 seconds,
/// each put at its place (0, 940): every step one kill more, a base and a job line. The lines of
/// the first frame were there before and count nothing; the 15 kills after it, read from the
/// pictures, give 93,790 base and 18,760 job EXP, the same base value three times (12,523) and
/// another twice (5,074), each a kill of its own.
#[test]
fn exp_of_the_battle_log_is_added_up_line_by_line() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("kampflog");
    let base = fixture("jagd_kampflog_basis.png");
    // The pictures go on by the program's reads of the battle log, 2 each, not by the clock: it
    // learns the log over its first reads (seconds that grow with the PC's load; what scrolls in
    // before that it never saw), so the first state stays for 5 x 2 of them, and the last for 3 x
    // 2 (a line counts once reads agree). The run ends once the last had its reads
    // (`testlauf-bilder-gezeigt`).
    let frames: Vec<Rgba> = [0, 0, 0, 0, 0]
        .into_iter()
        .chain(1..16)
        .chain([15, 15])
        .map(|i| {
            let mut f = base.clone();
            paste(&mut f, &fixture(&format!("jagd_kampflog_{i:02}.png")), 0, 940);
            f
        })
        .collect();
    let root = p.window(&frames, 1.0);
    std::fs::write(root.join("blicke.txt"), "2").unwrap();
    std::fs::write(root.join("blick-auf.txt"), "60,1000").unwrap();
    let code = p.run(&root, 240, |p| p.home.join("testlauf-bilder-gezeigt").exists());
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    assert_eq!(c["name"], serde_json::json!(real("Brutalus_Maximus")), "{c}");
    assert_eq!(c["map"].as_str(), Some("Nordfeld Cave 2F"), "{c}");
    assert_eq!((c["base_exp"].as_u64(), c["job_exp"].as_u64(), c["kills"].as_u64()), (Some(93_790), Some(18_760), Some(15)), "{c}");
}

/// A character at the highest base level (Khabib_Normagomedov, "Base Lv. 70 / Job Lv. 70", in
/// Nordfeld Cave 2F on 20.10.2026 17:12): his Basic Information window draws no bars, his battle
/// log only "You got …". The program takes it for the highest level. Before, it kept his last bar
/// of level 69, told "bar not readable" for hours and booked that bar as EXP of level 70.
#[test]
fn the_highest_level_is_told_from_the_character_window() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("hoechststufe");
    let root = p.window(&[fixture("jagd_hoechststufe_70.png")], 1.0);
    let want = [("name", serde_json::json!(real("Gregor_Kurzweilmann"))), ("level", serde_json::json!(70)), ("max_level", serde_json::json!(true))];
    let code = p.run(&root, 60, |p| p.reads(&want));
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    assert_eq!(c["name"], serde_json::json!(real("Gregor_Kurzweilmann")), "{c}");
    assert_eq!((c["level"].as_u64(), c["max_level"].as_bool(), c["exp_lines"].as_u64()), (Some(70), Some(true), Some(0)), "{c}");
}

/// The highest level of the game is the same for every character: -Sandra-'s window shows level
/// 70 without bars (20.10.2026 18:16, her client at 117 %, the picture with the scaling undone),
/// Khabib_Normagomedov's hotkey bar lies over the level row of his (after the restart into
/// 1.3.229), his level 70 known from his run of it. Both count as at the highest level; before,
/// Khabib went on with "bar not readable".
#[test]
fn the_highest_level_holds_for_a_window_with_its_level_row_hidden() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("hoechststufe_verdeckt");
    let khabib = real("Gregor_Kurzweilmann");
    let runs = serde_json::json!({"runs": {khabib.clone(): {"level": 70, "since": 1792481426, "last": 1792509032, "from_start": true, "read": 0.0, "estimated": 0.0, "counted": 0.0, "bar": 0.0, "active": 0.0, "watched": 25799.0, "covered": 0.0}}});
    std::fs::write(p.home.join("level-laeufe.json"), runs.to_string()).unwrap();
    let root = p.windows(&[&[fixture("jagd_hoechststufe_sandra.png")], &[fixture("jagd_hoechststufe_skillleiste.png")]], 1.0);
    let both = |p: &Place| {
        let now: Option<Vec<serde_json::Value>> = std::fs::read_to_string(p.home.join("testlauf-ergebnis.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        now.is_some_and(|v| v.len() == 2 && v.iter().all(|c| c["max_level"].as_bool() == Some(true)))
    };
    let code = p.run(&root, 60, both);
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    let by_name = |n: &str| result.iter().find(|c| c["name"] == serde_json::json!(n)).cloned().unwrap_or_default();
    let (sandra, khabib) = (by_name(&real("-Bianca-")), by_name(&khabib));
    assert_eq!((sandra["level"].as_u64(), sandra["max_level"].as_bool()), (Some(70), Some(true)), "{result:?}");
    assert_eq!(khabib["max_level"].as_bool(), Some(true), "{result:?}");
}

/// OnlyAutoHunt's battle log ("Kampfmeldung", nine EXP lines) with his inventory 5 px over its
/// top right corner (20.10.2026 17:12, Nordfeld Cave 2F): its text whole, the corner of its frame
/// hidden. The program finds it beside the general chat. Before, it found the general chat only,
/// and his EXP went uncounted from 10:57 on.
#[test]
fn a_battle_log_with_its_corner_under_the_inventory_is_found() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("kampflog_ecke");
    let root = p.window(&[fixture("jagd_kampflog_ecke_verdeckt.png")], 1.0);
    let battle_log = serde_json::json!([23, 872, 330, 152]);
    let found = |p: &Place| {
        let now: Option<Vec<serde_json::Value>> = std::fs::read_to_string(p.home.join("testlauf-ergebnis.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        now.is_some_and(|v| v.iter().any(|c| c["chat_windows"].as_array().is_some_and(|w| w.contains(&battle_log))))
    };
    let code = p.run(&root, 60, found);
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    let wins = c["chat_windows"].as_array().cloned().unwrap_or_default();
    assert!(wins.len() == 2 && wins.contains(&serde_json::json!([32, 1108, 580, 251])) && wins.contains(&battle_log), "{c}");
    assert_eq!(c["max_level"].as_bool(), Some(false), "{c}");
}

// The game's UI scaling on (Game Settings, "UI-Skalierung"): the same pictures as above, shown
// as a client with the scaling on shows them (`scaled`). Every one of them must give what it
// gives at 100 %: the program tells the scaling from the pixels and reads the undone pictures.

/// The store at 117 %: its cards arrive with the market's map and their merchant.
#[test]
fn ui_scaling_117_a_store_reaches_the_server() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("skaliert_laden");
    let rows = p.run_until_arrived(
        &p.window(&[scaled(&store(), 117, 0..0, 0.0)], 1.0),
        &CARDS,
        MARKET,
    );
    let merchant = real("Haendler_1");
    assert!(
        rows.iter()
            .filter(|r| r.item.ends_with("Card"))
            .all(|r| r.merchant == merchant && r.kind == 0),
        "{rows:?}"
    );
}

/// The buying store at 130 %: its rows arrive as buying offers with the amounts it buys.
#[test]
fn ui_scaling_130_a_buying_store_arrives_as_buying() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("skaliert_ankauf");
    let want = [
        ("Amethyst", 10_000),
        ("Star Crumb", 3_000),
        ("Iron Ore", 400),
    ];
    let rows = p.run_until_arrived(
        &p.window(
            &[scaled(
                &fixture("markt_vollbild_ankauf.png"),
                130,
                0..0,
                0.0,
            )],
            1.0,
        ),
        &want,
        MARKET,
    );
    let merchant = real("Laden_Ankauf");
    assert!(
        rows.iter().all(|r| r.kind == 1 && r.merchant == merchant),
        "alle als Ankauf von {merchant}: {rows:?}"
    );
    let amount = |item: &str| rows.iter().find(|r| r.item == item).and_then(|r| r.amount);
    assert_eq!(
        (amount("Amethyst"), amount("Iron Ore")),
        (Some(46), Some(280)),
        "{rows:?}"
    );
}

/// The store of the restart on 17.10.2026 (classic look, a sign over the minimap) at 125 %, its
/// left part with a shift of its own: what needs no item window arrives with the market's map
/// (read from the minimap), the gear without its window does not.
#[test]
fn ui_scaling_125_the_store_of_the_restart_arrives() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("skaliert_vorfall");
    let want = [
        ("Weapon +7 Refinement Guarantee Ticket", 10_600_000),
        ("Crystal Blue", 5_500),
        ("Silver Guard", 49_000),
        ("Shield", 39_000),
        ("Poo Poo Hat", 49_000),
    ];
    let frame = scaled(
        &fixture("markt_vollbild_klassisch_schild.png"),
        125,
        0..700,
        -0.12,
    );
    let rows = p.run_until_arrived(&p.window(&[frame], 1.0), &want, MARKET);
    let merchant = real("Laden_Schild");
    assert!(
        rows.iter().all(|r| r.merchant == merchant && r.kind == 0),
        "{rows:?}"
    );
    assert_eq!(
        rows.iter()
            .find(|r| r.item == "Crystal Blue")
            .and_then(|r| r.amount),
        Some(102)
    );
    for gear in ["Jur", "Composite Bow", "Coat", "Gladius", "Crossbow"] {
        assert!(
            !rows.iter().any(|r| r.item == gear),
            "{gear} ohne Itemfenster: {rows:?}"
        );
    }
}

/// The piece of gear with its item window at 117 %: it arrives with the options its window
/// shows, the others of its kind without a window do not.
#[test]
fn ui_scaling_117_gear_arrives_with_the_options_of_its_window() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("skaliert_itemfenster");
    let frames: Vec<Rgba> = [store(), store(), store(), market_without_store()]
        .iter()
        .map(|f| scaled(f, 117, 0..0, 0.0))
        .collect();
    let rows = p.run_until_arrived(&p.window(&frames, 4.0), &[("Arc Wand", 2_599_999)], MARKET);
    let wand = rows.iter().find(|r| r.item == "Arc Wand").unwrap();
    for option in [
        "MATK +23",
        "Variable Casting Time -10%",
        "Magical Damage to Demon Monsters +10%",
    ] {
        assert!(wand.affixes.contains(option), "{option}: {wand:?}");
    }
    assert_eq!(
        rows.iter().filter(|r| r.item == "Arc Wand").count(),
        1,
        "nur das Stück mit Itemfenster: {rows:?}"
    );
}

/// The game's Shop Search at 130 %: its offers arrive under their shops' titles, without a map,
/// none made up.
#[test]
fn ui_scaling_130_offers_of_the_shop_search_arrive() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("skaliert_suche");
    let mut frame = fixture("markt_vollbild_klassisch.png");
    paste(&mut frame, &fixture("markt_suche_fenster.png"), 554, 176);
    let want = [
        ("Ele Converter!!", "Elemental Converter (Earth)", 16_000),
        ("+7 GODLIKE IT...", "Elemental Converter (Earth)", 16_500),
        ("Nord", "Elemental Converter (Wind)", 19_000),
        ("Nordfeld Beer", "Elemental Converter (Fire)", 22_990),
        ("+7 for All", "Elemental Converter (Fire)", 24_999),
    ];
    let root = p.window(&[scaled(&frame, 130, 0..0, 0.0)], 1.0);
    let code = p.run(&root, 75, |p| p.missing_offers(&want).is_empty());
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let missing = p.missing_offers(&want);
    let rows = p.rows();
    assert!(
        missing.is_empty(),
        "nicht angekommen: {missing:?}\nangekommen: {rows:?}\nMarkt-Protokoll:\n{}",
        p.log()
    );
    let offers: Vec<&Row> = rows.iter().filter(|r| r.source == "search").collect();
    assert!(
        offers
            .iter()
            .all(|r| r.map.is_empty() && r.merchant.is_empty()),
        "{offers:?}"
    );
}

/// The character's own vending shop at 117 % (his window in front): the rows arrive as his own.
#[test]
fn ui_scaling_117_the_characters_own_shop_arrives_as_his() {
    grindwatch::skip_without_fixtures!();
    let mut p = Place::new("skaliert_eigenladen");
    p.front = Some(1);
    let mut market = fixture("markt_vollbild_klassisch.png");
    let cover = Rgba {
        w: 565,
        h: 415,
        data: [60u8, 60, 60, 255].repeat(565 * 415),
    };
    paste(&mut market, &cover, 0, 116);
    let mut setup = market.clone();
    paste(
        &mut setup,
        &fixture("market/1017-1911541-w0_panel.png"),
        0,
        184,
    );
    let mut question = market.clone();
    paste(
        &mut question,
        &fixture("market/1017-1912012-w0_panel.png"),
        762,
        656,
    );
    let mut frames = vec![market.clone(); 10];
    frames.extend([
        setup.clone(),
        setup.clone(),
        setup,
        question.clone(),
        question,
        market,
    ]);
    let frames: Vec<Rgba> = frames.iter().map(|f| scaled(f, 117, 0..0, 0.0)).collect();
    let root = p.window(&frames, 2.0);
    let want = [
        ("Shark Family Card", 8_500_000),
        ("Baby Shark Card", 9_999_999),
    ];
    let rows = p.run_until_arrived(&root, &want, MARKET);
    let me = real("Bandito");
    assert!(
        rows.iter()
            .all(|r| r.merchant == me && r.reader == me && r.kind == 0),
        "{rows:?}"
    );
    assert_eq!(rows.len(), 2, "nur die beiden Karten: {rows:?}");
}

/// The character hunting with autohunt (OnlySage in Sograt Desert, Zero look) at 130 %: name,
/// level, HP, SP, map with its field from the minimap, autohunt on, and none of the others' finds
/// in the chat as its loot.
#[test]
fn ui_scaling_130_a_hunting_character_is_read() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("skaliert_jagd");
    let frames = [
        scaled(&fixture("jagd_autohunt_sograt_1.png"), 130, 0..0, 0.0),
        scaled(&fixture("jagd_autohunt_sograt_2.png"), 130, 0..0, 0.0),
    ];
    let root = p.window(&frames, 5.0);
    let started = Instant::now();
    let code = p.run(&root, 60, |_| started.elapsed() > Duration::from_secs(25));
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    assert_eq!(c["name"], serde_json::json!(real("JustSage")), "{c}");
    assert_eq!(
        (
            c["level"].as_u64(),
            c["map"].as_str(),
            c["autohunt"].as_bool()
        ),
        (Some(38), Some("Sograt Desert (moc_fild13)"), Some(true)),
        "{c}"
    );
    assert_eq!(
        (c["hp"].clone(), c["sp"].clone()),
        (serde_json::json!([332, 332]), serde_json::json!([73, 260])),
        "{c}"
    );
    assert_eq!(c["loot"], serde_json::json!([]), "{c}");
}

/// EXP from the battle log over time at 125 %: the 15 kills after the first picture give 93,790
/// base and 18,760 job EXP, as at 100 %.
#[test]
fn ui_scaling_125_exp_of_the_battle_log_is_added_up() {
    grindwatch::skip_without_fixtures!();
    let p = Place::new("skaliert_kampflog");
    let base = fixture("jagd_kampflog_basis.png");
    let frames: Vec<Rgba> = [0, 0, 0, 0, 0]
        .into_iter()
        .chain(1..16)
        .chain([15, 15])
        .map(|i| {
            let mut f = base.clone();
            paste(
                &mut f,
                &fixture(&format!("jagd_kampflog_{i:02}.png")),
                0,
                940,
            );
            scaled(&f, 125, 0..0, 0.0)
        })
        .collect();
    let root = p.window(&frames, 1.0);
    std::fs::write(root.join("blicke.txt"), "2").unwrap();
    // The point the battle log covers, where it lies in the stretched picture.
    std::fs::write(root.join("blick-auf.txt"), "75,1250").unwrap();
    let code = p.run(&root, 240, |p| {
        p.home.join("testlauf-bilder-gezeigt").exists()
    });
    assert_eq!((code, p.errors()), (0, String::new()), "Programmfehler");
    let result = p.result();
    assert_eq!(result.len(), 1, "{result:?}");
    let c = &result[0];
    assert_eq!(
        c["name"],
        serde_json::json!(real("Brutalus_Maximus")),
        "{c}"
    );
    assert_eq!(c["map"].as_str(), Some("Nordfeld Cave 2F"), "{c}");
    assert_eq!(
        (
            c["base_exp"].as_u64(),
            c["job_exp"].as_u64(),
            c["kills"].as_u64()
        ),
        (Some(93_790), Some(18_760), Some(15)),
        "{c}"
    );
}
