//! Holding tabs placed one by one on a Profile: where a line drawn across the parts crosses their
//! outlines, and where on the cut each placed tab goes.
//!
//! A placed tab is kept as a point on the shape's outline, in the sketch's coordinates. The cutter
//! runs beside the outline, so its tab is made where the cut passes that point: straight out from
//! the outline by the cutter's compensation, whatever tool, side or allowance is set later.

use crate::tab_hold::{Down, Line, Loop, Material};
use crate::track::Track;
use crate::{P2, Region, dist, signed_area};
use std::collections::BTreeSet;

/// A placed tab this far from every outline is no longer on one, mm. Curves are followed in short
/// chords, so a point on one can be a little off them.
pub const ON_OUTLINE: f64 = 0.02;
/// Within this of the drawn line a point counts as on it, mm.
const ON_LINE: f64 = 1e-6;
/// An end of the drawn line this near an outline reaches it, mm.
const REACHES: f64 = 1e-3;

/// Where a drawn line crosses outlines.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Crossings {
    /// The crossings, on the outlines, in order along the line. No two at the same place.
    pub points: Vec<P2>,
    /// Stretches of outline the line runs along instead of crossing: no tab is placed there.
    pub along: usize,
}

/// Every place where the line from `a` to `b` crosses an outline of `regions`, holes included.
/// It must pass from one side of the outline to the other, or end on it: touching a curve or a
/// corner is no crossing, and passing through a corner is one.
pub fn crossings(regions: &[Region], a: P2, b: P2) -> Crossings {
    let len = dist(a, b);
    let mut out = Crossings::default();
    if !(len > REACHES) {
        return out;
    }
    let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
    let mut found: Vec<(f64, P2)> = Vec::new();
    for ring in regions.iter().flat_map(Region::loops) {
        let n = ring.len();
        // Each point's distance along the line and to its left; on the line is exactly 0.
        let at: Vec<(f64, f64)> = ring
            .iter()
            .map(|q| {
                let v = [q[0] - a[0], q[1] - a[1]];
                let side = u[0] * v[1] - u[1] * v[0];
                (u[0] * v[0] + u[1] * v[1], if side.abs() < ON_LINE { 0.0 } else { side })
            })
            .collect();
        // Start off the line, so that no stretch on it is split.
        let Some(start) = (0..n).find(|&i| at[i].1 != 0.0) else { continue };
        let mut k = 0;
        while k < n {
            let (i, j) = ((start + k) % n, (start + k + 1) % n);
            let (p, q) = (at[i], at[j]);
            if q.1 != 0.0 {
                if p.1 * q.1 < 0.0 {
                    let t = p.1 / (p.1 - q.1);
                    let along = p.0 + (q.0 - p.0) * t;
                    found.push((along, [ring[i][0] + (ring[j][0] - ring[i][0]) * t, ring[i][1] + (ring[j][1] - ring[i][1]) * t]));
                }
                k += 1;
                continue;
            }
            // One or more points on the line: a crossing when the outline leaves on the other side.
            let mut last = k + 1;
            while at[(start + last + 1) % n].1 == 0.0 {
                last += 1;
            }
            let (first_on, last_on) = (at[j].0, at[(start + last) % n].0);
            let next = at[(start + last + 1) % n].1;
            if (last_on - first_on).abs() > REACHES {
                // Only where the drawn line itself runs along it.
                if first_on.max(last_on) > REACHES && first_on.min(last_on) < len - REACHES {
                    out.along += 1;
                }
            } else if p.1 * next < 0.0 {
                found.push((first_on, ring[j]));
            }
            k = last;
        }
    }
    found.retain(|(t, _)| *t >= -REACHES && *t <= len + REACHES);
    found.sort_by(|x, y| x.0.total_cmp(&y.0));
    for (_, p) in found {
        if !out.points.iter().any(|q| dist(*q, p) < ON_OUTLINE / 2.0) {
            out.points.push(p);
        }
    }
    out
}

/// The outline point nearest `q`, and how far away it is; None without shapes.
pub fn nearest_outline(regions: &[Region], q: P2) -> Option<(P2, f64)> {
    let tracks: Vec<Track> = regions.iter().flat_map(Region::loops).map(|ring| Track::new(ring)).collect();
    nearest_on(&tracks, q)
}

