//! Whether a Profile's tab has enough to hold on to: a tab can be whole and still join the part to a
//! strip of material that the cuts either side leave next to nothing of, as in a slot a little wider
//! than two cutters, or join it to an arm as thin.
//!
//! What is left standing below the tabs' tops is all the material the cutter's centre keeps its
//! radius from. A strip of it `width` wide is a way for a disc that big. So a tab holds when a disc
//! half as wide as the tab is long can be moved from the part to the waste through it, clear of
//! every cut.
//!
//! That is found in two steps, neither of which looks into the open: parts and sheets are large.
//! [`Rooms`] are the separate pieces of material the disc fits in with every tab cut through, from a
//! triangulation of the cuts alone. Then a small grid around each tab finds which rooms the disc gets
//! to through it.

use crate::{P2, dist, point_in_loop, signed_area};
use spade::{DelaunayTriangulation, Point2, PositionInTriangulation, Triangulation};
use std::collections::{HashMap, HashSet, VecDeque};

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

/// A tab: the loop it is on, and its middle line from one end of it to the other.
pub(crate) type Line = (usize, Vec<P2>);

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

/// The rooms the disc gets to on the inside and on the outside of a tab's loop, for one stretch of
/// the tab it can cross at.
type Way = [Vec<usize>; 2];

pub(crate) struct Material<'a> {
    loops: Vec<Loop<'a>>,
    boxes: Vec<[f64; 4]>,
    ccw: Vec<bool>,
    pieces: Vec<Piece>,
    /// Around the tabs, the pieces within `reach` of anywhere in each square, `square` wide.
    near: HashMap<Cell, Vec<u32>>,
    square: f64,
    /// Coarse, then fine. The coarse one only ever finds a way there is, and most tabs have a wide
    /// one: the fine one is for the rest.
    grids: [Grid; 2],
    rooms: Rooms,
}

