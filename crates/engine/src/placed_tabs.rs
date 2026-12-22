//! Holding tabs placed one by one on a Profile: where a line drawn across the parts crosses their
//! outlines, and where on the cut each placed tab goes.
//!
//! A placed tab is kept as a point on the shape's outline, in the sketch's coordinates. The cutter
//! runs beside the outline, so its tab is made where the cut passes that point: straight out from
//! the outline by the cutter's compensation, whatever tool, side or allowance is set later.

use crate::ops::{nearest_along, point_at, ring_length};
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
    regions
        .iter()
        .flat_map(Region::loops)
        .map(|ring| {
            let (s, d) = nearest_along(ring, q);
            (point_at(ring, s), d)
        })
        .min_by(|x, y| x.1.total_cmp(&y.1))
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
            let ((a, da), (b, db)) = (nearest_along(ring, p), nearest_along(ring, q));
            (da <= ON_OUTLINE && db <= ON_OUTLINE).then(|| arc_between(a, b, ring_length(ring)))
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
    pub loops: &'a [Vec<Vec<P2>>],
    /// Each shape's loops of the passes before the final one; empty without a final pass.
    pub down: &'a [Vec<Vec<P2>>],
    /// The automatic tabs' centres on each of those loops.
    pub automatic: &'a [Vec<Vec<P2>>],
    /// From the outline to the tool's centre, mm: away from the shape, or into it (negative).
    pub offset: f64,
    /// The stretch of cut held up for a tab, and with a ramped tab's ramps, mm.
    pub lift: f64,
    pub span: f64,
    pub tool_diameter: f64,
    /// How much nearer to its neighbours the passes before the final one run, mm.
    pub last: f64,
}