/// [`nearest_outline`] among outlines already measured.
pub(crate) fn nearest_on(outlines: &[Track], q: P2) -> Option<(P2, f64)> {
    let near = outlines.iter().map(|track| (track, track.nearest(q))).min_by(|x, y| x.1.1.total_cmp(&y.1.1));
    near.map(|(track, (s, d))| (track.at(s), d))
}

/// Whether `p` lies on an outline of `regions`.
pub fn on_outline(regions: &[Region], p: P2) -> bool {
    nearest_outline(regions, p).is_some_and(|(_, d)| d <= ON_OUTLINE)
}

/// How far apart two points on the same outline are along it, mm; None when no outline has both.
pub fn along_outline(regions: &[Region], p: P2, q: P2) -> Option<f64> {
    regions
        .iter()
        .flat_map(Region::loops)
        .filter_map(|ring| {
            let track = Track::new(ring);
            let ((a, da), (b, db)) = (track.nearest(p), track.nearest(q));
            (da <= ON_OUTLINE && db <= ON_OUTLINE).then(|| arc_between(a, b, track.length()))
        })
        .min_by(f64::total_cmp)
}

fn arc_between(a: f64, b: f64, perimeter: f64) -> f64 {
    let d = (a - b).rem_euclid(perimeter);
    d.min(perimeter - d)
}

/// Why a placed tab can't be cut as asked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trouble {
    /// No longer on an outline: the shapes, or which are cut, changed.
    Stale,
    /// The cutter doesn't come near it (a corner or an opening narrower than the cutter).
    OutOfReach,
    /// Its shape's cut is too short for a tab: none of it reaches full depth.
    WholeLoop,
    /// The cut runs past it again and through it: another shape's, or its own in a narrow notch.
    CutAway,
    /// The cut turns beside it and leaves less than half its length to hold by.
    Narrow,
    /// It is whole, but the material it joins on one side is thinner than half its length, as
    /// between the cuts down both sides of a slot.
    Thin,
    /// Made this far from where it was placed, the nearest the cutter comes, mm.
    Moved(f64),
    /// It joins a neighbouring tab.
    Joined,
}

/// A tab on one loop of the cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Centre {
    /// The shape, and which of its loops on the cut.
    pub shape: usize,
    pub ring: usize,
    /// The tool's centre at the middle of the tab, and the way the cut runs there.
    pub at: P2,
    pub along: P2,
}

/// Where on the cut one placed tab is made.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    /// The placed point, on the outline.
    pub at: P2,
    /// On each cut it holds: shapes sharing an edge have one each.
    pub centres: Vec<Centre>,
    pub trouble: Option<Trouble>,
}

/// The cut the tabs are placed on.
pub(crate) struct Cut<'a> {
    /// Each shape's loops, as the tool's centre follows them last.
    pub loops: &'a [Vec<&'a [P2]>],
    /// Each shape's loops of the passes before the final one; empty without a final pass.
    pub down: &'a [Vec<&'a [P2]>],
    /// The automatic tabs' centres on each of those loops.
    pub automatic: &'a [Vec<Vec<P2>>],
    /// The stretches of each `down` loop held up beside the automatic tabs, along it.
    pub beside: &'a [Vec<Vec<(f64, f64)>>],
    /// From the outline to the tool's centre, mm: away from the shape, or into it (negative).
    pub offset: f64,
    /// The stretch of cut held up for a tab, and with a ramped tab's ramps, mm.
    pub lift: f64,
    pub span: f64,
    pub tool_diameter: f64,
    /// How much nearer to its neighbours the passes before the final one run, mm.
    pub last: f64,
    /// A `down` loop further than this from a tab does not run beside it, mm.
    pub within: f64,
    /// The shapes are what is kept, and the sheet around them the waste.
    pub sheet_outside: bool,
}

