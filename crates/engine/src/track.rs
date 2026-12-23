//! A closed loop looked up at many places: the point nearest another, and the point some way along
//! it. A Profile's tabs do this dozens of times each, on loops of thousands of points, and the
//! plugin has only so much computation. So each segment is measured once, and a search skips the
//! stretches that are too far away.
//!
//! What is found is exactly, to the last bit, what looking at every segment in turn finds: toolpaths
//! are made from it.

use crate::P2;

/// Segments to a stretch.
const STRETCH: usize = 32;

pub(crate) struct Track<'a> {
    pub ring: &'a [P2],
    /// Each point's distance to the next, the last's to the first.
    lengths: Vec<f64>,
    stretches: Vec<Stretch>,
    length: f64,
}

struct Stretch {
    /// How far along the loop it starts.
    from: f64,
    /// It lies within this, with room for rounding: least x and y, most x and y.
    within: [f64; 4],
}

/// Squared distances are compared with this much room, so that rounding rules out nothing.
fn or_as_near(squared: f64) -> f64 {
    squared * (1.0 + 1e-12) + 1e-280
}

impl<'a> Track<'a> {
    pub fn new(ring: &'a [P2]) -> Track<'a> {
        let n = ring.len();
        let lengths: Vec<f64> = (0..n).map(|i| (ring[(i + 1) % n][0] - ring[i][0]).hypot(ring[(i + 1) % n][1] - ring[i][1])).collect();
        let mut length = 0.0;
        let mut stretches = Vec::with_capacity(n.div_ceil(STRETCH));
        for first in (0..n).step_by(STRETCH) {
            let last = (first + STRETCH).min(n);
            let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            for i in first..=last {
                let q = ring[i % n];
                b = [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])];
            }
            let room = 1e-9 + 1e-12 * b.iter().fold(0.0, |m: f64, v| m.max(v.abs()));
            stretches.push(Stretch { from: length, within: [b[0] - room, b[1] - room, b[2] + room, b[3] + room] });
            for l in &lengths[first..last] {
                length += l;
            }
        }
        Track { ring, lengths, stretches, length }
    }

    /// All the way round.
    pub fn length(&self) -> f64 {
        self.length
    }

    /// The point `s` along the loop from its first point.
    pub fn at(&self, s: f64) -> P2 {
        let mut left = s;
        for (i, &l) in self.lengths.iter().enumerate() {
            if left <= l && l > 0.0 {
                let (a, b, t) = (self.ring[i], self.ring[(i + 1) % self.ring.len()], left / l);
                return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            }
            left -= l;
        }
        self.ring.first().copied().unwrap_or([0.0, 0.0])
    }

    /// How far along segment `i`, of 1, its nearest place to `q` is, and the way there from `q`.
    fn to_segment(&self, i: usize, q: P2) -> (f64, P2) {
        let (a, b, l) = (self.ring[i], self.ring[(i + 1) % self.ring.len()], self.lengths[i]);
        let t = if l > 0.0 { (((q[0] - a[0]) * (b[0] - a[0]) + (q[1] - a[1]) * (b[1] - a[1])) / (l * l)).clamp(0.0, 1.0) } else { 0.0 };
        (t, [a[0] + (b[0] - a[0]) * t - q[0], a[1] + (b[1] - a[1]) * t - q[1]])
    }

    /// Where on the loop (from its first point along it) the point nearest `q` lies, the first of
    /// several as near, and how far from it.
    pub fn nearest(&self, q: P2) -> (f64, f64) {
        let segments = |k: usize| k * STRETCH..((k + 1) * STRETCH).min(self.lengths.len());
        // No place in a stretch is nearer than this, squared.
        let least = |s: &Stretch| {
            let b = s.within;
            let (x, y) = ((b[0] - q[0]).max(q[0] - b[2]).max(0.0), (b[1] - q[1]).max(q[1] - b[3]).max(0.0));
            x * x + y * y
        };
        let mut most = f64::MAX;
        let look = |k: usize, most: f64| {
            segments(k).fold(most, |most, i| {
                let (_, v) = self.to_segment(i, q);
                most.min(v[0] * v[0] + v[1] * v[1])
            })
        };
        // The likeliest stretch first: it rules out most of the others.
        let likeliest = self.stretches.iter().map(least).enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((k, _)) = likeliest {
            most = look(k, most);
        }
        for (k, s) in self.stretches.iter().enumerate() {
            if Some(k) != likeliest.map(|l| l.0) && least(s) <= or_as_near(most) {
                most = look(k, most);
            }
        }
        // Those as near, measured in full.
        let (mut best, mut at) = (f64::MAX, 0.0);
        for (k, s) in self.stretches.iter().enumerate().filter(|(_, s)| least(s) <= or_as_near(most)) {
            let mut along = s.from;
            for i in segments(k) {
                let (t, v) = self.to_segment(i, q);
                if v[0] * v[0] + v[1] * v[1] <= or_as_near(most) {
                    let d = v[0].hypot(v[1]);
                    if d < best {
                        (best, at) = (d, along + self.lengths[i] * t);
                    }
                }
                along += self.lengths[i];
            }
        }
        (at, best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every segment in turn.
    fn plainly(ring: &[P2], q: P2) -> (f64, f64) {
        let n = ring.len();
        let (mut best, mut at, mut s) = (f64::MAX, 0.0, 0.0);
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            let l = (b[0] - a[0]).hypot(b[1] - a[1]);
            let t = if l > 0.0 { (((q[0] - a[0]) * (b[0] - a[0]) + (q[1] - a[1]) * (b[1] - a[1])) / (l * l)).clamp(0.0, 1.0) } else { 0.0 };
            let d = (a[0] + (b[0] - a[0]) * t - q[0]).hypot(a[1] + (b[1] - a[1]) * t - q[1]);
            if d < best {
                (best, at) = (d, s + l * t);
            }
            s += l;
        }
        (at, best)
    }

    #[test]
    fn finds_what_looking_at_every_segment_does() {
        let mut seed = 7u64;
        let mut random = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        for case in 0..400 {
            let n = 1 + (random() * 300.0) as usize;
            let (r, far) = (1.0 + 200.0 * random(), 2000.0 * random());
            let mut ring: Vec<P2> = (0..n)
                .map(|i| {
                    let (t, r) = (std::f64::consts::TAU * i as f64 / n as f64, if case % 3 == 0 { r } else { r * (0.3 + random()) });
                    [far + r * t.cos(), far + r * t.sin()]
                })
                .collect();
            // Points twice over, and square corners, where many places are as near.
            if case % 4 == 1 {
                ring = ring.iter().flat_map(|&q| [q, q]).collect();
            }
            if case % 5 == 2 {
                ring = ring.iter().map(|q| q.map(f64::round)).collect();
            }
            let track = Track::new(&ring);
            for k in 0..60 {
                let q = match k {
                    0 => [far, far],
                    1..20 => ring[(random() * ring.len() as f64) as usize],
                    20..40 => track.at(track.length() * random()),
                    _ => [far + 3.0 * r * (random() - 0.5), far + 3.0 * r * (random() - 0.5)],
                };
                assert_eq!(track.nearest(q), plainly(&ring, q), "case {case}, {q:?}");
            }
        }
    }
}
