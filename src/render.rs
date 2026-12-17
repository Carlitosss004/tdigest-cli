//! Text rendering: summary table and histogram.

use crate::tdigest::TDigest;
use std::fmt::Write;

pub const SUMMARY_QUANTILES: [(&str, f64); 8] = [
    ("min", 0.0),
    ("p1", 0.01),
    ("p25", 0.25),
    ("p50", 0.5),
    ("p75", 0.75),
    ("p95", 0.95),
    ("p99", 0.99),
    ("max", 1.0),
];

pub fn summary(d: &mut TDigest) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "count  {}", d.count());
    for (name, q) in SUMMARY_QUANTILES {
        let v = d.quantile(q).unwrap_or(f64::NAN);
        let _ = writeln!(s, "{name:<6} {}", fmt_num(v));
    }
    s
}

/// Histogram estimated from the CDF; `bins` equal-width buckets.
pub fn histogram(d: &mut TDigest, bins: usize, width: usize) -> String {
    let (Some(lo), Some(hi)) = (d.min(), d.max()) else { return String::new() };
    let bins = bins.max(1);
    if hi <= lo {
        return format!("[{}] all {} values identical\n", fmt_num(lo), d.count());
    }
    let step = (hi - lo) / bins as f64;
    let n = d.count();
    let mut counts = Vec::with_capacity(bins);
    let mut prev = 0.0;
    for i in 1..=bins {
        let edge = if i == bins { hi } else { lo + step * i as f64 };
        let c = d.cdf(edge).unwrap_or(1.0);
        counts.push(((c - prev).max(0.0)) * n);
        prev = c;
    }
    let peak = counts.iter().cloned().fold(0.0, f64::max).max(1e-12);
    let mut s = String::new();
    for (i, c) in counts.iter().enumerate() {
        let a = lo + step * i as f64;
        let b = a + step;
        let len = (c / peak * width as f64).round() as usize;
        let _ = writeln!(s, "{:>12} .. {:<12} {:>9.0} {}", fmt_num(a), fmt_num(b), c, "█".repeat(len));
    }
    s
}

pub fn fmt_num(v: f64) -> String {
    if v.is_nan() {
        "nan".into()
    } else if v != 0.0 && (v.abs() >= 1e9 || v.abs() < 1e-4) {
        format!("{v:.4e}")
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}
