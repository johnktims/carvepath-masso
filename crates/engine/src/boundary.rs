//! The machining boundary of a 3D toolpath: the area its tool's centre stays in. The model's
//! own area (its box grown by the tool's border, kept inside the material), the whole material,
//! or closed shapes picked in a sketch, each grown or shrunk by an offset and kept inside
//! the material when there is a Job Setup.
//!
//! Coordinates are the design's XY, mm, as the height map's.

use serde::{Deserialize, Serialize};

use crate::{Error, P2, Region, err, signed_area};

/// Which area a 3D toolpath keeps its tool's centre in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryKind {
    /// The model's box, grown by the tool's border so the tool can come down beside the model,
    /// and never past the material (with a Job Setup).
    #[default]
    Model,
    /// The whole material: outside the model, the surface is the model's floor.
    Material,
    /// Closed shapes of a sketch, their holes left out and kept inside the material.
    Sketch,
}

/// A 3D toolpath's machining boundary, as kept with it. Toolpaths saved before it existed read
/// as the default: the model's area, no offset.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Boundary {
    pub kind: BoundaryKind,
    /// Grows (positive) or shrinks (negative) the area, mm.
    pub offset: f64,
    /// Sketch: the sketch's name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sketch: String,
    /// Sketch: the closed profiles picked in it (`sketch.inspect` indices); empty: all of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<usize>,
    /// Curve IDs of each picked profile, so a later profile reorder cannot switch the area.
    /// Older saved toolpaths have only indices and keep their previous interpretation.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profile_curves: Vec<Vec<String>>,
    /// The sketch feature's stable ID. A replacement sketch may reuse its curve IDs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sketch_id: Option<u64>,
    /// How many profiles the sketch had when these shapes were picked.
    #[serde(skip_serializing_if = "is_zero")]
    pub sketch_profile_count: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Boundary {
    pub fn is_default(&self) -> bool {
        *self == Boundary::default()
    }
}

/// What a boundary is resolved against, read from the design.
#[derive(Debug, Clone, Default)]
pub struct Area {
    /// The material's box in design XY: [x0, y0, x1, y1]. None without a Job Setup.
    pub material: Option<[f64; 4]>,
    /// A Sketch boundary's regions in design XY.
    pub sketch: Option<Vec<Region>>,
}

/// A rectangle [x0, y0, x1, y1] as an anticlockwise loop.
fn rect_loop(r: [f64; 4]) -> Vec<P2> {
    vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
}

fn intersect(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r[2] > r[0] + 1e-9 && r[3] > r[1] + 1e-9).then_some(r)
}

/// Flattening step for the arcs an offset makes, mm.
const ARC_STEP: f64 = 0.05;

