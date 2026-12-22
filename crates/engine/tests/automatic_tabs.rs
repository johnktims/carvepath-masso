//! A Profile's automatic tabs hold on every pass that reaches them, with and without a final pass.

use carvepath_engine::ops::*;
use carvepath_engine::{P2, Region};

mod common;
use common::{bridge, slotted};

const TOP: f64 = -7.0;

fn part(outer: Vec<P2>) -> Region {
    Region { outer, holes: vec![] }
}
fn rect(w: f64, h: f64) -> Vec<P2> {
    vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
}
fn polygon(n: usize, r: f64) -> Vec<P2> {
    (0..n).map(|i| std::f64::consts::TAU * i as f64 / n as f64).map(|t| [r * t.cos(), r * t.sin()]).collect()
}
const ROOMS: [P2; 12] = [
    [0.0, 0.0],
    [40.0, 0.0],
    [40.0, 16.5],
    [60.0, 16.5],
    [60.0, 0.0],
    [100.0, 0.0],
    [100.0, 40.0],
    [60.0, 40.0],
    [60.0, 23.5],
    [40.0, 23.5],
    [40.0, 40.0],
    [0.0, 40.0],
];
/// Four passes; the last two go below the tabs' tops.
fn params() -> ProfileParams {
    ProfileParams {
        tool: Tool { kind: ToolKind::EndMill, diameter: 6.35, pass_depth: 2.5, ..Tool::default() },
        depth: 10.0,
        tab_length: 6.0,
        tab_thickness: 3.0,
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    }
}
fn gap(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
fn is_deep(p: &Pass) -> bool {
    p.moves.iter().any(|m| m.to[2] < TOP - 0.01)
}

/// The stretches of a pass once round a loop that run level at the tabs' tops, their lengths.
fn held(p: &Pass) -> Vec<f64> {
    let mut runs: Vec<f64> = Vec::new();
    let (mut on, mut first) = (false, false);
    for (i, w) in p.moves.windows(2).enumerate() {
        let l = gap([w[0].to[0], w[0].to[1]], [w[1].to[0], w[1].to[1]]);
        let level = w.iter().all(|m| (m.to[2] - TOP).abs() < 0.005);
        if level && l > 0.0 {
            if on {
                *runs.last_mut().unwrap() += l
            } else {
                runs.push(l)
            }
            first |= i == 0;
        }
        // Straight up or down at a flat tab's end is no part of a stretch.
        on = level;
    }
    // One over the loop's start is at both ends of the pass.
    if first && on && runs.len() > 1 {
        let l = runs.pop().unwrap();
        runs[0] += l;
    }
    runs
}

/// Where a pass cuts below the tabs' tops, every 0.1 mm or less.
fn deep_points(p: &Pass) -> Vec<P2> {
    let mut out = Vec::new();
    for w in p.moves.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        let n = (gap([a[0], a[1]], [b[0], b[1]]) / 0.1).ceil().max(1.0) as usize;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let q: [f64; 3] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
            if q[2] < TOP - 0.01 {
                out.push([q[0], q[1]]);
            }
        }
    }
    out
}

/// The middle line of the tab at `c`: along the final loop, `length` long.
fn middle_line(ring: &Pass, c: P2, length: f64) -> Vec<P2> {
    let mut pts: Vec<P2> = Vec::new();
    for w in ring.moves.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        let n = (gap([a[0], a[1]], [b[0], b[1]]) / 0.05).ceil() as usize;
        pts.extend((0..n).map(|i| i as f64 / n as f64).map(|t| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]));
    }
    let near = (0..pts.len()).min_by(|&i, &j| gap(pts[i], c).total_cmp(&gap(pts[j], c))).unwrap();
    let mut out = vec![pts[near]];
    for way in [1, pts.len() - 1] {
        let (mut i, mut l) = (near, 0.0);
        loop {
            let j = (i + way) % pts.len();
            l += gap(pts[i], pts[j]);
            if l > length / 2.0 {
                break;
            }
            out.push(pts[j]);
            i = j;
        }
    }
    out
}

