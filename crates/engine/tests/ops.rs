use carvepath_engine::ops::*;
use carvepath_engine::{Params, Region, parse_sketch, sketch_circles, sketch_regions};

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}
fn rect_region() -> Vec<Region> {
    vec![Region { outer: rect(0.0, 0.0, 40.0, 20.0), holes: vec![] }]
}
/// A 40 x 20 plate with a 10 x 6 hole in it.
fn plate_with_hole() -> Vec<Region> {
    vec![Region { outer: rect(0.0, 0.0, 40.0, 20.0), holes: vec![rect(15.0, 7.0, 25.0, 13.0)] }]
}
fn ob() -> Vec<Region> {
    let s = parse_sketch(include_str!("data/ob_sketch.json")).unwrap();
    sketch_regions(&s, 0.15).unwrap().0
}
fn pts(op: &Operation) -> Vec<[f64; 3]> {
    op.passes.iter().flat_map(|p| p.moves.iter().map(|m| m.to)).collect()
}
fn signed_area(l: &[[f64; 3]]) -> f64 {
    let n = l.len();
    (0..n).map(|i| l[i][0] * l[(i + 1) % n][1] - l[(i + 1) % n][0] * l[i][1]).sum::<f64>() / 2.0
}
fn end_mill(d: f64) -> Tool {
    Tool { kind: ToolKind::EndMill, diameter: d, pass_depth: 2.0, ..Tool::default() }
}

// ---------------------------------------------------------------- profile ----

#[test]
fn profile_outside_keeps_the_tool_radius_off_the_part() {
    let p = ProfileParams { tool: end_mill(3.0), depth: 6.0, ramp_angle_deg: 0.0, ..ProfileParams::default() };
    let op = profile(&rect_region(), &p).unwrap();
    assert_eq!(op.passes.len(), 3, "6 mm in 2 mm passes");
    let loops = vec![rect(0.0, 0.0, 40.0, 20.0)];
    for q in pts(&op) {
        let inside = q[0] > 0.0 && q[0] < 40.0 && q[1] > 0.0 && q[1] < 20.0;
        assert!(!inside, "tool centre inside the part at {q:?}");
        let d = distance_to_loops([q[0], q[1]], &loops);
        assert!((d - 1.5).abs() < 0.01, "tool centre {d:.4} mm from the edge, want 1.5");
    }
    assert!((op.deepest() - 6.0).abs() < 1e-9);
}

#[test]
fn profile_climb_and_conventional_run_opposite_ways() {
    let base = ProfileParams { tool: end_mill(3.0), depth: 2.0, ramp_angle_deg: 0.0, ..ProfileParams::default() };
    let climb = profile(&rect_region(), &base).unwrap();
    let conv = profile(&rect_region(), &ProfileParams { direction: Direction::Conventional, ..base.clone() }).unwrap();
    // Outside cut, CW spindle: climb keeps the part on the right, so the tool runs clockwise.
    assert!(signed_area(&pts(&climb)) < 0.0, "climb outside = clockwise");
    assert!(signed_area(&pts(&conv)) > 0.0, "conventional outside = counter-clockwise");
    // Inside cut: climb runs counter-clockwise.
    let inside = profile(&rect_region(), &ProfileParams { side: Side::Inside, ..base }).unwrap();
    assert!(signed_area(&pts(&inside)) > 0.0, "climb inside = counter-clockwise");
}

#[test]
fn profile_outside_of_a_plate_with_a_hole_cuts_into_the_hole() {
    let p = ProfileParams { tool: end_mill(3.0), depth: 2.0, ramp_angle_deg: 0.0, ..ProfileParams::default() };
    let op = profile(&plate_with_hole(), &p).unwrap();
    assert_eq!(op.passes.len(), 2, "around the outside and around the hole");
    let hole_pass = op.passes.iter().find(|ps| ps.moves.iter().all(|m| m.to[0] > 10.0 && m.to[0] < 30.0)).expect("a pass in the hole");
    for m in &hole_pass.moves {
        let q = m.to;
        let d = distance_to_loops([q[0], q[1]], &[rect(15.0, 7.0, 25.0, 13.0)]);
        assert!(q[0] > 15.0 && q[0] < 25.0 && q[1] > 7.0 && q[1] < 13.0 && (d - 1.5).abs() < 0.01, "{q:?}");
    }
}

#[test]
fn profile_tabs_hold_the_part() {
    let p = ProfileParams {
        tool: end_mill(3.0),
        depth: 6.0,
        tabs: 4,
        tab_length: 5.0,
        tab_thickness: 2.0,
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    };
    let op = profile(&rect_region(), &p).unwrap();
    let last = &op.passes[2];
    let low: Vec<_> = last.moves.iter().filter(|m| (m.to[2] + 6.0).abs() < 1e-9).collect();
    let tab: Vec<_> = last.moves.iter().filter(|m| (m.to[2] + 4.0).abs() < 1e-9).collect();
    assert!(!low.is_empty() && !tab.is_empty(), "final pass dips to -6 and lifts to -4 over tabs");
    // Total lifted length = 4 tabs x (5 mm tab + 3 mm tool).
    let lifted: f64 = last
        .moves
        .windows(2)
        .filter(|w| (w[0].to[2] + 4.0).abs() < 1e-9 && (w[1].to[2] + 4.0).abs() < 1e-9)
        .map(|w| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]))
        .sum();
    assert!((lifted - 32.0).abs() < 0.05, "lifted {lifted:.3} mm, want 32");
    // Earlier passes (above the tab top) are not touched.
    assert!(op.passes[0].moves.iter().all(|m| (m.to[2] + 2.0).abs() < 1e-9));
}

/// Length of a pass's moves that stay at height `z`.
fn length_at(ps: &Pass, z: f64) -> f64 {
    ps.moves
        .windows(2)
        .filter(|w| (w[0].to[2] - z).abs() < 1e-9 && (w[1].to[2] - z).abs() < 1e-9)
        .map(|w| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]))
        .sum()
}

#[test]
fn profile_shapes_too_short_for_their_tabs_get_as_many_as_fit_and_a_warning() {
    // Outside a 3 mm tool, each tab lifts the cut 12 + 3 = 15 mm. The 40 x 20 plate's cut is
    // 129.4 mm round (room for 8), the 10 x 10 square's 49.4 (room for 3), the 1 x 1 square's
    // 13.4 (none).
    let regions = vec![
        Region { outer: rect(0.0, 0.0, 40.0, 20.0), holes: vec![] },
        Region { outer: rect(60.0, 0.0, 70.0, 10.0), holes: vec![] },
        Region { outer: rect(80.0, 0.0, 81.0, 1.0), holes: vec![] },
    ];
    let p = ProfileParams {
        tool: end_mill(3.0),
        depth: 6.0,
        tabs: 4,
        tab_length: 12.0,
        tab_thickness: 2.0,
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    };
    let op = profile(&regions, &p).unwrap();
    let lifted = |i: usize| length_at(&op.passes[i], -4.0);
    assert!((lifted(2) - 4.0 * 15.0).abs() < 0.05, "the plate keeps its 4: {:.2}", lifted(2));
    assert!((lifted(5) - 3.0 * 15.0).abs() < 0.05, "the square gets 3: {:.2}", lifted(5));
    assert!(lifted(8) < 1e-9, "the small square gets none");
    assert_eq!(op.warnings.len(), 2, "{:?}", op.warnings);
    assert_eq!(op.warnings[0], "1 shape is too short for a tab and will cut free: each tab takes 15.0 mm of the cut");
    assert_eq!(op.warnings[1], "1 shape has room for fewer tabs than asked, as few as 3");
    // The warnings go wherever tool warnings go (the toolpath's reply and the G-code), named.
    let named = carvepath_engine::setup::check_tools(std::slice::from_ref(&op));
    assert_eq!(named[0], format!("Profile: {}", op.warnings[0]));
    // Shapes with room for all their tabs give no warning.
    let p = ProfileParams { tabs: 3, ..p };
    assert!(profile(&regions[..2], &p).unwrap().warnings.is_empty());
}

#[test]
fn profile_tabs_by_spacing_follow_each_shapes_size() {
    // The plate's cut is 129.4 mm round: a tab every 30 mm gives 4 (129.4 / 30 = 4.3).
    let tabs = |spacing: f64| {
        let p = ProfileParams {
            tool: end_mill(3.0),
            depth: 6.0,
            tab_spacing: spacing,
            tab_length: 5.0,
            tab_thickness: 2.0,
            ramp_angle_deg: 0.0,
            ..ProfileParams::default()
        };
        let op = profile(&rect_region(), &p).unwrap();
        assert!(op.warnings.is_empty(), "{:?}", op.warnings);
        length_at(&op.passes[2], -4.0) / 8.0
    };
    assert!((tabs(30.0) - 4.0).abs() < 0.01);
    assert!((tabs(15.0) - 9.0).abs() < 0.01);
    // However far apart, every shape gets one.
    assert!((tabs(1000.0) - 1.0).abs() < 0.01);
    // The count is ignored when spaced.
    let p = ProfileParams {
        tool: end_mill(3.0),
        tabs: 7,
        tab_spacing: 30.0,
        tab_length: 5.0,
        tab_thickness: 2.0,
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    };
    assert!((length_at(&profile(&rect_region(), &p).unwrap().passes[2], -4.0) - 32.0).abs() < 0.05);
}

