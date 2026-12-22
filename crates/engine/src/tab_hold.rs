//! Whether a Profile's tab has enough to hold on to: a tab can be whole and still join the part to a
//! strip of material that the cuts either side leave next to nothing of, as in a slot a little wider
//! than two cutters, or join it to an arm as thin.
//!
//! What is left standing below the tabs' tops is all the material the cutter's centre keeps its
//! radius from. A strip of it `width` wide is a way for a disc that big. So a tab holds when a disc
//! half as wide as the tab is long can be moved from the part to the waste through it, clear of
//! every cut. That is tried on a grid, a coarse one first, around each tab.

use crate::{P2, dist, point_in_loop, signed_area};
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

/// One loop of the finished cut.
pub(crate) struct Loop<'a> {
    pub ring: &'a [P2],
    /// The stretches held up on it, as distances along it on whichever lap.
    pub held: Vec<(f64, f64)>,
    /// The sheet the parts are cut from is outside it: not so where the inside is what is cut out.
    pub sheet_outside: bool,
}

/// A loop of the passes before the final one, and the stretches held up on it.
pub(crate) type Down<'a> = (&'a [P2], Vec<(f64, f64)>);

/// A grid place.
type Cell = (i32, i32);

/// A stretch of the cut, straight.
struct Piece {
    a: P2,
    b: P2,
    /// Held up for a tab.
    held: bool,
    /// The loop of the finished cut it is on; None on the passes before the final one.
    of: Option<usize>,
}

/// What a place on the sheet's side of a loop is known to join.
#[derive(Clone, Copy, PartialEq)]
enum Joins {
    /// The sheet around all the cuts.
    Sheet,
    /// Nothing more, when looked at from this loop.
    Nothing(usize),
}

pub(crate) struct Material<'a> {
    loops: Vec<Loop<'a>>,
    boxes: Vec<[f64; 4]>,
    ccw: Vec<bool>,
    pieces: Vec<Piece>,
    /// The pieces within `reach` of anywhere in each square, `square` wide.
    near: HashMap<Cell, Vec<u32>>,
    square: f64,
    /// Coarse, then fine. The coarse one only ever finds a way there is, and most tabs have a wide
    /// one: the fine one is for the rest.
    grids: [Grid; 2],
    /// Around every cut, with room for the disc.
    around: [f64; 4],
}

struct Grid {
    step: f64,
    /// How far the disc keeps its middle from the cutter's.
    reach: f64,
    /// What has been found out of the places on it.
    known: HashMap<Cell, Joins>,
}

impl Grid {
    fn cell(&self, q: P2) -> Cell {
        cell(q, self.step)
    }
    fn at(&self, c: Cell) -> P2 {
        [f64::from(c.0) * self.step, f64::from(c.1) * self.step]
    }
}

impl<'a> Material<'a> {
    pub fn new(loops: Vec<Loop<'a>>, down: Vec<Down>, tool_diameter: f64, tab_length: f64) -> Material<'a> {
        let half = tab_length / 4.0;
        let reach = tool_diameter / 2.0 + half;
        let grid = |step: f64, slack: f64| Grid { step, reach: reach - slack, known: HashMap::new() };
        let fine = (half / 12.0).clamp(0.05, 0.2);
        // On the fine one a strip just wide enough must not be missed for falling between the lines.
        let grids = [grid((half / 2.0).clamp(0.1, 1.0), 0.0), grid(fine, (fine / 2.0).min(half / 2.0))];
        let mut pieces = Vec::new();
        for (i, l) in loops.iter().enumerate() {
            cut_up(l.ring, &l.held, Some(i), &mut pieces);
        }
        for (ring, held) in &down {
            cut_up(ring, held, None, &mut pieces);
        }
        let square = 1.25 * reach;
        let mut near: HashMap<Cell, Vec<u32>> = HashMap::new();
        for (i, p) in pieces.iter().enumerate() {
            // Looked at every half reach, a place within reach of the piece is within a square's
            // width of one of those points, and so in its square or one beside it.
            let n = (2.0 * dist(p.a, p.b) / reach).ceil().max(1.0);
            let mut last = None;
            for k in 0..=n as usize {
                let c = cell(between(p.a, p.b, k as f64 / n), square);
                if last.replace(c) == Some(c) {
                    continue;
                }
                for x in c.0 - 1..=c.0 + 1 {
                    for y in c.1 - 1..=c.1 + 1 {
                        let v = near.entry((x, y)).or_default();
                        if v.last() != Some(&(i as u32)) {
                            v.push(i as u32);
                        }
                    }
                }
            }
        }
        let boxes: Vec<[f64; 4]> = loops.iter().map(|l| bbox(l.ring)).collect();
        let all =
            boxes.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, l| [b[0].min(l[0]), b[1].min(l[1]), b[2].max(l[2]), b[3].max(l[3])]);
        // The passes before the final one run less than a cutter's radius further out.
        let room = reach + tool_diameter / 2.0;
        let around = [all[0] - room, all[1] - room, all[2] + room, all[3] + room];
        let ccw = loops.iter().map(|l| signed_area(l.ring) > 0.0).collect();
        Material { loops, boxes, ccw, pieces, near, square, grids, around }
    }