struct Grid {
    step: f64,
    /// How far the disc keeps its middle from the cutter's.
    reach: f64,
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
        let fine = (half / 12.0).clamp(0.05, 0.2);
        // On the fine one a strip just wide enough must not be missed for falling between the lines.
        let grids = [Grid { step: (half / 2.0).clamp(0.1, 1.0), reach }, Grid { step: fine, reach: reach - (fine / 2.0).min(half / 2.0) }];
        // A curve is followed more loosely where the cuts are very long, as [`Rooms`] has it too.
        let length: f64 = loops.iter().map(|l| l.ring).chain(down.iter().map(|d| d.0)).map(crate::ops::ring_length).sum();
        let off = 0.01 * (length / 30_000.0).clamp(1.0, 5.0);
        let mut pieces = Vec::new();
        for (i, l) in loops.iter().enumerate() {
            cut_up(l.ring, &l.held, Some(i), off, &mut pieces);
        }
        for (ring, held) in &down {
            cut_up(ring, held, None, off, &mut pieces);
        }
        // Looked at every half reach, a place within reach of a piece, or a step of the grid from
        // one, is within a square's width of one of those points: in its square or one beside it.
        let square = 1.25 * reach + 1.5 * grids[0].step;
        let squares = |p: &Piece| {
            let n = (2.0 * dist(p.a, p.b) / reach).ceil().max(1.0);
            let (a, b) = (p.a, p.b);
            let mut on: Vec<Cell> = (0..=n as usize).map(|k| cell(between(a, b, k as f64 / n), square)).collect();
            on.dedup();
            on.into_iter().flat_map(|c| (c.0 - 1..=c.0 + 1).flat_map(move |x| (c.1 - 1..=c.1 + 1).map(move |y| (x, y))))
        };
        let mut near: HashMap<Cell, Vec<u32>> = pieces.iter().filter(|p| p.held).flat_map(squares).map(|c| (c, Vec::new())).collect();
        for (i, p) in pieces.iter().enumerate() {
            for c in squares(p) {
                if let Some(v) = near.get_mut(&c).filter(|v| v.last() != Some(&(i as u32))) {
                    v.push(i as u32);
                }
            }
        }
        let rooms = Rooms::between(&pieces, grids[1].reach);
        let boxes = loops.iter().map(|l| bbox(l.ring)).collect();
        let ccw = loops.iter().map(|l| signed_area(l.ring) > 0.0).collect();
        Material { loops, boxes, ccw, pieces, near, square, grids, rooms }
    }

    /// Whether each of all the tabs on the cut holds: the disc can go through it from one side of its
    /// loop to the other, on to the sheet or a part that is held to it on the outside, and the tabs
    /// on the loop hold more between them than a lobe of what is inside it.
    pub fn holds(&self, tabs: &[Line]) -> Vec<bool> {
        let mut ways: Vec<Vec<Way>> = tabs.iter().map(|t| self.ways(&self.grids[0], t)).collect();
        let coarse = self.judge(tabs, &ways);
        if coarse.iter().all(|&h| h) {
            return coarse;
        }
        for (i, t) in tabs.iter().enumerate().filter(|(i, _)| !coarse[*i]) {
            ways[i].extend(self.ways(&self.grids[1], t));
        }
        self.judge(tabs, &ways)
    }

    fn judge(&self, tabs: &[Line], ways: &[Vec<Way>]) -> Vec<bool> {
        let joined = |but: Option<usize>| {
            let mut all = Sets::new(self.rooms.widest.len());
            for (_, ways) in tabs.iter().zip(ways).filter(|(t, _)| Some(t.0) != but) {
                for [inside, outside] in ways {
                    // The disc has to get through, not only to both ends of one side.
                    if let (Some(&first), false) = (inside.first(), outside.is_empty()) {
                        inside.iter().chain(outside).for_each(|&r| all.join(first, r));
                    }
                }
            }
            all
        };
        let mut all = joined(None);
        // Whether a room is in a shape held to the sheet, by whichever tabs.
        let parts: Vec<usize> = (0..self.loops.len()).filter(|&o| self.loops[o].sheet_outside).collect();
        let in_loop = |r: usize, o: usize| {
            r != SHEET && in_box(self.rooms.widest[r].1, self.boxes[o]) && point_in_loop(self.rooms.widest[r].1, self.loops[o].ring)
        };
        let held: Vec<bool> = (0..self.rooms.widest.len()).map(|r| all.same(r, SHEET)).collect();
        let mut on: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, t) in tabs.iter().enumerate() {
            on.entry(t.0).or_default().push(i);
        }
        let mut out = vec![false; tabs.len()];
        for (own, on) in on {
            let to_sheet = self.sheet_beyond(own);
            // The rooms got to without going back through this loop, worked out if needed.
            let mut others: Option<Sets> = None;
            let mut good = |[inside, outside]: &Way| {
                if inside.is_empty() || outside.is_empty() {
                    return false;
                }
                if !to_sheet || outside.contains(&SHEET) {
                    return true;
                }
                let others = others.get_or_insert_with(|| joined(Some(own)));
                outside.iter().any(|&first| {
                    others.same(first, SHEET)
                        || (0..held.len()).any(|r| held[r] && others.same(first, r) && parts.iter().any(|&o| o != own && in_loop(r, o)))
                })
            };
            let mut body = self.widest_inside(own);
            for &i in &on {
                for way in ways[i].iter().filter(|w| good(w)) {
                    out[i] = true;
                    body.retain(|r| !way[0].contains(r));
                }
            }
            if !body.is_empty() {
                on.iter().for_each(|&i| out[i] = false);
            }
        }
        out
    }

    /// The room with the widest material inside loop `own` and outside the loops in it; more than one
    /// where they are as wide, as in a shape with two like halves.
    fn widest_inside(&self, own: usize) -> Vec<usize> {
        let within: Vec<usize> = (0..self.loops.len()).filter(|&o| self.within(o, own)).collect();
        let is_in = |q: P2, o: usize| in_box(q, self.boxes[o]) && point_in_loop(q, self.loops[o].ring);
        let inside = |&r: &usize| {
            let q = self.rooms.widest[r].1;
            r != SHEET && is_in(q, own) && !within.iter().any(|&o| is_in(q, o))
        };
        let rooms: Vec<usize> = (0..self.rooms.widest.len()).filter(inside).collect();
        let size = |r: usize| self.rooms.widest[r].0;
        let most = rooms.iter().map(|&r| size(r)).fold(0.0, f64::max);
        rooms.into_iter().filter(|&r| size(r) >= 0.998 * most).collect()
    }

    /// Where the disc gets through a tab, for each stretch of its middle line it can cross at.
    fn ways(&self, g: &Grid, (own, along): &Line) -> Vec<Way> {
        let clear: Vec<bool> = along.iter().map(|&q| self.clear(g, q)).collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < along.len() {
            let from = i;
            while i < along.len() && clear[i] {
                i += 1;
            }
            if i > from {
                out.push([true, false].map(|inside| {
                    let starts: Vec<Cell> = (from..i).flat_map(|k| self.either_side(g, *own, along, k, inside)).collect();
                    self.leads_to(g, &starts, *own, !inside && self.sheet_beyond(*own))
                }));
            }
            i += 1;
        }
        out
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

    /// The rooms the disc gets to from `starts`, beside a tab on loop `own`, staying on that side of
    /// the loop, and with `through` going on through other loops' tabs. It stops where it is in a
    /// room, so it never goes further than the tabs' own surroundings.
    fn leads_to(&self, g: &Grid, starts: &[Cell], own: usize, through: bool) -> Vec<usize> {
        let mut seen: HashSet<Cell> = starts.iter().copied().collect();
        let mut next: VecDeque<Cell> = seen.iter().copied().collect();
        let mut out = Vec::new();
        while let Some(c) = next.pop_front() {
            let q = g.at(c);
            if self.roomy(g, q) {
                if let Some(r) = self.rooms.at(q).filter(|r| !out.contains(r)) {
                    out.push(r);
                }
                continue;
            }
            for d in neighbours(c) {
                let to = g.at(d);
                if !seen.contains(&d) && self.clear(g, to) && self.crosses(q, to).all(|l| through && l != own) {
                    seen.insert(d);
                    next.push_back(d);
                }
            }
        }
        out
    }
}