#[test]
fn profile_ramped_tabs_ride_over_without_stopping() {
    let tool = end_mill(3.0);
    let flat = ProfileParams {
        tool: tool.clone(),
        depth: 6.0,
        tabs: 4,
        tab_length: 5.0,
        tab_thickness: 2.0,
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    };
    let ramped = ProfileParams { tab_shape: TabShape::Ramped, ..flat.clone() };
    let (f, r) = (profile(&rect_region(), &flat).unwrap(), profile(&rect_region(), &ramped).unwrap());
    let vertical = |ps: &Pass| {
        ps.moves
            .windows(2)
            .filter(|w| (w[0].to[0] - w[1].to[0]).hypot(w[0].to[1] - w[1].to[1]) < 1e-9 && (w[0].to[2] - w[1].to[2]).abs() > 1e-9)
            .count()
    };
    assert_eq!(vertical(&f.passes[2]), 8, "flat tabs: up and down at each of 4 tabs");
    assert_eq!(vertical(&r.passes[2]), 0, "ramped tabs: no stop to move in Z");
    // The tab's full height is as long as a flat tab's.
    assert!((length_at(&r.passes[2], -4.0) - 32.0).abs() < 0.05, "{:.3}", length_at(&r.passes[2], -4.0));
    // The ramps go down no faster than the plunge rate (feed 1000, plunge 300 mm/min), and they
    // are there: the steepest move is that steep.
    let mut steepest: f64 = 0.0;
    for w in r.passes[2].moves.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]).hypot(b[2] - a[2]);
        if len > 1e-9 {
            steepest = steepest.max((a[2] - b[2]) / len * tool.feed);
        }
        assert!(b[2] >= -6.0 - 1e-9 && b[2] <= -4.0 + 1e-9, "{b:?}");
    }
    assert!((steepest - tool.plunge_feed).abs() < 1.0, "steepest descent {steepest:.1} mm/min");
    assert!(r.passes[..2].iter().zip(&f.passes[..2]).all(|(a, b)| a.moves.len() == b.moves.len()), "passes above the tab top are untouched");
    // The ramps take room: 5 + 3 mm on top plus 2 / 0.31 mm each side, 20.7 mm in all. A
    // shape with too little room for 4 of those gets fewer.
    let r = profile(&[Region { outer: rect(0.0, 0.0, 15.0, 15.0), holes: vec![] }], &ramped).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("as few as 3")), "{:?}", r.warnings);
}

#[test]
fn profile_ramped_tabs_with_a_ramped_entry_and_a_final_pass() {
    let p = ProfileParams {
        tool: end_mill(3.0),
        depth: 6.0,
        tabs: 3,
        tab_shape: TabShape::Ramped,
        tab_length: 5.0,
        tab_thickness: 2.0,
        ramp_angle_deg: 3.0,
        final_pass: 0.3,
        ..ProfileParams::default()
    };
    let op = profile(&rect_region(), &p).unwrap();
    assert!(op.warnings.is_empty(), "{:?}", op.warnings);
    for ps in &op.passes[2..] {
        // Below the tab top only between tabs, and the tabs' full height is there on every pass.
        assert!(ps.moves.iter().all(|m| m.to[2] >= -6.0 - 1e-9 && m.to[2] <= 0.0));
        assert!(length_at(ps, -4.0) > 3.0 * 8.0 - 0.1, "{:.3}", length_at(ps, -4.0));
    }
    let last = op.passes.last().unwrap();
    assert!(
        last.moves.windows(2).all(|w| (w[0].to[0] - w[1].to[0]).hypot(w[0].to[1] - w[1].to[1]) > 1e-9
            || (w[0].to[2] - w[1].to[2]).abs() < 1e-9
            || w[0].to[2] > -4.0 - 1e-9),
        "the final pass only moves straight down on its way in"
    );
}

/// The stretches of a pass held up over tabs (above `floor`), each as its points.
fn tab_runs(ps: &Pass, floor: f64) -> Vec<Vec<[f64; 3]>> {
    let mut runs: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut run = Vec::new();
    for m in &ps.moves {
        if m.to[2] > floor + 1e-6 {
            run.push(m.to);
        } else if !run.is_empty() {
            runs.push(std::mem::take(&mut run));
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }
    runs
}

#[test]
fn profile_tabs_keep_off_corners_when_asked() {
    // Outside the 40 x 20 plate with a 3 mm tool, the cut runs straight 1.5 mm out from each
    // side and round an arc at each corner. Five tabs, evenly spaced, land two on the arcs.
    let on_a_side = |q: [f64; 3]| {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
        ((near(q[0], -1.5) || near(q[0], 41.5)) && (-1e-3..=20.001).contains(&q[1]))
            || ((near(q[1], -1.5) || near(q[1], 21.5)) && (-1e-3..=40.001).contains(&q[0]))
    };
    for shape in [TabShape::Flat, TabShape::Ramped] {
        let p = ProfileParams {
            tool: end_mill(3.0),
            depth: 6.0,
            tabs: 5,
            tab_length: 3.0,
            tab_thickness: 1.0,
            tab_shape: shape,
            ramp_angle_deg: 0.0,
            ..ProfileParams::default()
        };
        let last =
            |avoid: bool| profile(&rect_region(), &ProfileParams { tab_avoid_corners: avoid, ..p.clone() }).unwrap().passes.last().unwrap().clone();
        let (before, after) = (tab_runs(&last(false), -6.0), tab_runs(&last(true), -6.0));
        assert_eq!(before.len(), 5, "{shape:?}");
        assert_eq!(after.len(), 5, "{shape:?}: every tab is kept");
        assert!(before.iter().any(|r| !r.iter().all(|&q| on_a_side(q))), "{shape:?}: evenly spaced, some tab is on a corner");
        for r in &after {
            assert!(r.iter().all(|&q| on_a_side(q)), "{shape:?}: a tab (ramps and all) is on a corner: {r:?}");
        }
    }
}

#[test]
fn profile_tabs_stay_put_where_there_is_no_straight_stretch() {
    // A circle is curved all round: its tabs stay evenly spaced.
    let circle: Vec<[f64; 2]> = (0..360)
        .map(|k| {
            let a = (k as f64).to_radians();
            [25.0 * a.cos(), 25.0 * a.sin()]
        })
        .collect();
    let p = ProfileParams {
        tool: end_mill(3.0),
        depth: 6.0,
        tabs: 4,
        tab_length: 5.0,
        tab_thickness: 2.0,
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    };
    let region = vec![Region { outer: circle, holes: vec![] }];
    let a = profile(&region, &p).unwrap();
    let b = profile(&region, &ProfileParams { tab_avoid_corners: true, ..p.clone() }).unwrap();
    assert_eq!(pts(&a), pts(&b));
}

#[test]
fn profile_tabs_off_corners_on_a_big_sheet_part() {
    // A 1200 x 600 mm part with tabs every 150 mm: placing them stays quick, and they all fit.
    let regions = vec![Region { outer: rect(0.0, 0.0, 1200.0, 600.0), holes: vec![] }];
    let p = ProfileParams {
        tool: end_mill(6.35),
        depth: 18.0,
        tab_spacing: 150.0,
        tab_avoid_corners: true,
        tab_shape: TabShape::Ramped,
        tab_length: 8.0,
        tab_thickness: 3.0,
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    };
    let started = std::time::Instant::now();
    let op = profile(&regions, &p).unwrap();
    assert!(started.elapsed().as_secs_f64() < 2.0, "{:?}", started.elapsed());
    assert!(op.warnings.is_empty(), "{:?}", op.warnings);
    assert_eq!(tab_runs(op.passes.last().unwrap(), -18.0).len(), 24);
}

#[test]
fn profile_final_pass_leaves_a_skin_then_takes_it_off_at_full_depth() {
    let p = ProfileParams { tool: end_mill(3.0), depth: 6.0, ramp_angle_deg: 0.0, final_pass: 0.25, ..ProfileParams::default() };
    let op = profile(&rect_region(), &p).unwrap();
    assert_eq!(op.passes.len(), 4, "three passes down, then the final pass");
    let edge = vec![rect(0.0, 0.0, 40.0, 20.0)];
    let off = |ps: &Pass| ps.moves.iter().map(|m| distance_to_loops([m.to[0], m.to[1]], &edge)).fold(0.0_f64, f64::max);
    for ps in &op.passes[..3] {
        assert!((off(ps) - 1.75).abs() < 0.01, "a pass down leaves 0.25 mm: {:.4}", off(ps));
    }
    let last = &op.passes[3];
    assert!((off(last) - 1.5).abs() < 0.01, "the final pass is on the part's size");
    assert!(last.moves.iter().all(|m| (m.to[2] + 6.0).abs() < 1e-9), "the final pass is all at full depth");
    // Same direction as the rest: climb, outside, clockwise.
    assert!(signed_area(&last.moves.iter().map(|m| m.to).collect::<Vec<_>>()) < 0.0);
}

#[test]
fn profile_final_pass_keeps_the_tabs_in_line() {
    let p = ProfileParams {
        tool: end_mill(3.0),
        depth: 6.0,
        tabs: 4,
        tab_length: 5.0,
        tab_thickness: 2.0,
        ramp_angle_deg: 0.0,
        final_pass: 0.3,
        ..ProfileParams::default()
    };
    let op = profile(&rect_region(), &p).unwrap();
    assert_eq!(op.passes.len(), 4);
    // The tabs' centres, from the deepest pass down and from the final pass, lie side by side.
    let centres = |ps: &Pass| -> Vec<[f64; 2]> {
        let mut out = Vec::new();
        let mut run: Vec<[f64; 3]> = Vec::new();
        for m in &ps.moves {
            if (m.to[2] + 4.0).abs() < 1e-9 {
                run.push(m.to);
            } else if !run.is_empty() {
                let (a, b) = (run[0], run[run.len() - 1]);
                out.push([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]);
                run.clear();
            }
        }
        out
    };
    let (down, fin) = (centres(&op.passes[2]), centres(&op.passes[3]));
    assert_eq!(down.len(), 4, "{down:?}");
    assert_eq!(fin.len(), 4, "{fin:?}");
    for c in &fin {
        let near = down.iter().map(|d| (d[0] - c[0]).hypot(d[1] - c[1])).fold(f64::MAX, f64::min);
        assert!(near < 0.5, "a final-pass tab at {c:?} has no tab beside it in the passes down");
    }
}

#[test]
fn profile_final_pass_needs_a_side_and_less_than_the_radius() {
    let base = ProfileParams { tool: end_mill(3.0), depth: 2.0, final_pass: 0.25, ..ProfileParams::default() };
    assert!(profile(&rect_region(), &ProfileParams { side: Side::On, ..base.clone() }).is_err());
    assert!(profile(&rect_region(), &ProfileParams { final_pass: 1.5, ..base.clone() }).is_err());
    assert!(profile(&rect_region(), &ProfileParams { final_pass: -0.1, ..base.clone() }).is_err());
    assert!(profile(&rect_region(), &ProfileParams { side: Side::Inside, ..base }).is_ok());
}

#[test]
fn profile_ramps_in_at_the_angle() {
    let p = ProfileParams { tool: end_mill(3.0), depth: 4.0, ramp_angle_deg: 5.0, ..ProfileParams::default() };
    let op = profile(&rect_region(), &p).unwrap();
    let slope = 5f64.to_radians().tan();
    for ps in &op.passes {
        for w in ps.moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            let h = (b[0] - a[0]).hypot(b[1] - a[1]);
            assert!(a[2] - b[2] <= h * slope + 1e-6, "descends too steeply {a:?} -> {b:?}");
        }
    }
    assert_eq!(op.passes[1].moves[0].to[2], -2.0, "second pass starts where the first left off");
}