/// Which way the shape's outline faces at `s` along `ring` and how far out along it a cut beside
/// the outline runs, for an offset of 1: more than 1 in a corner the cutter must stay out of.
fn facing(track: &Track, hole: bool, s: f64, outwards: bool) -> (P2, f64) {
    let (ring, l) = (track.ring, track.length());
    let at = |s: f64| track.at(s.rem_euclid(l));
    let unit = |a: P2, b: P2| {
        let d = dist(a, b).max(1e-12);
        [(b[0] - a[0]) / d, (b[1] - a[1]) / d]
    };
    let h = ON_OUTLINE.min(l / 8.0);
    let (before, after) = (unit(at(s - h), at(s)), unit(at(s), at(s + h)));
    // Away from the filled area: right of a counter-clockwise outline, left of a hole's.
    let sign = if (signed_area(ring) > 0.0) != hole { 1.0 } else { -1.0 };
    let normal = |t: P2| [t[1] * sign, -t[0] * sign];
    let (n0, n1) = (normal(before), normal(after));
    let sum = [n0[0] + n1[0], n0[1] + n1[1]];
    let m = (sum[0] * sum[0] + sum[1] * sum[1]).sqrt();
    if m < 1e-6 {
        return (n0, 1.0);
    }
    let n = [sum[0] / m, sum[1] / m];
    // Turning towards the cutter's side: a corner it can't get into, its loop meeting further out.
    let turn = before[0] * after[1] - before[1] * after[0];
    let cutter_left = (sign < 0.0) == outwards;
    let concave = if cutter_left { turn > 1e-6 } else { turn < -1e-6 };
    let reach = if concave { 1.0 / (n[0] * n0[0] + n[1] * n0[1]).max(0.2) } else { 1.0 };
    (n, reach)
}

/// How many of a Profile's automatic tabs hold by too little.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Weak {
    /// By less than half their length, where the cut turns beside them ([`Trouble::Narrow`]).
    pub narrow: usize,
    /// Cut through where the cut runs past them again ([`Trouble::CutAway`]), with less
    /// than half their length left all the way across.
    pub cut_away: usize,
    /// Whole, but joined to thinner material than that ([`Trouble::Thin`]).
    pub thin: usize,
}

/// Where each of `placed` goes on the cut of `regions`, and what is wrong with it if anything; and
/// the automatic tabs that hold by too little.
pub(crate) fn spots(regions: &[Region], placed: &[P2], cut: &Cut) -> (Vec<Spot>, Weak) {
    let outlines: Vec<Vec<Track>> = regions.iter().map(|r| r.loops().map(|ring| Track::new(ring)).collect()).collect();
    let walks: Vec<Vec<Walk>> = cut.loops.iter().map(|loops| loops.iter().map(|l| Walk::new(l)).collect()).collect();
    let down: Vec<Vec<Walk>> = cut.down.iter().map(|loops| loops.iter().map(|l| Walk::new(l)).collect()).collect();
    let mut out: Vec<Spot> = placed.iter().map(|&at| spot(&outlines, at, cut, &walks)).collect();
    // Tabs on the same loop, by where they are along it.
    let mut on: Vec<Vec<Vec<f64>>> = walks
        .iter()
        .zip(cut.automatic)
        .map(|(walks, auto)| walks.iter().zip(auto).map(|(walk, c)| c.iter().map(|&c| walk.track.nearest(c).0).collect()).collect())
        .collect();
    for s in &out {
        for c in &s.centres {
            on[c.shape][c.ring].push(walks[c.shape][c.ring].track.nearest(c.at).0);
        }
    }
    let boxes: Vec<Vec<[f64; 4]>> = cut.loops.iter().map(|loops| loops.iter().map(|l| bbox(l)).collect()).collect();
    let too_narrow = |width: f64| width < (cut.lift - cut.tool_diameter) / 2.0;
    // Whether each tab holds on to enough, as in `on`; looked into only once a tab needs it.
    let mut holds: Option<Vec<Vec<Vec<bool>>>> = None;
    let mut thin = |c: &Centre| {
        let here = walks[c.shape][c.ring].track.nearest(c.at).0;
        let tab = on[c.shape][c.ring].iter().position(|&s| s == here);
        let holds = holds.get_or_insert_with(|| hold_on(cut, &walks, &down, &on));
        tab.is_some_and(|i| !holds[c.shape][c.ring][i])
    };
    for s in out.iter_mut().filter(|s| matches!(s.trouble, None | Some(Trouble::Moved(_)))) {
        if s.centres.iter().any(|c| cut.span >= walks[c.shape][c.ring].track.length()) {
            s.trouble = Some(Trouble::WholeLoop);
        } else if s.centres.iter().any(|c| too_narrow(neck(cut, &walks, &down, &on, c, false))) {
            s.trouble = Some(Trouble::Narrow);
        } else if s.centres.iter().any(|c| cut_away(cut, &walks, &on, &boxes, c) || lost_to_own(cut, &walks, &on, s.at, c) > MOST_LOST) {
            s.trouble = Some(Trouble::CutAway);
        } else if s.centres.iter().any(&mut thin) {
            s.trouble = Some(Trouble::Thin);
        } else if s.trouble.is_none() {
            let joined = s.centres.iter().any(|c| {
                let track = &walks[c.shape][c.ring].track;
                let (here, perimeter) = (track.nearest(c.at).0, track.length());
                on[c.shape][c.ring].iter().filter(|&&o| arc_between(here, o, perimeter) < cut.span - 1e-6).count() > 1
            });
            s.trouble = joined.then_some(Trouble::Joined);
        }
    }
    let mut weak = Weak::default();
    for (shape, loops) in cut.automatic.iter().enumerate() {
        for (ring, centres) in loops.iter().enumerate() {
            for &at in centres {
                let walk = &walks[shape][ring];
                let c = Centre { shape, ring, at, along: walk.direction(walk.track.nearest(at).0) };
                if too_narrow(neck(cut, &walks, &down, &on, &c, true)) {
                    weak.narrow += 1;
                } else if too_narrow(left_across(cut, &walks, &on, &boxes, &outlines[shape], &c)) {
                    weak.cut_away += 1;
                } else if thin(&c) {
                    weak.thin += 1;
                }
            }
        }
    }
    (out, weak)
}