/// The room around all the cuts.
const SHEET: usize = 0;

/// The separate pieces of material a disc fits in, clear of every cut and every tab.
///
/// In a Delaunay triangulation of points along the cuts, a triangle whose corners' circle is bigger
/// than the disc has a place for it, and the disc goes from one such triangle to the next between
/// the two points they share unless those are too near each other. So this takes as long as the cuts
/// are, however large what they enclose.
struct Rooms {
    triangles: DelaunayTriangulation<Point2<f64>>,
    /// The room each triangle is in, by its number; none where the disc does not fit.
    of: Vec<u32>,
    /// How far from the cuts, and where, each room is widest. The sheet has no such place.
    widest: Vec<(f64, P2)>,
}

const NO_ROOM: u32 = u32::MAX;

impl Rooms {
    fn between(pieces: &[Piece], reach: f64) -> Rooms {
        // Between two points this far apart on a straight cut the disc could come this much nearer.
        const DIP: f64 = 0.03;
        // Fewer points on a very long cut: memory is short in the plugin.
        const MOST: f64 = 100_000.0;
        let length: f64 = pieces.iter().map(|p| dist(p.a, p.b)).sum();
        let apart = (8.0 * reach * DIP).sqrt().max(length / MOST);
        // To a millionth of a millimetre, so that points meant to be the same are.
        let whole = |v: f64| (v * 1e6).round() / 1e6;
        let points = pieces.iter().flat_map(|p| {
            let n = (dist(p.a, p.b) / apart).ceil().max(1.0) as usize;
            (0..n).map(move |k| between(p.a, p.b, k as f64 / n as f64)).chain([p.b])
        });
        let mut points: Vec<[i64; 2]> = points.map(|q| q.map(|v| (v * 1e6).round() as i64)).collect();
        points.sort_unstable();
        points.dedup();
        let points = points.into_iter().map(|q| Point2::new(whole(q[0] as f64 / 1e6), whole(q[1] as f64 / 1e6))).collect();
        // A place found clear on a grid must be in a room here, whatever the rounding.
        let reach = reach - 1e-4;
        let triangles = DelaunayTriangulation::<Point2<f64>>::bulk_load(points).unwrap_or_default();
        let fits = reach * reach;
        let mut sets = Sets::new(triangles.num_all_faces());
        let mut size = vec![f64::INFINITY; triangles.num_all_faces()];
        for f in triangles.inner_faces() {
            size[f.fix().index()] = f.circumcircle().1;
        }
        for e in triangles.undirected_edges() {
            let e = e.as_directed();
            let faces = [e.face(), e.rev().face()].map(|f| f.fix().index());
            if faces.iter().any(|&f| size[f] <= fits) {
                continue;
            }
            // The nearest the disc passes its two points is in the middle between them, unless a
            // third is nearer: then the triangle with that one is as wide as it gets.
            let [a, b] = e.positions();
            let blocked = (a.x - b.x).powi(2) + (a.y - b.y).powi(2) <= 4.0 * fits
                && [e, e.rev()].into_iter().filter_map(|e| e.opposite_vertex()).all(|o| {
                    let o = o.position();
                    (a.x - o.x) * (b.x - o.x) + (a.y - o.y) * (b.y - o.y) >= 0.0
                });
            if !blocked {
                sets.join(faces[0], faces[1]);
            }
        }
        let outer = triangles.outer_face().fix().index();
        let mut number: HashMap<usize, u32> = HashMap::from([(sets.find(outer), SHEET as u32)]);
        let mut of = vec![NO_ROOM; size.len()];
        of[outer] = SHEET as u32;
        let mut widest = vec![(f64::INFINITY, [0.0; 2])];
        for f in triangles.inner_faces() {
            let i = f.fix().index();
            if size[i] <= fits {
                continue;
            }
            let room = *number.entry(sets.find(i)).or_insert(widest.len() as u32);
            of[i] = room;
            if room as usize == widest.len() {
                widest.push((0.0, [0.0; 2]));
            }
            if size[i] > widest[room as usize].0 {
                let c = f.circumcenter();
                widest[room as usize] = (size[i], [c.x, c.y]);
            }
        }
        Rooms { triangles, of, widest }
    }