// ----------------------------------------------------------------- pocket ----

fn covered(op: &Operation, q: [f64; 2], r: f64, z: f64) -> bool {
    op.passes.iter().any(|ps| {
        ps.moves.windows(2).any(|w| {
            (w[0].to[2] - z).abs() < 1e-6 && (w[1].to[2] - z).abs() < 1e-6 && {
                let (a, b) = (w[0].to, w[1].to);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let l2 = dx * dx + dy * dy;
                let t = if l2 == 0.0 { 0.0 } else { (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
                ((q[0] - a[0] - t * dx).powi(2) + (q[1] - a[1] - t * dy).powi(2)).sqrt() <= r + 1e-6
            }
        })
    })
}

fn check_pocket(style: PocketStyle) {
    let p = PocketParams { tool: end_mill(6.0), depth: 3.0, style, ramp_angle_deg: 3.0, ..PocketParams::default() };
    let op = pocket(&plate_with_hole(), &p).unwrap();
    let r = 3.0;
    let outer = rect(0.0, 0.0, 40.0, 20.0);
    let hole = rect(15.0, 7.0, 25.0, 13.0);
    let corners: Vec<[f64; 2]> = outer.iter().chain(hole.iter()).copied().collect();
    let mut x = 0.25;
    while x < 40.0 {
        let mut y = 0.25;
        while y < 20.0 {
            let in_island = x > 15.0 && x < 25.0 && y > 7.0 && y < 13.0;
            // Inside corners of the walls stay rounded to the tool radius.
            let corner = corners.iter().any(|c| (x - c[0]).hypot(y - c[1]) < r * 1.0);
            if !in_island && !corner {
                assert!(covered(&op, [x, y], r, -3.0), "{style:?}: floor point ({x}, {y}) left uncut");
            }
            y += 0.5;
        }
        x += 0.5;
    }
    // Never into the island or past the walls, anywhere along the moves
    // (checked every 0.05 mm, not just at the vertices).
    for ps in &op.passes {
        for w in ps.moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            let n = (((b[0] - a[0]).hypot(b[1] - a[1])) / 0.05).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let d = distance_to_loops(q, &[outer.clone(), hole.clone()]);
                assert!(d >= r - 0.01, "{style:?}: tool centre {d:.3} mm from a wall at {q:?}");
                assert!(!(q[0] > 15.0 && q[0] < 25.0 && q[1] > 7.0 && q[1] < 13.0), "{style:?}: in the island at {q:?}");
            }
        }
    }
}

#[test]
fn pocket_offset_clears_around_an_island() {
    check_pocket(PocketStyle::Offset);
}

#[test]
fn pocket_raster_clears_around_an_island() {
    check_pocket(PocketStyle::Raster);
}

#[test]
fn pocket_raster_at_an_angle_also_clears() {
    let p = PocketParams { tool: end_mill(4.0), depth: 1.0, style: PocketStyle::Raster, raster_angle_deg: 30.0, ..PocketParams::default() };
    let op = pocket(&rect_region(), &p).unwrap();
    let mut x = 2.0;
    while x <= 38.0 {
        let mut y = 2.0;
        while y <= 18.0 {
            assert!(covered(&op, [x, y], 2.0, -1.0), "({x}, {y}) uncut");
            y += 0.5;
        }
        x += 0.5;
    }
}

#[test]
fn pocket_final_pass_clears_short_of_the_walls_then_laps_them_at_full_depth() {
    for style in [PocketStyle::Offset, PocketStyle::Raster] {
        let p = PocketParams { tool: end_mill(4.0), depth: 4.0, style, ramp_angle_deg: 0.0, final_pass: 0.3, ..PocketParams::default() };
        let op = pocket(&plate_with_hole(), &p).unwrap();
        let walls = vec![rect(0.0, 0.0, 40.0, 20.0), rect(15.0, 7.0, 25.0, 13.0)];
        let nearest = |ps: &Pass| ps.moves.iter().map(|m| distance_to_loops([m.to[0], m.to[1]], &walls)).fold(f64::MAX, f64::min);
        // The laps of the walls come last: the outside and the island, each once.
        let finals: Vec<&Pass> = op.passes.iter().rev().take_while(|ps| (nearest(ps) - 2.0).abs() < 0.01).collect();
        assert!(!finals.is_empty(), "{style:?}: the walls are lapped at the tool's radius");
        let lapped: usize =
            finals.iter().map(|ps| ps.moves.windows(2).filter(|w| (w[0].to[0] - w[1].to[0]).hypot(w[0].to[1] - w[1].to[1]) > 1e-6).count()).sum();
        assert!(lapped > 0);
        for ps in &finals {
            assert!(ps.moves.iter().all(|m| (m.to[2] + 4.0).abs() < 1e-9), "{style:?}: the final laps are at full depth");
        }
        // Both walls are in the final laps.
        let pts: Vec<[f64; 3]> = finals.iter().flat_map(|ps| ps.moves.iter().map(|m| m.to)).collect();
        assert!(pts.iter().any(|q| q[0] < 5.0) && pts.iter().any(|q| q[0] > 12.0 && q[0] < 28.0 && q[1] > 4.0 && q[1] < 16.0), "{style:?}");
        // Everything before them stays 0.3 mm further off.
        for ps in &op.passes[..op.passes.len() - finals.len()] {
            assert!(nearest(ps) > 2.3 - 0.01, "{style:?}: the clearing came {:.3} mm from a wall", nearest(ps));
        }
    }
}

#[test]
fn pocket_final_pass_must_be_less_than_the_radius() {
    let base = PocketParams { tool: end_mill(4.0), depth: 2.0, final_pass: 0.3, ..PocketParams::default() };
    assert!(pocket(&rect_region(), &base).is_ok());
    assert!(pocket(&rect_region(), &PocketParams { final_pass: 2.0, ..base.clone() }).is_err());
    assert!(pocket(&rect_region(), &PocketParams { final_pass: -0.1, ..base }).is_err());
}

#[test]
fn pocket_too_small_for_the_tool_is_an_error() {
    let tiny = vec![Region { outer: rect(0.0, 0.0, 4.0, 4.0), holes: vec![] }];
    let p = PocketParams { tool: end_mill(6.0), ..PocketParams::default() };
    assert!(pocket(&tiny, &p).is_err());
}

// --------------------------------------------------------------- drilling ----

fn circles_sketch() -> Vec<([f64; 2], f64)> {
    let s = parse_sketch(
        r#"{"curves":[
        {"id":"c1","type":"circle","center_at":[10,10],"radius":2.5},
        {"id":"c2","type":"circle","center_at":[30,10],"radius":1.5},
        {"id":"c3","type":"circle","center_at":[20,25],"radius":4.0},
        {"id":"c4","type":"circle","center_at":[50,5],"radius":1.0,"construction":true},
        {"id":"l1","type":"line","start_at":[0,0],"end_at":[5,0]}],"profiles":[]}"#,
    )
    .unwrap();
    sketch_circles(&s)
}