    /// Whether the disc can go from one side of loop `own` to the other through the tab that is
    /// `along` its middle line, and on to material it fits in on both.
    pub fn holds(&mut self, own: usize, along: &[P2]) -> bool {
        (0..self.grids.len()).any(|g| self.holds_on(g, own, along))
    }

    fn holds_on(&mut self, g: usize, own: usize, along: &[P2]) -> bool {
        // Each stretch of the middle line the disc can cross at.
        let clear: Vec<bool> = along.iter().map(|&q| self.clear(&self.grids[g], q)).collect();
        let mut i = 0;
        while i < along.len() {
            let from = i;
            while i < along.len() && clear[i] {
                i += 1;
            }
            if i > from {
                let [inside, outside] =
                    [true, false].map(|side| (from..i).flat_map(|k| self.either_side(&self.grids[g], own, along, k, side)).collect::<Vec<_>>());
                if self.fits(&self.grids[g], &inside)
                    && if self.sheet_beyond(own) { self.joins_sheet(g, own, &outside) } else { self.fits(&self.grids[g], &outside) }
                {
                    return true;
                }
            }
            i += 1;
        }
        false
    }

    /// Whether the way out of a loop leads to the sheet: not where the part itself is outside it, or
    /// it lies within another loop, with only that loop's waste around it.
    fn sheet_beyond(&self, own: usize) -> bool {
        self.loops[own].sheet_outside && !(0..self.loops.len()).any(|o| self.within(own, o))
    }

    fn within(&self, own: usize, other: usize) -> bool {
        let (a, b) = (self.boxes[own], self.boxes[other]);
        own != other && a[0] > b[0] && a[1] > b[1] && a[2] < b[2] && a[3] < b[3] && point_in_loop(self.loops[own].ring[0], self.loops[other].ring)
    }

    /// Whether the disc gets from the tab that is `along` its middle line, on the inside of loop
    /// `own`, to where the material in there is widest. A tab on a lobe with only a thin neck to
    /// the rest holds that lobe and no more.
    pub fn holds_the_body(&self, own: usize, along: &[P2]) -> bool {
        let Some(body) = self.widest_inside(own) else { return true };
        self.grids.iter().any(|g| {
            let middle = along.len() / 2;
            let outwards = (middle..along.len()).zip((0..=middle).rev()).flat_map(|(a, b)| [a, b]);
            let start = outwards.filter(|&k| self.clear(g, along[k])).map(|k| self.either_side(g, own, along, k, true)).find(|c| !c.is_empty());
            start.is_some_and(|c| self.gets_to(g, &c, body))
        })
    }