impl Boundary {
    /// The area the tool's centre must stay in, for a height map covering `map` ([x0, y0, x1, y1],
    /// design XY): None when that is the whole map (nothing to limit).
    pub fn limit(&self, area: &Area, map: [f64; 4]) -> Result<Option<Limit>, Error> {
        if !self.offset.is_finite() {
            return err("the boundary offset must be a number");
        }
        let grow = |regions: Vec<(Vec<P2>, Vec<Vec<P2>>)>| -> Vec<Vec<P2>> {
            if self.offset.abs() < 1e-9 {
                let orient = |mut l: Vec<P2>, ccw: bool| {
                    if (signed_area(&l) > 0.0) != ccw {
                        l.reverse();
                    }
                    l
                };
                regions.into_iter().flat_map(|(o, h)| std::iter::once(orient(o, true)).chain(h.into_iter().map(move |h| orient(h, false)))).collect()
            } else {
                crate::clearing::grow_all(&regions, self.offset, ARC_STEP)
            }
        };
        let (loops, clip) = match self.kind {
            BoundaryKind::Model => {
                let base = match area.material {
                    Some(m) => {
                        intersect(map, m).ok_or_else(|| Error("the model lies outside the material: nothing inside both to machine".into()))?
                    }
                    None => map,
                };
                if self.offset.abs() < 1e-9 && base.iter().zip(&map).all(|(a, b)| (a - b).abs() < 1e-9) {
                    return Ok(None);
                }
                (grow(vec![(rect_loop(base), Vec::new())]), area.material)
            }
            BoundaryKind::Material => {
                let Some(m) = area.material else {
                    return err("a Material boundary needs a Job Setup (the material's size and place)");
                };
                (grow(vec![(rect_loop(m), Vec::new())]), None)
            }
            BoundaryKind::Sketch => {
                let Some(regions) = &area.sketch else {
                    return err("the boundary sketch wasn't read");
                };
                if regions.is_empty() {
                    return err("the boundary sketch has no closed profiles");
                }
                let regions = regions.iter().map(|r| (r.outer.clone(), r.holes.clone())).collect();
                // Preserve the map limit (including the off-model refusal), and intersect
                // it with the Job Setup's material so a picked sketch cannot cut past stock.
                let clip = area.material.map_or(map, |m| intersect(map, m).unwrap_or([0.0; 4]));
                (grow(regions), Some(clip))
            }
        };
        let limit = Limit::new(loops, clip);
        if limit.is_empty() {
            return err(match self.kind {
                BoundaryKind::Sketch => "the machining boundary leaves nothing to machine: its shapes lie off the model, or the offset removes them",
                _ => "the machining boundary leaves nothing to machine: the offset removes the whole area",
            });
        }
        Ok(Some(limit))
    }
}

/// An area as closed loops (outer boundaries anticlockwise, holes clockwise; where loops overlap
/// the area is their union), optionally cut down to a rectangle.
#[derive(Debug, Clone)]
pub struct Limit {
    loops: Vec<Vec<P2>>,
    /// The loops' edges that bound the area (not those inside an overlap).
    edges: Vec<(P2, P2)>,
    clip: Option<[f64; 4]>,
}

/// How far inside a point on the boundary may count as inside, mm.
const ON: f64 = 1e-6;

fn seg_dist(p: P2, a: P2, b: P2) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

fn cross(o: P2, a: P2, b: P2) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// The part of a straight boundary edge that lies in the material rectangle.
fn clip_edge(a: P2, b: P2, c: [f64; 4]) -> Option<(P2, P2)> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let mut lo: f64 = 0.0;
    let mut hi: f64 = 1.0;
    for (p, q) in [(-d[0], a[0] - c[0]), (d[0], c[2] - a[0]), (-d[1], a[1] - c[1]), (d[1], c[3] - a[1])] {
        if p.abs() < 1e-12 {
            if q < -1e-9 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 { lo = lo.max(t) } else { hi = hi.min(t) }
        }
    }
    if hi - lo < 1e-10 {
        return None;
    }
    Some(([a[0] + lo * d[0], a[1] + lo * d[1]], [a[0] + hi * d[0], a[1] + hi * d[1]]))
}

