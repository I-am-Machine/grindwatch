//! The calculator window end to end with a real Chromium and the calculator's website:
//! start, bridge, a character applied, the equipment list matched, the storage copied.
//!
//! Needs a Chromium and the internet, so it only runs on request:
//! `GRINDWATCH_BROWSER=/path/to/chrome GRINDWATCH_BROWSER_ARGS="--headless=new --no-sandbox" \
//!  cargo test --release --test calc_e2e -- --ignored --nocapture`

use grindwatch::calc;
use grindwatch::cdp::{self, Session};
use grindwatch::equip::{EquipItem, Slot, StatusRead};
use std::time::{Duration, Instant};

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    panic!("timed out waiting for {} (status: {:?})", what, calc::status());
}

fn page(home: &std::path::Path) -> Session {
    let port: u16 = std::fs::read_to_string(home.join("rechner/browser/DevToolsActivePort")).unwrap().lines().next().unwrap().parse().unwrap();
    let t = cdp::targets(port).unwrap().into_iter().find(|t| t.url.starts_with("https://landgris.github.io/ROCalculator")).unwrap();
    Session::connect(&t.ws).unwrap()
}

fn eval_str(s: &mut Session, expr: &str) -> String {
    let v = s.eval(expr).unwrap();
    v.as_str().map(String::from).unwrap_or_else(|| v.to_string())
}

