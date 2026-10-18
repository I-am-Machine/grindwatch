use crate::i18n::{lang, Lang};

/// A whole number with the thousands marked as the player's language does (see `i18n`):
/// 17.801.700 in German and Spanish, 17,801,700 in English, 17 801 700 in French.
pub fn fmt_int(v: u64) -> String {
    fmt_int_in(lang(), v)
}

pub fn fmt_int_in(l: Lang, v: u64) -> String {
    let sep = match l {
        Lang::De | Lang::Es => '.',
        Lang::En => ',',
        Lang::Fr => '\u{a0}',
    };
    let s = v.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

pub fn fmt_f(v: f64) -> String {
    if !v.is_finite() || v < 0.0 {
        return "–".into();
    }
    fmt_int(v.round() as u64)
}

/// A big number short: "12,3 Mio" (German), "12.3M" (English), "12,3 M" (French, Spanish).
pub fn fmt_compact(v: f64) -> String {
    fmt_compact_in(lang(), v)
}

pub fn fmt_compact_in(l: Lang, v: f64) -> String {
    if !v.is_finite() {
        return "–".into();
    }
    let units: [&str; 3] = match l {
        Lang::De => [" Tsd", " Mio", " Mrd"],
        Lang::En => ["k", "M", "B"],
        Lang::Fr => [" k", " M", " Md"],
        Lang::Es => [" mil", " M", " mil M"],
    };
    let a = v.abs();
    let (d, suf) = if a >= 1e9 {
        (1e9, units[2])
    } else if a >= 1e6 {
        (1e6, units[1])
    } else if a >= 1e3 {
        (1e3, units[0])
    } else {
        (1.0, "")
    };
    let x = v / d;
    let s = if d == 1.0 {
        format!("{:.0}", x)
    } else if x.abs() >= 100.0 {
        format!("{:.0}", x)
    } else if x.abs() >= 10.0 {
        format!("{:.1}", x)
    } else {
        format!("{:.2}", x)
    };
    let s = if l == Lang::En { s } else { s.replace('.', ",") };
    format!("{}{}", s, suf)
}

pub fn fmt_duration(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "–".into();
    }
    let s = secs.round() as u64;
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{}h {:02}m {:02}s", h, m, s)
    } else {
        format!("{}m {:02}s", m, s)
    }
}

pub fn fmt_pct(v: f64, decimals: usize) -> String {
    crate::i18n::decimal(&format!("{:.*}%", decimals, v * 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(fmt_int(0), "0");
        assert_eq!(fmt_int(999), "999");
        assert_eq!(fmt_int(1000), "1.000");
        assert_eq!(fmt_int(17_801_700), "17.801.700");
        assert_eq!(fmt_compact(12_345_678.0), "12,3 Mio");
        assert_eq!(fmt_compact(1_500.0), "1,50 Tsd");
        assert_eq!(fmt_compact(250_000_000.0), "250 Mio");
        assert_eq!(fmt_duration(3725.0), "1h 02m 05s");
        assert_eq!(fmt_duration(65.0), "1m 05s");
        assert_eq!(fmt_pct(0.4567, 1), "45,7%");
    }

    #[test]
    fn numbers_in_the_other_languages() {
        assert_eq!(fmt_int_in(Lang::En, 17_801_700), "17,801,700");
        assert_eq!(fmt_int_in(Lang::Fr, 1_000), "1\u{a0}000");
        assert_eq!(fmt_int_in(Lang::Es, 1_000), "1.000");
        assert_eq!(fmt_compact_in(Lang::En, 12_345_678.0), "12.3M");
        assert_eq!(fmt_compact_in(Lang::Fr, 1_500.0), "1,50 k");
        assert_eq!(fmt_compact_in(Lang::Es, 250_000_000.0), "250 M");
    }
}