#[test]
fn the_reported_inside_cut_keeps_its_one_tab_on_every_pass() {
    let r = [part(rect(40.0, 30.0))];
    for ramp_angle_deg in [0.0, 3.0] {
        for tab_shape in [TabShape::Flat, TabShape::Ramped] {
            let p = ProfileParams { side: Side::Inside, tabs: 1, final_pass: 0.5, ramp_angle_deg, tab_shape, ..params() };
            let op = profile(&r, &p).unwrap();
            // Whole, but in the corner, where it holds by little.
            assert!(op.warnings.len() == 1 && op.warnings[0].contains("where the cut turns"), "{:?}", op.warnings);
            let deep: Vec<&Pass> = op.passes.iter().filter(|q| is_deep(q)).collect();
            assert_eq!(deep.len(), 3, "two passes down and the final one");
            for (i, pass) in deep.iter().enumerate() {
                let l: f64 = held(pass).iter().sum();
                assert!(l > 12.34, "{tab_shape:?}, ramp {ramp_angle_deg}, pass {i}: held up for {l:.2} mm");
            }
        }
    }
}

#[test]
fn every_pass_keeps_every_automatic_tab_whole() {
    let l_shape = vec![[0.0, 0.0], [70.0, 0.0], [70.0, 30.0], [35.0, 30.0], [35.0, 65.0], [0.0, 65.0]];
    let shapes = [
        ("40 x 30", rect(40.0, 30.0)),
        ("60 x 60", rect(60.0, 60.0)),
        ("triangle", polygon(3, 45.0)),
        ("hexagon", polygon(6, 30.0)),
        ("circle", polygon(800, 20.0)),
        ("L", l_shape),
        // Two rooms joined by a neck only the final pass goes through (inside).
        ("rooms", ROOMS.to_vec()),
        ("sharp", vec![[0.0, 0.0], [90.0, 0.0], [90.0, 40.0]]),
    ];
    let (mut wrong, mut tried) = (Vec::new(), 0);
    for (name, outline) in shapes {
        let r = [part(outline)];
        for side in [Side::Inside, Side::Outside] {
            for direction in [Direction::Climb, Direction::Conventional] {
                for tab_shape in [TabShape::Flat, TabShape::Ramped] {
                    for (final_pass, ramp_angle_deg) in [(0.0, 0.0), (0.1, 0.0), (0.5, 0.0), (0.5, 3.0), (2.0, 0.0)] {
                        for (tabs, tab_spacing, tab_avoid_corners) in
                            [(1, 0.0, false), (2, 0.0, false), (3, 0.0, true), (4, 0.0, false), (0, 50.0, false)]
                        {
                            let p = ProfileParams {
                                side,
                                direction,
                                tab_shape,
                                final_pass,
                                ramp_angle_deg,
                                tabs,
                                tab_spacing,
                                tab_avoid_corners,
                                ..params()
                            };
                            let op = profile(&r, &p).unwrap();
                            let what = format!(
                                "{name} {side:?} {direction:?} {tab_shape:?} final {final_pass} ramp {ramp_angle_deg} tabs {tabs}/{tab_spacing}"
                            );
                            // Ramped tabs' ramps need room of their own, and may then be fewer.
                            let placed = automatic_tabs(&r, &p);
                            let count = placed.len();
                            let deep: Vec<&Pass> = op.passes.iter().filter(|q| is_deep(q)).collect();
                            for (i, pass) in deep.iter().enumerate() {
                                tried += 1;
                                // With a ramp down, only the final pass goes round just once.
                                // The rooms are cut one by one on the way down.
                                let whole = name != "rooms" || side == Side::Outside || final_pass == 0.0 || i + 1 == deep.len();
                                if whole && (ramp_angle_deg == 0.0 || i + 1 == deep.len()) {
                                    let h = held(pass);
                                    if h.len() != count || h.iter().any(|&l| l < 12.34) {
                                        wrong.push(format!("{what}, pass {i} of {}: {count} tabs, held {h:.2?}", deep.len()));
                                    }
                                }
                            }
                            if final_pass == 0.0 {
                                continue;
                            }
                            // The material itself: the passes down take no more of a tab's middle
                            // line than the final pass, going round a corner beside it, does.
                            let (last, down) = deep.split_last().unwrap();
                            let last_deep = deep_points(last);
                            let down: Vec<P2> = down.iter().flat_map(|q| deep_points(q)).collect();
                            let clear = |of: &[P2], q: P2| of.iter().map(|&d| gap(d, q)).fold(f64::MAX, f64::min) - 6.35 / 2.0;
                            for s in tab_spots(&r, &ProfileParams { tabs: 0, tab_spacing: 0.0, placed_tabs: placed, ..p.clone() }) {
                                for q in middle_line(last, s.centres[0].at, 6.0).into_iter().step_by(8) {
                                    let c = clear(&down, q);
                                    if c < -0.1 && c < clear(&last_deep, q) - 0.1 {
                                        wrong.push(format!("{what}: the passes down cut {:.2} mm into the tab at {:.2?}", -c, s.centres[0].at));
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong of {tried} passes: {:#?}", wrong.len(), &wrong[..wrong.len().min(60)]);
}

#[test]
fn a_hole_and_its_outline_keep_their_own_tabs_and_placed_ones() {
    let washer = Region { outer: rect(90.0, 80.0), holes: vec![vec![[25.0, 25.0], [25.0, 55.0], [65.0, 55.0], [65.0, 25.0]]] };
    // Placed mid-edge, one on each outline, clear of the automatic ones on every loop.
    let placed_tabs = vec![[45.0, 0.0], [45.0, 25.0]];
    for side in [Side::Inside, Side::Outside] {
        for direction in [Direction::Climb, Direction::Conventional] {
            for tab_shape in [TabShape::Flat, TabShape::Ramped] {
                let auto = ProfileParams { side, direction, tab_shape, tabs: 1, final_pass: 0.5, ..params() };
                for (p, count) in [(auto.clone(), 1), (ProfileParams { placed_tabs: placed_tabs.clone(), ..auto }, 2)] {
                    let op = profile(std::slice::from_ref(&washer), &p).unwrap();
                    let deep: Vec<&Pass> = op.passes.iter().filter(|q| is_deep(q)).collect();
                    assert_eq!(deep.len(), 6, "two passes down and a final one for each outline");
                    for (i, pass) in deep.iter().enumerate() {
                        let h = held(pass);
                        assert!(
                            h.len() == count && h.iter().all(|&l| l > 12.34),
                            "{side:?} {direction:?} {tab_shape:?} pass {i}: {count} tabs, held {h:.2?}"
                        );
                    }
                }
            }
        }
    }
}

/// Four-sided outlines, no two alike: the one tab, half way round the cut, comes in a corner, near
/// one or mid-edge.
fn four_sided() -> Vec<Vec<P2>> {
    let mut out = vec![rect(40.0, 30.0), rect(60.0, 40.0)];
    for a in [0.0, 6.0, 12.0, 18.0, 24.0] {
        for b in [0.0, 5.0, 10.0, 20.0] {
            out.push(vec![[0.0, 0.0], [50.0, 0.0], [50.0, 28.0 + a], [b, 34.0]]);
        }
    }
    out
}

#[test]
fn an_automatic_tab_that_holds_by_little_is_warned_of() {
    let (mut named, mut quiet, mut wrong) = (0, 0, Vec::new());
    for outline in four_sided() {
        let r = [part(outline)];
        for (side, tab_avoid_corners, direction) in [
            (Side::Inside, false, Direction::Climb),
            (Side::Inside, false, Direction::Conventional),
            (Side::Inside, true, Direction::Climb),
            (Side::Outside, false, Direction::Climb),
        ] {
            for tab_length in [1.5, 3.0, 6.0, 10.0] {
                for final_pass in [0.0, 0.5] {
                    let p = ProfileParams { side, tabs: 1, tab_avoid_corners, direction, tab_length, final_pass, ..params() };
                    let op = profile(&r, &p).unwrap();
                    let wide = bridge(&op, TOP, [22.0, 15.0], [-12.0, -12.0]);
                    let told = !op.warnings.is_empty();
                    if told {
                        named += 1
                    } else {
                        quiet += 1
                    }
                    if if told { wide > tab_length * 0.5 + 0.35 } else { wide < tab_length * 0.5 - 0.35 } {
                        wrong.push(format!(
                            "{side:?} {direction:?} {:?} {tab_length} tab, {final_pass} final, avoid {tab_avoid_corners}: held by {wide:.2}, {:?}",
                            r[0].outer, op.warnings
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong of {}: {wrong:#?}", wrong.len(), named + quiet);
    assert!(named > 50 && quiet > 50, "{named} {quiet}");
}

#[test]
fn an_automatic_tab_the_cut_comes_back_through_is_warned_of() {
    let said = |r: &[Region], p: &ProfileParams| profile(r, p).unwrap().warnings;
    // Two parts beside each other, their tabs not level: hardly further apart than the cutter is
    // wide, each one's cut goes through the other's tab between them.
    let beside = |apart: f64| {
        let right = [[0.0, 0.0], [60.0, 0.0], [60.0, 80.0], [0.0, 80.0]].map(|q: P2| [q[0] + 60.0 + apart, q[1]]);
        [part(rect(60.0, 50.0)), part(right.to_vec())]
    };
    for final_pass in [0.0, 0.5] {
        let p = ProfileParams { tabs: 4, tab_avoid_corners: true, final_pass, ..params() };
        assert_eq!(
            said(&beside(7.0), &p),
            ["2 automatic tabs are cut into where the cut runs past them again: place tabs yourself with Profile Tabs"]
        );
        // Clear of each other.
        assert!(said(&beside(20.0), &p).is_empty());
    }
}

#[test]
fn an_automatic_tab_on_a_thin_strip_in_a_slot_is_warned_of() {
    // The one tab, half way round the cut, comes in the slot or not by where the slot and the
    // outline's first point are.
    let (mut named, mut quiet, mut wrong) = ([0, 0], [0, 0], Vec::new());
    for w in [13.0, 14.0, 15.0, 17.0, 20.0] {
        for off in [-12.0, -9.0, -6.0, 0.0, 6.0, 9.0, 12.0] {
            for first in 0..8 {
                let mut outline = slotted(w, off);
                outline.rotate_left(first);
                let r = [part(outline)];
                for final_pass in [0.0, 0.5] {
                    let p = ProfileParams { tabs: 1, final_pass, ..params() };
                    let at = automatic_tabs(&r, &p)[0];
                    // Well inside the slot, where nothing but the strip can be thin.
                    if !((at[0] - 30.0 - off).abs() < w / 2.0 + 0.1 && (16.0..32.0).contains(&at[1])) {
                        continue;
                    }
                    let op = profile(&r, &p).unwrap();
                    let wide = bridge(&op, TOP, [30.0, 5.0], [-12.0, -12.0]);
                    let told = op.warnings.iter().any(|w| w.contains("holds on only through material thinner than half its length"));
                    let count = if told { &mut named } else { &mut quiet };
                    count[usize::from(final_pass > 0.0)] += 1;
                    if if told { wide > 3.35 } else { wide < 2.65 } {
                        wrong.push(format!("{w} wide, {off} off, {final_pass} final, at {at:.1?}: held by {wide:.2}, {:?}", op.warnings));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(named.iter().chain(&quiet).all(|&n| n > 0), "{named:?} {quiet:?}");
}

#[test]
fn what_is_said_of_weak_automatic_tabs() {
    let r = [part(rect(40.0, 30.0)), part(rect(40.0, 30.0).iter().map(|q| [q[0] + 100.0, q[1]]).collect())];
    let p = ProfileParams { side: Side::Inside, tabs: 1, tab_length: 3.0, ..params() };
    let rest = "make the tabs longer or place tabs yourself with Profile Tabs";
    assert_eq!(
        profile(&r, &p).unwrap().warnings,
        [format!("2 automatic tabs hold by less than half their length where the cut turns: turn on Keep tabs off corners and curves, {rest}")]
    );
    let off = ProfileParams { tab_avoid_corners: true, ..p.clone() };
    assert!(profile(&r, &off).unwrap().warnings.is_empty(), "moved off the corner");
    // No straight stretch in reach: they stay where they are, which turning it on can't help.
    let crowded = ProfileParams { tabs: 9, ..off };
    let said = profile(&r[..1], &crowded).unwrap().warnings;
    assert!(said.iter().any(|w| w.contains("where the cut turns: try fewer or longer tabs, or ")), "{said:?}");
}

#[test]
fn automatic_tabs_turned_into_placed_ones_stay_where_they_were() {
    let lopsided = [part(vec![[0.0, 0.0], [70.0, 0.0], [70.0, 28.0], [12.0, 45.0]])];
    for side in [Side::Inside, Side::Outside] {
        for direction in [Direction::Climb, Direction::Conventional] {
            for final_pass in [0.0, 0.5] {
                let p = ProfileParams { side, direction, final_pass, tabs: 3, tab_avoid_corners: true, ..params() };
                let placed = ProfileParams { tabs: 0, placed_tabs: automatic_tabs(&lopsided, &p), ..p.clone() };
                let up = |p: &ProfileParams| -> Vec<P2> {
                    let op = profile(&lopsided, p).unwrap();
                    op.passes.last().unwrap().moves.iter().filter(|m| (m.to[2] - TOP).abs() < 1e-6).map(|m| [m.to[0], m.to[1]]).collect()
                };
                let (a, b) = (up(&p), up(&placed));
                let stray = |a: &[P2], b: &[P2]| a.iter().map(|&q| b.iter().map(|&o| gap(q, o)).fold(f64::MAX, f64::min)).fold(0.0, f64::max);
                assert!(!a.is_empty() && stray(&a, &b) < 0.05 && stray(&b, &a) < 0.05, "{side:?} {direction:?} {final_pass}: {a:.2?} for {b:.2?}");
            }
        }
    }
}