#[test]
#[ignore]
fn calculator_gets_the_character() {
    if std::env::var_os("GRINDWATCH_BROWSER").is_none() {
        eprintln!("GRINDWATCH_BROWSER not set");
        return;
    }
    let home = std::env::temp_dir().join(format!("grindwatch_calc_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("GRINDWATCH_HOME", &home);

    let name = "Brutalus";
    calc::note_level(name, 52);
    calc::note_job_level(name, 44);
    calc::note_class(name, "AB");
    let mut st = StatusRead::default();
    st.stats = [Some((40, 5)), Some((30, 2)), Some((20, 1)), Some((60, 9)), Some((50, 4)), Some((1, 0))];
    calc::note_status(name, st);
    calc::note_equipment(
        name,
        vec![
            EquipItem { slot: Slot::HeadTop, name: "Nordfeld Platinum Helm".into(), refine: None, cut: false },
            EquipItem { slot: Slot::Shoes, name: "Hill Patrol Boots".into(), refine: Some(7), cut: false },
        ],
    );

    calc::open(name, true);
    wait_for("the calculator with the character", 90, || calc::status().line.contains("offen mit"));
    let mut s = page(&home);
    wait_for("the character applied", 60, || eval_str(&mut s, "String(__roTracker.applied)") != "0");
    let got = eval_str(
        &mut s,
        "JSON.stringify([evue.status.classid, evue.status.Level, evue.status.JOBLevel, evue.status.INT, evue.equipspartlist[2].equipname, evue.equipspartlist[7].equipname, document.title, localStorage.getItem('uiLocale')])",
    );
    println!("applied: {}", got);
    assert_eq!(got, "[\"AB\",52,44,60,\"Nordfeld Platinum Helm\",\"+7 Hill Patrol Boots\",\"Landgris Rechner (Grindwatch)\",\"de\"]");
    assert_eq!(calc::showing().as_deref(), Some(name));

    // The player gives the helm its effects and saves it in the calculator's equipment list: the
    // tracker copies the storage and matches the helm from now on.
    eval_str(
        &mut s,
        "evue.equipspartlist[2].effectlist.push({EffectNumber: 3, EffectType: {id: 'INT'}, Enable: true, targetId: null}); evue.onSaveEquip(2); 'ok'",
    );
    let backup = home.join("rechner-sets.json");
    wait_for("the storage copy", 20, || std::fs::read_to_string(&backup).is_ok_and(|t| t.contains("Nordfeld Platinum Helm")));
    // A new request applies again, now with the saved helm and its effect.
    eval_str(&mut s, "evue.onClearEquipPart(2); 'ok'");
    calc::open(name, true);
    wait_for("the second apply", 30, || eval_str(&mut s, "String(__roTracker.applied)") == "2");
    let helm = eval_str(&mut s, "JSON.stringify([evue.equipspartlist[2].equipname, evue.equipspartlist[2].effectlist.length])");
    println!("helm: {}", helm);
    assert_eq!(helm, "[\"Nordfeld Platinum Helm\",1]");
    let panel = eval_str(&mut s, "document.getElementById('ro-tracker').innerText");
    println!("panel:\n{}", panel);
    assert!(panel.contains("Brutalus") && panel.contains("mit Werten") && panel.contains("ohne Werte"));

    // Saving a wish set the way the player does: the panel's "Set speichern", a name in the
    // calculator's own dialog, its save button. The dialog must be on screen (not hidden with the
    // donation parts) and the set must reach the tracker's copy.
    eval_str(&mut s, &format!("{}; panelButton('Set speichern').click(); 'ok'", HELPERS));
    wait_for("the save dialog", 10, || eval_str(&mut s, &format!("{}; String(!!openDialog('input'))", HELPERS)) == "true");
    let saved = eval_str(
        &mut s,
        &format!(
            "{}; var d = openDialog('input'), i = d.querySelector('input'); i.value = 'Brutalus Wunsch'; i.dispatchEvent(new Event('input')); 'ok'",
            HELPERS
        ),
    );
    assert_eq!(saved, "ok");
    wait_for("the save button", 10, || {
        eval_str(&mut s, &format!("{}; var b = openDialog('input').querySelector('.el-button--success'); b && shown(b) ? (b.click(), 'ok') : ''", HELPERS)) == "ok"
    });
    wait_for("the set in the page's storage", 10, || eval_str(&mut s, "String((localStorage.getItem('StoreDB_AllSet') || '').indexOf('Brutalus Wunsch') >= 0)") == "true");
    wait_for("the set in the tracker's copy", 20, || std::fs::read_to_string(&backup).is_ok_and(|t| t.contains("Brutalus Wunsch")));

    // Loading it back: change the character in the calculator, then "Wunschsets" and the set's
    // load button in the calculator's list.
    let load = |s: &mut Session| {
        eval_str(s, &format!("{}; panelButton('Wunschsets').click(); 'ok'", HELPERS));
        wait_for("the set list", 10, || eval_str(s, &format!("{}; String(!!openDialog('Brutalus Wunsch'))", HELPERS)) == "true");
        let clicked = eval_str(
            s,
            &format!(
                "{}; var d = openDialog('Brutalus Wunsch'); var row = Array.prototype.filter.call(d.querySelectorAll('.el-row'), function (r) {{ return r.innerText.indexOf('Brutalus Wunsch') >= 0 && r.querySelector('.el-button--success, .el-button--primary'); }}).pop(); var b = row && row.querySelector('.el-button--success, .el-button--primary'); b && shown(b) ? (b.click(), 'ok') : 'kein Knopf'",
                HELPERS
            ),
        );
        assert_eq!(clicked, "ok");
    };
    eval_str(&mut s, "evue.status.Level = 1; evue.onClearEquipPart(7); 'ok'");
    load(&mut s);
    wait_for("the set loaded", 10, || eval_str(&mut s, "JSON.stringify([evue.status.Level, evue.equipspartlist[7].equipname])") == "[52,\"+7 Hill Patrol Boots\"]");

    // A character without stats and equipment read: the panel asks for both windows, and once
    // the game has shown them the character goes in by itself.
    let fresh = "Neuling";
    calc::note_level(fresh, 31);
    calc::open(fresh, true);
    wait_for("the request for the windows", 30, || {
        eval_str(&mut s, "document.getElementById('ro-tracker').innerText").contains("Statusfenster (Alt+A) und Ausrüstungsfenster (Alt+Q)")
    });
    let applied = eval_str(&mut s, "String(__roTracker.applied)");
    let mut st = StatusRead::default();
    st.stats = [Some((33, 4)), Some((20, 1)), Some((10, 0)), Some((1, 0)), Some((25, 3)), Some((5, 0))];
    calc::note_status(fresh, st);
    calc::note_equipment(fresh, vec![EquipItem { slot: Slot::Armor, name: "Nordium Plate".into(), refine: Some(4), cut: false }]);
    wait_for("the character applied by itself", 30, || eval_str(&mut s, "String(__roTracker.applied)") != applied);
    let got = eval_str(&mut s, "JSON.stringify([evue.status.Level, evue.status.STR, evue.status.DEX, evue.equipspartlist[5].equipname])");
    println!("by itself: {}", got);
    assert_eq!(got, "[31,33,25,\"+4 Nordium Plate\"]");
    assert!(!eval_str(&mut s, "document.getElementById('ro-tracker').innerText").contains("einmal öffnen"));

    // The second tab of the equipment window: the costumes go into the calculator's one costume
    // place, under their names one after the other.
    calc::note_special(
        fresh,
        vec![
            EquipItem { slot: Slot::CostumeTop, name: "[Costume] Drooping Argio".into(), refine: None, cut: false },
            EquipItem { slot: Slot::CostumeGarment, name: "[Costume] Baby Shark Bag".into(), refine: None, cut: false },
        ],
    );
    wait_for("the costumes in the page", 20, || eval_str(&mut s, "String(!!(__roTracker.payload && __roTracker.payload.special))") == "true");
    let panel = eval_str(&mut s, "document.getElementById('ro-tracker').innerText");
    assert!(panel.contains("[Costume] Drooping Argio + [Costume] Baby Shark Bag") && !panel.contains("Reiter"), "{panel}");
    eval_str(&mut s, &format!("{}; panelButton('Charakter übernehmen').click(); 'ok'", HELPERS));
    let costume = eval_str(&mut s, "evue.equipspartlist.filter(function (e) { return e.id === 'costume'; })[0].equipname");
    println!("costume: {}", costume);
    assert_eq!(costume, "[Costume] Drooping Argio + [Costume] Baby Shark Bag");

    let _ = s.call("Browser.close", serde_json::json!({}), Duration::from_secs(5));
    drop(s);
    wait_for("the window closed", 20, || !calc::status().open);

    // A new browser profile (another PC, a deleted folder) gets the copy back: the saved helm is
    // there and matched again.
    // The browser lets go of its profile a moment after its window closed.
    wait_for("the old profile deleted", 20, || std::fs::remove_dir_all(home.join("rechner/browser")).is_ok());
    calc::open(name, true);
    wait_for("the calculator again", 90, || calc::status().line.contains("offen mit"));
    let mut s = page(&home);
    wait_for("the apply in the new profile", 60, || eval_str(&mut s, "String(__roTracker.applied)") != "0");
    let again = eval_str(&mut s, "JSON.stringify([evue.StoreDB_Equip.length, evue.equipspartlist[2].effectlist.length, evue.uiLocale, evue.StoreDB_AllSet.length])");
    println!("restored: {}", again);
    assert_eq!(again, "[1,1,\"de\",1]");
    // The restored set loads like before.
    eval_str(&mut s, "evue.status.Level = 1; evue.onClearEquipPart(7); 'ok'");
    load(&mut s);
    wait_for("the restored set loaded", 10, || eval_str(&mut s, "JSON.stringify([evue.status.Level, evue.equipspartlist[7].equipname])") == "[52,\"+7 Hill Patrol Boots\"]");
    let _ = s.call("Browser.close", serde_json::json!({}), Duration::from_secs(5));
}

/// Page helpers for the tests: a button of the tracker's panel by its text, the calculator's open
/// dialog that holds `what` (a selector or a text), and whether an element is on screen.
const HELPERS: &str = "\
function shown(e) { var r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== 'hidden'; }\
function panelButton(t) { return Array.prototype.filter.call(document.querySelectorAll('#ro-tracker .rt-btn'), function (b) { return b.textContent === t; })[0]; }\
function openDialog(what) { return Array.prototype.filter.call(document.querySelectorAll('.el-dialog__wrapper'), function (w) { var d = w.querySelector('.el-dialog'); return d && shown(d) && (w.querySelector(what.match(/^[a-z.#]/) ? what : '_') || w.innerText.indexOf(what) >= 0); })[0]; }";

