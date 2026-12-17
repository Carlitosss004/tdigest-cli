//! A merging t-digest (Dunning & Ertl) using the k1 (arcsin) scale function.
//!
//! The digest keeps at most O(compression) weighted centroids. Centroids near
//! the tails (q close to 0 or 1) are kept tiny, so extreme quantiles such as
//! p99.9 stay accurate, while the middle is compressed aggressively.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Centroid {
    pub mean: f64,
    pub weight: f64,
}

#[derive(Debug, Clone)]
pub struct TDigest {
    compression: f64,
    centroids: Vec<Centroid>,
    buffer: Vec<f64>,
    count: f64,
    min: f64,
    max: f64,
}

impl TDigest {
    pub fn new(compression: f64) -> Self {
        let compression = if compression.is_finite() { compression.max(10.0) } else { 100.0 };
        TDigest {
            compression,
            centroids: Vec::new(),
            buffer: Vec::new(),
            count: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        }
    }

    /// Rebuild a digest from already-compressed parts (used by the codec).
    pub fn from_parts(compression: f64, centroids: Vec<Centroid>, min: f64, max: f64) -> Self {
        let count = centroids.iter().map(|c| c.weight).sum();
        TDigest { compression: compression.max(10.0), centroids, buffer: Vec::new(), count, min, max }
    }

    pub fn compression(&self) -> f64 {
        self.compression
    }

    /// Total weight observed.
    pub fn count(&self) -> f64 {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0.0
    }

    pub fn min(&self) -> Option<f64> {
        (!self.is_empty()).then_some(self.min)
    }

    pub fn max(&self) -> Option<f64> {
        (!self.is_empty()).then_some(self.max)
    }

    /// Add one observation. Returns false (and ignores it) if not finite.
    pub fn add(&mut self, x: f64) -> bool {
        if !x.is_finite() {
            return false;
        }
        self.buffer.push(x);
        self.count += 1.0;
        self.min = self.min.min(x);
        self.max = self.max.max(x);
        if self.buffer.len() >= (self.compression as usize) * 8 {
            self.flush();
        }
        true
    }

    /// Merge another digest into this one.
    pub fn merge(&mut self, other: &TDigest) {
        if other.is_empty() {
            return;
        }
        self.flush();
        let mut o = other.clone();
        o.flush();
        self.count += o.count;
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        let own = std::mem::take(&mut self.centroids);
        self.centroids = self.compress(own.into_iter().chain(o.centroids).collect());
    }

    fn k(&self, q: f64) -> f64 {
        self.compression / (2.0 * PI) * (2.0 * q - 1.0).asin()
    }

    fn k_inv(&self, k: f64) -> f64 {
        if k >= self.compression / 4.0 {
            1.0
        } else {
            ((k * 2.0 * PI / self.compression).sin() + 1.0) / 2.0
        }
    }

    /// Fold the buffer into the centroid list.
    pub fn flush(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        let mut all = std::mem::take(&mut self.centroids);
        all.extend(self.buffer.drain(..).map(|x| Centroid { mean: x, weight: 1.0 }));
        self.centroids = self.compress(all);
    }

    fn compress(&self, mut items: Vec<Centroid>) -> Vec<Centroid> {
        items.sort_by(|a, b| a.mean.total_cmp(&b.mean));
        let total: f64 = items.iter().map(|c| c.weight).sum();
        let mut out: Vec<Centroid> = Vec::new();
        let mut iter = items.into_iter();
        let Some(mut cur) = iter.next() else { return out };
        let mut done = 0.0; // weight strictly before `cur`
        let mut limit = self.k_inv(self.k(0.0) + 1.0);
        for c in iter {
            if (done + cur.weight + c.weight) / total <= limit {
                let w = cur.weight + c.weight;
                cur.mean += (c.mean - cur.mean) * c.weight / w;
                cur.weight = w;
            } else {
                done += cur.weight;
                limit = self.k_inv(self.k(done / total) + 1.0);
                out.push(cur);
                cur = c;
            }
        }
        out.push(cur);
        out
    }

    /// Centroids after flushing pending observations.
    pub fn centroids(&mut self) -> &[Centroid] {
        self.flush();
        &self.centroids
    }