/// Whether each tab in `on` (by where it is along its loop) joins enough material on both sides.
fn hold_on(cut: &Cut, walks: &[Vec<Walk>], beside: &[Vec<Walk>], on: &[Vec<Vec<f64>>]) -> Vec<Vec<Vec<bool>>> {
    let loops = walks.iter().flatten().zip(on.iter().flatten()).enumerate();
    let tabs: Vec<Line> = loops.flat_map(|(own, (walk, tabs))| tabs.iter().map(move |&s| (own, middle_line(cut, walk, s)))).collect();
    let mut holds = left_standing(cut, walks, beside, on).holds(&tabs).into_iter();
    on.iter().map(|rings| rings.iter().map(|tabs| holds.by_ref().take(tabs.len()).collect()).collect()).collect()
}

/// The middle line of the tab at `here` along its loop, from one end of it to the other.
fn middle_line(cut: &Cut, walk: &Walk, here: f64) -> Vec<P2> {
    let length = cut.lift - cut.tool_diameter;
    let n = (length / 0.25).ceil().clamp(8.0, 100.0);
    (0..=n as usize).map(|k| walk.at(here + length * (k as f64 / n - 0.5))).collect()
}

/// What the whole cut leaves below the tabs' tops, with every tab in `on` (by where it is along its
/// loop). A ramped tab's ramps count as cut.
fn left_standing<'a>(cut: &Cut<'a>, walks: &[Vec<Walk>], beside: &[Vec<Walk>], on: &[Vec<Vec<f64>>]) -> Material<'a> {
    let half = cut.lift / 2.0;
    let mut loops = Vec::new();
    let mut down: Vec<Vec<Down>> =
        cut.down.iter().zip(cut.beside).map(|(rings, held)| rings.iter().zip(held).map(|(&r, h)| (r, h.clone())).collect()).collect();
    for (shape, rings) in cut.loops.iter().enumerate() {
        for (i, ring) in rings.iter().enumerate() {
            let tabs = &on[shape][i];
            loops.push(Loop { ring, held: tabs.iter().map(|s| (s - half, s + half)).collect(), sheet_outside: cut.sheet_outside });
            // The passes down lift for the placed ones, which come after the automatic ones.
            for &s in tabs.iter().skip(cut.automatic[shape][i].len()) {
                let c = walks[shape][i].at(s);
                let near = beside.get(shape).and_then(|l| l.iter().map(|w| w.track.nearest(c)).enumerate().min_by(|x, y| x.1.1.total_cmp(&y.1.1)));
                if let Some((l, (s, _))) = near.filter(|b| b.1.1 <= cut.within) {
                    down[shape][l].1.push((s - half, s + half));
                }
            }
        }
    }
    Material::new(loops, down.into_iter().flatten().collect(), cut.tool_diameter, cut.lift - cut.tool_diameter)
}

/// A closed loop to be looked up at many places: each point's distance along it.
struct Walk<'a> {
    ring: &'a [P2],
    track: Track<'a>,
    /// One more than the points: the last is the loop's length.
    along: Vec<f64>,
}

