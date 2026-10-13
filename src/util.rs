pub fn fmt_int(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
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

pub fn fmt_compact(v: f64) -> String {
    if !v.is_finite() {
        return "–".into();
    }
    let a = v.abs();
    let (d, suf) = if a >= 1e9 {
        (1e9, " Mrd")
    } else if a >= 1e6 {
        (1e6, " Mio")
    } else if a >= 1e3 {
        (1e3, " Tsd")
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
    format!("{}{}", s.replace('.', ","), suf)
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
    format!("{:.*}%", decimals, v * 100.0).replace('.', ",")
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
}
