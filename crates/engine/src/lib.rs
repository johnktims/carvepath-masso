//! carvepath-engine: V-carve toolpaths from closed 2D profiles.
//!
//! Input is the subset of SolidCraft's `sketch.inspect` reply that describes
//! geometry: curves (lines and conics) and profiles (outer loop + holes).
//! The engine has no SolidCraft dependency, so it can be unit-tested natively
//! and compiled to Wasm for the plugin.
//!
//! Method: sample each region's boundary densely, build a constrained Delaunay
//! triangulation, and join the circumcentres of adjacent interior triangles.
//! That approximates the medial axis. A V-bit with included angle θ centred on
//! a point at distance r from the nearest edge cuts exactly to that edge at
//! depth r / tan(θ/2).
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]
// Checks such as `!(depth > 0.0)` are written that way on purpose: they also refuse NaN, which
// `depth <= 0.0` would let through.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use serde::{Deserialize, Serialize};
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
use std::collections::{HashMap, HashSet};

pub mod boundary;
pub mod clearing;
pub mod estimate;
pub mod image;
pub mod job;
pub mod laser;
pub mod library;
pub mod ops;
pub mod placed_tabs;
pub mod relief;
pub mod setup;
pub mod sides;
pub mod store;
mod tab_hold;
mod track;
pub mod wrap_preview;

pub type P2 = [f64; 2];

/// A closed loop's signed area: positive when its points go anticlockwise.
pub fn signed_area(l: &[P2]) -> f64 {
    let n = l.len();
    (0..n).map(|i| l[i][0] * l[(i + 1) % n][1] - l[(i + 1) % n][0] * l[i][1]).sum::<f64>() / 2.0
}

/// The last item of a run, or the default for an empty one. Runs are built non-empty;
/// this keeps a mistake from crashing the host instead of giving a wrong-looking path.
pub(crate) fn end<T: Copy + Default>(v: &[T]) -> T {
    v.last().copied().unwrap_or_default()
}

// ---------------------------------------------------------------- input ----

#[derive(Debug, Clone, Deserialize)]
pub struct Sketch {
    #[serde(default)]
    pub name: String,
    pub curves: Vec<Curve>,
    pub profiles: Vec<Profile>,
    /// What the sketch's linked curves come from (`sketch.inspect` links): a text's words, ...
    #[serde(default)]
    pub links: Vec<Link>,
}

/// A group of sketch curves made by one host tool, such as the letters of one `sketch.text`.
#[derive(Debug, Clone, Deserialize)]
pub struct Link {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub source: serde_json::Value,
}

