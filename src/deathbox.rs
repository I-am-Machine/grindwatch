//! The game's own word that the character died: when autohunt runs and the character dies, the
//! client opens a message box in the middle of its window, titled "message", saying "The player
//! has died. Automatic hunting has been stopped." with a "Confirm" button, and keeps it open
//! until the player clicks that (ThisIsAFK! on 13.11.2026: open from 14:47 until after 17:08,
//! HP 1/6094 all along). The text is neither in the client's message table nor anywhere else in
//! its files or its exe: the server sends it, so every client shows the same English words.
//!
//! It is read pixel for pixel like every other window text of the client ([`uifont::find`]):
//! Tahoma 12 in black on the box's white, the title "message" in black on its blue title bar
//! above. Both must stand where they stand in the box, so a text that only looks like it (a
//! player's chat, a shop's sign) never counts, and neither does a box the mouse pointer covers
//! (the next look reads it).
//!
//! Why not the death animation of the character (the user on 13.11.2026): the dead character
//! lies in the very middle of the window, and this box stands right on top of it as long as it
//! is open; damage numbers and other players cover the rest (the hunting picture of
//! Khabib_Normagomedov the same minute: the character hidden under a damage number of six
//! digits). The 17.10.2026 attempt with the monsters' death animations failed on exactly that
//! (see `sprite.rs`). The box is what the game itself says.

use crate::imageops::Rgba;
use crate::uifont;

/// The first words of the box: the death itself. The rest of the line ("Automatic hunting ha")
/// is cut where the box wraps.
pub const TEXT: &str = "The player has died.";

/// The title of the box, on its title bar.
pub const TITLE: &str = "message";

/// The part of the window the box is looked for in, as (x, y, w, h): around its middle, wide
/// enough for a box the player has dragged a little.
pub fn area(w: u32, h: u32) -> (i32, i32, u32, u32) {
    let (aw, ah) = (AREA_W.min(w), AREA_H.min(h));
    ((w - aw) as i32 / 2, (h - ah) as i32 / 2, aw, ah)
}

const AREA_W: u32 = 900;
const AREA_H: u32 = 560;

/// Where the title stands from the text: its pen from the text's pen and its cell top from the
/// text's, with some room either way (measured on the 13.11.2026 box: see the tests).
const TITLE_DX: (i32, i32) = (-30, 30);
const TITLE_DY: (i32, i32) = (-40, -8);

/// Whether `img` (the whole window, as the readers see it: the game's UI scaling undone) shows
/// the box, and where its text stands (pen, cell top).
pub fn find(img: &Rgba) -> Option<(i32, i32)> {
    let (x, y, w, h) = area(img.w, img.h);
    let ink = |p: [u8; 4]| uifont::is_black(p);
    let text_w = uifont::width(TEXT)?;
    let (pen, top) = uifont::find(img, TEXT, (x, x + w as i32 - text_w), (y, y + h as i32 - uifont::CELL as i32), &ink)?;
    // On the box's white: the rows right above and below the text's cell are white over its
    // whole width.
    let white = |yy: i32| (pen..pen + text_w).all(|xx| xx >= 0 && yy >= 0 && (xx as u32) < img.w && (yy as u32) < img.h && img.px(xx as u32, yy as u32)[..3].iter().all(|&c| c >= 240));
    if !white(top - 1) || !white(top + uifont::CELL as i32) {
        return None;
    }
    // Its title above it.
    uifont::find(img, TITLE, (pen + TITLE_DX.0, pen + TITLE_DX.1), (top + TITLE_DY.0, top + TITLE_DY.1), &ink)?;
    Some((pen, top))
}

/// Whether `img` (the whole window) shows the box.
pub fn shown(img: &Rgba) -> bool {
    find(img).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Option<Rgba> {
        let Some(dir) = crate::testdata::dir() else {
            assert!(!crate::testdata::required(), "Testdaten fehlen");
            return None;
        };
        Some(load_png_rgba(&dir.join(name)).unwrap())
    }

    /// ThisIsAFK!, dead in Clock Tower B2F on 13.11.2026 (HP 1/6094): the box over the middle
    /// of its window, a party member standing right above it.
    #[test]
    fn the_box_of_a_real_death_is_found() {
        let Some(img) = fixture("tod_fenster_thisisafk.png") else { return };
        let at = find(&img).expect("box");
        println!("text at {at:?}");
        // The box measured by hand: white from x 826 to 1103, the title bar from y 660.
        assert!((826..900).contains(&at.0) && (677..760).contains(&at.1), "{at:?}");
    }

    /// The same window with the box gone (its middle painted over with the floor next to it):
    /// nothing; and the same box anywhere near the middle, as after the player dragged it.
    #[test]
    fn only_the_box_counts() {
        let Some(img) = fixture("tod_fenster_thisisafk.png") else { return };
        let mut gone = img.clone();
        for y in 650..790 {
            for x in 815..1115 {
                let src = gone.px(x - 300, y);
                let i = ((y * gone.w + x) * 4) as usize;
                gone.data[i..i + 4].copy_from_slice(&src);
            }
        }
        assert!(!shown(&gone));
        // Moved 120 px left and 80 down.
        let mut moved = gone.clone();
        for y in 650..790u32 {
            for x in 815..1115u32 {
                let p = img.px(x, y);
                let i = (((y + 80) * moved.w + x - 120) * 4) as usize;
                moved.data[i..i + 4].copy_from_slice(&p);
            }
        }
        assert!(shown(&moved));
        // Without its title (another box with the same words): not the box.
        let mut untitled = img.clone();
        for y in 660..676u32 {
            for x in 826..1104u32 {
                let i = ((y * untitled.w + x) * 4) as usize;
                untitled.data[i..i + 4].copy_from_slice(&[181, 198, 239, 255]);
            }
        }
        assert!(!shown(&untitled));
    }

    /// The words painted on white in the client's font, without a title: no box. With the title
    /// above, where the client puts it: the box.
    #[test]
    fn painted_words_need_the_title() {
        let mut img = Rgba::new(1920, 1440);
        img.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[120, 105, 104, 255]));
        for y in 677..779u32 {
            for x in 826..1104u32 {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        uifont::paint(&mut img, 839, 686, TEXT, [0, 0, 0, 255]).unwrap();
        assert!(!shown(&img), "no title");
        for y in 660..676u32 {
            for x in 826..1104u32 {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 4].copy_from_slice(&[181, 198, 239, 255]);
            }
        }
        uifont::paint(&mut img, 840, 661, TITLE, [0, 0, 0, 255]).unwrap();
        assert_eq!(find(&img), Some((839, 686)));
    }

    /// Hunting pictures of the same minute and the test pictures of hunting and the market: no
    /// box in any of them.
    #[test]
    fn no_box_while_hunting() {
        let Some(dir) = crate::testdata::dir() else { return };
        let mut looked = 0;
        for name in ["tod_fenster_keins_khabib.png", "jagd_autohunt_sograt_1.png", "jagd_autohunt_sograt_2.png", "markt_vollbild_zero.png", "markt_vollbild_klassisch.png", "jagd_kampflog_basis.png"] {
            let p = dir.join(name);
            if !p.exists() {
                assert!(!crate::testdata::required(), "{name} fehlt");
                continue;
            }
            let img = load_png_rgba(&p).unwrap();
            assert!(!shown(&img), "{name}");
            looked += 1;
        }
        assert!(looked > 0 || !crate::testdata::required());
    }
}