#[test]
fn drilling_pecks_every_circle_to_depth() {
    let circles = circles_sketch();
    assert_eq!(circles.len(), 3, "construction circles are left out");
    let p = DrillParams { depth: 5.0, peck: 2.0, ..DrillParams::default() };
    let op = drill(&circles, &p).unwrap();
    assert_eq!(op.passes.len(), 3);
    for ps in &op.passes {
        let c = ps.moves[0].to;
        assert!(ps.moves.iter().all(|m| m.to[0] == c[0] && m.to[1] == c[1]), "stays over its hole");
        assert!((ps.moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min) + 5.0).abs() < 1e-9, "reaches -5");
        // Each feed move goes down at most one peck (5/3 mm) plus the 0.5 mm re-entry gap.
        let mut z = ps.moves[0].to[2];
        for m in &ps.moves[1..] {
            if !m.rapid {
                // Depth fed into material (the part below the stock top).
                assert!(z.min(0.0) - m.to[2] <= 5.0 / 3.0 + 0.5 + 1e-9, "peck too deep: {z} -> {}", m.to[2]);
                assert!(m.to[2] < z, "feeds only go down");
            } else {
                assert!(m.to[2] > -5.0 + 1e-9 || m.to[2] >= z, "no rapid into uncut material");
            }
            z = m.to[2];
        }
    }
}

#[test]
fn drilling_filters_by_diameter_and_chip_breaks() {
    let p = DrillParams { depth: 4.0, peck: 1.0, full_retract: false, min_diameter: 4.0, max_diameter: 6.0, ..DrillParams::default() };
    let op = drill(&circles_sketch(), &p).unwrap();
    assert_eq!(op.passes.len(), 1, "only the 5 mm circle");
    let ups: Vec<f64> = op.passes[0].moves.iter().filter(|m| m.rapid).map(|m| m.to[2]).collect();
    // Chip-break retracts lift 0.5 mm, staying in the hole.
    assert!(ups[1..].iter().all(|&z| z <= 0.0), "{ups:?}");
}

#[test]
fn drilling_dwell_is_written() {
    let p = DrillParams { depth: 3.0, peck: 0.0, dwell_s: 0.5, ..DrillParams::default() };
    let op = drill(&circles_sketch(), &p).unwrap();
    let g = job_gcode(&[op], "holes", 5.0, None);
    assert_eq!(g.matches("G4 P0.50").count(), 3, "one dwell per hole");
}

// ---------------------------------------------------------------- chamfer ----

#[test]
fn chamfer_depth_and_offsets() {
    // 90° bit, 1 mm chamfer: 1 mm deep, tool tip on the edge.
    let p = ChamferParams { width: 1.0, ..ChamferParams::default() };
    assert!((chamfer_depth(&p) - 1.0).abs() < 1e-9);
    let op = chamfer(&rect_region(), &p).unwrap();
    assert_eq!(op.passes.len(), 1);
    for q in pts(&op) {
        assert!((q[2] + 1.0).abs() < 1e-9);
        let d = distance_to_loops([q[0], q[1]], &[rect(0.0, 0.0, 40.0, 20.0)]);
        assert!(d < 1e-6, "tip on the edge: {d}");
    }
    // In 0.5 mm passes: the first pass sits 0.5 mm out (on the air side), at -0.5.
    let p2 = ChamferParams {
        tool: Tool { kind: ToolKind::VBit, angle_deg: 90.0, pass_depth: 0.5, ..Tool::default() },
        width: 1.0,
        ..ChamferParams::default()
    };
    let op2 = chamfer(&rect_region(), &p2).unwrap();
    assert_eq!(op2.passes.len(), 2);
    for m in &op2.passes[0].moves {
        let q = m.to;
        assert!((q[2] + 0.5).abs() < 1e-9);
        let outside = !(q[0] > 0.0 && q[0] < 40.0 && q[1] > 0.0 && q[1] < 20.0);
        let d = distance_to_loops([q[0], q[1]], &[rect(0.0, 0.0, 40.0, 20.0)]);
        assert!(outside && (d - 0.5).abs() < 0.01, "first pass 0.5 mm outside: {q:?} {d}");
    }
}

#[test]
fn chamfer_inside_a_hole_goes_into_the_hole() {
    let p = ChamferParams {
        width: 1.0,
        side: Side::Inside,
        tool: Tool { kind: ToolKind::VBit, angle_deg: 60.0, pass_depth: 0.6, ..Tool::default() },
        ..ChamferParams::default()
    };
    let hole = vec![Region { outer: rect(10.0, 10.0, 20.0, 16.0), holes: vec![] }];
    let op = chamfer(&hole, &p).unwrap();
    let depth = 1.0 / 30f64.to_radians().tan();
    assert!((op.deepest() - depth).abs() < 1e-9, "60° bit, 1 mm wide: {depth:.4} deep");
    for q in pts(&op) {
        assert!(q[0] >= 10.0 - 1e-9 && q[0] <= 20.0 + 1e-9 && q[1] >= 10.0 - 1e-9 && q[1] <= 16.0 + 1e-9, "inside the hole: {q:?}");
    }
}

// ---------------------------------------------------------- V-bit passes ----

fn v_bit_passes(regions: &[Region], p: &Params) -> Vec<Vec<[f64; 3]>> {
    let tp = carvepath_engine::vcarve_regions(regions, p).unwrap();
    let v = Tool { kind: ToolKind::VBit, angle_deg: p.bit_angle_deg, ..Tool::default() };
    let ops = vcarve_operations(&tp, p, &v, None, "V");
    ops.last().unwrap().passes.iter().map(|q| q.moves.iter().map(|m| m.to).collect()).collect()
}