    /// Estimate the value at quantile `q` in [0, 1]. None if empty.
    pub fn quantile(&mut self, q: f64) -> Option<f64> {
        self.flush();
        if self.is_empty() || q.is_nan() {
            return None;
        }
        let q = q.clamp(0.0, 1.0);
        let cs = &self.centroids;
        let target = q * self.count;
        let n = cs.len();
        if n == 1 {
            return Some(cs[0].mean);
        }
        let first_half = cs[0].weight / 2.0;
        if target <= first_half {
            // Interpolate between min and the first centroid centre.
            return Some(lerp(self.min, cs[0].mean, frac(target, 0.0, first_half)));
        }
        let mut before = 0.0;
        for i in 0..n - 1 {
            let c_i = before + cs[i].weight / 2.0;
            let c_next = before + cs[i].weight + cs[i + 1].weight / 2.0;
            if target <= c_next {
                return Some(lerp(cs[i].mean, cs[i + 1].mean, frac(target, c_i, c_next)));
            }
            before += cs[i].weight;
        }
        let last_start = self.count - cs[n - 1].weight / 2.0;
        Some(lerp(cs[n - 1].mean, self.max, frac(target, last_start, self.count)))
    }

    /// Estimate the fraction of observations <= x. None if empty.
    pub fn cdf(&mut self, x: f64) -> Option<f64> {
        self.flush();
        if self.is_empty() || x.is_nan() {
            return None;
        }
        if x < self.min {
            return Some(0.0);
        }
        if x >= self.max {
            return Some(1.0);
        }
        let cs = &self.centroids;
        let n = cs.len();
        if n == 1 {
            return Some(frac(x, self.min, self.max));
        }
        if x < cs[0].mean {
            return Some(frac(x, self.min, cs[0].mean) * cs[0].weight / 2.0 / self.count);
        }
        let mut before = 0.0;
        for i in 0..n - 1 {
            if x < cs[i + 1].mean {
                let c_i = before + cs[i].weight / 2.0;
                let c_next = before + cs[i].weight + cs[i + 1].weight / 2.0;
                let t = frac(x, cs[i].mean, cs[i + 1].mean);
                return Some(lerp(c_i, c_next, t) / self.count);
            }
            before += cs[i].weight;
        }
        let last_start = self.count - cs[n - 1].weight / 2.0;
        let t = frac(x, cs[n - 1].mean, self.max);
        Some(lerp(last_start, self.count, t) / self.count)
    }
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Position of x within [lo, hi] as a fraction; 0.5 for a degenerate range.
fn frac(x: f64, lo: f64, hi: f64) -> f64 {
    if hi > lo {
        ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
    } else {
        0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_digest_has_no_answers() {
        let mut d = TDigest::new(100.0);
        assert_eq!(d.quantile(0.5), None);
        assert_eq!(d.cdf(1.0), None);
        assert_eq!(d.min(), None);
    }

    #[test]
    fn ignores_non_finite() {
        let mut d = TDigest::new(100.0);
        assert!(!d.add(f64::NAN));
        assert!(!d.add(f64::INFINITY));
        assert!(d.add(1.0));
        assert_eq!(d.count(), 1.0);
        assert_eq!(d.quantile(0.9), Some(1.0));
    }

    #[test]
    fn extremes_are_exact() {
        let mut d = TDigest::new(50.0);
        for i in 1..=10_000 {
            d.add(i as f64);
        }
        assert_eq!(d.quantile(0.0), Some(1.0));
        assert_eq!(d.quantile(1.0), Some(10_000.0));
    }

    #[test]
    fn size_is_bounded() {
        let mut d = TDigest::new(100.0);
        for i in 0..200_000 {
            d.add((i as f64 * 0.37).sin() * 1000.0);
        }
        assert!(d.centroids().len() < 300, "got {}", d.centroids().len());
        assert_eq!(d.count(), 200_000.0);
    }

    #[test]
    fn centroid_weights_sum_to_count() {
        let mut d = TDigest::new(100.0);
        for i in 0..5000 {
            d.add(i as f64);
        }
        let s: f64 = d.centroids().iter().map(|c| c.weight).sum();
        assert_eq!(s, 5000.0);
    }
}