impl Walk<'_> {
    fn new(ring: &[P2]) -> Walk<'_> {
        let mut along = vec![0.0; ring.len() + 1];
        for i in 0..ring.len() {
            along[i + 1] = along[i] + dist(ring[i], ring[(i + 1) % ring.len()]);
        }
        Walk { ring, track: Track::new(ring), along }
    }
    fn length(&self) -> f64 {
        self.along[self.ring.len()]
    }
    /// The point `s` along the loop, on whichever lap.
    fn at(&self, s: f64) -> P2 {
        let s = s.rem_euclid(self.length());
        let i = self.along.partition_point(|&a| a <= s).clamp(1, self.ring.len()) - 1;
        let (a, b) = (self.ring[i], self.ring[(i + 1) % self.ring.len()]);
        let l = self.along[i + 1] - self.along[i];
        let t = if l > 0.0 { ((s - self.along[i]) / l).min(1.0) } else { 0.0 };
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }
    /// Which way the loop runs there.
    fn direction(&self, s: f64) -> P2 {
        let (p, q) = (self.at(s - 0.1), self.at(s + 0.1));
        let m = dist(p, q).max(1e-12);
        [(q[0] - p[0]) / m, (q[1] - p[1]) / m]
    }
}

fn spot(outlines: &[Vec<Track>], at: P2, cut: &Cut, walks: &[Vec<Walk>]) -> Spot {
    let (mut centres, mut moved, mut lost, mut found) = (Vec::new(), 0.0_f64, false, false);
    for (r, loops) in outlines.iter().enumerate() {
        for (i, track) in loops.iter().enumerate() {
            let (s, d) = track.nearest(at);
            if d > ON_OUTLINE {
                continue;
            }
            found = true;
            let (n, reach) = facing(track, i > 0, s, cut.offset > 0.0);
            let wanted = [at[0] + n[0] * cut.offset * reach, at[1] + n[1] * cut.offset * reach];
            let near = walks[r]
                .iter()
                .enumerate()
                .map(|(l, walk)| {
                    let (s, d) = walk.track.nearest(wanted);
                    (Centre { shape: r, ring: l, at: walk.track.at(s), along: walk.direction(s) }, d)
                })
                .min_by(|x, y| x.1.total_cmp(&y.1));
            match near {
                Some((c, off)) if off <= cut.lift / 2.0 => {
                    centres.push(c);
                    moved = moved.max(off);
                }
                _ => lost = true,
            }
        }
    }
    let trouble = if !found {
        Some(Trouble::Stale)
    } else if lost {
        Some(Trouble::OutOfReach)
    } else {
        // Less than this is the sampling of curves, not a tab in another place.
        (moved > 0.1).then_some(Trouble::Moved(moved))
    };
    Spot { at, centres, trouble }
}

fn bbox(l: &[P2]) -> [f64; 4] {
    l.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, q| [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])])
}

/// Whether another loop, where it is at full depth, cuts into the tab at `own`.
fn cut_away(cut: &Cut, walks: &[Vec<Walk>], on: &[Vec<Vec<f64>>], boxes: &[Vec<[f64; 4]>], own: &Centre) -> bool {
    others_through(cut, walks, on, boxes, own).next().is_some()
}

/// The places where another loop is at full depth and cuts into the tab at `own`.
fn others_through<'a>(
    cut: &'a Cut,
    walks: &'a [Vec<Walk>],
    on: &'a [Vec<Vec<f64>>],
    boxes: &'a [Vec<[f64; 4]>],
    own: &'a Centre,
) -> impl Iterator<Item = P2> + 'a {
    const SLACK: f64 = 0.1;
    let (c, t) = (own.at, own.along);
    // The tab: its length along the cut, the cutter's width across it.
    let along = cut.lift / 2.0 - SLACK;
    let across = cut.tool_diameter + cut.last - SLACK;
    let reach = along.max(0.0).hypot(across);
    let loops = cut.loops.iter().enumerate().flat_map(|(r, loops)| loops.iter().enumerate().map(move |(i, other)| (r, i, other)));
    let near = loops.filter(move |&(r, i, _)| {
        let b = boxes[r][i];
        (r, i) != (own.shape, own.ring) && c[0] >= b[0] - reach && c[0] <= b[2] + reach && c[1] >= b[1] - reach && c[1] <= b[3] + reach
    });
    near.flat_map(move |(r, i, other)| {
        let perimeter = walks[r][i].track.length();
        let starts = other.iter().enumerate().scan(0.0, move |s, (k, &a)| {
            let b = other[(k + 1) % other.len()];
            let from = *s;
            *s += dist(a, b);
            Some((from, a, b))
        });
        starts.flat_map(move |(s, a, b)| {
            let seg = dist(a, b);
            // Long straight moves are looked at every half millimetre.
            let steps = (seg / 0.5).ceil().max(1.0) as usize;
            (0..steps).filter_map(move |j| {
                let f = j as f64 / steps as f64;
                let q = [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
                let v = [q[0] - c[0], q[1] - c[1]];
                let inside = (v[0] * t[0] + v[1] * t[1]).abs() < along && (v[0] * t[1] - v[1] * t[0]).abs() < across;
                let held = || on[r][i].iter().any(|&o| arc_between(o, s + seg * f, perimeter) <= cut.lift / 2.0 + 1e-6);
                (inside && !held()).then_some(q)
            })
        })
    })
}