    fn gets_to(&self, g: &Grid, starts: &[Cell], to: P2) -> bool {
        let order = |c: Cell| std::cmp::Reverse(((dist(g.at(c), to) * 1000.0) as i64, c));
        let mut next: BinaryHeap<_> = starts.iter().map(|&c| order(c)).collect();
        let mut seen: HashSet<Cell> = starts.iter().copied().collect();
        while let Some(std::cmp::Reverse((_, c))) = next.pop() {
            let q = g.at(c);
            if dist(q, to) <= 1.5 * g.step {
                return true;
            }
            for d in neighbours(c) {
                let way = g.at(d);
                if !seen.contains(&d) && self.clear(g, way) && self.crosses(q, way).next().is_none() {
                    seen.insert(d);
                    next.push(order(d));
                }
            }
        }
        false
    }

    /// The place inside loop `own`, and outside the loops in it, that is furthest from every cut;
    /// None where the disc fits nowhere. Squares are halved where they could still hold a better one.
    fn widest_inside(&self, own: usize) -> Option<P2> {
        let b = self.boxes[own];
        let near = |p: &&Piece| p.a[0].max(p.b[0]) >= b[0] && p.a[0].min(p.b[0]) <= b[2] && p.a[1].max(p.b[1]) >= b[1] && p.a[1].min(p.b[1]) <= b[3];
        let pieces: Vec<&Piece> = self.pieces.iter().filter(near).collect();
        let within: Vec<&[P2]> = (0..self.loops.len()).filter(|&o| self.within(o, own)).map(|o| self.loops[o].ring).collect();
        // Less than nothing where it is not in there.
        let room = |q: P2| {
            let d = pieces.iter().map(|p| to_piece(q, p)).fold(f64::MAX, f64::min);
            if point_in_loop(q, self.loops[own].ring) && !within.iter().any(|l| point_in_loop(q, l)) { d } else { -d }
        };
        let least = self.grids[0].reach;
        let half = (b[2] - b[0]).max(b[3] - b[1]) / 2.0;
        let start = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        let mut best = (room(start), start);
        let mut squares = vec![(best.0, start, half)];
        while let Some((d, c, half)) = squares.pop() {
            // The most any place in the square can have; a little more is not worth finding.
            if d + half * std::f64::consts::SQRT_2 <= best.0.max(least) + 0.1 * least.max(best.0) {
                continue;
            }
            let h = half / 2.0;
            let mut four = [[-h, -h], [h, -h], [-h, h], [h, h]].map(|o| [c[0] + o[0], c[1] + o[1]]).map(|q| (room(q), q, h));
            four.sort_by(|x, y| x.0.total_cmp(&y.0));
            for f in four {
                if f.0 > best.0 {
                    best = (f.0, f.1);
                }
                squares.push(f);
            }
        }
        (best.0 >= least).then_some(best.1)
    }

    /// The grid places just off the middle line of a tab on loop `own` at its `k`th point, on the
    /// loop's inside or outside.
    fn either_side(&self, g: &Grid, own: usize, along: &[P2], k: usize, inside: bool) -> Vec<Cell> {
        let (a, b) = (along[k.max(1) - 1], along[(k + 1).min(along.len() - 1)]);
        let l = dist(a, b).max(1e-12);
        let way = if inside == self.ccw[own] { g.step } else { -g.step };
        let q = [along[k][0] - (b[1] - a[1]) / l * way, along[k][1] + (b[0] - a[0]) / l * way];
        self.beside(g, q, own, inside)
    }