/// The deepest z the path `pass` reaches at `q` (on it, to 1e-6), if it passes there.
fn path_z(pass: &[[f64; 3]], q: [f64; 3]) -> Option<f64> {
    pass.windows(2)
        .filter_map(|w| {
            let (a, b) = (w[0], w[1]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l2 = dx * dx + dy * dy;
            let t = if l2 == 0.0 { 0.0 } else { (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
            let d = (a[0] + t * dx - q[0]).hypot(a[1] + t * dy - q[1]);
            (d < 1e-6).then(|| a[2] + t * (b[2] - a[2]))
        })
        .reduce(f64::min)
}

#[test]
fn a_deep_v_carve_is_cut_in_levels_of_the_pass_depth_then_as_before() {
    // 100 x 60 rectangle, 90 degree V-bit, 5 deep: flat-capped at 5 along its middle.
    let region = vec![Region { outer: rect(40.0, 40.0, 140.0, 100.0), holes: vec![] }];
    let single = Params { bit_angle_deg: 90.0, max_depth: 5.0, ..Params::default() };
    let before = v_bit_passes(&region, &single);
    let after = v_bit_passes(&region, &Params { v_pass_depth: 2.0, ..single });
    assert!(after.len() > before.len());
    let (levels, last) = after.split_at(after.len() - before.len());
    assert_eq!(last, &before[..], "the last pass is the single pass as it was");
    // Each earlier pass is the final path lifted to Z-2 or Z-4, never deeper than either.
    let mut flat = std::collections::BTreeSet::new();
    for pass in levels {
        let low = pass.iter().map(|q| q[2]).fold(0.0, f64::min);
        assert!((low + 2.0).abs() < 1e-9 || (low + 4.0).abs() < 1e-9, "a level at {low}");
        flat.insert((low * 1000.0).round() as i64);
        for q in pass {
            let z = before.iter().filter_map(|b| path_z(b, *q)).reduce(f64::min).expect("on the final path");
            assert!((q[2] - z.max(low)).abs() < 1e-6, "{q:?}: the final path at {z} lifted to {low}");
        }
    }
    assert_eq!(flat.into_iter().collect::<Vec<_>>(), vec![-4000, -2000]);
    // Level Z-4 only where Z-2 was already cut deeper than the surface: it starts at Z-2.
    for pass in levels.iter().filter(|p| p.iter().any(|q| (q[2] + 4.0).abs() < 1e-9)) {
        for end in [pass[0], pass[pass.len() - 1]] {
            assert!(end[2] <= -2.0 + 1e-9, "a Z-4 stretch starts at {end:?}, above Z-2");
        }
    }
}

#[test]
fn no_pass_depth_or_a_shallow_carve_keeps_the_single_pass() {
    let region = vec![Region { outer: rect(40.0, 40.0, 140.0, 100.0), holes: vec![] }];
    let single = Params { bit_angle_deg: 90.0, max_depth: 5.0, ..Params::default() };
    let before = v_bit_passes(&region, &single);
    assert_eq!(v_bit_passes(&region, &Params { v_pass_depth: 5.0, ..single }), before);
    assert_eq!(v_bit_passes(&region, &Params { v_pass_depth: 6.0, ..single }), before);
    assert!(v_levels(&[vec![[0.0, 0.0, 0.0], [1.0, 0.0, -3.0]]], 0.0, 0.005).is_empty());
    assert!(carvepath_engine::validate(&Params { v_pass_depth: -1.0, ..single }).is_err());
    assert!(carvepath_engine::validate(&Params { v_pass_depth: f64::NAN, ..single }).is_err());
}

#[test]
fn a_level_follows_a_ramp_down_and_back_up() {
    // Down from the surface to 5 and back up: lifted to 2, then to 4 only where deeper than 2.
    let pass = vec![[0.0, 0.0, 0.0], [5.0, 0.0, -5.0], [10.0, 0.0, 0.0]];
    let l = v_levels(&[pass], 2.0, 1e-9);
    assert_eq!(l.len(), 2);
    let close = |a: &[[f64; 3]], b: &[[f64; 3]]| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (0..3).all(|i| (p[i] - q[i]).abs() < 1e-9));
    assert!(close(&l[0], &[[0.0, 0.0, 0.0], [2.0, 0.0, -2.0], [8.0, 0.0, -2.0], [10.0, 0.0, 0.0]]), "{:?}", l[0]);
    assert!(close(&l[1], &[[2.0, 0.0, -2.0], [4.0, 0.0, -4.0], [6.0, 0.0, -4.0], [8.0, 0.0, -2.0]]), "{:?}", l[1]);
}

#[test]
fn an_inlay_cuts_its_v_bit_in_levels_and_ends_as_before() {
    let regions = ob();
    let ip = InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 4.0 };
    let base = Params { bit_angle_deg: 60.0, flat_tool_diameter: 3.0, ..Params::default() };
    let v = Tool { kind: ToolKind::VBit, angle_deg: 60.0, ..Tool::default() };
    let ct = end_mill(3.0);
    let (f0, m0) = inlay(&regions, &ip, &base, &v, Some(&ct)).unwrap();
    let (f1, m1) = inlay(&regions, &ip, &Params { v_pass_depth: 1.5, ..base }, &v, Some(&ct)).unwrap();
    for (before, after) in [(&f0, &f1), (&m0, &m1)] {
        assert_eq!(before.len(), after.len());
        for (b, a) in before.iter().zip(after) {
            let (bp, ap) = (pts(b), pts(a));
            if b.tool.kind == ToolKind::EndMill {
                assert_eq!(bp, ap, "the clearing is unchanged");
                continue;
            }
            assert!(ap.len() > bp.len() && ap.ends_with(&bp), "{}: levels, then the V-bit's passes as before", a.name);
            assert!(a.deepest() == b.deepest());
        }
    }
}

// ------------------------------------------------------------------ inlay ----

#[test]
fn inlay_female_and_mirrored_male() {
    let regions = ob();
    let ip = InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 4.0 };
    let base = Params { bit_angle_deg: 60.0, ..Params::default() };
    let v = Tool { kind: ToolKind::VBit, angle_deg: 60.0, ..Tool::default() };
    let (female, male) = inlay(&regions, &ip, &base, &v, None).unwrap();
    let fdeep = female.iter().map(|o| o.deepest()).fold(0.0, f64::max);
    assert!(fdeep <= 3.0 + 1e-9 && fdeep > 2.0, "female flat depth 3: {fdeep}");
    // The male never cuts above its start depth, and no deeper than start + male depth.
    for o in &male {
        for q in pts(o) {
            assert!(q[2] <= -1.5 + 1e-9 && q[2] >= -4.5 - 1e-9, "male z {q:?}");
        }
    }
    // Mirrored: the male's background is the margin box minus the mirrored letters.
    let male_regions = inlay_male_regions(&regions, 4.0);
    assert_eq!(male_regions.len(), 1 + 2, "background plus the two counters");
    let (minx, maxx) = regions.iter().flat_map(|r| r.outer.iter()).fold((f64::MAX, f64::MIN), |b, q| (b.0.min(q[0]), b.1.max(q[0])));
    let cx = (minx + maxx) / 2.0;
    // The O (left in the original) is on the right in the mirror.
    let o_centroid_x = regions[0].outer.iter().map(|q| q[0]).sum::<f64>() / regions[0].outer.len() as f64;
    let mirrored_o_x = male_regions[0].holes[0].iter().map(|q| q[0]).sum::<f64>() / male_regions[0].holes[0].len() as f64;
    assert!((mirrored_o_x - (2.0 * cx - o_centroid_x)).abs() < 1e-6);
}

#[test]
fn inlay_rejects_start_deeper_than_pocket() {
    let ip = InlayParams { pocket_depth: 2.0, start_depth: 2.5, ..InlayParams::default() };
    let v = Tool { kind: ToolKind::VBit, ..Tool::default() };
    assert!(inlay(&ob(), &ip, &Params::default(), &v, None).is_err());
}

// -------------------------------------------------------------------- job ----

#[test]
fn job_groups_tools_and_starts_the_spindle() {
    let em = end_mill(6.0);
    let pk = pocket(&plate_with_hole(), &PocketParams { tool: em.clone(), depth: 2.0, ..PocketParams::default() }).unwrap();
    let pr = profile(&rect_region(), &ProfileParams { tool: em.clone(), depth: 4.0, ..ProfileParams::default() }).unwrap();
    let dr = drill(&circles_sketch(), &DrillParams::default()).unwrap();
    let ch = chamfer(&rect_region(), &ChamferParams::default()).unwrap();
    let ops = vec![pk, pr, dr, ch];
    assert_eq!(job_tools(&ops), vec!["6 mm end mill", "3 mm drill", "90deg V-bit"]);
    let g = job_gcode(&ops, "job", 5.0, None);
    assert_eq!(g.matches("\nM0").count(), 2, "two tool changes");
    assert_eq!(g.matches("\nM3 S18000").count(), 3, "spindle on for each tool");
    assert!(g.trim_end().ends_with("M5\nM30"));
    // One tool only.
    let only = job_gcode(&ops, "job", 5.0, Some("3 mm drill"));
    assert!(!only.contains("\nM0") && only.contains("-- Drilling --") && !only.contains("-- Pocket --"));
    // Never deeper than the deepest operation, never a G1 cut above the stock except drill clearance.
    for line in g.lines().filter(|l| l.starts_with("G1")) {
        if let Some(z) = line.split_whitespace().find_map(|w| w.strip_prefix('Z')) {
            let z: f64 = z.parse().unwrap();
            assert!((-6.0 - 1e-9..=1e-9).contains(&z), "{line}");
        }
    }
}

#[test]
fn same_tool_at_another_speed_sets_the_new_speed() {
    let fast = Tool { rpm: 18000.0, ..end_mill(6.0) };
    let slow = Tool { rpm: 12000.0, ..end_mill(6.0) };
    let pr = profile(&rect_region(), &ProfileParams { tool: fast.clone(), depth: 2.0, ..ProfileParams::default() }).unwrap();
    let pk = pocket(&plate_with_hole(), &PocketParams { tool: slow, depth: 2.0, ..PocketParams::default() }).unwrap();
    let again = profile(&rect_region(), &ProfileParams { tool: fast, depth: 2.0, ..ProfileParams::default() }).unwrap();
    let g = job_gcode(&[pr, pk, again], "job", 5.0, None);
    let speeds: Vec<&str> = g.lines().filter(|l| l.starts_with("M3 ")).collect();
    assert_eq!(speeds, vec!["M3 S18000", "M3 S12000", "M3 S18000"]);
    assert!(!g.contains("\nM0"), "one tool: no tool change");
    // Each new speed is set at safe Z, before the next operation starts.
    let at = g.find("M3 S12000").unwrap();
    assert!(g[..at].trim_end().ends_with("G0 Z5.000"), "{}", &g[..at]);
    assert!(at < g.find("-- Pocket --").unwrap());
}

#[test]
fn ticks_point_the_way_the_tool_moves() {
    use carvepath_engine::ops::{Move, Pass, with_direction_ticks};
    // Along +X, 100 mm at Z -1: ticks every 20 mm, wings behind the tip.
    let pass = Pass { moves: vec![Move { to: [0.0, 0.0, -1.0], rapid: false }, Move { to: [100.0, 0.0, -1.0], rapid: false }] };
    let mut budget = 100;
    let pts = with_direction_ticks(&pass, 20.0, 2.0, &mut budget);
    assert_eq!(budget, 95, "ticks at 10, 30, 50, 70, 90");
    assert_eq!(pts.first(), Some(&[0.0, 0.0, -1.0]));
    assert_eq!(pts.last(), Some(&[100.0, 0.0, -1.0]));
    // First tick: tip at x 10, wings at x 8, either side of the line.
    assert_eq!(pts[1], [10.0, 0.0, -1.0]);
    assert_eq!(pts[2], [8.0, 1.0, -1.0]);
    assert_eq!(pts[4], [8.0, -1.0, -1.0]);
    // Reversed travel puts the wings on the other side of the tip.
    let back = Pass { moves: pass.moves.iter().rev().cloned().collect() };
    let mut budget = 1;
    let pts = with_direction_ticks(&back, 20.0, 2.0, &mut budget);
    assert_eq!(pts[1], [90.0, 0.0, -1.0]);
    assert!(pts[2][0] > 90.0);
    assert_eq!(budget, 0, "the budget caps the ticks");
    // Rapids and plunges get none.
    let plunge = Pass {
        moves: vec![
            Move { to: [0.0, 0.0, 5.0], rapid: true },
            Move { to: [0.0, 0.0, -1.0], rapid: false },
            Move { to: [50.0, 0.0, 5.0], rapid: true },
        ],
    };
    let mut budget = 100;
    assert_eq!(with_direction_ticks(&plunge, 20.0, 2.0, &mut budget).len(), 3);
}

// ------------------------------------------------------------------ arcs ----

