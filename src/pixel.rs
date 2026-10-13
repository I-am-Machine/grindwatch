//! Colour tests shared by the pixel readers.
//!
//! The readers compare captured pixels with the exact colours of the client's UI, measured in
//! its 32-bit colour mode. In the 16-bit mode the client keeps only the top five bits of every
//! channel (six for green in R5G6B5), and what reaches the capture is that value either
//! zero-filled (`156 -> 152`) or expanded by bit replication (`159 -> 156`), as the GPU does
//! when it samples a 16-bit texture. Both keep the top five bits, so "same top five bits" admits
//! exactly the values a UI colour can arrive as in either mode, and nothing further away.

/// Low bits of a channel that the 16-bit colour mode does not keep.
const DROPPED_BITS: u32 = 3;
const DROPPED: u8 = (1 << DROPPED_BITS) - 1;

/// Channel values that pass as `c`: within `tol` of it, or sharing its top five bits. Both are
/// ranges around `c`, so together they are one.
#[inline]
const fn range(c: u8, tol: u8) -> (u8, u8) {
    let (lo, hi) = (c.saturating_sub(tol), c.saturating_add(tol));
    let (blo, bhi) = (c & !DROPPED, c | DROPPED);
    (if lo < blo { lo } else { blo }, if hi > bhi { hi } else { bhi })
}

/// Whether channel value `v` can be the client's rendering of the UI channel value `c`.
#[inline]
pub fn same_channel(v: u8, c: u8) -> bool {
    v >> DROPPED_BITS == c >> DROPPED_BITS
}

/// Whether pixel `p` (RGB or RGBA) can be the UI colour `c`, in 32-bit or 16-bit colour.
#[inline]
pub fn same(p: &[u8], c: [u8; 3]) -> bool {
    near(p, c, 0)
}

/// Whether every channel of `p` is within `tol` of `c`, or can be `c` in 16-bit colour.
#[inline]
pub fn near(p: &[u8], c: [u8; 3], tol: u8) -> bool {
    (0..3).all(|i| {
        let (lo, hi) = range(c[i], tol);
        (lo..=hi).contains(&p[i])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R5G6B5 with zero-fill or bit replication, as the client's 16-bit mode delivers it.
    fn rgb565(c: [u8; 3], replicate: bool) -> [u8; 3] {
        let q = |v: u8, bits: u32| {
            let k = v >> (8 - bits);
            (k << (8 - bits)) | if replicate { k >> (2 * bits - 8) } else { 0 }
        };
        [q(c[0], 5), q(c[1], 6), q(c[2], 5)]
    }

    #[test]
    fn ui_colours_survive_16_bit() {
        // Frame of the monster bars, chat frame lines, EXP strip, equipment preview stripes.
        for c in [[16, 24, 156], [66, 66, 66], [255, 0, 231], [140, 140, 140], [255, 255, 255], [34, 34, 34], [24, 24, 165], [17, 34, 34], [0xc6; 3], [0xf7; 3]] {
            for replicate in [false, true] {
                assert!(same(&rgb565(c, replicate), c), "{c:?} replicate={replicate}");
            }
            assert!(same(&c, c));
        }
        assert_eq!(rgb565([16, 24, 156], false), [16, 24, 152]);
    }

    #[test]
    fn neighbouring_ui_colours_stay_apart() {
        // The two stripes of the equipment preview differ by 8 and must not merge in 16-bit.
        for replicate in [false, true] {
            assert!(!same(&rgb565([0xff; 3], replicate), [0xf7; 3]));
            assert!(!same(&rgb565([0xf7; 3], replicate), [0xff; 3]));
        }
        assert!(!same(&[150, 150, 150], [140, 140, 140]));
        assert!(!same(&[16, 24, 164], [16, 24, 156]));
    }

    #[test]
    fn one_range_per_channel() {
        for c in 0..=255u8 {
            for tol in [0, 2, 3, 5, 12, 14] {
                for v in 0..=255u8 {
                    assert_eq!(near(&[v, c, c], [c, c, c], tol), v.abs_diff(c) <= tol || same_channel(v, c), "{v} {c} {tol}");
                }
            }
        }
    }

    #[test]
    fn tolerance_adds_to_quantisation() {
        assert!(near(&[37, 31, 34, 255], [34, 34, 34], 3));
        assert!(!near(&[41, 34, 34, 255], [34, 34, 34], 3));
        assert!(!near(&[34, 30, 34, 255], [34, 34, 34], 3));
        // 32 is a zero-filled 34 even though it is 2 below.
        assert!(near(&[32, 32, 32], [34, 34, 34], 0));
    }
}