/// How wide the tab at `own` is where it is narrowest: from the end of the cut before it to the
/// start of the cut after it, less the cutter. On a straight cut that is its length; round a
/// corner the two ends come nearer each other, and can leave nothing between them.
fn neck(cut: &Cut, walks: &[Vec<Walk>], down: &[Vec<Walk>], on: &[Vec<Vec<f64>>], own: &Centre, automatic: bool) -> f64 {
    const STEP: f64 = 0.25;
    let half = cut.lift / 2.0;
    let walk = &walks[own.shape][own.ring];
    let tabs = &on[own.shape][own.ring];
    // The cut either side of the tab, on its own loop and on the passes down beside it.
    let mut sides: [Vec<P2>; 2] = Default::default();
    // From the ends of the stretch held up for the tab, where nothing else is held up.
    let mut look = |walk: &Walk, ends: [f64; 2], turned: bool, held: &dyn Fn(f64) -> bool| {
        // As far as a cut coming back round the end of a notch can reach the tab, but not round
        // a small loop to its other side.
        let far = cut.lift.min((walk.length() - (ends[1] - ends[0])) / 4.0).max(0.0);
        for (i, way) in [-1.0, 1.0].into_iter().enumerate() {
            let places = (0..=(far / STEP) as usize).map(|k| ends[i] + way * k as f64 * STEP);
            sides[if turned { 1 - i } else { i }].extend(places.filter(|&s| !held(s)).map(|s| walk.at(s)));
        }
    };
    let here = walk.track.nearest(own.at).0;
    look(walk, [here - half, here + half], false, &|s| tabs.iter().any(|&o| arc_between(o, s, walk.length()) < half - 1e-6));
    let near = |walk: &Walk| walk.track.nearest(own.at);
    let beside = down.get(own.shape).and_then(|l| l.iter().map(near).enumerate().min_by(|a, b| a.1.1.total_cmp(&b.1.1)));
    if let Some((l, (here, _))) = beside {
        let down = &down[own.shape][l];
        // The passes down may run the other way round.
        let t = down.direction(here);
        let turned = t[0] * own.along[0] + t[1] * own.along[1] < 0.0;
        if automatic {
            // Lifted for longer than the tab itself, as far as it takes. Where no stretch is, they
            // do not run beside it.
            let lifted = &cut.beside[own.shape][l];
            let lap = |s: f64, &(a, _): &(f64, f64)| a + (s - a).rem_euclid(down.length());
            if let Some(&(a, b)) = lifted.iter().find(|i| lap(here, i) <= i.1) {
                look(down, [a, b], turned, &|s| lifted.iter().any(|i| (i.0 + 1e-6..i.1 - 1e-6).contains(&lap(s, i))));
            }
        } else {
            let held: Vec<f64> = tabs.iter().map(|&s| down.track.nearest(walk.at(s)).0).collect();
            look(down, [here - half, here + half], turned, &|s| held.iter().any(|&o| arc_between(o, s, down.length()) < half - 1e-6));
        }
    }
    let [before, after] = sides;
    before.iter().flat_map(|a| after.iter().map(|b| dist(*a, *b))).fold(f64::MAX, f64::min) - cut.tool_diameter
}

/// The most of a tab its own loop may cut into without a word: the sampling of a tight curve.
const MOST_LOST: f64 = 0.05;