fn arc_points(c: [f64; 2], r: f64, from_deg: f64, to_deg: f64, steps: usize, z: f64) -> Vec<[f64; 3]> {
    (0..=steps)
        .map(|i| {
            let a = (from_deg + (to_deg - from_deg) * i as f64 / steps as f64).to_radians();
            [c[0] + r * a.cos(), c[1] + r * a.sin(), z]
        })
        .collect()
}

#[test]
fn points_along_a_circle_are_one_arc_turning_their_way() {
    let ccw = arc_points([10.0, 5.0], 3.175, 0.0, 90.0, 24, -2.0);
    let (e, c, turns_ccw) = fit_arc(&ccw, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM).unwrap();
    assert_eq!(e, 24, "the whole quarter turn");
    assert!((c[0] - 10.0).abs() < 1e-6 && (c[1] - 5.0).abs() < 1e-6, "{c:?}");
    assert!(turns_ccw);
    let cw = arc_points([10.0, 5.0], 3.175, 90.0, 0.0, 24, -2.0);
    assert!(!fit_arc(&cw, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM).unwrap().2);
    // An arc then a straight run: the arc stops where the circle does.
    let mut then_line = ccw.clone();
    then_line.extend([[10.0 - 5.0, 8.175, -2.0], [10.0 - 10.0, 8.175, -2.0]]);
    assert_eq!(fit_arc(&then_line, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM).unwrap().0, 24);
}

#[test]
fn a_nearly_straight_arc_turns_the_way_its_points_go_round_the_centre() {
    // A gentle arc, as 3D roughing makes: 2 degrees of a 71.6 mm circle, counter-clockwise. Its
    // second point lies 4 µm inside the circle (within the tolerance), so the first three points
    // alone bend clockwise. G2 here would send the controller 358 degrees the long way round.
    let mut gentle = arc_points([0.0, 0.0], 71.6, 88.0, 90.0, 8, -1.0);
    let a = 88.25_f64.to_radians();
    gentle[1] = [(71.6 - 0.004) * a.cos(), (71.6 - 0.004) * a.sin(), -1.0];
    let (e, _, ccw) = fit_arc(&gentle, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM).unwrap();
    assert_eq!(e, 8);
    assert!(ccw, "counter-clockwise round the centre: G3");
    let mut back = gentle.clone();
    back.reverse();
    // Reversed, the nudged point is second from the end; nudge the new second point outward
    // (the same flip for a clockwise run).
    let a = 89.75_f64.to_radians();
    back[1] = [(71.6 + 0.004) * a.cos(), (71.6 + 0.004) * a.sin(), -1.0];
    assert!(!fit_arc(&back, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM).unwrap().2, "clockwise: G2");
}

#[test]
fn a_steady_ramp_around_a_circle_is_one_helical_arc() {
    let mut helix = arc_points([0.0, 0.0], 5.0, 0.0, 180.0, 72, 0.0);
    for (i, p) in helix.iter_mut().enumerate() {
        p[2] = -0.02 * i as f64;
    }
    let (e, _, ccw) = fit_arc(&helix, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM).unwrap();
    assert_eq!(e, 72);
    assert!(ccw);
}

#[test]
fn lines_coarse_polygons_and_uneven_depths_are_not_arcs() {
    let fit = |p: &[[f64; 3]]| fit_arc(p, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM);
    let line: Vec<[f64; 3]> = (0..10).map(|i| [i as f64, 0.0, -1.0]).collect();
    assert!(fit(&line).is_none(), "a straight run");
    // An octagon's corners lie on a circle, but its sides bow far from it: not an arc.
    assert!(fit(&arc_points([0.0, 0.0], 20.0, 0.0, 270.0, 6, -1.0)).is_none());
    // A depth that changes unevenly along the circle stays lines.
    let mut uneven = arc_points([0.0, 0.0], 5.0, 0.0, 180.0, 72, 0.0);
    for (i, p) in uneven.iter_mut().enumerate() {
        p[2] = -0.001 * (i * i) as f64;
    }
    assert!(fit(&uneven).is_none());
    // A full circle is split: no single arc sweeps a whole turn.
    let full = arc_points([0.0, 0.0], 5.0, 0.0, 360.0, 72, -1.0);
    assert!(fit(&full).unwrap().0 < 72);
}

#[test]
fn an_outside_profile_writes_its_corners_as_arcs() {
    let p = ProfileParams { tool: end_mill(6.35), depth: 2.0, ramp_angle_deg: 0.0, ..ProfileParams::default() };
    let op = profile(&rect_region(), &p).unwrap();
    let with = job_gcode(std::slice::from_ref(&op), "t", 5.0, None);
    let without = job_gcode_post(
        std::slice::from_ref(&op),
        "t",
        &carvepath_engine::setup::Post { arcs: false, ..carvepath_engine::setup::Post::plain(5.0) },
        None,
    );
    let count = |g: &str, w: &str| g.lines().filter(|l| l.starts_with(w)).count();
    let passes = op.passes.len();
    // Climb on an outside profile runs clockwise: four G2 corners a pass, nothing counter-clockwise.
    assert_eq!(count(&with, "G2 "), 4 * passes, "{with}");
    assert!(passes >= 1);
    assert_eq!(count(&with, "G3 "), 0);
    assert!(count(&with, "G1 ") * 4 < count(&without, "G1 "), "far fewer lines");
    // Each arc is the tool's radius about a corner of the part, and ends where the lines did.
    for l in with.lines().filter(|l| l.starts_with("G2 ")) {
        let v = |k: char| l.split_whitespace().find(|w| w.starts_with(k)).and_then(|w| w[1..].parse::<f64>().ok()).unwrap();
        assert!((v('I').hypot(v('J')) - 3.175).abs() < 1e-3, "{l}");
        let (x, y) = (v('X'), v('Y'));
        assert!(without.contains(&format!("X{x:.4} Y{y:.4}")), "the arc ends on the original path: {l}");
    }
}

// ---------------------------------------------------------- pass order ----

/// Each pass's deepest point (positive mm) and which of two squares (left or right of x 50) it cuts.
fn levels_and_shapes(op: &Operation) -> Vec<(f64, bool)> {
    op.passes
        .iter()
        .map(|p| {
            let deepest = p.moves.iter().map(|m| -m.to[2]).fold(0.0, f64::max);
            let right = p.moves.iter().all(|m| m.to[0] > 50.0);
            ((deepest * 1000.0).round() / 1000.0, right)
        })
        .collect()
}

fn two_squares() -> Vec<Region> {
    vec![Region { outer: rect(0.0, 0.0, 30.0, 30.0), holes: vec![] }, Region { outer: rect(70.0, 0.0, 100.0, 30.0), holes: vec![] }]
}

fn assert_shape_by_shape(op: &Operation, levels: &[f64]) {
    let seen = levels_and_shapes(op);
    // The left square is finished, every depth, before the right one starts…
    let first_right = seen.iter().position(|(_, r)| *r).unwrap();
    assert!(seen[first_right..].iter().all(|(_, r)| *r), "{seen:?}");
    // …and each square goes down depth by depth.
    for side in [false, true] {
        let depths: Vec<f64> = seen.iter().filter(|(_, r)| *r == side).map(|(d, _)| *d).collect();
        assert!(depths.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
        for &level in levels {
            assert!(depths.iter().any(|d| (d - level).abs() < 1e-6), "level {level}: {seen:?}");
        }
    }
}

#[test]
fn a_pocket_of_several_shapes_finishes_each_before_the_next() {
    for style in [PocketStyle::Offset, PocketStyle::Raster] {
        let p = PocketParams { tool: end_mill(6.0), depth: 6.0, style, ramp_angle_deg: 0.0, ..PocketParams::default() };
        assert_shape_by_shape(&pocket(&two_squares(), &p).unwrap(), &[2.0, 4.0, 6.0]);
    }
}

#[test]
fn a_profile_of_several_shapes_finishes_each_before_the_next() {
    let p = ProfileParams { tool: end_mill(6.0), depth: 6.0, ramp_angle_deg: 0.0, ..ProfileParams::default() };
    let op = profile(&two_squares(), &p).unwrap();
    assert_eq!(op.passes.len(), 6, "two shapes, three depths");
    assert_shape_by_shape(&op, &[2.0, 4.0, 6.0]);
}

/// Every pass stays at one depth once its ramp is done: the tool never lifts within a pass.
fn stays_down(pass: &Pass) -> bool {
    let z = pass.moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min);
    let down = pass.moves.iter().position(|m| (m.to[2] - z).abs() < 1e-9).unwrap();
    pass.moves[down..].iter().all(|m| (m.to[2] - z).abs() < 1e-9)
}

#[test]
fn a_raster_pocket_zigzags_and_laps_its_edge_without_lifting() {
    let p = PocketParams { tool: end_mill(6.0), depth: 6.0, style: PocketStyle::Raster, ramp_angle_deg: 3.0, ..PocketParams::default() };
    let op = pocket(&rect_region(), &p).unwrap();
    assert_eq!(op.passes.len(), 3, "one pass a depth: the raster, then the edge lap, joined");
    assert!(op.passes.iter().all(stays_down));
    // The pass ends with the edge lap: back where the lap began, on the tool-radius inset (3 mm).
    let last = op.passes[0].moves.last().unwrap().to;
    assert!(last[0] < 3.0 + 1e-6 || last[0] > 37.0 - 1e-6 || last[1] < 3.0 + 1e-6 || last[1] > 17.0 - 1e-6, "{last:?}");
}

