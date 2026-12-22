//! Measured on a toolpath's own moves, for the tests of Profile tabs.

use carvepath_engine::P2;
use carvepath_engine::ops::Operation;

/// A 60 x 40 part with a slot `w` wide in its top edge, 30 deep and `off` its middle.
#[allow(dead_code)]
pub fn slotted(w: f64, off: f64) -> Vec<P2> {
    let (a, b) = (30.0 + off - w / 2.0, 30.0 + off + w / 2.0);
    vec![[0.0, 0.0], [60.0, 0.0], [60.0, 40.0], [b, 40.0], [b, 10.0], [a, 10.0], [a, 40.0], [0.0, 40.0]]
}

/// The narrowest material that joins the middle of a shape to the sheet around it below the tabs'
/// tops, measured on the toolpath: 0 when it is cut free. `inside` and `outside` are points on
/// either side of the cut. Good to about 0.3 mm.
pub fn bridge(op: &Operation, top: f64, inside: P2, outside: P2) -> f64 {
    const H: f64 = 0.25;
    let mut deep: Vec<(P2, P2)> = Vec::new();
    for w in op.passes.iter().flat_map(|q| q.moves.windows(2)) {
        let (a, b) = (w[0].to, w[1].to);
        let seg = ([a[0], a[1]], [b[0], b[1]]);
        if a[2].max(b[2]) < top - 0.01 && !deep.contains(&seg) {
            deep.push(seg);
        }
    }
    let r = op.tool.diameter / 2.0;
    let lo = deep.iter().fold([f64::MAX; 2], |m, s| [m[0].min(s.0[0]).min(s.1[0]), m[1].min(s.0[1]).min(s.1[1])]).map(|v| v - 10.0);
    let hi = deep.iter().fold([f64::MIN; 2], |m, s| [m[0].max(s.0[0]).max(s.1[0]), m[1].max(s.0[1]).max(s.1[1])]).map(|v| v + 10.0);
    let n = [((hi[0] - lo[0]) / H) as usize + 1, ((hi[1] - lo[1]) / H) as usize + 1];
    // How far each place is from the cut, in micrometres.
    let mut known: Vec<Option<i64>> = vec![None; n[0] * n[1]];
    let mut clear = |i: usize| -> i64 {
        if let Some(c) = known[i] {
            return c;
        }
        let q = [lo[0] + (i % n[0]) as f64 * H, lo[1] + (i / n[0]) as f64 * H];
        let d = deep.iter().map(|&(a, b)| {
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [q[0] - a[0], q[1] - a[1]]);
            let t = ((u[0] * v[0] + u[1] * v[1]) / (u[0] * u[0] + u[1] * u[1]).max(1e-12)).clamp(0.0, 1.0);
            (v[0] - u[0] * t).hypot(v[1] - u[1] * t)
        });
        let c = ((d.fold(f64::MAX, f64::min) - r) * 1000.0) as i64;
        known[i] = Some(c);
        c
    };
    let cell = |q: P2| {
        ((q[1] - lo[1]) / H).round().clamp(0.0, (n[1] - 1) as f64) as usize * n[0]
            + ((q[0] - lo[0]) / H).round().clamp(0.0, (n[0] - 1) as f64) as usize
    };
    // The way from one to the other that keeps furthest from the cut.
    let (from, to) = (cell(inside), cell(outside));
    let mut seen = vec![false; n[0] * n[1]];
    let mut next = std::collections::BinaryHeap::from([(clear(from), from)]);
    while let Some((c, i)) = next.pop() {
        if c <= 0 || i == to {
            return (2.0 * c as f64 / 1000.0).max(0.0);
        }
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let (x, y) = ((i % n[0]) as i64, (i / n[0]) as i64);
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let (x, y) = (x + dx, y + dy);
            if x >= 0 && y >= 0 && (x as usize) < n[0] && (y as usize) < n[1] {
                let j = y as usize * n[0] + x as usize;
                if !seen[j] {
                    next.push((c.min(clear(j)), j));
                }
            }
        }
    }
    0.0
}