/// How much of the tab at `own` (placed at `at` on the outline) its own loop cuts away where it
/// comes back past it, as on the other side of a narrow notch: 0 for none, 1 for all.
fn lost_to_own(cut: &Cut, walks: &[Vec<Walk>], on: &[Vec<Vec<f64>>], at: P2, own: &Centre) -> f64 {
    let rows = lost_across(cut, &walks[own.shape][own.ring], own, &coming_back(cut, walks, on, at, own));
    rows.iter().sum::<f64>() / rows.len() as f64
}

/// How wide a strip of the tab at `own` still goes all the way across the cut, by what its own loop
/// and others cut away where they run past it. A cut along the tab's far side leaves none, however
/// little of the tab it takes: what the tab would hold on to is gone. One across its end leaves
/// the rest.
fn left_across(cut: &Cut, walks: &[Vec<Walk>], on: &[Vec<Vec<f64>>], boxes: &[Vec<[f64; 4]>], outlines: &[Track], own: &Centre) -> f64 {
    let Some((at, _)) = nearest_on(outlines, own.at) else { return f64::MAX };
    let mut past = coming_back(cut, walks, on, at, own);
    past.extend(others_through(cut, walks, on, boxes, own));
    let most = lost_across(cut, &walks[own.shape][own.ring], own, &past).into_iter().fold(0.0, f64::max);
    (cut.lift - cut.tool_diameter) * (1.0 - most)
}

/// Where the loop of the tab at `own` (beside `at` on the outline) comes back past it at full depth.
/// The cut running on from the tab, straight or round a corner, is [`neck`]'s to judge.
fn coming_back(cut: &Cut, walks: &[Vec<Walk>], on: &[Vec<Vec<f64>>], at: P2, own: &Centre) -> Vec<P2> {
    const STEP: f64 = 0.25;
    let walk = &walks[own.shape][own.ring];
    let tabs = &on[own.shape][own.ring];
    let perimeter = walk.length();
    let here = walk.track.nearest(own.at).0;
    let (c, t) = (own.at, own.along);
    let length = cut.lift - cut.tool_diameter;
    let reach = length / 2.0 + 2.0 * cut.tool_diameter + cut.last;
    // The passes before the final one run further from the outline, on this side of the loop.
    let away = if (c[0] - at[0]) * -t[1] + (c[1] - at[1]) * t[0] >= 0.0 { cut.last } else { -cut.last };
    let half = (perimeter / 2.0 / STEP).floor() as usize;
    let mut back: Vec<P2> = Vec::new();
    for way in [1.0, -1.0] {
        // Running on until it turns back towards the tab or has left it.
        let mut running_on = true;
        for k in 0..=half {
            let s = (here + way * k as f64 * STEP).rem_euclid(perimeter);
            let q = walk.at(s);
            if dist(q, c) > reach {
                running_on = false;
                continue;
            }
            let d = walk.direction(s);
            running_on &= d[0] * t[0] + d[1] * t[1] > -0.2;
            if running_on || tabs.iter().any(|&o| arc_between(o, s, perimeter) <= cut.lift / 2.0 + 1e-6) {
                continue;
            }
            back.push(q);
            if cut.last > 0.0 {
                back.push([q[0] - d[1] * away, q[1] + d[0] * away]);
            }
        }
    }
    back
}

/// How much of the tab at `own` a cutter at `past` takes, in strips along it from one side of the
/// cut to the other: 0 for none of a strip, 1 for all.
fn lost_across(cut: &Cut, walk: &Walk, own: &Centre, past: &[P2]) -> [f64; 12] {
    const SLACK: f64 = 0.05;
    const ALONG: usize = 24;
    let mut lost = [0.0; 12];
    if past.is_empty() {
        return lost;
    }
    let here = walk.track.nearest(own.at).0;
    let length = cut.lift - cut.tool_diameter;
    // The tab: its length along the loop, the cutter's width across it.
    let across = lost.len() as f64;
    for i in 0..ALONG {
        let s = here + length * ((i as f64 + 0.5) / ALONG as f64 - 0.5);
        let (q, d) = (walk.at(s), walk.direction(s));
        for (j, lost) in lost.iter_mut().enumerate() {
            let w = cut.tool_diameter * ((j as f64 + 0.5) / across - 0.5);
            let q = [q[0] - d[1] * w, q[1] + d[0] * w];
            if past.iter().any(|&b| dist(b, q) < cut.tool_diameter / 2.0 - SLACK) {
                *lost += 1.0 / ALONG as f64;
            }
        }
    }
    lost
}