impl Sketch {
    /// The link every curve of a profile's outline was made by (a text's `j1`), if they share one.
    pub fn profile_link(&self, profile: &Profile) -> Option<&str> {
        let mut links = profile.curves.iter().map(|id| self.curves.iter().find(|c| &c.id == id).and_then(|c| c.link.as_deref()));
        let first = links.next()??;
        links.all(|l| l == Some(first)).then_some(first)
    }
    /// The words of a text link, if the sketch has that text.
    pub fn text_of(&self, link: &str) -> Option<&str> {
        self.links.iter().find(|l| l.id == link && l.kind == "text").and_then(|l| l.source["text"].as_str())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Curve {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub start_at: Option<P2>,
    #[serde(default)]
    pub end_at: Option<P2>,
    #[serde(default)]
    pub apex_at: Option<P2>,
    #[serde(default)]
    pub center_at: Option<P2>,
    #[serde(default)]
    pub radius: Option<f64>,
    #[serde(default)]
    pub rho: Option<f64>,
    #[serde(default)]
    pub construction: bool,
    /// The link that made this curve (`j1` for the letters of a text), if any.
    #[serde(default)]
    pub link: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub index: usize,
    pub curves: Vec<String>,
    #[serde(default)]
    pub holes: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
pub struct Params {
    /// Included angle of the V-bit, degrees (60, 90, …).
    pub bit_angle_deg: f64,
    /// Deepest the bit may go, mm (positive). Wider areas are left flat-capped.
    pub max_depth: f64,
    /// Boundary sampling step, mm. Smaller = more accurate, slower.
    pub step: f64,
    /// Leaf branches shorter than this are pruned as sampling noise, mm.
    pub spur_len: f64,
    /// Polyline simplification tolerance, mm.
    pub simplify_tol: f64,
    pub safe_z: f64,
    pub feed: f64,
    pub plunge_feed: f64,
    /// Flat end mill diameter for clearing the floor where `max_depth` caps the
    /// V-bit, mm. 0 = no clearing (the V-bit alone, flat-capped).
    pub flat_tool_diameter: f64,
    /// Clearing step-over as a fraction of the flat tool's diameter.
    pub stepover: f64,
    /// Clearing depth per layer, mm. 0 = the full depth in one layer.
    pub stepdown: f64,
    /// Highest ridge the V-bit may leave on a floor the end mill can't reach
    /// (narrower than the end mill), mm. Sets the spacing of extra V-bit floor
    /// passes. 0 = no extra passes.
    pub floor_ridge: f64,
    /// End mill entry: ramp down along each clearing loop at this angle,
    /// degrees from horizontal. 0 = plunge straight down.
    pub ramp_angle_deg: f64,
    /// Spindle speed, rpm (M3 S...).
    pub rpm: f64,
    /// Deepest the V-bit cuts in one pass, mm: a deeper carve is cut in levels this far apart
    /// before its final pass. 0 = the full depth in one pass.
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub v_pass_depth: f64,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

impl Default for Params {
    fn default() -> Self {
        Params {
            bit_angle_deg: 60.0,
            max_depth: 3.0,
            step: 0.15,
            spur_len: 0.45,
            simplify_tol: 0.005,
            safe_z: 5.0,
            feed: 1000.0,
            plunge_feed: 300.0,
            flat_tool_diameter: 0.0,
            stepover: 0.4,
            stepdown: 0.0,
            floor_ridge: 0.1,
            ramp_angle_deg: 3.0,
            rpm: 18000.0,
            v_pass_depth: 0.0,
        }
    }
}

// --------------------------------------------------------------- output ----

#[derive(Debug, Clone, Serialize)]
pub struct Toolpath {
    /// Each pass is a polyline of [x, y, z] (z ≤ 0).
    pub passes: Vec<Vec<[f64; 3]>>,
    /// Flat end mill passes (closed loops, one per layer), cut before the V-bit.
    #[serde(default)]
    pub clearing: Vec<Vec<[f64; 3]>>,
    /// Boundary loops actually carved, for previews.
    pub loops: Vec<Vec<P2>>,
    pub stats: Stats,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Stats {
    pub regions: usize,
    pub skipped_counters: usize,
    pub passes: usize,
    pub points: usize,
    pub cut_length_mm: f64,
    pub deepest_mm: f64,
    pub clamped_points: usize,
    pub clearing_passes: usize,
    pub clearing_length_mm: f64,
    /// Shapes with a flat floor to clear that the end mill does not fit in.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub uncleared: usize,
}

fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
fn err<T>(m: impl Into<String>) -> Result<T, Error> {
    Err(Error(m.into()))
}

// ------------------------------------------------------------- geometry ----

fn dist(a: P2, b: P2) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Flatten one curve to a polyline (start..=end), segments ≤ step.
fn flatten(c: &Curve, step: f64) -> Result<Vec<P2>, Error> {
    let need = |o: Option<P2>, what: &str| o.ok_or_else(|| Error(format!("curve {}: missing {what}", c.id)));
    match c.kind.as_str() {
        "line" => {
            let (a, b) = (need(c.start_at, "start_at")?, need(c.end_at, "end_at")?);
            let n = (dist(a, b) / step).ceil().max(1.0) as usize;
            Ok((0..=n)
                .map(|i| {
                    let t = i as f64 / n as f64;
                    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
                })
                .collect())
        }
        "conic" => {
            // Rational quadratic Bézier; weight of the apex w = rho / (1 - rho).
            // rho = 0.5 (TrueType glyphs) is an ordinary quadratic.
            let (a, m, b) = (need(c.start_at, "start_at")?, need(c.apex_at, "apex_at")?, need(c.end_at, "end_at")?);
            let rho = c.rho.unwrap_or(0.5).clamp(1e-6, 1.0 - 1e-6);
            let w = rho / (1.0 - rho);
            let approx = dist(a, m) + dist(m, b);
            let n = (approx / step).ceil().max(2.0) as usize;
            Ok((0..=n)
                .map(|i| {
                    let t = i as f64 / n as f64;
                    let (b0, b1, b2) = ((1.0 - t).powi(2), 2.0 * t * (1.0 - t) * w, t * t);
                    let d = b0 + b1 + b2;
                    [(b0 * a[0] + b1 * m[0] + b2 * b[0]) / d, (b0 * a[1] + b1 * m[1] + b2 * b[1]) / d]
                })
                .collect())
        }
        "circle" => {
            let (o, r) = (need(c.center_at, "center_at")?, c.radius.ok_or_else(|| Error(format!("curve {}: missing radius", c.id)))?);
            let n = ((std::f64::consts::TAU * r) / step).ceil().max(8.0) as usize;
            Ok((0..=n)
                .map(|i| {
                    let t = std::f64::consts::TAU * i as f64 / n as f64;
                    [o[0] + r * t.cos(), o[1] + r * t.sin()]
                })
                .collect())
        }
        "arc" => {
            // SolidCraft arcs run counter-clockwise from start to end about centre.
            let (o, a, b) = (need(c.center_at, "center_at")?, need(c.start_at, "start_at")?, need(c.end_at, "end_at")?);
            let r = dist(o, a);
            let a0 = (a[1] - o[1]).atan2(a[0] - o[0]);
            let mut a1 = (b[1] - o[1]).atan2(b[0] - o[0]);
            while a1 <= a0 {
                a1 += std::f64::consts::TAU;
            }
            let n = ((r * (a1 - a0)) / step).ceil().max(2.0) as usize;
            Ok((0..=n)
                .map(|i| {
                    let t = a0 + (a1 - a0) * i as f64 / n as f64;
                    [o[0] + r * t.cos(), o[1] + r * t.sin()]
                })
                .collect())
        }
        other => err(format!("curve {}: type '{other}' not supported yet (line, conic, arc, circle)", c.id)),
    }
}

/// Join a profile loop's curves end to end into one closed polyline
/// (first point not repeated). Curves may be listed in either direction.
fn build_loop(ids: &[String], curves: &HashMap<&str, &Curve>, step: f64) -> Result<Vec<P2>, Error> {
    const TOL: f64 = 1e-3;
    let mut pieces: Vec<Vec<P2>> = Vec::new();
    for id in ids {
        let c = curves.get(id.as_str()).ok_or_else(|| Error(format!("profile names unknown curve {id}")))?;
        let piece = flatten(c, step)?;
        if piece.len() < 2 {
            return err(format!("curve {id} is too short to follow"));
        }
        pieces.push(piece);
    }
    if pieces.is_empty() {
        return err("profile has no curves");
    }
    if pieces.len() == 1 {
        let mut p = pieces.pop().unwrap_or_default();
        p.pop();
        return Ok(p);
    }
    // Orient the first piece so that its end touches the second piece.
    let (s1, e1) = (pieces[1][0], end(&pieces[1]));
    let end0 = end(&pieces[0]);
    if dist(end0, s1).min(dist(end0, e1)) > TOL {
        pieces[0].reverse();
    }
    let mut out = pieces[0].clone();
    for (k, mut p) in pieces.into_iter().enumerate().skip(1) {
        let cur = end(&out);
        if dist(cur, p[0]) > dist(cur, end(&p)) {
            p.reverse();
        }
        if dist(cur, p[0]) > TOL {
            return err(format!("loop is not closed at curve {}", ids[k]));
        }
        out.extend_from_slice(&p[1..]);
    }
    if dist(out[0], end(&out)) > TOL {
        return err("loop does not close back on its first curve");
    }
    out.pop();
    Ok(out)
}

fn point_in_loop(p: P2, poly: &[P2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n == 0 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// A filled area: an outer loop and its holes (sketch-plane mm).
#[derive(Debug, Clone)]
pub struct Region {
    pub outer: Vec<P2>,
    pub holes: Vec<Vec<P2>>,
}

impl Region {
    pub fn contains(&self, p: P2) -> bool {
        point_in_loop(p, &self.outer) && !self.holes.iter().any(|h| point_in_loop(p, h))
    }
    pub fn loops(&self) -> impl Iterator<Item = &Vec<P2>> {
        std::iter::once(&self.outer).chain(self.holes.iter())
    }
    /// Distance from p to the nearest boundary segment.
    pub fn edge_distance(&self, p: P2) -> f64 {
        let mut best = f64::INFINITY;
        for l in self.loops() {
            for i in 0..l.len() {
                best = best.min(seg_dist(p, l[i], l[(i + 1) % l.len()]));
            }
        }
        best
    }
}

fn seg_dist(p: P2, a: P2, b: P2) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
    dist(p, [a[0] + t * dx, a[1] + t * dy])
}

fn circumcenter(a: P2, b: P2, c: P2) -> Option<P2> {
    let d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
    if d.abs() < 1e-12 {
        return None;
    }
    let (a2, b2, c2) = (a[0] * a[0] + a[1] * a[1], b[0] * b[0] + b[1] * b[1], c[0] * c[0] + c[1] * c[1]);
    Some([(a2 * (b[1] - c[1]) + b2 * (c[1] - a[1]) + c2 * (a[1] - b[1])) / d, (a2 * (c[0] - b[0]) + b2 * (a[0] - c[0]) + c2 * (b[0] - a[0])) / d])
}

// ---------------------------------------------------------- medial axis ----

/// Medial-axis graph of one region: node positions + radii, and edges.
struct Axis {
    pos: Vec<P2>,
    radius: Vec<f64>,
    adj: Vec<Vec<usize>>,
}

fn medial_axis(region: &Region) -> Result<Axis, Error> {
    let mut cdt: ConstrainedDelaunayTriangulation<Point2<f64>> = ConstrainedDelaunayTriangulation::new();
    for l in region.loops() {
        let mut handles = Vec::with_capacity(l.len());
        for p in l {
            handles.push(cdt.insert(Point2::new(p[0], p[1])).map_err(|e| Error(format!("triangulation: {e:?}")))?);
        }
        for i in 0..handles.len() {
            let (a, b) = (handles[i], handles[(i + 1) % handles.len()]);
            if a != b && cdt.can_add_constraint(a, b) {
                cdt.add_constraint(a, b);
            }
        }
    }

    // One node per interior triangle, placed at its circumcentre (or centroid
    // when the circumcentre falls outside the region, as it can next to the
    // boundary).
    let mut node_of_face: HashMap<usize, usize> = HashMap::new();
    let mut pos = Vec::new();
    for f in cdt.inner_faces() {
        let v = f.vertices().map(|v| {
            let p = v.position();
            [p.x, p.y]
        });
        let centroid = [(v[0][0] + v[1][0] + v[2][0]) / 3.0, (v[0][1] + v[1][1] + v[2][1]) / 3.0];
        if !region.contains(centroid) {
            continue;
        }
        let p = match circumcenter(v[0], v[1], v[2]) {
            Some(c) if region.contains(c) => c,
            _ => centroid,
        };
        node_of_face.insert(f.fix().index(), pos.len());
        pos.push(p);
    }
    let mut adj = vec![Vec::new(); pos.len()];
    for e in cdt.undirected_edges() {
        if cdt.is_constraint_edge(e.fix()) {
            continue;
        }
        let d = e.as_directed();
        let (Some(f1), Some(f2)) = (d.face().as_inner(), d.rev().face().as_inner()) else {
            continue;
        };
        if let (Some(&a), Some(&b)) = (node_of_face.get(&f1.fix().index()), node_of_face.get(&f2.fix().index())) {
            adj[a].push(b);
            adj[b].push(a);
        }
    }
    let radius = pos.iter().map(|&p| region.edge_distance(p)).collect();
    Ok(Axis { pos, radius, adj })
}

/// Remove short leaf branches (sampling noise on smooth curves). A branch is
/// the run of nodes from a leaf to the first junction.
fn prune(axis: &mut Axis, spur_len: f64) {
    let mut alive = vec![true; axis.pos.len()];
    for _round in 0..3 {
        let mut changed = false;
        let degree = |n: usize, alive: &[bool], adj: &[Vec<usize>]| adj[n].iter().filter(|&&m| alive[m]).count();
        for leaf in 0..axis.pos.len() {
            if !alive[leaf] || degree(leaf, &alive, &axis.adj) != 1 {
                continue;
            }
            let mut branch = vec![leaf];
            let mut len = 0.0;
            let (mut prev, mut cur) = (usize::MAX, leaf);
            loop {
                let next = axis.adj[cur].iter().copied().find(|&m| alive[m] && m != prev);
                let Some(next) = next else { break };
                len += dist(axis.pos[cur], axis.pos[next]);
                if degree(next, &alive, &axis.adj) != 2 || len > spur_len {
                    break;
                }
                branch.push(next);
                prev = cur;
                cur = next;
            }
            if len <= spur_len && degree(end(&branch), &alive, &axis.adj) <= 2 {
                // Only prune when the branch really ends at a junction.
                let end = end(&branch);
                let beyond = axis.adj[end].iter().copied().find(|&m| alive[m] && !branch.contains(&m));
                if beyond.is_some_and(|b| degree(b, &alive, &axis.adj) >= 3) {
                    for n in branch {
                        alive[n] = false;
                    }
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for n in 0..axis.pos.len() {
        if !alive[n] {
            axis.adj[n].clear();
        } else {
            axis.adj[n].retain(|&m| alive[m]);
        }
    }
}

/// Split the graph into polylines between junctions/leaves (and closed rings).
fn chains(axis: &Axis) -> Vec<Vec<usize>> {
    let mut used: HashSet<(usize, usize)> = HashSet::new();
    let key = |a: usize, b: usize| (a.min(b), a.max(b));
    let mut out = Vec::new();
    let walk = |start: usize, first: usize, used: &mut HashSet<(usize, usize)>| {
        let mut chain = vec![start, first];
        used.insert(key(start, first));
        let (mut prev, mut cur) = (start, first);
        while axis.adj[cur].len() == 2 {
            let next = if axis.adj[cur][0] == prev { axis.adj[cur][1] } else { axis.adj[cur][0] };
            if used.contains(&key(cur, next)) {
                break;
            }
            used.insert(key(cur, next));
            chain.push(next);
            prev = cur;
            cur = next;
        }
        chain
    };
    for (n, adj) in axis.adj.iter().enumerate().take(axis.pos.len()) {
        if adj.len() != 2 && !adj.is_empty() {
            for &m in adj {
                if !used.contains(&key(n, m)) {
                    out.push(walk(n, m, &mut used));
                }
            }
        }
    }
    // Rings with no junction (e.g. the centre line of an "O").
    for (n, adj) in axis.adj.iter().enumerate().take(axis.pos.len()) {
        for &m in adj {
            if !used.contains(&key(n, m)) {
                out.push(walk(n, m, &mut used));
            }
        }
    }
    out
}

pub fn simplify(pts: &[[f64; 3]], tol: f64) -> Vec<[f64; 3]> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (pts[a], pts[b]);
        let ab = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let l2 = ab.iter().map(|v| v * v).sum::<f64>();
        let (mut worst, mut idx) = (0.0, a);
        for (i, q) in pts.iter().enumerate().take(b).skip(a + 1) {
            let ap = [q[0] - pa[0], q[1] - pa[1], q[2] - pa[2]];
            let t = if l2 == 0.0 { 0.0 } else { (ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / l2 };
            let t = t.clamp(0.0, 1.0);
            let d = ((ap[0] - t * ab[0]).powi(2) + (ap[1] - t * ab[1]).powi(2) + (ap[2] - t * ab[2]).powi(2)).sqrt();
            if d > worst {
                worst = d;
                idx = i;
            }
        }
        if worst > tol {
            keep[idx] = true;
            stack.push((a, idx));
            stack.push((idx, b));
        }
    }
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// Greedy ordering of passes to shorten rapid moves; passes may be reversed.
fn order_passes(mut passes: Vec<Vec<[f64; 3]>>) -> Vec<Vec<[f64; 3]>> {
    passes.retain(|p| !p.is_empty());
    let mut out = Vec::with_capacity(passes.len());
    let mut at = [0.0, 0.0];
    while !passes.is_empty() {
        let (mut best, mut best_d, mut rev) = (0, f64::INFINITY, false);
        for (i, p) in passes.iter().enumerate() {
            let (s, e) = (p[0], end(p));
            let ds = dist(at, [s[0], s[1]]);
            let de = dist(at, [e[0], e[1]]);
            if ds < best_d {
                (best, best_d, rev) = (i, ds, false);
            }
            if de < best_d {
                (best, best_d, rev) = (i, de, true);
            }
        }
        let mut p = passes.swap_remove(best);
        if rev {
            p.reverse();
        }
        let e = end(&p);
        at = [e[0], e[1]];
        out.push(p);
    }
    out
}

// ------------------------------------------------------------------ API ----

/// Compute V-carve passes for every inked region of the sketch. Profiles
/// nested an odd number of times (the counter of an "O") are left uncut.
pub fn validate(params: &Params) -> Result<(), Error> {
    if !(1.0..179.0).contains(&params.bit_angle_deg) {
        return err("bit angle must be between 1 and 179 degrees");
    }
    if params.max_depth <= 0.0 || params.step <= 0.0 {
        return err("max_depth and step must be positive");
    }
    if params.flat_tool_diameter < 0.0 || params.stepdown < 0.0 {
        return err("flat_tool_diameter and stepdown must not be negative");
    }
    if !(params.v_pass_depth >= 0.0) {
        return err("the V-bit pass depth must not be negative");
    }
    if !(0.0..=45.0).contains(&params.ramp_angle_deg) {
        return err("ramp_angle_deg must be between 0 (plunge) and 45 degrees");
    }
    if params.flat_tool_diameter > 0.0 && !(0.05..=0.95).contains(&params.stepover) {
        return err("stepover must be between 0.05 and 0.95 of the flat tool's diameter");
    }
    Ok(())
}

/// The inked regions of a sketch: each profile with its holes, leaving out
/// profiles nested an odd number of times (the counter of an "O"). Also
/// returns how many were left out.
pub fn sketch_regions(sketch: &Sketch, step: f64) -> Result<(Vec<Region>, usize), Error> {
    let curves: HashMap<&str, &Curve> = sketch.curves.iter().filter(|c| !c.construction).map(|c| (c.id.as_str(), c)).collect();
    let outers: Vec<Vec<P2>> = sketch.profiles.iter().map(|p| build_loop(&p.curves, &curves, step)).collect::<Result<_, _>>()?;
    let mut regions = Vec::new();
    let mut skipped = 0;
    for (i, prof) in sketch.profiles.iter().enumerate() {
        // Nesting depth: how many other outer loops contain this one.
        let probe = outers[i][0];
        let probe_in = |j: usize| j != i && point_in_loop(probe, &outers[j]) && !outers[j].iter().all(|q| outers[i].contains(q));
        let nesting = (0..outers.len()).filter(|&j| probe_in(j)).count();
        if nesting % 2 == 1 {
            skipped += 1;
            continue;
        }
        let holes = prof.holes.iter().map(|h| build_loop(h, &curves, step)).collect::<Result<Vec<_>, _>>()?;
        regions.push(Region { outer: outers[i].clone(), holes });
    }
    Ok((regions, skipped))
}

/// The regions of the picked profiles: each profile's outer loop with its own holes, as the app
/// highlights it when picked.
pub fn picked_regions(sketch: &Sketch, picked: &[usize], step: f64) -> Result<Vec<Region>, Error> {
    let curves: HashMap<&str, &Curve> = sketch.curves.iter().filter(|c| !c.construction).map(|c| (c.id.as_str(), c)).collect();
    picked
        .iter()
        .map(|i| {
            let p = sketch.profiles.iter().find(|p| p.index == *i).ok_or_else(|| {
                Error(format!(
                    "a picked profile is no longer in sketch '{}' (it was edited): edit the toolpath and pick its profiles again",
                    sketch.name
                ))
            })?;
            let outer = build_loop(&p.curves, &curves, step)?;
            let holes = p.holes.iter().map(|h| build_loop(h, &curves, step)).collect::<Result<Vec<_>, _>>()?;
            Ok(Region { outer, holes })
        })
        .collect()
}

/// Circles of a sketch (not construction): centre and radius, for drilling.
pub fn sketch_circles(sketch: &Sketch) -> Vec<(P2, f64)> {
    sketch.curves.iter().filter(|c| !c.construction && c.kind == "circle").filter_map(|c| Some((c.center_at?, c.radius?))).collect()
}

/// A chain of sketch curves joined end to end.
#[derive(Debug, Clone)]
pub struct Path {
    pub points: Vec<P2>,
    /// Closed paths do not repeat their first point at the end.
    pub closed: bool,
}

/// All non-construction curves of a sketch, chained into paths where their
/// ends meet (only where exactly two curve ends meet; at a junction of three
/// or more, paths stop). Circles are closed paths of their own.
pub fn sketch_paths(sketch: &Sketch, step: f64) -> Result<Vec<Path>, Error> {
    const TOL: f64 = 1e-3;
    let mut pieces: Vec<Vec<P2>> = Vec::new();
    for c in sketch.curves.iter().filter(|c| !c.construction) {
        match c.kind.as_str() {
            "line" | "arc" | "conic" | "circle" => {
                let piece = flatten(c, step)?;
                if piece.len() >= 2 {
                    pieces.push(piece);
                }
            }
            _ => {} // splines and ellipses: not yet
        }
    }
    // Ends of every open piece, to find where exactly two meet.
    let key = |q: P2| ((q[0] / TOL).round() as i64, (q[1] / TOL).round() as i64);
    let mut ends: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, p) in pieces.iter().enumerate() {
        if dist(p[0], end(p)) > TOL {
            ends.entry(key(p[0])).or_default().push(i);
            ends.entry(key(end(p))).or_default().push(i);
        }
    }
    let mut used = vec![false; pieces.len()];
    let mut out = Vec::new();
    for i in 0..pieces.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut chain = pieces[i].clone();
        if dist(chain[0], end(&chain)) <= TOL {
            chain.pop();
            out.push(Path { points: chain, closed: true });
            continue;
        }
        // Grow forward, then backward, through ends shared by exactly two pieces.
        for _dir in 0..2 {
            loop {
                let tail = end(&chain);
                let Some(cands) = ends.get(&key(tail)) else { break };
                if cands.len() != 2 {
                    break;
                }
                let Some(&j) = cands.iter().find(|&&j| !used[j]) else { break };
                used[j] = true;
                let mut q = pieces[j].clone();
                if dist(q[0], tail) > dist(end(&q), tail) {
                    q.reverse();
                }
                chain.extend_from_slice(&q[1..]);
            }
            chain.reverse();
        }
        let closed = chain.len() > 2 && dist(chain[0], end(&chain)) <= TOL;
        if closed {
            chain.pop();
        }
        out.push(Path { points: chain, closed });
    }
    Ok(out)
}

/// The largest circle that fits in a region (its radius), from the medial axis.
pub fn max_inscribed_radius(region: &Region) -> Result<f64, Error> {
    let axis = medial_axis(region)?;
    Ok(axis.radius.iter().copied().fold(0.0, f64::max))
}

pub fn vcarve(sketch: &Sketch, params: &Params) -> Result<Toolpath, Error> {
    validate(params)?;
    let (regions, skipped) = sketch_regions(sketch, params.step)?;
    let mut tp = vcarve_regions(&regions, params)?;
    tp.stats.skipped_counters = skipped;
    Ok(tp)
}

/// V-carve the given regions.
pub fn vcarve_regions(regions: &[Region], params: &Params) -> Result<Toolpath, Error> {
    vcarve_regions_with(regions, params, Exactness::default())
}

/// Refinements a V-carve can take where its shape must match another part's (an inlay's pocket
/// and plug). Off for ordinary V-carves, whose output stays as it was.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Exactness {
    /// Check the floor's edge bands for the end mill's reach every step along them, not only at
    /// their corners: a long straight side can leave the end mill's reach in its middle, and
    /// skipping it there leaves a ridge of the full band width on the floor.
    pub(crate) dense_floor_bands: bool,
    /// Carry the centre line on into the region's sharp corners, at the surface.
    pub(crate) sharp_corners: bool,
}

pub(crate) fn vcarve_regions_with(regions: &[Region], params: &Params, exact: Exactness) -> Result<Toolpath, Error> {
    validate(params)?;
    let tan_half = (params.bit_angle_deg.to_radians() / 2.0).tan();
    let mut stats = Stats::default();
    let mut passes = Vec::new();
    let mut clearing_passes: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut loops = Vec::new();

    for region in regions {
        let mut axis = medial_axis(region)?;
        prune(&mut axis, params.spur_len);

        // Flat-area clearing: the floor is the region inset by w (where the
        // capped V-bit meets the walls); the end mill pockets it.
        let w = params.max_depth * tan_half;
        let r = params.flat_tool_diameter / 2.0;
        let mut pocketed = false;
        if r > 0.0 {
            let floor = clearing::inset(&region.outer, &region.holes, w, params.step);
            if !floor.is_empty() {
                let loops = clearing::pocket(&region.outer, &region.holes, w, r, params.stepover * params.flat_tool_diameter, params.step);
                pocketed = !loops.is_empty();
                if !pocketed {
                    stats.uncleared += 1;
                }
                let layers = if params.stepdown > 0.0 { (params.max_depth / params.stepdown).ceil().max(1.0) as usize } else { 1 };
                for k in 1..=layers {
                    let z = -params.max_depth * k as f64 / layers as f64;
                    for l in &loops {
                        let mut pass: Vec<[f64; 3]> = l.iter().map(|q| [q[0], q[1], z]).collect();
                        pass.push(pass[0]);
                        clearing_passes.push(simplify(&pass, params.simplify_tol));
                    }
                }
                // The V-bit traces the floor's edge at full depth: it cuts the
                // walls to the outline and the floor's corners the end mill can't reach.
                for l in &floor {
                    let mut pass: Vec<[f64; 3]> = l.iter().map(|q| [q[0], q[1], -params.max_depth]).collect();
                    pass.push(pass[0]);
                    passes.push(simplify(&pass, params.simplify_tol));
                }
                // Floor the end mill can't reach lies within r of the floor's edge.
                // Cover it with V-bit offsets spaced so the ridges between tip
                // passes stay under floor_ridge; skip what the end mill cleared.
                if params.floor_ridge > 0.0 {
                    let spacing = 2.0 * params.floor_ridge * tan_half;
                    let segs: Vec<(P2, P2)> = loops.iter().flat_map(|l| (0..l.len()).map(move |i| (l[i], l[(i + 1) % l.len()]))).collect();
                    let cleared = |q: P2| segs.iter().any(|(a, b)| seg_dist(q, *a, *b) <= r - 1e-3);
                    let mut k = 1;
                    while (k as f64) * spacing < r {
                        let band = clearing::inset(&region.outer, &region.holes, w + k as f64 * spacing, params.step);
                        if band.is_empty() {
                            break;
                        }
                        for l in &band {
                            // Checked every step along the ring, not just at its corners: a long
                            // straight side can pass the end mill's reach in its middle only.
                            let mut ring: Vec<P2> = Vec::new();
                            for i in 0..l.len() {
                                let (a, b) = (l[i], l[(i + 1) % l.len()]);
                                let n = if exact.dense_floor_bands { (dist(a, b) / params.step).ceil().max(1.0) as usize } else { 1 };
                                ring.extend((0..n).map(|j| {
                                    let t = j as f64 / n as f64;
                                    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
                                }));
                            }
                            ring.push(l[0]);
                            let mut run: Vec<[f64; 3]> = Vec::new();
                            for q in ring {
                                if cleared(q) {
                                    if run.len() >= 2 {
                                        passes.push(simplify(&run, params.simplify_tol));
                                    }
                                    run.clear();
                                } else {
                                    run.push([q[0], q[1], -params.max_depth]);
                                }
                            }
                            if run.len() >= 2 {
                                passes.push(simplify(&run, params.simplify_tol));
                            }
                        }
                        k += 1;
                    }
                }
            }
        }
        // Centreline points inside the pocketed area are redundant: trim them.
        let trimmed = |n: usize| pocketed && axis.radius[n] >= w + r - 1e-9;
        // A sharp corner's centre line ends a little short of the corner (its last point is the
        // circle through the corner's nearest samples): carry it on to the corner itself, at the
        // surface, so the bit cuts the corner sharp.
        let corners = if exact.sharp_corners { sharp_corners(region) } else { Vec::new() };
        let corner_for = |n: usize| -> Option<P2> {
            if axis.adj[n].len() != 1 {
                return None;
            }
            corners
                .iter()
                .copied()
                .filter(|c| dist(*c, axis.pos[n]) <= 3.0 * params.step)
                .min_by(|a, b| dist(*a, axis.pos[n]).total_cmp(&dist(*b, axis.pos[n])))
        };
        for ch in chains(&axis) {
            let mut run: Vec<[f64; 3]> = Vec::new();
            if let Some(c) = corner_for(ch[0]) {
                run.push([c[0], c[1], 0.0]);
            }
            let flush = |run: &mut Vec<[f64; 3]>, passes: &mut Vec<Vec<[f64; 3]>>| {
                let pts = simplify(run, params.simplify_tol);
                if pts.len() >= 2 {
                    passes.push(pts);
                }
                run.clear();
            };
            for &n in &ch {
                if trimmed(n) {
                    flush(&mut run, &mut passes);
                    continue;
                }
                let mut z = axis.radius[n] / tan_half;
                if z > params.max_depth {
                    z = params.max_depth;
                    stats.clamped_points += 1;
                }
                stats.deepest_mm = stats.deepest_mm.max(z);
                run.push([axis.pos[n][0], axis.pos[n][1], -z]);
            }
            if let Some(c) = ch.last().copied().and_then(corner_for).filter(|_| !run.is_empty()) {
                run.push([c[0], c[1], 0.0]);
            }
            flush(&mut run, &mut passes);
        }
        if pocketed {
            stats.deepest_mm = stats.deepest_mm.max(params.max_depth);
        }
        loops.extend(region.loops().cloned());
        stats.regions += 1;
    }
    let passes = order_passes(passes);
    stats.passes = passes.len();
    stats.points = passes.iter().map(|p| p.len()).sum();
    stats.cut_length_mm = passes.iter().map(|p| p.windows(2).map(|w| dist([w[0][0], w[0][1]], [w[1][0], w[1][1]])).sum::<f64>()).sum();
    stats.clearing_passes = clearing_passes.len();
    stats.clearing_length_mm = clearing_passes.iter().map(|p| p.windows(2).map(|w| dist([w[0][0], w[0][1]], [w[1][0], w[1][1]])).sum::<f64>()).sum();
    Ok(Toolpath { passes, clearing: clearing_passes, loops, stats })
}

/// The region's outline points where it turns sharply (inside angle under 170 degrees) with the
/// region inside the turn: corners a V-bit's centre line runs into.
fn sharp_corners(region: &Region) -> Vec<P2> {
    let mut out = Vec::new();
    for l in region.loops() {
        let n = l.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let (a, b, c) = (l[(i + n - 1) % n], l[i], l[(i + 1) % n]);
            let (la, lc) = (dist(a, b), dist(c, b));
            if la < 1e-9 || lc < 1e-9 {
                continue;
            }
            let e1 = [(a[0] - b[0]) / la, (a[1] - b[1]) / la];
            let e2 = [(c[0] - b[0]) / lc, (c[1] - b[1]) / lc];
            let cos = (e1[0] * e2[0] + e1[1] * e2[1]).clamp(-1.0, 1.0);
            if cos.acos().to_degrees() >= 170.0 {
                continue;
            }
            let u = [e1[0] + e2[0], e1[1] + e2[1]];
            let lu = u[0].hypot(u[1]);
            if lu < 1e-9 {
                continue;
            }
            let probe = [b[0] + u[0] / lu * 1e-4, b[1] + u[1] / lu * 1e-4];
            if region.contains(probe) {
                out.push(b);
            }
        }
    }
    out
}

/// Depth change between clearing layers.
fn layer_step(p: &Params) -> f64 {
    if p.stepdown > 0.0 { p.max_depth / (p.max_depth / p.stepdown).ceil().max(1.0) } else { p.max_depth }
}

/// The moves that cut one closed clearing loop (all points at depth z): feed
/// down to the depth the layer above left, ramp down along the loop at the ramp
/// angle (lapping as often as needed), then one full lap at depth so the ramp's
/// shallow section is cut too. Returns the start point and the moves after it.
pub fn ramp_loop(pass: &[[f64; 3]], p: &Params) -> ([f64; 3], Vec<[f64; 3]>) {
    let z = pass[0][2];
    let start_z = (z + layer_step(p)).min(0.0);
    // Ring of distinct points (the pass repeats its first point at the end).
    let mut ring: Vec<[f64; 3]> = pass.to_vec();
    if ring.len() > 1 && (ring[0][0] - ring[ring.len() - 1][0]).hypot(ring[0][1] - ring[ring.len() - 1][1]) < 1e-9 {
        ring.pop();
    }
    let n = ring.len();
    let perimeter: f64 = (0..n).map(|i| (ring[(i + 1) % n][0] - ring[i][0]).hypot(ring[(i + 1) % n][1] - ring[i][1])).sum();
    if p.ramp_angle_deg <= 0.0 || n < 2 || perimeter < 1e-6 || start_z - z < 1e-9 {
        // Plunge: start at depth and go once around.
        let mut moves: Vec<[f64; 3]> = ring[1..].to_vec();
        moves.push(ring[0]);
        return ([ring[0][0], ring[0][1], z], moves);
    }
    let slope = p.ramp_angle_deg.to_radians().tan();
    let mut moves = Vec::new();
    let mut cur = [ring[0][0], ring[0][1], start_z];
    let mut i = 0; // cur lies on segment i -> i+1 (or at vertex i)
    // Ramp.
    loop {
        let next = ring[(i + 1) % n];
        let seg = (next[0] - cur[0]).hypot(next[1] - cur[1]);
        let z_at_next = cur[2] - seg * slope;
        if z_at_next <= z {
            // Depth is reached part-way along this segment.
            let t = if seg > 0.0 { (cur[2] - z) / slope / seg } else { 0.0 };
            cur = [cur[0] + (next[0] - cur[0]) * t, cur[1] + (next[1] - cur[1]) * t, z];
            moves.push(cur);
            break;
        }
        cur = [next[0], next[1], z_at_next];
        moves.push(cur);
        i = (i + 1) % n;
    }
    // One full lap at depth, back to where the ramp ended.
    let end = cur;
    for k in 1..=n {
        let v = ring[(i + k) % n];
        moves.push([v[0], v[1], z]);
    }
    moves.push(end);
    ([ring[0][0], ring[0][1], start_z], moves)
}

pub fn parse_sketch(json: &str) -> Result<Sketch, Error> {
    serde_json::from_str(json).map_err(|e| Error(format!("sketch JSON: {e}")))
}