    /// The room `q` is in, where the disc is clear of every cut and tab.
    fn at(&self, q: P2) -> Option<usize> {
        use PositionInTriangulation::{NoTriangulation, OnEdge, OnFace, OnVertex, OutsideOfConvexHull};
        let room = |i: usize| (self.of[i] != NO_ROOM).then_some(self.of[i] as usize);
        match self.triangles.locate(Point2::new(q[0], q[1])) {
            OnFace(f) => room(f.index()),
            OnEdge(e) => {
                let e = self.triangles.directed_edge(e);
                room(e.face().fix().index()).or(room(e.rev().face().fix().index()))
            }
            OutsideOfConvexHull(_) => Some(SHEET),
            OnVertex(_) | NoTriangulation => None,
        }
    }
}

/// Things joined into sets, by number.
struct Sets(Vec<u32>);

impl Sets {
    fn new(n: usize) -> Sets {
        Sets((0..n as u32).collect())
    }
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] as usize != i {
            self.0[i] = self.0[self.0[i] as usize];
            i = self.0[i] as usize;
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b) as u32;
    }
    fn same(&mut self, a: usize, b: usize) -> bool {
        self.find(a) == self.find(b)
    }
}

/// `ring` in pieces, each held up all along or not at all.
fn cut_up(ring: &[P2], held: &[(f64, f64)], of: Option<usize>, off: f64, out: &mut Vec<Piece>) {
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
    let first = out.len();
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
    straighten(out, first, off);
}

/// The short pieces of curves from the `first` on, joined into longer ones no more than `off` from
/// them: a loop follows a curve far more finely than is needed here.
fn straighten(pieces: &mut Vec<Piece>, first: usize, off: f64) {
    let (mut from, mut to) = (first, first);
    while from < pieces.len() {
        let one = |k: usize| Piece { a: pieces[from].a, b: pieces[k].b, held: pieces[from].held, of: pieces[from].of };
        let mut last = from;
        while last + 1 < pieces.len() && last - from < 64 && pieces[last + 1].held == pieces[from].held {
            let longer = one(last + 1);
            if !(from..=last).all(|k| to_piece(pieces[k].b, &longer) <= off) {
                break;
            }
            last += 1;
        }
        pieces[to] = one(last);
        (from, to) = (last + 1, to + 1);
    }
    pieces.truncate(to);
}

fn between(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn in_box(q: P2, b: [f64; 4]) -> bool {
    q[0] > b[0] && q[1] > b[1] && q[0] < b[2] && q[1] < b[3]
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