#[test]
fn an_offset_pocket_steps_out_loop_to_loop_at_depth_without_lifting() {
    let p = PocketParams { tool: end_mill(6.0), depth: 2.0, ramp_angle_deg: 3.0, ..PocketParams::default() };
    let op = pocket(&rect_region(), &p).unwrap();
    assert_eq!(op.passes.len(), 1, "one depth, one continuous pass: no lift between loops");
    // Once the ramp reaches depth it stays there to the end of the pass.
    let zs: Vec<f64> = op.passes[0].moves.iter().map(|m| m.to[2]).collect();
    let down = zs.iter().position(|z| (*z + 2.0).abs() < 1e-9).unwrap();
    assert!(zs[down..].iter().all(|z| (*z + 2.0).abs() < 1e-9), "{zs:?}");
    assert!(down < zs.len() / 2, "only the first loop ramps");
    // Deeper pockets: one pass a depth, each ramping down from the one before.
    let deep = pocket(&rect_region(), &PocketParams { depth: 6.0, ..p }).unwrap();
    assert_eq!(deep.passes.len(), 3);
    for (pass, top) in deep.passes.iter().zip([0.0, -2.0, -4.0]) {
        assert!((pass.moves[0].to[2] - top).abs() < 1e-9, "starts at the depth before: {:?}", pass.moves[0].to);
    }
}

#[test]
fn a_pocket_never_links_across_an_island() {
    let tool = end_mill(3.0);
    for style in [PocketStyle::Offset, PocketStyle::Raster] {
        let p = PocketParams { tool: tool.clone(), depth: 2.0, style, ramp_angle_deg: 0.0, ..PocketParams::default() };
        let op = pocket(&plate_with_hole(), &p).unwrap();
        // The tool centre keeps its radius clear of the hole (15..25 x 7..13) along every move, but
        // for the 0.01 mm that straight chords round a curve may cut in; a link across the island
        // would cut millimetres in.
        let r = tool.diameter / 2.0 - 0.01;
        for pass in &op.passes {
            for w in pass.moves.windows(2) {
                for i in 0..=20 {
                    let t = i as f64 / 20.0;
                    let x = w[0].to[0] + (w[1].to[0] - w[0].to[0]) * t;
                    let y = w[0].to[1] + (w[1].to[1] - w[0].to[1]) * t;
                    let inside_grown = x > 15.0 - r && x < 25.0 + r && y > 7.0 - r && y < 13.0 + r;
                    let near_corner = (x < 15.0 || x > 25.0) && (y < 7.0 || y > 13.0);
                    let dx = if x < 15.0 {
                        15.0 - x
                    } else if x > 25.0 {
                        x - 25.0
                    } else {
                        0.0
                    };
                    let dy = if y < 7.0 {
                        7.0 - y
                    } else if y > 13.0 {
                        y - 13.0
                    } else {
                        0.0
                    };
                    assert!(!inside_grown || (near_corner && dx.hypot(dy) >= r), "{style:?}: ({x:.3}, {y:.3}) cuts into the island");
                }
            }
        }
    }
}

#[test]
fn passes_are_joined_by_the_moves_between_them() {
    use carvepath_engine::ops::joined_by_travel;
    let a = vec![[0.0, 0.0, -1.0], [10.0, 0.0, -1.0]];
    let b = vec![[10.0, 0.0, -2.0], [0.0, 0.0, -2.0]];
    let c = vec![[0.0, 0.0, -2.0], [0.0, 5.0, -2.0]];
    let far = vec![[50.0, 50.0, -1.0], [60.0, 50.0, -1.0]];
    let line = joined_by_travel(&[a, b, c, Vec::new(), far], 5.0);
    assert_eq!(
        line,
        vec![
            [0.0, 0.0, -1.0],
            [10.0, 0.0, -1.0],
            // Up to Z1 and down again, over the same spot.
            [10.0, 0.0, 5.0],
            [10.0, 0.0, 5.0],
            [10.0, 0.0, -2.0],
            [0.0, 0.0, -2.0],
            // Starts where the last ended: no move.
            [0.0, 0.0, -2.0],
            [0.0, 5.0, -2.0],
            // Up, across at Z1, down.
            [0.0, 5.0, 5.0],
            [50.0, 50.0, 5.0],
            [50.0, 50.0, -1.0],
            [60.0, 50.0, -1.0],
        ]
    );
}

// ---------------------------------------------------------------- drawing ----

