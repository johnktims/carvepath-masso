//! A Profile's automatic tabs hold on every pass that reaches them, with and without a final pass.

use carvepath_engine::ops::*;
use carvepath_engine::{P2, Region};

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
            assert!(op.warnings.is_empty(), "{:?}", op.warnings);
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