    /// The grid places round `q`, just off loop `own`, that are on the side of it asked for and clear.
    fn beside(&self, g: &Grid, q: P2, own: usize, inside: bool) -> Vec<Cell> {
        let c = g.cell(q);
        let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|d| (c.0 + d.0, c.1 + d.1));
        let kept = |&c: &Cell| self.clear(g, g.at(c)) && !self.crosses(q, g.at(c)).any(|l| l == own);
        // In a tight bend even the place just off the line can be across it.
        if self.side(q, own) != inside {
            return Vec::new();
        }
        four.into_iter().filter(kept).collect()
    }

    /// Whether `q`, next to the held stretch of loop `own`, is inside the loop: which side of its
    /// nearest piece it is on.
    fn side(&self, q: P2, own: usize) -> bool {
        let of = self.around(q).filter(|p| p.of == Some(own));
        let Some((p, d)) = of.map(|p| (p, to_piece(q, p))).min_by(|x, y| x.1.total_cmp(&y.1)) else { return false };
        // At a corner two pieces are as near: the one it is squarest to tells.
        let turn = |p: &Piece| (p.b[0] - p.a[0]) * (q[1] - p.a[1]) - (p.b[1] - p.a[1]) * (q[0] - p.a[0]);
        let square = |p: &Piece| turn(p).abs() / dist(p.a, p.b).max(1e-12);
        let best = self.around(q).filter(|o| o.of == Some(own) && to_piece(q, o) < d + 1e-9).max_by(|x, y| square(x).total_cmp(&square(y)));
        (turn(best.unwrap_or(p)) > 0.0) == self.ccw[own]
    }

    fn around(&self, q: P2) -> impl Iterator<Item = &Piece> {
        self.near.get(&cell(q, self.square)).into_iter().flatten().map(|&i| &self.pieces[i as usize])
    }

    /// Whether the disc is clear of every cut there.
    fn clear(&self, g: &Grid, q: P2) -> bool {
        self.around(q).all(|p| p.held || to_piece(q, p) >= g.reach)
    }

    /// Whether it would be if no tab were left: in material of some size, not in a tab.
    fn roomy(&self, g: &Grid, q: P2) -> bool {
        self.around(q).all(|p| to_piece(q, p) >= g.reach)
    }

    /// The loops whose tabs the way from `a` to `b` goes over the middle of.
    fn crosses(&self, a: P2, b: P2) -> impl Iterator<Item = usize> {
        self.around(a).filter(move |p| p.held && p.of.is_some() && cross(a, b, p.a, p.b)).filter_map(|p| p.of)
    }

    /// Whether the disc gets from one of `starts` to material it fits in, on the same side of every
    /// loop. The cuts are near all the way, so there is never far to look.
    fn fits(&self, g: &Grid, starts: &[Cell]) -> bool {
        let mut seen: HashSet<Cell> = starts.iter().copied().collect();
        let mut next: VecDeque<Cell> = starts.iter().copied().collect();
        while let Some(c) = next.pop_front() {
            let q = g.at(c);
            if self.roomy(g, q) {
                return true;
            }
            for d in neighbours(c) {
                let to = g.at(d);
                if !seen.contains(&d) && self.clear(g, to) && self.crosses(q, to).next().is_none() {
                    seen.insert(d);
                    next.push_back(d);
                }
            }
        }
        false
    }

    /// Whether the disc gets from one of `starts`, outside loop `own`, to the sheet around all the
    /// cuts, or through another shape's tab to that shape.
    fn joins_sheet(&mut self, on: usize, own: usize, starts: &[Cell]) -> bool {
        let g = &self.grids[on];
        // Where cuts overlap or share an edge, the tab may be on another shape already.
        let into = |&c: &Cell| {
            let q = g.at(c);
            (0..self.loops.len()).any(|o| {
                let b = self.boxes[o];
                o != own && q[0] > b[0] && q[1] > b[1] && q[0] < b[2] && q[1] < b[3] && point_in_loop(q, self.loops[o].ring)
            })
        };
        if starts.first().is_some_and(into) {
            return true;
        }
        // Nearest the way out first.
        let [x0, y0, x1, y1] = self.around;
        let out = |q: P2| (q[0] - x0).min(q[1] - y0).min(x1 - q[0]).min(y1 - q[1]);
        let order = |c: Cell, q: P2| std::cmp::Reverse(((out(q) * 1000.0) as i64, c));
        let mut next: BinaryHeap<_> = starts.iter().map(|&c| order(c, g.at(c))).collect();
        let mut seen: HashSet<Cell> = starts.iter().copied().collect();
        let mut found = None;
        'search: while let Some(std::cmp::Reverse((_, c))) = next.pop() {
            let q = g.at(c);
            match g.known.get(&c) {
                Some(Joins::Sheet) => found = Some(true),
                Some(&Joins::Nothing(o)) if o == own => return false,
                _ if out(q) <= 0.0 => found = Some(true),
                _ => {}
            }
            if found.is_some() {
                break;
            }
            for d in neighbours(c) {
                let to = g.at(d);
                if seen.contains(&d) || !self.clear(g, to) {
                    continue;
                }
                let (mut back, mut other) = (false, false);
                for l in self.crosses(q, to) {
                    (back, other) = (back || l == own, other || l != own);
                }
                if other && !back {
                    // Not the sheet for the other shape's own tabs: nothing to remember.
                    found = Some(false);
                    break 'search;
                }
                if !back {
                    seen.insert(d);
                    next.push(order(d, to));
                }
            }
        }
        match found {
            Some(true) => self.grids[on].known.extend(seen.into_iter().map(|c| (c, Joins::Sheet))),
            None => self.grids[on].known.extend(seen.into_iter().map(|c| (c, Joins::Nothing(own)))),
            Some(false) => {}
        }
        found.is_some()
    }
}