impl Limit {
    pub fn new(loops: Vec<Vec<P2>>, clip: Option<[f64; 4]>) -> Limit {
        let loops: Vec<Vec<P2>> = loops.into_iter().filter(|l| l.len() >= 3 && signed_area(l).abs() > 1e-12).collect();
        let mut limit = Limit { loops, edges: Vec::new(), clip };
        // The parts of edges that bound the area, where one side is in and the other out: where
        // loops overlap (shapes picked over each other), the edges inside the overlap don't.
        let boxes: Vec<[f64; 4]> = limit
            .loops
            .iter()
            .map(|l| l.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]))
            .collect();
        let overlaps = |a: &[f64; 4], b: &[f64; 4]| a[0] <= b[2] + 1e-9 && b[0] <= a[2] + 1e-9 && a[1] <= b[3] + 1e-9 && b[1] <= a[3] + 1e-9;
        let mut edges = Vec::new();
        for (li, l) in limit.loops.iter().enumerate() {
            for i in 0..l.len() {
                let (a, b) = (l[i], l[(i + 1) % l.len()]);
                let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                if len < 1e-12 {
                    continue;
                }
                let eb = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
                // Where other loops cross it.
                let mut ts = vec![0.0, 1.0];
                for (lj, m) in limit.loops.iter().enumerate() {
                    if lj == li || !overlaps(&eb, &boxes[lj]) {
                        continue;
                    }
                    for k in 0..m.len() {
                        let (c, d) = (m[k], m[(k + 1) % m.len()]);
                        let fb = [c[0].min(d[0]), c[1].min(d[1]), c[0].max(d[0]), c[1].max(d[1])];
                        if !overlaps(&eb, &fb) {
                            continue;
                        }
                        let den = (b[0] - a[0]) * (d[1] - c[1]) - (b[1] - a[1]) * (d[0] - c[0]);
                        if den.abs() < 1e-15 {
                            continue;
                        }
                        let t = ((c[0] - a[0]) * (d[1] - c[1]) - (c[1] - a[1]) * (d[0] - c[0])) / den;
                        let s = ((c[0] - a[0]) * (b[1] - a[1]) - (c[1] - a[1]) * (b[0] - a[0])) / den;
                        if t > 0.0 && t < 1.0 && (-1e-12..=1.0 + 1e-12).contains(&s) {
                            ts.push(t);
                        }
                    }
                }
                ts.sort_by(f64::total_cmp);
                let at = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let e = (len * 1e-4).clamp(1e-7, 1e-4);
                let n = [-(b[1] - a[1]) / len * e, (b[0] - a[0]) / len * e];
                for w in ts.windows(2) {
                    if (w[1] - w[0]) * len < 1e-9 {
                        continue;
                    }
                    let m = at((w[0] + w[1]) / 2.0);
                    if limit.in_loops([m[0] + n[0], m[1] + n[1]]) != limit.in_loops([m[0] - n[0], m[1] - n[1]]) {
                        edges.push((at(w[0]), at(w[1])));
                    }
                }
            }
        }
        limit.edges = edges;
        limit
    }

    /// A rectangle.
    pub fn rect(r: [f64; 4]) -> Limit {
        Limit::new(vec![rect_loop(r)], None)
    }

    /// Whether the area is empty.
    pub fn is_empty(&self) -> bool {
        let b = self.bbox();
        if !(b[2] > b[0] && b[3] > b[1]) {
            return true;
        }
        // Some span on a few lines across it.
        !(1..16).any(|k| {
            let y = b[1] + (b[3] - b[1]) * k as f64 / 16.0;
            self.spans(false, y).iter().any(|(a, b)| b - a > 1e-6)
        })
    }

    /// The area's bounding box [x0, y0, x1, y1].
    pub fn bbox(&self) -> [f64; 4] {
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in self.loops.iter().flatten() {
            b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
        }
        if let Some(c) = self.clip {
            b = [b[0].max(c[0]), b[1].max(c[1]), b[2].min(c[2]), b[3].min(c[3])];
        }
        b
    }

    /// The loops' winding number round `p` is not zero.
    fn in_loops(&self, p: P2) -> bool {
        let mut w = 0i32;
        for l in &self.loops {
            for i in 0..l.len() {
                let (a, b) = (l[i], l[(i + 1) % l.len()]);
                if a[1] <= p[1] {
                    if b[1] > p[1] && cross(a, b, p) > 0.0 {
                        w += 1;
                    }
                } else if b[1] <= p[1] && cross(a, b, p) < 0.0 {
                    w -= 1;
                }
            }
        }
        w != 0
    }

    fn in_clip(&self, p: P2, tol: f64) -> bool {
        self.clip.is_none_or(|c| p[0] >= c[0] - tol && p[1] >= c[1] - tol && p[0] <= c[2] + tol && p[1] <= c[3] + tol)
    }

    /// How far `p` is from the area's edge: the loops' boundary and the clip's.
    pub fn edge_distance(&self, p: P2) -> f64 {
        let mut d = self.edges.iter().map(|&(a, b)| seg_dist(p, a, b)).fold(f64::MAX, f64::min);
        if let Some(c) = self.clip {
            let dx = (c[0] - p[0]).max(p[0] - c[2]);
            let dy = (c[1] - p[1]).max(p[1] - c[3]);
            let to_clip = if dx <= 0.0 && dy <= 0.0 { (-dx).min(-dy) } else { dx.max(0.0).hypot(dy.max(0.0)) };
            d = d.min(to_clip);
        }
        d
    }

    /// Whether `p` is in the area (a point on its edge counts as in).
    pub fn contains(&self, p: P2) -> bool {
        (self.in_loops(p) && self.in_clip(p, 0.0)) || (self.in_clip(p, ON) && self.edge_distance(p) <= ON && self.near_inside(p))
    }

    /// On the edge: whether the area is next to it (not just a stray loop edge).
    fn near_inside(&self, p: P2) -> bool {
        let e = 10.0 * ON;
        [[e, 0.0], [-e, 0.0], [0.0, e], [0.0, -e], [e, e], [-e, -e], [e, -e], [-e, e]]
            .iter()
            .any(|d| self.in_loops([p[0] + d[0], p[1] + d[1]]) && self.in_clip([p[0] + d[0], p[1] + d[1]], 0.0))
    }

    /// Where a line across the area is in it: (from, to) along the line, in order. `along_y`:
    /// the line X = `v`, measured along Y; else the line Y = `v`, along X.
    pub fn spans(&self, along_y: bool, v: f64) -> Vec<(f64, f64)> {
        let (ui, vi) = if along_y { (1, 0) } else { (0, 1) };
        if let Some(c) = self.clip
            && (v < c[vi] || v > c[vi + 2])
        {
            return Vec::new();
        }
        // Crossings of the line with the loops' edges: (u, winding change).
        let mut xs: Vec<(f64, i32)> = Vec::new();
        for l in &self.loops {
            for i in 0..l.len() {
                let (a, b) = (l[i], l[(i + 1) % l.len()]);
                let (av, bv) = (a[vi], b[vi]);
                if (av <= v) == (bv <= v) {
                    continue;
                }
                let t = (v - av) / (bv - av);
                let u = a[ui] + (b[ui] - a[ui]) * t;
                xs.push((u, if bv > av { 1 } else { -1 }));
            }
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<(f64, f64)> = Vec::new();
        let mut w = 0;
        let mut from = 0.0;
        for (u, dw) in xs {
            let was = w != 0;
            w += dw;
            match (was, w != 0) {
                (false, true) => from = u,
                (true, false) => {
                    // Join spans that touch (loops sharing an edge).
                    match out.last_mut() {
                        Some(last) if (from - last.1).abs() < 1e-9 => last.1 = u,
                        _ => out.push((from, u)),
                    }
                }
                _ => {}
            }
        }
        if let Some(c) = self.clip {
            out = out.into_iter().map(|(a, b)| (a.max(c[ui]), b.min(c[ui + 2]))).filter(|(a, b)| b > a).collect();
        }
        out
    }

    /// Split a sampled straight line at every boundary crossing, including holes and the
    /// material clip. Raster rows and perimeter sweeps are straight, so their intersections
    /// need computing only once per line, not once per map sample.
    /// Each returned run can be cut continuously; separate runs need a clearance retract unless
    /// a later checked link stays inside the selected area.
    pub fn clipped_line(&self, line: &[P2]) -> Vec<Vec<P2>> {
        let (Some(&a), Some(&b)) = (line.first(), line.last()) else { return Vec::new() };
        let r = [b[0] - a[0], b[1] - a[1]];
        let len2 = r[0] * r[0] + r[1] * r[1];
        if len2 < 1e-20 {
            return Vec::new();
        }
        let at = |t: f64| [a[0] + t * r[0], a[1] + t * r[1]];
        let mut edges = self.edges.clone();
        if let Some(c) = self.clip {
            let rect = rect_loop(c);
            edges.extend((0..4).map(|i| (rect[i], rect[(i + 1) % 4])));
        }
        let mut ts = vec![0.0, 1.0];
        for &(c, d) in &edges {
            let s = [d[0] - c[0], d[1] - c[1]];
            let den = r[0] * s[1] - r[1] * s[0];
            if den.abs() < 1e-12 {
                continue;
            }
            let q = [c[0] - a[0], c[1] - a[1]];
            let t = (q[0] * s[1] - q[1] * s[0]) / den;
            let u = (q[0] * r[1] - q[1] * r[0]) / den;
            if (-1e-10..=1.0 + 1e-10).contains(&t) && (-1e-10..=1.0 + 1e-10).contains(&u) {
                ts.push(t.clamp(0.0, 1.0));
            }
        }
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let mut runs = Vec::new();
        for w in ts.windows(2) {
            if w[1] - w[0] < 1e-10 || !self.contains(at((w[0] + w[1]) * 0.5)) {
                continue;
            }
            let mut run = vec![at(w[0])];
            for &p in &line[1..line.len() - 1] {
                let t = ((p[0] - a[0]) * r[0] + (p[1] - a[1]) * r[1]) / len2;
                if t > w[0] + 1e-9 && t < w[1] - 1e-9 {
                    run.push(p);
                }
            }
            run.push(at(w[1]));
            runs.push(run);
        }
        runs
    }

    /// Short coverage runs at each corner of the selected area, including corners made by
    /// clipping a loop to the material. Raster rows already cover the straight edge spans.
    /// Each run remains separate so no low link can cross an excluded area.
    pub fn corner_lines(&self, step: f64) -> Vec<Vec<P2>> {
        // Sketch contours are often tessellated into thousands of collinear edges. Pick turns
        // and extrema before clipping; a pass for every tessellation point exhausts host fuel.
        let mut edges = Vec::new();
        for loop_ in &self.loops {
            let n = loop_.len();
            let mut keep = Vec::new();
            for i in 0..n {
                let (a, p, b) = (loop_[(i + n - 1) % n], loop_[i], loop_[(i + 1) % n]);
                let u = [p[0] - a[0], p[1] - a[1]];
                let v = [b[0] - p[0], b[1] - p[1]];
                let length = u[0].hypot(u[1]) * v[0].hypot(v[1]);
                let turn = if length > 1e-18 { (u[0] * v[1] - u[1] * v[0]).abs() / length } else { 0.0 };
                if turn > 0.087 || u[0] * v[0] + u[1] * v[1] < 0.0 {
                    keep.push(i);
                }
            }
            for axis in 0..2 {
                for extreme in [false, true] {
                    let Some(i) = (0..n).min_by(|&i, &j| {
                        let cmp = loop_[i][axis].total_cmp(&loop_[j][axis]);
                        if extreme { cmp.reverse() } else { cmp }
                    }) else {
                        continue;
                    };
                    keep.push(i);
                }
            }
            keep.sort_unstable();
            keep.dedup();
            for k in 0..keep.len() {
                edges.push((loop_[keep[k]], loop_[keep[(k + 1) % keep.len()]]));
            }
        }
        if let Some(c) = self.clip {
            let rect = rect_loop(c);
            edges.extend((0..4).map(|i| (rect[i], rect[(i + 1) % 4])));
        }
        edges
            .into_iter()
            .flat_map(|(a, b)| {
                self.clipped_line(&[a, b]).into_iter().flat_map(|run| {
                    let (Some(&a), Some(&b)) = (run.first(), run.last()) else { return Vec::new() };
                    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                    let t = (step.max(1e-3) / len).min(0.5);
                    let near_a = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    let near_b = [b[0] + (a[0] - b[0]) * t, b[1] + (a[1] - b[1]) * t];
                    vec![vec![a, near_a], vec![near_b, b]]
                })
            })
            .filter(|run| (run[0][0] - run[1][0]).hypot(run[0][1] - run[1][1]) > 1e-9)
            .collect()
    }

    /// Follow genuinely curved selected-area edges, including silhouettes and hole rims.
    /// Consecutive tessellation edges share a pass; passes are split at a bounded path length
    /// to keep preview/export work finite. Material clipping is done edge by edge so the curved
    /// path cannot shortcut through a hole or across the stock boundary.
    pub fn perimeter_lines(&self, step: f64) -> Vec<Vec<P2>> {
        let mut pieces: Vec<(P2, P2)> = Vec::new();
        for loop_ in &self.loops {
            let n = loop_.len();
            let mut keep = Vec::new();
            for i in 0..n {
                let (a, p, b) = (loop_[(i + n - 1) % n], loop_[i], loop_[(i + 1) % n]);
                let u = [p[0] - a[0], p[1] - a[1]];
                let v = [b[0] - p[0], b[1] - p[1]];
                let len = u[0].hypot(u[1]) * v[0].hypot(v[1]);
                if len > 1e-18 && (u[0] * v[1] - u[1] * v[0]).abs() > 0.087 * len {
                    keep.push(i);
                }
            }
            for axis in 0..2 {
                if let Some(i) = (0..n).min_by(|&i, &j| loop_[i][axis].total_cmp(&loop_[j][axis])) {
                    keep.push(i)
                }
                if let Some(i) = (0..n).max_by(|&i, &j| loop_[i][axis].total_cmp(&loop_[j][axis])) {
                    keep.push(i)
                }
            }
            keep.sort_unstable();
            keep.dedup();
            let curved = (0..keep.len()).any(|k| {
                let (start, end) = (keep[k], keep[(k + 1) % keep.len()]);
                let mut i = (start + 1) % n;
                while i != end {
                    if seg_dist(loop_[i], loop_[start], loop_[end]) > 0.01 {
                        return true;
                    }
                    i = (i + 1) % n;
                }
                false
            });
            if !curved {
                continue;
            }
            for i in 0..n {
                let (a, b) = (loop_[i], loop_[(i + 1) % n]);
                if let Some(edge) = match self.clip {
                    Some(c) => clip_edge(a, b, c),
                    None => Some((a, b)),
                } {
                    pieces.push(edge);
                }
            }
        }
        let max_len = step.max(1e-3);
        let mut out = Vec::new();
        let mut current: Vec<P2> = Vec::new();
        let mut used = 0.0;
        for (a, b) in pieces {
            if (b[0] - a[0]).hypot(b[1] - a[1]) < 1e-9 {
                continue;
            }
            if current.last().is_none_or(|p| (p[0] - a[0]).hypot(p[1] - a[1]) > 1e-7) {
                if current.len() >= 2 {
                    out.push(std::mem::take(&mut current));
                }
                current = vec![a];
                used = 0.0;
            }
            let mut from = a;
            loop {
                if used >= max_len - 1e-9 {
                    if current.len() >= 2 {
                        out.push(std::mem::take(&mut current));
                    }
                    current = vec![from];
                    used = 0.0;
                }
                let remaining = (b[0] - from[0]).hypot(b[1] - from[1]);
                let room = max_len - used;
                if remaining <= room + 1e-9 {
                    current.push(b);
                    used += remaining;
                    break;
                }
                let t = room / remaining;
                let cut = [from[0] + (b[0] - from[0]) * t, from[1] + (b[1] - from[1]) * t];
                current.push(cut);
                out.push(std::mem::take(&mut current));
                current.push(cut);
                used = 0.0;
                from = cut;
            }
        }
        if current.len() >= 2 {
            out.push(current);
        }
        out
    }

    /// Whether the straight line from `a` to `b` stays in the area. Points `step` mm apart are
    /// checked, and the line must cross none of the area's edges.
    pub fn holds_segment(&self, a: P2, b: P2, step: f64) -> bool {
        if !self.contains(a) || !self.contains(b) {
            return false;
        }
        let eps = 1e-9;
        for &(c, d) in &self.edges {
            let (o1, o2) = (cross(a, b, c), cross(a, b, d));
            let (o3, o4) = (cross(c, d, a), cross(c, d, b));
            if ((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps)) && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps)) {
                return false;
            }
        }
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        // Even a chord shorter than the normal sampling step can cut through a curved hole.
        let n = (len / step.max(1e-3)).ceil().max(2.0) as usize;
        (1..n).all(|k| {
            let t = k as f64 / n as f64;
            self.contains([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
        })
    }

    /// For each point of a grid (row-major from the bottom row: (x0 + i d, y0 + j d)), how far it
    /// lies inside the area, up to `reach` mm: negative outside (how far out, up to `reach`).
    pub fn depths(&self, nx: usize, ny: usize, x0: f64, y0: f64, d: f64, reach: f64) -> Vec<f64> {
        // In or out, row by row.
        let mut inside = vec![false; nx * ny];
        for j in 0..ny {
            let y = y0 + j as f64 * d;
            for (a, b) in self.spans(false, y) {
                let i0 = ((a - x0) / d).ceil().max(0.0) as usize;
                let i1 = ((b - x0) / d).floor();
                if i1 < 0.0 {
                    continue;
                }
                for i in i0..=(i1 as usize).min(nx.saturating_sub(1)) {
                    inside[j * nx + i] = true;
                }
            }
        }
        // Distance to the loops' edges, near them.
        let mut dist = vec![reach; nx * ny];
        let k = (reach / d).ceil() as i64 + 1;
        for &(a, b) in &self.edges {
            let lo = [a[0].min(b[0]), a[1].min(b[1])];
            let hi = [a[0].max(b[0]), a[1].max(b[1])];
            let i0 = (((lo[0] - x0) / d).floor() as i64 - k).max(0);
            let i1 = (((hi[0] - x0) / d).ceil() as i64 + k).min(nx as i64 - 1);
            let j0 = (((lo[1] - y0) / d).floor() as i64 - k).max(0);
            let j1 = (((hi[1] - y0) / d).ceil() as i64 + k).min(ny as i64 - 1);
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let p = [x0 + i as f64 * d, y0 + j as f64 * d];
                    let at = j as usize * nx + i as usize;
                    dist[at] = dist[at].min(seg_dist(p, a, b));
                }
            }
        }
        let mut out = vec![0.0; nx * ny];
        for j in 0..ny {
            for i in 0..nx {
                let at = j * nx + i;
                let p = [x0 + i as f64 * d, y0 + j as f64 * d];
                let in_loops = inside[at];
                let to_edge = dist[at];
                out[at] = match self.clip {
                    None => {
                        if in_loops {
                            to_edge
                        } else {
                            -to_edge
                        }
                    }
                    Some(c) => {
                        let dx = (c[0] - p[0]).max(p[0] - c[2]);
                        let dy = (c[1] - p[1]).max(p[1] - c[3]);
                        let in_clip = dx <= 0.0 && dy <= 0.0;
                        let to_clip = if in_clip { (-dx).min(-dy) } else { dx.max(0.0).hypot(dy.max(0.0)) }.min(reach);
                        match (in_loops, in_clip) {
                            (true, true) => to_edge.min(to_clip),
                            (true, false) => -to_clip,
                            (false, true) => -to_edge,
                            (false, false) => -to_edge.max(to_clip),
                        }
                    }
                };
            }
        }
        out
    }
}

/// A sketch's regions, from its own plane to the design's XY.
pub fn regions_to_design(regions: Vec<Region>, origin: [f64; 3], x_dir: [f64; 3], y_dir: [f64; 3]) -> Result<Vec<Region>, Error> {
    if x_dir[2].abs() > 1e-6 || y_dir[2].abs() > 1e-6 {
        return err("the boundary sketch is not parallel to the XY plane");
    }
    let map = |l: Vec<P2>| -> Vec<P2> {
        l.into_iter().map(|[x, y]| [origin[0] + x * x_dir[0] + y * y_dir[0], origin[1] + x * x_dir[1] + y * y_dir[1]]).collect()
    };
    let orient = |mut l: Vec<P2>, ccw: bool| {
        if (signed_area(&l) > 0.0) != ccw {
            l.reverse();
        }
        l
    };
    Ok(regions
        .into_iter()
        .map(|r| Region { outer: orient(map(r.outer), true), holes: r.holes.into_iter().map(|h| orient(map(h), false)).collect() })
        .collect())
}