/// A circle as a polygon sampled every 0.15 mm, as sketch regions are.
fn circle_region(c: [f64; 2], r: f64) -> Region {
    let n = ((2.0 * std::f64::consts::PI * r) / 0.15).ceil() as usize;
    let outer = (0..n)
        .map(|i| {
            let a = i as f64 / n as f64 * 2.0 * std::f64::consts::PI;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect();
    Region { outer, holes: vec![] }
}

/// Two Euro hinge cups (Ø35, 13 deep) pocketed with a 1/4 in end mill: drawn whole, this is
/// more 3D curves than SolidCraft keeps in one sketch.
fn two_cups() -> Operation {
    let tool = Tool { kind: ToolKind::EndMill, diameter: 6.35, pass_depth: 1.5, stepover: 0.4, ..Tool::default() };
    let p = PocketParams { tool, depth: 13.0, ..PocketParams::default() };
    pocket(&[circle_region([39.85, 88.9], 17.5), circle_region([39.85, 643.1], 17.5)], &p).unwrap()
}

#[test]
fn a_dense_drawing_is_simplified_to_fit_a_sketch() {
    let op = two_cups();
    let moves: usize = op.passes.iter().map(|p| p.moves.len()).sum();
    assert!(moves > DRAWING_MAX_POINTS, "the case must be over the budget unsimplified: {moves}");
    let d = drawing(std::slice::from_ref(&op), 5.0, DRAWING_MAX_POINTS);
    assert!(d.complete && d.ticks, "{d:?}");
    assert!(d.points.len() <= DRAWING_MAX_POINTS, "{} points", d.points.len());
    assert!(d.tolerance > 0.0 && d.tolerance <= 0.05, "a fine tolerance is enough: {}", d.tolerance);
    // Both cups are drawn, all the way down.
    let near = |c: [f64; 2]| d.points.iter().any(|p| (p[0] - c[0]).hypot(p[1] - c[1]) < 17.5 && (p[2] + 13.0).abs() < 1e-6);
    assert!(near([39.85, 88.9]) && near([39.85, 643.1]));
}

#[test]
fn simplifying_keeps_every_point_within_the_tolerance() {
    let op = two_cups();
    let tol = 0.02;
    for pass in op.passes.iter().take(20) {
        let pts: Vec<[f64; 3]> = pass.moves.iter().map(|m| m.to).collect();
        let keep = simplify_indices(&pts, tol);
        assert_eq!(keep.first(), Some(&0));
        assert_eq!(keep.last(), Some(&(pts.len() - 1)));
        assert!(keep.len() < pts.len() / 3 || pts.len() < 10, "arcs sampled at 0.15 mm thin well: {} of {}", keep.len(), pts.len());
        for w in keep.windows(2) {
            for p in &pts[w[0]..=w[1]] {
                assert!(dist_to_segment(*p, pts[w[0]], pts[w[1]]) <= tol + 1e-12);
            }
        }
    }
}

#[test]
fn a_small_drawing_is_the_path_point_for_point() {
    let p = PocketParams { tool: end_mill(6.0), depth: 3.0, ..PocketParams::default() };
    let op = pocket(&rect_region(), &p).unwrap();
    let d = drawing(std::slice::from_ref(&op), 5.0, DRAWING_MAX_POINTS);
    assert_eq!(d.tolerance, 0.0);
    assert!(d.complete && d.ticks);
    // Every move of the toolpath is a point of the drawing.
    for m in op.passes.iter().flat_map(|p| &p.moves) {
        assert!(d.points.iter().any(|q| (0..3).all(|i| (q[i] - m.to[i]).abs() < 1e-9)), "{:?} missing", m.to);
    }
}

#[test]
fn simplifying_keeps_the_rapid_moves() {
    // Two straight feeds of 100 points each, joined by a lift, a rapid across and a plunge.
    let feed = |x0: f64| (0..=100).map(move |i| Move { to: [x0 + i as f64 * 0.1, 0.0, -1.0], rapid: false });
    let mut moves: Vec<Move> = feed(0.0).collect();
    moves.push(Move { to: [10.0, 0.0, 5.0], rapid: true });
    moves.push(Move { to: [20.0, 0.0, 5.0], rapid: true });
    moves.push(Move { to: [20.0, 0.0, -1.0], rapid: false });
    moves.extend(feed(20.0));
    let op = Operation { name: "Test".into(), tool: end_mill(6.0), passes: vec![Pass { moves }], dwell_s: 0.0, warnings: vec![] };
    let d = drawing(std::slice::from_ref(&op), 5.0, 40);
    assert!(d.complete && d.tolerance > 0.0, "{d:?}");
    // The straight runs lost their middles; the rapids' ends are all still there.
    for q in [[0.0, 0.0, -1.0], [10.0, 0.0, -1.0], [10.0, 0.0, 5.0], [20.0, 0.0, 5.0], [20.0, 0.0, -1.0], [30.0, 0.0, -1.0]] {
        assert!(d.points.iter().any(|p| (0..3).all(|i| (p[i] - q[i]).abs() < 1e-9)), "{q:?} missing from {:?}", d.points);
    }
}

#[test]
fn a_drawing_that_cannot_fit_is_cut_short_and_says_so() {
    let op = two_cups();
    let d = drawing(std::slice::from_ref(&op), 5.0, 50);
    assert!(!d.complete && !d.ticks);
    assert_eq!(d.points.len(), 50);
}

// ------------------------------------------------------ holes before outline ----

fn circle_at(c: [f64; 2], r: f64) -> Vec<[f64; 2]> {
    (0..240).map(|i| i as f64 / 240.0 * std::f64::consts::TAU).map(|a| [c[0] + r * a.cos(), c[1] + r * a.sin()]).collect()
}
/// A Ø60 washer with a Ø20 hole, centred at `c`.
fn washer(c: [f64; 2]) -> Region {
    Region { outer: circle_at(c, 30.0), holes: vec![circle_at(c, 10.0)] }
}
fn inside_xy(p: [f64; 2], l: &[[f64; 2]]) -> bool {
    let n = l.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (l[i], l[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            inside = !inside;
        }
    }
    inside
}
/// Each pass's nesting depth among the op's passes: how many other loops are round it. The
/// passes down and the final pass of one loop (areas within half again of each other) count once.
fn pass_nesting(op: &Operation) -> Vec<usize> {
    let xy: Vec<Vec<[f64; 2]>> = op.passes.iter().map(|p| p.moves.iter().map(|m| [m.to[0], m.to[1]]).collect()).collect();
    let area: Vec<f64> = xy.iter().map(|l| signed_area_xy(l).abs()).collect();
    (0..xy.len())
        .map(|i| {
            let mut round: Vec<f64> =
                (0..xy.len()).filter(|&j| area[j] > 1.5 * area[i] && inside_xy(xy[i][xy[i].len() / 2], &xy[j])).map(|j| area[j]).collect();
            round.sort_by(f64::total_cmp);
            round.iter().enumerate().filter(|&(k, a)| k == 0 || *a > 1.5 * round[k - 1]).count()
        })
        .collect()
}
/// The same moves, to within float noise from offsetting the loops together or one by one.
fn same_moves(a: &[Pass], b: &[Pass]) {
    assert_eq!(a.len(), b.len());
    for (p, q) in a.iter().zip(b) {
        assert_eq!(p.moves.len(), q.moves.len());
        for (m, n) in p.moves.iter().zip(&q.moves) {
            assert!(m.rapid == n.rapid && (0..3).all(|k| (m.to[k] - n.to[k]).abs() < 1e-6), "{:?} vs {:?}", m.to, n.to);
        }
    }
}
fn signed_area_xy(l: &[[f64; 2]]) -> f64 {
    let n = l.len();
    (0..n).map(|i| l[i][0] * l[(i + 1) % n][1] - l[(i + 1) % n][0] * l[i][1]).sum::<f64>() / 2.0
}
fn moves_of(passes: &[Pass]) -> Vec<Vec<([f64; 3], bool)>> {
    passes.iter().map(|p| p.moves.iter().map(|m| (m.to, m.rapid)).collect()).collect()
}
fn washer_params() -> ProfileParams {
    let t2 = Tool { kind: ToolKind::EndMill, diameter: 6.35, pass_depth: 3.175, ..Tool::default() };
    ProfileParams { tool: t2, depth: 18.5, side: Side::Outside, ..ProfileParams::default() }
}

#[test]
fn a_profile_cuts_a_washers_hole_before_its_outline() {
    let op = profile(&[washer([60.0, 60.0])], &washer_params()).unwrap();
    let nest = pass_nesting(&op);
    assert_eq!(op.passes.len(), 12, "{nest:?}");
    assert_eq!(nest, [vec![1; 6], vec![0; 6]].concat(), "the Ø20 hole's six passes, then the Ø60 outline's");
    // The hole's passes run round the middle 6.82 mm out, the outline's 33.18 mm out.
    let radius = |p: &Pass| p.moves.iter().map(|m| ((m.to[0] - 60.0).powi(2) + (m.to[1] - 60.0).powi(2)).sqrt()).fold(0.0, f64::max);
    assert!((radius(&op.passes[0]) - 6.825).abs() < 0.01 && (radius(&op.passes[11]) - 33.175).abs() < 0.01);
    // The same moves as each loop cut on its own: only the order changed.
    let hole =
        profile(&[Region { outer: circle_at([60.0, 60.0], 10.0), holes: vec![] }], &ProfileParams { side: Side::Inside, ..washer_params() }).unwrap();
    let rim = profile(&[Region { outer: circle_at([60.0, 60.0], 30.0), holes: vec![] }], &washer_params()).unwrap();
    same_moves(&op.passes[..6], &hole.passes);
    same_moves(&op.passes[6..], &rim.passes);
}

#[test]
fn a_profile_cuts_every_hole_of_a_plate_and_of_letters_before_their_outlines() {
    let holes = [[20.0, 20.0], [80.0, 20.0], [20.0, 60.0], [80.0, 60.0]].map(|c| circle_at(c, 5.0)).to_vec();
    let plate = Region { outer: rect(0.0, 0.0, 100.0, 80.0), holes };
    let op = profile(&[plate], &washer_params()).unwrap();
    assert_eq!(pass_nesting(&op), [vec![1; 24], vec![0; 6]].concat());
    // O and B: each letter's counters, then its outline, O before B as before.
    let letters = ob();
    assert!(letters.iter().all(|r| !r.holes.is_empty()));
    let p = ProfileParams { tool: end_mill(1.0), depth: 2.0, ramp_angle_deg: 0.0, ..ProfileParams::default() };
    let all = profile(&letters, &p).unwrap();
    let each: Vec<Operation> = letters.iter().map(|r| profile(std::slice::from_ref(r), &p).unwrap()).collect();
    assert_eq!(moves_of(&all.passes), moves_of(&each.iter().flat_map(|o| o.passes.clone()).collect::<Vec<_>>()));
    for o in &each {
        let nest = pass_nesting(o);
        assert!(nest[0] > 0 && nest.windows(2).all(|w| w[0] >= w[1]), "{nest:?}");
        assert_eq!(*nest.last().unwrap(), 0);
    }
}

#[test]
fn a_profile_of_two_washers_finishes_the_first_before_starting_the_second() {
    let (a, b) = (washer([60.0, 60.0]), washer([160.0, 60.0]));
    let op = profile(&[a.clone(), b.clone()], &washer_params()).unwrap();
    let first = profile(&[a], &washer_params()).unwrap();
    let second = profile(&[b], &washer_params()).unwrap();
    assert_eq!(moves_of(&op.passes), moves_of(&[first.passes.clone(), second.passes.clone()].concat()));
    assert_eq!(pass_nesting(&first), [vec![1; 6], vec![0; 6]].concat());
}

#[test]
fn a_profile_with_tabs_and_a_final_pass_cuts_the_hole_and_its_final_pass_first() {
    let p = ProfileParams { tabs: 3, tab_shape: TabShape::Ramped, final_pass: 0.5, ..washer_params() };
    let op = profile(&[washer([60.0, 60.0])], &p).unwrap();
    // Per loop: six passes down, then the final pass.
    assert_eq!(op.passes.len(), 14);
    assert_eq!(pass_nesting(&op), [vec![1; 7], vec![0; 7]].concat());
    // The hole keeps its tabs: its deepest passes and its final pass lift to the tab top.
    let tab_top = -(p.depth - p.tab_thickness);
    for k in [5, 6, 12, 13] {
        assert!(op.passes[k].moves.iter().any(|m| (m.to[2] - tab_top).abs() < 1e-9), "pass {k} has no tab");
    }
    for side in [Side::Inside, Side::On] {
        let fp = if side == Side::On { 0.0 } else { 0.5 };
        let op = profile(&[washer([60.0, 60.0])], &ProfileParams { side, final_pass: fp, ..p.clone() }).unwrap();
        let nest = pass_nesting(&op);
        assert!(nest[0] == 1 && nest.windows(2).all(|w| w[0] >= w[1]), "{side:?}: {nest:?}");
    }
}

/// A C whose 4 mm opening a 6.35 mm cutter bridges: one closed contour, no holes, yet its outside
/// offset has a loop inside the outline.
fn bridged_c() -> Region {
    let pts = [[20, 20], [100, 20], [100, 58], [85, 58], [85, 35], [35, 35], [35, 85], [85, 85], [85, 62], [100, 62], [100, 100], [20, 100]];
    Region { outer: pts.iter().map(|&[x, y]| [x as f64, y as f64]).collect(), holes: vec![] }
}

#[test]
fn a_profile_of_a_shape_without_holes_keeps_its_order_where_the_offset_nests_a_loop() {
    let op = profile(&[bridged_c()], &washer_params()).unwrap();
    assert_eq!(op.passes.len(), 12);
    // The offset nests one loop in the other, but the pick has no holes: the outline (out to
    // X 103.175) is cut first, as before, then the loop inside it.
    assert_eq!(pass_nesting(&op), [vec![0; 6], vec![1; 6]].concat());
    let max_x = |p: &Pass| p.moves.iter().map(|m| m.to[0]).fold(f64::MIN, f64::max);
    assert!(op.passes[..6].iter().all(|p| (max_x(p) - 103.175).abs() < 1e-6));
    assert!(op.passes[6..].iter().all(|p| max_x(p) < 90.0));
}