/// `ring` in pieces, each held up all along or not at all.
fn cut_up(ring: &[P2], held: &[(f64, f64)], of: Option<usize>, out: &mut Vec<Piece>) {
    let n = ring.len();
    let length: f64 = (0..n).map(|i| dist(ring[i], ring[(i + 1) % n])).sum();
    if !(length > 0.0) {
        return;
    }
    // On the first lap, in two where one runs over the loop's first point.
    let mut on: Vec<(f64, f64)> = Vec::new();
    for &(a, b) in held {
        let from = a.rem_euclid(length);
        let to = from + (b - a).min(length);
        on.push((from, to.min(length)));
        if to > length {
            on.push((0.0, to - length));
        }
    }
    on.sort_by(|x, y| x.0.total_cmp(&y.0));
    // Those that overlap as one, so that both ends come in order.
    let mut joined: Vec<(f64, f64)> = Vec::new();
    for (a, b) in on {
        match joined.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => joined.push((a, b)),
        }
    }
    let (mut s, mut next) = (0.0, 0);
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        let l = dist(a, b);
        if l == 0.0 {
            continue;
        }
        while next < joined.len() && joined[next].1 <= s {
            next += 1;
        }
        let mut ends = vec![s];
        ends.extend(joined[next..].iter().take_while(|h| h.0 < s + l).flat_map(|h| [h.0, h.1]).filter(|&e| e > s && e < s + l));
        ends.push(s + l);
        for w in ends.windows(2) {
            let middle = (w[0] + w[1]) / 2.0;
            let held = joined[next..].iter().take_while(|h| h.0 < s + l).any(|h| h.0 <= middle && middle <= h.1);
            out.push(Piece { a: between(a, b, (w[0] - s) / l), b: between(a, b, (w[1] - s) / l), held, of });
        }
        s += l;
    }
}

fn between(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn cell(q: P2, size: f64) -> Cell {
    ((q[0] / size).floor() as i32, (q[1] / size).floor() as i32)
}

fn neighbours(c: Cell) -> [Cell; 8] {
    [(1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, 1), (-1, -1), (1, -1)].map(|d| (c.0 + d.0, c.1 + d.1))
}

fn to_piece(q: P2, p: &Piece) -> f64 {
    let (u, v) = ([p.b[0] - p.a[0], p.b[1] - p.a[1]], [q[0] - p.a[0], q[1] - p.a[1]]);
    let t = ((u[0] * v[0] + u[1] * v[1]) / (u[0] * u[0] + u[1] * u[1]).max(1e-18)).clamp(0.0, 1.0);
    ((v[0] - u[0] * t).powi(2) + (v[1] - u[1] * t).powi(2)).sqrt()
}

/// Whether going from `a` to `b` changes sides of the piece from `c` to `d`. On it counts as its
/// left, and its ends as on it, so that no way through a loop slips between two pieces.
fn cross(a: P2, b: P2, c: P2, d: P2) -> bool {
    let left = |p: P2, q: P2, r: P2| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    (left(c, d, a) >= 0.0) != (left(c, d, b) >= 0.0) && {
        let (x, y) = (left(a, b, c), left(a, b, d));
        x.min(y) <= 0.0 && x.max(y) >= 0.0
    }
}

fn bbox(l: &[P2]) -> [f64; 4] {
    l.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, q| [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])])
}