/// What to say of the placed tabs that can't be cut as asked, counted from 1 as the Profile Tabs
/// form lists them. No brackets: G-code comments can't hold them.
pub fn warnings(spots: &[Spot]) -> Vec<String> {
    let which = |of: &dyn Fn(&Trouble) -> bool| -> Vec<usize> {
        spots.iter().enumerate().filter(|(_, s)| s.trouble.as_ref().is_some_and(of)).map(|(i, _)| i + 1).collect()
    };
    let furthest = spots.iter().filter_map(|s| if let Some(Trouble::Moved(d)) = s.trouble { Some(d) } else { None }).fold(0.0, f64::max);
    let say = |n: Vec<usize>, one: &str, many: &str| (!n.is_empty()).then(|| format!("{} {}", numbered(&n), if n.len() == 1 { one } else { many }));
    [
        say(which(&|t| *t == Trouble::Stale), "is no longer on an outline that is cut", "are no longer on an outline that is cut"),
        say(
            which(&|t| *t == Trouble::OutOfReach),
            "can't be cut where it is placed: the cutter does not come near enough",
            "can't be cut where they are placed: the cutter does not come near enough",
        ),
        say(
            which(&|t| *t == Trouble::WholeLoop),
            "is longer than the cut around its shape, which stays uncut at the bottom",
            "are longer than the cut around their shape, which stays uncut at the bottom",
        ),
        say(which(&|t| *t == Trouble::CutAway), "is cut into where the cut runs past it again", "are cut into where the cut runs past them again"),
        say(
            which(&|t| *t == Trouble::Narrow),
            "holds by less than half its length where the cut turns: move it away from the corner or make the tabs longer",
            "hold by less than half their length where the cut turns: move them away from the corner or make the tabs longer",
        ),
        say(
            which(&|t| *t == Trouble::Thin),
            "holds on only through material thinner than half its length, which will not hold well: move it to where more is left on both sides of the cut",
            "hold on only through material thinner than half their length, which will not hold well: move them to where more is left on both sides of the cut",
        ),
        say(
            which(&|t| matches!(t, Trouble::Moved(_))),
            &format!("is made up to {furthest:.1} mm from where it is placed, the nearest the cutter comes"),
            &format!("are made up to {furthest:.1} mm from where they are placed, the nearest the cutter comes"),
        ),
        say(which(&|t| *t == Trouble::Joined), "runs into the next tab", "run into the next tab"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// What to say of the automatic tabs that hold by too little; `avoiding` when they are already kept
/// off corners. No brackets, as [`warnings`].
pub(crate) fn weak_warnings(weak: Weak, avoiding: bool) -> Vec<String> {
    let instead = "place tabs yourself with Profile Tabs";
    let narrow = (weak.narrow > 0).then(|| {
        let what = if weak.narrow == 1 {
            "1 automatic tab holds by less than half its length".into()
        } else {
            format!("{} automatic tabs hold by less than half their length", weak.narrow)
        };
        let first = if avoiding { "try fewer or longer tabs, or" } else { "turn on Keep tabs off corners and curves, make the tabs longer or" };
        format!("{what} where the cut turns: {first} {instead}")
    });
    let cut_away = (weak.cut_away > 0).then(|| {
        let what = if weak.cut_away == 1 {
            "1 automatic tab is cut into where the cut runs past it".into()
        } else {
            format!("{} automatic tabs are cut into where the cut runs past them", weak.cut_away)
        };
        format!("{what} again: {instead}")
    });
    let thin = (weak.thin > 0).then(|| {
        let what = if weak.thin == 1 {
            "1 automatic tab holds on only through material thinner than half its length".into()
        } else {
            format!("{} automatic tabs hold on only through material thinner than half their length", weak.thin)
        };
        format!("{what}, which will not hold well: {instead} where more is left on both sides of the cut")
    });
    narrow.into_iter().chain(cut_away).chain(thin).collect()
}

/// "placed tab 2", "placed tabs 1, 2 and 5".
pub fn numbered(n: &[usize]) -> String {
    let n: Vec<String> = n.iter().collect::<BTreeSet<_>>().into_iter().map(usize::to_string).collect();
    match n.as_slice() {
        [] => "no placed tab".into(),
        [one] => format!("placed tab {one}"),
        [most @ .., last] => format!("placed tabs {} and {last}", most.join(", ")),
    }
}