/// Which way the shape's outline faces at `s` along `ring` and how far out along it a cut beside
/// the outline runs, for an offset of 1: more than 1 in a corner the cutter must stay out of.
fn facing(ring: &[P2], hole: bool, s: f64, outwards: bool) -> (P2, f64) {
    let l = ring_length(ring);
    let at = |s: f64| point_at(ring, s.rem_euclid(l));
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

/// Where each of `placed` goes on the cut of `regions`, and what is wrong with it if anything.
pub(crate) fn spots(regions: &[Region], placed: &[P2], cut: &Cut) -> Vec<Spot> {
    let mut out: Vec<Spot> = placed.iter().map(|&at| spot(regions, at, cut)).collect();
    // Tabs on the same loop, by where they are along it.
    let mut on: Vec<Vec<Vec<f64>>> = cut
        .loops
        .iter()
        .zip(cut.automatic)
        .map(|(loops, auto)| loops.iter().zip(auto).map(|(ring, c)| c.iter().map(|&c| nearest_along(ring, c).0).collect()).collect())
        .collect();
    for s in &out {
        for c in &s.centres {
            on[c.shape][c.ring].push(nearest_along(&cut.loops[c.shape][c.ring], c.at).0);
        }
    }
    let boxes: Vec<Vec<[f64; 4]>> = cut.loops.iter().map(|loops| loops.iter().map(|l| bbox(l)).collect()).collect();
    for s in out.iter_mut().filter(|s| matches!(s.trouble, None | Some(Trouble::Moved(_)))) {
        if s.centres.iter().any(|c| cut.span >= ring_length(&cut.loops[c.shape][c.ring])) {
            s.trouble = Some(Trouble::WholeLoop);
        } else if s.centres.iter().any(|c| neck(cut, &on, c) < (cut.lift - cut.tool_diameter) / 2.0) {
            s.trouble = Some(Trouble::Narrow);
        } else if s.centres.iter().any(|c| cut_away(cut, &on, &boxes, c) || lost_to_own(cut, &on, s.at, c) > MOST_LOST) {
            s.trouble = Some(Trouble::CutAway);
        } else if s.trouble.is_none() {
            let joined = s.centres.iter().any(|c| {
                let ring = &cut.loops[c.shape][c.ring];
                let (here, perimeter) = (nearest_along(ring, c.at).0, ring_length(ring));
                on[c.shape][c.ring].iter().filter(|&&o| arc_between(here, o, perimeter) < cut.span - 1e-6).count() > 1
            });
            s.trouble = joined.then_some(Trouble::Joined);
        }
    }
    out
}

fn spot(regions: &[Region], at: P2, cut: &Cut) -> Spot {
    let (mut centres, mut moved, mut lost, mut found) = (Vec::new(), 0.0_f64, false, false);
    for (r, region) in regions.iter().enumerate() {
        for (i, ring) in region.loops().enumerate() {
            let (s, d) = nearest_along(ring, at);
            if d > ON_OUTLINE {
                continue;
            }
            found = true;
            let (n, reach) = facing(ring, i > 0, s, cut.offset > 0.0);
            let wanted = [at[0] + n[0] * cut.offset * reach, at[1] + n[1] * cut.offset * reach];
            let near = cut.loops[r]
                .iter()
                .enumerate()
                .map(|(l, ring)| {
                    let (s, d) = nearest_along(ring, wanted);
                    (Centre { shape: r, ring: l, at: point_at(ring, s), along: direction(ring, s) }, d)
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

/// Which way `ring` runs at `s` along it.
fn direction(ring: &[P2], s: f64) -> P2 {
    let l = ring_length(ring);
    let (p, q) = (point_at(ring, (s - 0.1).rem_euclid(l)), point_at(ring, (s + 0.1).rem_euclid(l)));
    let m = dist(p, q).max(1e-12);
    [(q[0] - p[0]) / m, (q[1] - p[1]) / m]
}

/// Whether another loop, where it is at full depth, cuts into the tab at `own`.
fn cut_away(cut: &Cut, on: &[Vec<Vec<f64>>], boxes: &[Vec<[f64; 4]>], own: &Centre) -> bool {
    const SLACK: f64 = 0.1;
    let (c, t) = (own.at, own.along);
    // The tab: its length along the cut, the cutter's width across it.
    let along = cut.lift / 2.0 - SLACK;
    let across = cut.tool_diameter + cut.last - SLACK;
    let reach = along.max(0.0).hypot(across);
    for (r, loops) in cut.loops.iter().enumerate() {
        for (i, other) in loops.iter().enumerate() {
            let b = boxes[r][i];
            if (r, i) == (own.shape, own.ring) || c[0] < b[0] - reach || c[0] > b[2] + reach || c[1] < b[1] - reach || c[1] > b[3] + reach {
                continue;
            }
            let perimeter = ring_length(other);
            let mut s = 0.0;
            for k in 0..other.len() {
                let (a, b) = (other[k], other[(k + 1) % other.len()]);
                let seg = dist(a, b);
                // Long straight moves are looked at every half millimetre.
                let steps = (seg / 0.5).ceil().max(1.0) as usize;
                for j in 0..steps {
                    let f = j as f64 / steps as f64;
                    let v = [a[0] + (b[0] - a[0]) * f - c[0], a[1] + (b[1] - a[1]) * f - c[1]];
                    let inside = (v[0] * t[0] + v[1] * t[1]).abs() < along && (v[0] * t[1] - v[1] * t[0]).abs() < across;
                    if inside && !on[r][i].iter().any(|&o| arc_between(o, s + seg * f, perimeter) <= cut.lift / 2.0 + 1e-6) {
                        return true;
                    }
                }
                s += seg;
            }
        }
    }
    false
}

/// How wide the tab at `own` is where it is narrowest: from the end of the cut before it to the
/// start of the cut after it, less the cutter. On a straight cut that is its length; round a
/// corner the two ends come nearer each other, and can leave nothing between them.
fn neck(cut: &Cut, on: &[Vec<Vec<f64>>], own: &Centre) -> f64 {
    const STEP: f64 = 0.25;
    let ring = &cut.loops[own.shape][own.ring];
    let tabs = &on[own.shape][own.ring];
    // The cut either side of the tab, on its own loop and on the passes down beside it.
    let mut sides: [Vec<P2>; 2] = Default::default();
    let mut look = |ring: &[P2], here: f64, tabs: &[f64]| {
        let perimeter = ring_length(ring);
        // As far as a cut coming back round the end of a notch can reach the tab, but not round
        // a small loop to its other side.
        let far = cut.lift.min((perimeter - cut.lift) / 4.0).max(0.0);
        for (side, way) in sides.iter_mut().zip([-1.0, 1.0]) {
            for k in 0..=(far / STEP) as usize {
                let s = (here + way * (cut.lift / 2.0 + k as f64 * STEP)).rem_euclid(perimeter);
                if !tabs.iter().any(|&o| arc_between(o, s, perimeter) < cut.lift / 2.0 - 1e-6) {
                    side.push(point_at(ring, s));
                }
            }
        }
    };
    look(ring, nearest_along(ring, own.at).0, tabs);
    let beside = cut.down.get(own.shape).and_then(|l| l.iter().min_by(|a, b| nearest_along(a, own.at).1.total_cmp(&nearest_along(b, own.at).1)));
    if let Some(down) = beside {
        let held: Vec<f64> = tabs.iter().map(|&s| nearest_along(down, point_at(ring, s)).0).collect();
        // The passes down may run the other way round.
        let (here, d) = (nearest_along(down, own.at).0, own.along);
        let t = direction(down, here);
        if t[0] * d[0] + t[1] * d[1] < 0.0 {
            let turned: Vec<P2> = down.iter().rev().copied().collect();
            let held: Vec<f64> = held.iter().map(|&s| nearest_along(&turned, point_at(down, s)).0).collect();
            look(&turned, nearest_along(&turned, own.at).0, &held);
        } else {
            look(down, here, &held);
        }
    }
    let [before, after] = sides;
    before.iter().flat_map(|a| after.iter().map(|b| dist(*a, *b))).fold(f64::MAX, f64::min) - cut.tool_diameter
}

/// The most of a tab its own loop may cut into without a word: the sampling of a tight curve.
const MOST_LOST: f64 = 0.05;

/// How much of the tab at `own` (placed at `at` on the outline) its own loop cuts away where it
/// comes back past it, as on the other side of a narrow notch: 0 for none, 1 for all. The cut
/// running on from the tab, straight or round a corner, is [`neck`]'s to judge.
fn lost_to_own(cut: &Cut, on: &[Vec<Vec<f64>>], at: P2, own: &Centre) -> f64 {
    const STEP: f64 = 0.25;
    const SLACK: f64 = 0.05;
    let ring = &cut.loops[own.shape][own.ring];
    let tabs = &on[own.shape][own.ring];
    let perimeter = ring_length(ring);
    let here = nearest_along(ring, own.at).0;
    let (c, t) = (own.at, own.along);
    let radius = cut.tool_diameter / 2.0;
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
            let q = point_at(ring, s);
            let d = direction(ring, s);
            let near = dist(q, c) <= reach;
            running_on &= near && d[0] * t[0] + d[1] * t[1] > -0.2;
            if running_on || !near || tabs.iter().any(|&o| arc_between(o, s, perimeter) <= cut.lift / 2.0 + 1e-6) {
                continue;
            }
            back.push(q);
            if cut.last > 0.0 {
                back.push([q[0] - d[1] * away, q[1] + d[0] * away]);
            }
        }
    }
    if back.is_empty() {
        return 0.0;
    }
    // The tab: its length along the loop, the cutter's width across it.
    const ALONG: usize = 24;
    const ACROSS: usize = 12;
    let mut lost = 0;
    for i in 0..ALONG {
        let s = (here + length * ((i as f64 + 0.5) / ALONG as f64 - 0.5)).rem_euclid(perimeter);
        let (q, d) = (point_at(ring, s), direction(ring, s));
        for j in 0..ACROSS {
            let w = cut.tool_diameter * ((j as f64 + 0.5) / ACROSS as f64 - 0.5);
            let q = [q[0] - d[1] * w, q[1] + d[0] * w];
            lost += usize::from(back.iter().any(|&b| dist(b, q) < radius - SLACK));
        }
    }
    lost as f64 / (ALONG * ACROSS) as f64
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

/// "placed tab 2", "placed tabs 1, 2 and 5".
pub fn numbered(n: &[usize]) -> String {
    let n: Vec<String> = n.iter().collect::<BTreeSet<_>>().into_iter().map(usize::to_string).collect();
    match n.as_slice() {
        [] => "no placed tab".into(),
        [one] => format!("placed tab {one}"),
        [most @ .., last] => format!("placed tabs {} and {last}", most.join(", ")),
    }
}
