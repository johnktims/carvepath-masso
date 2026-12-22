//! Tabs placed one by one on a Profile, and by a line drawn across the parts.

use carvepath_engine::job::*;
use carvepath_engine::ops::*;
use carvepath_engine::placed_tabs::*;
use carvepath_engine::setup::Setup;
use carvepath_engine::{P2, Region, Sketch, parse_sketch};

mod common;
use common::{bridge, slotted};

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<P2> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}
fn part(outer: Vec<P2>) -> Region {
    Region { outer, holes: vec![] }
}
fn circle(c: P2, r: f64) -> Vec<P2> {
    let n = ((std::f64::consts::TAU * r) / 0.15).ceil() as usize;
    (0..n).map(|i| std::f64::consts::TAU * i as f64 / n as f64).map(|t| [c[0] + r * t.cos(), c[1] + r * t.sin()]).collect()
}
/// Two 40 x 30 parts side by side, 20 mm apart.
fn two() -> Vec<Region> {
    vec![part(rect(0.0, 0.0, 40.0, 30.0)), part(rect(60.0, 0.0, 100.0, 30.0))]
}
fn cross(r: &[Region], a: P2, b: P2) -> Vec<P2> {
    crossings(r, a, b).points
}
fn near(a: &[P2], b: &[P2]) {
    assert_eq!(a.len(), b.len(), "{a:?} for {b:?}");
    for (p, q) in a.iter().zip(b) {
        assert!((p[0] - q[0]).hypot(p[1] - q[1]) < 1e-3, "{a:?} for {b:?}");
    }
}
fn params() -> ProfileParams {
    ProfileParams {
        tool: Tool { kind: ToolKind::EndMill, diameter: 6.0, pass_depth: 2.5, ..Tool::default() },
        depth: 10.0,
        tab_length: 8.0,
        tab_thickness: 3.0,
        // Once round each pass, so its tabs can be counted.
        ramp_angle_deg: 0.0,
        ..ProfileParams::default()
    }
}

/// The lowest the tool goes with any of its flat end over `q`, in the whole toolpath.
fn floor_at(op: &Operation, q: P2) -> f64 {
    let r = op.tool.diameter / 2.0 - 1e-6;
    let mut low = 0.0_f64;
    for pass in &op.passes {
        for w in pass.moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            let n = ((a[0] - b[0]).hypot(a[1] - b[1]) / 0.05).ceil().max(1.0) as usize;
            for i in 0..=n {
                let t = i as f64 / n as f64;
                let p: [f64; 3] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
                if (p[0] - q[0]).hypot(p[1] - q[1]) < r {
                    low = low.min(p[2]);
                }
            }
        }
    }
    low
}

// -------------------------------------------------------------- crossings ----

#[test]
fn a_line_through_two_parts_crosses_four_edges_level_with_each_other() {
    near(&cross(&two(), [-10.0, 15.0], [110.0, 15.0]), &[[0.0, 15.0], [40.0, 15.0], [60.0, 15.0], [100.0, 15.0]]);
    // Drawn the other way: the same places.
    near(&cross(&two(), [110.0, 15.0], [-10.0, 15.0]), &[[100.0, 15.0], [60.0, 15.0], [40.0, 15.0], [0.0, 15.0]]);
    // Only as far as it is drawn.
    near(&cross(&two(), [20.0, 15.0], [50.0, 15.0]), &[[40.0, 15.0]]);
    assert!(cross(&two(), [5.0, 15.0], [35.0, 15.0]).is_empty(), "inside a part");
    // Ends snapped onto edges reach them.
    near(&cross(&two(), [0.0, 15.0], [40.0, 15.0]), &[[0.0, 15.0], [40.0, 15.0]]);
    assert!(cross(&two(), [7.0, 7.0], [7.0, 7.0]).is_empty(), "no length");
}

#[test]
fn every_crossing_of_one_contour_counts_holes_too() {
    // A U: up one leg, across the gap, up the other.
    let u = part(vec![[0.0, 0.0], [60.0, 0.0], [60.0, 40.0], [40.0, 40.0], [40.0, 10.0], [20.0, 10.0], [20.0, 40.0], [0.0, 40.0]]);
    near(&cross(&[u], [-5.0, 25.0], [65.0, 25.0]), &[[0.0, 25.0], [20.0, 25.0], [40.0, 25.0], [60.0, 25.0]]);
    let washer = Region { outer: circle([0.0, 0.0], 30.0), holes: vec![circle([0.0, 0.0], 10.0)] };
    near(&cross(&[washer], [-40.0, 0.0], [40.0, 0.0]), &[[-30.0, 0.0], [-10.0, 0.0], [10.0, 0.0], [30.0, 0.0]]);
}

#[test]
fn touching_is_no_crossing_and_a_corner_is_one() {
    let c = part(circle([0.0, 0.0], 20.0));
    for y in [20.0, -20.0, 20.0 + 1e-9, 20.0 - 1e-9] {
        assert!(cross(std::slice::from_ref(&c), [-30.0, y], [30.0, y]).is_empty(), "tangent at {y}");
    }
    let r = [part(rect(0.0, 0.0, 40.0, 40.0))];
    // Touching one corner from outside.
    assert!(cross(&r, [-10.0, 10.0], [10.0, -10.0]).is_empty());
    // Through two corners: once each, though each belongs to two edges.
    near(&cross(&r, [-10.0, -10.0], [50.0, 50.0]), &[[0.0, 0.0], [40.0, 40.0]]);
    // Along an edge: nothing to cross, and said so.
    let along = crossings(&r, [-10.0, 0.0], [50.0, 0.0]);
    assert_eq!((along.points.len(), along.along), (0, 1));
    // Along part of a stepped outline that it does leave on the other side: no tab on the stretch.
    let step = [part(vec![[0.0, 0.0], [40.0, 0.0], [40.0, 20.0], [20.0, 20.0], [20.0, 40.0], [0.0, 40.0]])];
    let along = crossings(&step, [-10.0, 20.0], [50.0, 20.0]);
    near(&along.points, &[[0.0, 20.0]]);
    assert_eq!(along.along, 1);
    // Beyond the end of the drawn line.
    assert_eq!(crossings(&r, [-10.0, 0.0], [-5.0, 0.0]).along, 0);
}

#[test]
fn an_edge_two_parts_share_is_crossed_once() {
    let r = [part(rect(0.0, 0.0, 20.0, 20.0)), part(rect(20.0, 0.0, 40.0, 20.0))];
    near(&cross(&r, [-5.0, 10.0], [45.0, 10.0]), &[[0.0, 10.0], [20.0, 10.0], [40.0, 10.0]]);
}

// ---------------------------------------------------------------- the cut ----

#[test]
fn placed_tabs_hold_full_thickness_where_the_line_crossed_and_nowhere_else() {
    let hole = vec![Region { outer: rect(0.0, 0.0, 60.0, 50.0), holes: vec![] }];
    for (regions, side) in [(two(), Side::Outside), (hole, Side::Inside), (two(), Side::On)] {
        let placed = cross(&regions, [-10.0, 15.0], [110.0, 15.0]);
        for shape in [TabShape::Flat, TabShape::Ramped] {
            for (final_pass, allowance) in [(0.0, 0.0), (0.0, 0.4), (0.6, 0.0)] {
                if side == Side::On && (final_pass > 0.0 || allowance > 0.0) {
                    continue;
                }
                for (direction, ramp_angle_deg) in [(Direction::Climb, 0.0), (Direction::Climb, 3.0), (Direction::Conventional, 0.0)] {
                    let p = ProfileParams {
                        ramp_angle_deg,
                        side,
                        tab_shape: shape,
                        final_pass,
                        allowance,
                        direction,
                        placed_tabs: placed.clone(),
                        ..params()
                    };
                    let what = format!("{side:?} {shape:?} {final_pass} {allowance} {direction:?} {ramp_angle_deg}");
                    let op = profile(&regions, &p).unwrap();
                    assert!(op.warnings.is_empty(), "{what}: {:?}", op.warnings);
                    assert!((op.deepest() - 10.0).abs() < 1e-9, "{what}");
                    let spots = tab_spots(&regions, &p);
                    for s in &spots {
                        assert_eq!(s.centres.len(), 1);
                        let c = s.centres[0].at;
                        // Straight out from the crossing by the cutter's compensation, level with it.
                        let d = if side == Side::On { 0.0 } else { 3.0 + allowance };
                        assert!((c[1] - 15.0).abs() < 1e-6, "{what}: {c:?}");
                        assert!(((c[0] - s.at[0]).abs() - d).abs() < 1e-6, "{what}: {c:?} from {:?}", s.at);
                        // The tab's whole length keeps its thickness, across the cut.
                        for dy in [-3.95, -2.0, 0.0, 2.0, 3.95] {
                            for dx in [-2.5, 0.0, 2.5] {
                                let z = floor_at(&op, [c[0] + dx, c[1] + dy]);
                                assert!(z >= -7.0 - 1e-6, "{what}: cut to {z} in the tab at {c:?}");
                            }
                        }
                        // Past it (and a ramped tab's ramps) the cut goes through.
                        let past = 4.0 + if shape == TabShape::Ramped { 2.0 * 10.0 } else { 0.1 };
                        if past < 15.0 {
                            assert!(floor_at(&op, [c[0], c[1] + past]) < -9.9, "{what}: beside the tab");
                        }
                    }
                    if ramp_angle_deg == 0.0 {
                        assert_eq!(held(op.passes.last().unwrap(), -7.0), 2, "{what}: tabs on the last loop");
                    }
                }
            }
        }
    }
}

/// How far a pass runs level at `top`, but for what thinning its points takes off a ramp's end.
fn length_at(p: &Pass, top: f64) -> f64 {
    let level = |z: f64| (z - top).abs() < 0.005;
    p.moves.windows(2).filter(|w| level(w[0].to[2]) && level(w[1].to[2])).map(|w| (w[0].to[0] - w[1].to[0]).hypot(w[0].to[1] - w[1].to[1])).sum()
}

#[test]
fn a_tab_is_whole_wherever_the_cut_starts() {
    let hexagon = (0..6).map(|i| f64::from(i) * std::f64::consts::FRAC_PI_3).map(|t| [50.0 + 40.0 * t.cos(), 50.0 + 40.0 * t.sin()]).collect();
    let mut short = Vec::new();
    let mut tried = 0;
    for (name, outline) in [("rectangle", rect(20.0, 20.0, 80.0, 60.0)), ("hexagon", hexagon)] {
        // Right round the outline, past the first point of every loop cut along it.
        let round: Vec<P2> = (0..outline.len())
            .flat_map(|i| {
                let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
                let n = (a[0] - b[0]).hypot(a[1] - b[1]).round() as usize;
                (0..n).map(move |k| k as f64 / n as f64).map(move |t| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
            })
            .collect();
        let r = [part(outline)];
        for side in [Side::Inside, Side::Outside] {
            for direction in [Direction::Climb, Direction::Conventional] {
                for tab_shape in [TabShape::Flat, TabShape::Ramped] {
                    for (final_pass, ramp_angle_deg) in [(0.0, 0.0), (0.5, 0.0), (0.5, 3.0)] {
                        for &at in &round {
                            let p = ProfileParams { side, direction, tab_shape, final_pass, ramp_angle_deg, placed_tabs: vec![at], ..quarter_inch() };
                            let op = profile(&r, &p).unwrap();
                            // With a ramp down, only the final pass goes round just once.
                            let once = if ramp_angle_deg > 0.0 { op.passes.len() - 1 } else { 0 };
                            for (i, pass) in op.passes.iter().enumerate().skip(once) {
                                if pass.moves.iter().all(|m| m.to[2] > -7.0 - 1e-6) {
                                    continue;
                                }
                                tried += 1;
                                let l = length_at(pass, -7.0);
                                // The tab and the cutter; up to one short move more where a ramp ends on a curve.
                                if !(12.34..12.55).contains(&l) {
                                    short.push(format!(
                                        "{name} {side:?} {direction:?} {tab_shape:?} {final_pass} {ramp_angle_deg} {at:?} pass {i}: {l:.2}"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(short.is_empty(), "{} of {tried} passes don't lift for the whole tab: {:#?}", short.len(), &short[..short.len().min(40)]);
}

/// How many separate stretches of a pass run level at `top`.
fn held(p: &Pass, top: f64) -> usize {
    let on: Vec<bool> = p.moves.windows(2).filter(|w| w[0].to[..2] != w[1].to[..2]).map(|w| w.iter().all(|m| (m.to[2] - top).abs() < 1e-9)).collect();
    let runs = (0..on.len()).filter(|&i| on[i] && (i == 0 || !on[i - 1])).count();
    // A tab over the loop's start is at both ends of the pass.
    runs - usize::from(runs > 1 && on[0] && on[on.len() - 1])
}

#[test]
fn a_part_away_from_the_line_gets_no_tab() {
    let r = two();
    let p = ProfileParams { placed_tabs: cross(&r[..1], [-10.0, 15.0], [110.0, 15.0]), ..params() };
    let spots = tab_spots(&r, &p);
    assert!(spots.iter().all(|s| s.centres.len() == 1 && s.centres[0].shape == 0), "{spots:?}");
    let op = profile(&r, &p).unwrap();
    assert_eq!(held(op.passes.last().unwrap(), -7.0), 0, "the second part's last pass");
}

#[test]
fn placed_tabs_join_the_automatic_ones_and_none_changes_nothing() {
    let r = two();
    for auto in [ProfileParams { tabs: 2, ..params() }, ProfileParams { tab_spacing: 60.0, tab_avoid_corners: true, ..params() }] {
        let before = profile(&r, &auto).unwrap();
        let more = profile(&r, &ProfileParams { placed_tabs: vec![[40.0, 25.0]], ..auto.clone() }).unwrap();
        let first = before.passes.len() / 2 - 1;
        assert_eq!(held(&more.passes[first], -7.0), held(&before.passes[first], -7.0) + 1);
        assert_eq!(
            before.passes.last().unwrap().moves.iter().map(|m| m.to).collect::<Vec<_>>(),
            more.passes.last().unwrap().moves.iter().map(|m| m.to).collect::<Vec<_>>(),
            "the other part is cut as before"
        );
        // Saved without placed tabs, the settings read as they always did.
        assert!(serde_json::to_value(&auto).unwrap().get("placed_tabs").is_none());
        // Turned into placed ones, they hold in the same places.
        let placed = automatic_tabs(&r, &auto);
        let turned = ProfileParams { tabs: 0, tab_spacing: 0.0, placed_tabs: placed, ..auto.clone() };
        let turned = profile(&r, &turned).unwrap();
        assert_eq!(held(turned.passes.last().unwrap(), -7.0), held(before.passes.last().unwrap(), -7.0));
    }
}

#[test]
fn a_corner_keeps_its_tab_on_every_pass() {
    // At a corner the cutter goes round (outside), and one it can't get into (inside, with the
    // passes down meeting further out than the final one).
    for side in [Side::Outside, Side::Inside] {
        for final_pass in [0.0, 1.0] {
            let p = ProfileParams { side, final_pass, tab_length: 12.0, placed_tabs: vec![[0.0, 0.0]], ..params() };
            let op = profile(&two()[..1], &p).unwrap();
            assert!(op.warnings.is_empty(), "{side:?} {final_pass}: {:?}", op.warnings);
            let c = tab_spots(&two()[..1], &p)[0].centres[0].at;
            assert!((c[0] - c[1]).abs() < 1e-3, "{side:?}: on the diagonal, {c:?}");
            for pass in op.passes.iter().filter(|p| p.moves.iter().any(|m| m.to[2] < -7.1)) {
                assert_eq!(held(pass, -7.0), 1, "{side:?} {final_pass}");
            }
            assert!(floor_at(&op, c) >= -7.0 - 1e-6, "{side:?} {final_pass}: cut through at {c:?}");
        }
    }
}

// --------------------------------------------------------------- troubles ----

fn trouble(r: &[Region], p: &ProfileParams) -> Vec<Option<Trouble>> {
    tab_spots(r, p).into_iter().map(|s| s.trouble).collect()
}

#[test]
fn tabs_that_cannot_be_cut_as_asked_are_named() {
    let with = |p: ProfileParams, at: Vec<P2>| ProfileParams { placed_tabs: at, ..p };
    // Inside, right beside a corner: the cutter stops 3 mm from both walls.
    let inside = ProfileParams { side: Side::Inside, ..params() };
    let r = two();
    // Long enough to hold round it.
    let p = with(ProfileParams { tab_length: 12.0, ..inside.clone() }, vec![[1.0, 0.0], [28.0, 0.0]]);
    let t = trouble(&r, &p);
    assert!(matches!(t[0], Some(Trouble::Moved(d)) if (d - 2.0).abs() < 1e-3), "{t:?}");
    assert_eq!(t[1], None);
    assert_eq!(profile(&r, &p).unwrap().warnings, ["placed tab 1 is made up to 2.0 mm from where it is placed, the nearest the cutter comes"]);
    // In a slot too narrow for the cutter, and in a shape it does not fit in at all.
    let keyhole = [part(vec![[0.0, 0.0], [40.0, 0.0], [40.0, 13.0], [70.0, 13.0], [70.0, 17.0], [40.0, 17.0], [40.0, 30.0], [0.0, 30.0]])];
    let p = with(inside.clone(), vec![[60.0, 13.0]]);
    assert_eq!(trouble(&keyhole, &p), [Some(Trouble::OutOfReach)]);
    assert!(profile(&keyhole, &p).unwrap().warnings[0].contains("the cutter does not come near enough"));
    assert_eq!(trouble(&[part(rect(0.0, 0.0, 5.0, 5.0))], &with(inside.clone(), vec![[2.0, 0.0]])), [Some(Trouble::OutOfReach)]);
    // Longer than the whole cut.
    assert_eq!(trouble(&[part(rect(0.0, 0.0, 8.0, 8.0))], &with(inside, vec![[4.0, 0.0]])), [Some(Trouble::WholeLoop)]);
    // Closer than their length.
    assert_eq!(trouble(&r, &with(params(), vec![[10.0, 0.0], [15.0, 0.0]])), [Some(Trouble::Joined); 2]);
    // Into an automatic tab.
    let auto = automatic_tabs(&r[..1], &ProfileParams { tabs: 1, ..params() });
    assert_eq!(trouble(&r, &with(ProfileParams { tabs: 1, ..params() }, auto)), [Some(Trouble::Joined)]);
}

#[test]
fn a_tab_another_parts_cut_runs_through_is_named_and_aligned_ones_are_not() {
    // Two parts 8 mm apart with a 6 mm cutter: their cuts overlap.
    let r = [part(rect(0.0, 0.0, 40.0, 30.0)), part(rect(48.0, 0.0, 88.0, 30.0))];
    let one = ProfileParams { placed_tabs: vec![[40.0, 15.0]], ..params() };
    assert_eq!(trouble(&r, &one), [Some(Trouble::CutAway)]);
    let c = tab_spots(&r, &one)[0].centres[0].at;
    assert!(floor_at(&profile(&r, &one).unwrap(), [c[0] + 2.9, c[1]]) < -9.9, "it really is cut");
    // The line gives both a tab, level: neither cuts the other's.
    for gap in [6.0, 8.0, 11.0] {
        let r = [part(rect(0.0, 0.0, 40.0, 30.0)), part(rect(40.0 + gap, 0.0, 90.0, 30.0))];
        let p = ProfileParams { placed_tabs: cross(&r, [-10.0, 15.0], [110.0, 15.0]), ..params() };
        assert_eq!(trouble(&r, &p), [None; 4], "{gap} mm apart");
        let op = profile(&r, &p).unwrap();
        for s in tab_spots(&r, &p) {
            assert!(floor_at(&op, s.centres[0].at) >= -7.0 - 1e-6);
        }
    }
    // On the line, a shared edge is cut twice and held both times.
    let shared = [part(rect(0.0, 0.0, 40.0, 30.0)), part(rect(40.0, 0.0, 80.0, 30.0))];
    let p = ProfileParams { side: Side::On, placed_tabs: cross(&shared, [-10.0, 15.0], [110.0, 15.0]), ..params() };
    let spots = tab_spots(&shared, &p);
    assert_eq!(spots.iter().map(|s| (s.centres.len(), s.trouble)).collect::<Vec<_>>(), [(1, None), (2, None), (1, None)]);
    assert!(floor_at(&profile(&shared, &p).unwrap(), [40.0, 15.0]) >= -7.0 - 1e-6);
}

/// How much of each tab the whole toolpath leaves, 0 to 1, for tabs on a straight stretch of cut.
fn left(regions: &[Region], p: &ProfileParams) -> Vec<f64> {
    let op = profile(regions, p).unwrap();
    let r = p.tool.diameter / 2.0;
    let mut deep = Vec::new();
    for w in op.passes.iter().flat_map(|q| q.moves.windows(2)) {
        let (a, b) = (w[0].to, w[1].to);
        let n = ((a[0] - b[0]).hypot(a[1] - b[1]) / 0.1).ceil().max(1.0) as usize;
        let at = (0..=n).map(|i| i as f64 / n as f64).map(|t| -> [f64; 3] { std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t) });
        deep.extend(at.filter(|q| q[2] < p.tab_thickness - p.depth - 1e-6));
    }
    let one = |c: &Centre| {
        let (n, mut kept) = (20, 0);
        for i in 0..n {
            for j in 0..n {
                let (u, v) = (p.tab_length * ((i as f64 + 0.5) / n as f64 - 0.5), 2.0 * r * ((j as f64 + 0.5) / n as f64 - 0.5));
                let q = [c.at[0] + c.along[0] * u - c.along[1] * v, c.at[1] + c.along[1] * u + c.along[0] * v];
                kept += usize::from(deep.iter().all(|d| (d[0] - q[0]).hypot(d[1] - q[1]) >= r - 0.02));
            }
        }
        kept as f64 / (n * n) as f64
    };
    tab_spots(regions, p).iter().map(|s| s.centres.iter().map(one).fold(1.0, f64::min)).collect()
}

/// An 80 x 60 part with a notch `w` wide in its top edge.
fn notched(w: f64) -> Region {
    part(vec![[20.0, 20.0], [100.0, 20.0], [100.0, 80.0], [60.0 + w, 80.0], [60.0 + w, 35.0], [60.0, 35.0], [60.0, 80.0], [20.0, 80.0]])
}
fn quarter_inch() -> ProfileParams {
    ProfileParams { tool: Tool { diameter: 6.35, ..params().tool }, tab_length: 6.0, ..params() }
}

#[test]
fn a_tab_its_own_cut_comes_back_through_is_named() {
    let gone = Some(Trouble::CutAway);
    let r = [notched(8.0)];
    for final_pass in [0.0, 0.5] {
        let on = |a: P2, b: P2| ProfileParams { final_pass, placed_tabs: cross(&r, a, b), ..quarter_inch() };
        // The line ends in the notch: the cut down its other side takes most of the tab.
        let p = on([10.0, 60.0], [64.0, 60.0]);
        assert_eq!(trouble(&r, &p), [None, gone]);
        assert!(left(&r, &p)[1] < 0.3, "it really is cut: {:?}", left(&r, &p));
        assert_eq!(profile(&r, &p).unwrap().warnings, ["placed tab 2 is cut into where the cut runs past it again"]);
        // Slanting across it, the two tabs are not level.
        let p = on([50.0, 50.0], [80.0, 70.0]);
        assert_eq!(trouble(&r, &p), [gone; 2]);
        assert!(left(&r, &p).iter().all(|&l| l < 0.5));
        // Straight across, each side holds up the other's: whole, but they join the part to itself,
        // with none of the sheet left between them.
        let p = on([10.0, 60.0], [110.0, 60.0]);
        assert_eq!(trouble(&r, &p), [None, Some(Trouble::Thin), Some(Trouble::Thin), None]);
        let alone = ProfileParams { placed_tabs: p.placed_tabs[1..3].to_vec(), ..p.clone() };
        assert_eq!(bridge(&profile(&r, &alone).unwrap(), -7.0, [40.0, 40.0], [8.0, 8.0]), 0.0);
        assert!(left(&r, &p).iter().all(|&l| l > 0.99), "{:?}", left(&r, &p));
        assert_eq!(
            profile(&r, &p).unwrap().warnings,
            [
                "placed tabs 2 and 3 hold on only through material thinner than half their length, which will not hold well: move them to where more is left on both sides of the cut"
            ]
        );
    }
    // Inside a slot, one tab and two across from each other, with no waste left for them to hold.
    let slot = [part(rect(0.0, 0.0, 60.0, 7.0))];
    let p = ProfileParams { side: Side::Inside, placed_tabs: vec![[30.0, 0.0]], ..params() };
    assert_eq!(trouble(&slot, &p), [gone]);
    assert!(left(&slot, &p)[0] < 0.3);
    let p = ProfileParams { placed_tabs: vec![[30.0, 0.0], [30.0, 7.0]], ..p };
    assert_eq!(trouble(&slot, &p), [Some(Trouble::Thin); 2]);
    assert!(left(&slot, &p).iter().all(|&l| l > 0.99));
}

const THIN: Option<Trouble> = Some(Trouble::Thin);

/// The trouble with one placed tab, and what holds by it, measured on the toolpath.
fn one_tab(outline: Vec<P2>, at: P2, p: ProfileParams, inside: P2) -> (Option<Trouble>, f64) {
    let (r, p) = ([part(outline)], ProfileParams { placed_tabs: vec![at], ..p });
    (trouble(&r, &p)[0], bridge(&profile(&r, &p).unwrap(), -7.0, inside, [-12.0, -12.0]))
}

#[test]
fn a_tab_on_a_thin_strip_in_a_slot_is_named() {
    // A quarter-inch cutter goes down both sides: this much less two cutters is left between.
    for (w, final_pass, named) in [
        (13.0, 0.0, true),
        (13.0, 0.5, true),
        (14.0, 0.0, true),
        (14.0, 0.5, true),
        (15.4, 0.0, true),
        (16.0, 0.0, false),
        (16.4, 0.5, true),
        (17.0, 0.5, false),
        (20.0, 0.0, false),
        (20.0, 0.5, false),
    ] {
        for tab_shape in [TabShape::Flat, TabShape::Ramped] {
            for direction in [Direction::Climb, Direction::Conventional] {
                let p = ProfileParams { final_pass, tab_shape, direction, ..quarter_inch() };
                let (t, wide) = one_tab(slotted(w, 0.0), [30.0 - w / 2.0, 25.0], p, [30.0, 5.0]);
                let strip = (w - 2.0 * (6.35 + final_pass)).clamp(0.0, 6.0);
                // A ramped tab holds by some of its ramps too.
                assert!((wide - strip).abs() < 0.35 || tab_shape == TabShape::Ramped, "{w} wide, {final_pass} final: {wide}, {strip}");
                assert_eq!(t, named.then_some(Trouble::Thin), "{w} wide, {final_pass} final, {tab_shape:?} {direction:?}: held by {wide}");
            }
        }
    }
    // Wide where the tab is, but the way out to the sheet is thin.
    let bulb = |mouth: f64| {
        let (a, b) = (40.0 - mouth / 2.0, 40.0 + mouth / 2.0);
        vec![
            [0.0, 0.0],
            [80.0, 0.0],
            [80.0, 70.0],
            [b, 70.0],
            [b, 50.0],
            [60.0, 50.0],
            [60.0, 10.0],
            [20.0, 10.0],
            [20.0, 50.0],
            [a, 50.0],
            [a, 70.0],
            [0.0, 70.0],
        ]
    };
    assert_eq!(one_tab(bulb(14.0), [20.0, 30.0], quarter_inch(), [10.0, 5.0]).0, THIN);
    assert_eq!(one_tab(bulb(18.0), [20.0, 30.0], quarter_inch(), [10.0, 5.0]).0, None);
}

#[test]
fn a_tab_on_a_thin_arm_is_named() {
    // Inside: the waste in an arm of the opening, as a strip in a slot. Outside: an arm of the part.
    let arm = |w: f64| vec![[0.0, 0.0], [50.0, 0.0], [50.0, 20.0], [90.0, 20.0], [90.0, 20.0 + w], [50.0, 20.0 + w], [50.0, 60.0], [0.0, 60.0]];
    for final_pass in [0.0, 0.5] {
        for (side, w, named) in [(Side::Inside, 14.0, true), (Side::Inside, 20.0, false), (Side::Outside, 2.0, true), (Side::Outside, 8.0, false)] {
            let (t, wide) = one_tab(arm(w), [70.0, 20.0], ProfileParams { side, final_pass, ..quarter_inch() }, [25.0, 30.0]);
            assert_eq!(t, named.then_some(Trouble::Thin), "{side:?} {w} wide, {final_pass} final: held by {wide}");
            assert_eq!(wide < 3.0, named, "{side:?} {w} wide, {final_pass} final: held by {wide}");
        }
    }
    // Two rooms with a thin neck between: a tab on the small one holds the big one by the neck,
    // unless that has a tab of its own.
    let rooms = |at: Vec<P2>| {
        let outline = vec![
            [0.0, 0.0],
            [40.0, 0.0],
            [40.0, 19.0],
            [60.0, 19.0],
            [60.0, 10.0],
            [80.0, 10.0],
            [80.0, 30.0],
            [60.0, 30.0],
            [60.0, 21.0],
            [40.0, 21.0],
            [40.0, 40.0],
            [0.0, 40.0],
        ];
        trouble(&[part(outline)], &ProfileParams { placed_tabs: at, ..quarter_inch() })
    };
    assert_eq!(rooms(vec![[80.0, 20.0]]), [THIN]);
    assert_eq!(rooms(vec![[0.0, 20.0]]), [None]);
    assert_eq!(rooms(vec![[80.0, 20.0], [0.0, 20.0]]), [None; 2]);
    // The same with two like halves: each needs one.
    let halves = |at: Vec<P2>| {
        let outline = vec![
            [0.0, 0.0],
            [40.0, 0.0],
            [40.0, 19.0],
            [60.0, 19.0],
            [60.0, 0.0],
            [100.0, 0.0],
            [100.0, 40.0],
            [60.0, 40.0],
            [60.0, 21.0],
            [40.0, 21.0],
            [40.0, 40.0],
            [0.0, 40.0],
        ];
        trouble(&[part(outline)], &ProfileParams { placed_tabs: at, ..quarter_inch() })
    };
    assert_eq!([halves(vec![[0.0, 20.0]]), halves(vec![[100.0, 20.0]])], [[THIN], [THIN]]);
    assert_eq!(halves(vec![[0.0, 20.0], [100.0, 20.0]]), [None; 2]);
}

#[test]
fn large_open_areas_are_not_searched() {
    // Metres across, which any search of the area itself would take minutes and gigabytes for.
    let s = 6000.0;
    let m = s / 2.0;
    // A frame round an opening whose only way out is a 14 mm gap.
    let frame = |gap: f64| {
        let (a, b) = (m + 20.0 - gap / 2.0, m + 20.0 + gap / 2.0);
        let (i, o) = (s + 20.0, s + 40.0);
        [part(vec![[0.0, 0.0], [o, 0.0], [o, o], [b, o], [b, i], [i, i], [i, 20.0], [20.0, 20.0], [20.0, i], [a, i], [a, o], [0.0, o]])]
    };
    for final_pass in [0.0, 0.5] {
        let p = |at: Vec<P2>| ProfileParams { final_pass, placed_tabs: at, ..quarter_inch() };
        let inside = vec![[20.0, 1000.0], [20.0, 3000.0], [3000.0, 20.0]];
        assert_eq!(trouble(&frame(14.0), &p(inside.clone())), [THIN; 3]);
        assert_eq!(trouble(&frame(20.0), &p(inside)), [None; 3]);
        assert_eq!(trouble(&frame(14.0), &p(vec![[0.0, 3000.0]])), [None]);
    }
    // Two panels joined by a neck, tabs on the smaller.
    let panels = [part(vec![
        [0.0, 0.0],
        [s, 0.0],
        [s, m - 1.0],
        [s + 30.0, m - 1.0],
        [s + 30.0, 0.0],
        [2.0 * s + 60.0, 0.0],
        [2.0 * s + 60.0, s + 30.0],
        [s + 30.0, s + 30.0],
        [s + 30.0, m + 1.0],
        [s, m + 1.0],
        [s, s],
        [0.0, s],
    ])];
    let small: Vec<P2> = (1..10).map(|i| [0.0, 600.0 * f64::from(i)]).collect();
    assert_eq!(trouble(&panels, &ProfileParams { placed_tabs: small.clone(), ..quarter_inch() }), [THIN; 9]);
    let both = [small, vec![[2.0 * s + 60.0, m]]].concat();
    assert_eq!(trouble(&panels, &ProfileParams { placed_tabs: both, ..quarter_inch() }), [None; 10]);
}

#[test]
fn a_tab_between_two_parts_is_named_by_what_is_left_between_them() {
    let r = |gap: f64| [part(rect(0.0, 0.0, 60.0, 60.0)), part(rect(60.0 + gap, 0.0, 120.0 + gap, 60.0))];
    for final_pass in [0.0, 0.5] {
        let p = |at: Vec<P2>| ProfileParams { final_pass, placed_tabs: at, ..quarter_inch() };
        // A strip of the sheet, and enough of it.
        assert_eq!(trouble(&r(14.0), &p(vec![[60.0, 30.0]])), [THIN]);
        assert_eq!(trouble(&r(20.0), &p(vec![[60.0, 30.0]])), [None]);
        // Level with each other, they hold on to the other part, which must be held to the sheet: by
        // a tab of its own, or by this part's others.
        for gap in [6.35, 7.0, 10.0, 14.0] {
            let level = vec![[60.0, 30.0], [60.0 + gap, 30.0]];
            let with = |more: P2| p([level.clone(), vec![more]].concat());
            let bridged = |p: &ProfileParams| bridge(&profile(&r(gap), p).unwrap(), -7.0, [30.0, 30.0], [30.0, -9.0]);
            assert_eq!(trouble(&r(gap), &p(level.clone())), [THIN; 2], "{gap} mm apart, loose as a pair");
            assert!(bridged(&p(level.clone())) < 1.5);
            for more in [[120.0 + gap, 30.0], [0.0, 30.0]] {
                assert_eq!(trouble(&r(gap), &with(more)), [None; 3], "{gap} mm apart, held at {more:?}");
                let wide = bridged(&with(more));
                assert!(wide > 3.35, "{gap} mm apart, {final_pass} final, {more:?}: {wide}");
            }
        }
        // The other part's own tab has to hold too: this one is on a strip.
        let three = [r(14.0).to_vec(), vec![part(rect(134.0 + 14.0, 0.0, 200.0, 60.0))]].concat();
        assert_eq!(trouble(&three, &p(vec![[60.0, 30.0], [74.0, 30.0], [134.0, 30.0]])), [THIN; 3]);
    }
    // A small part in the big one's hole holds on to the hole's waste.
    let hole = vec![[20.0, 20.0], [20.0, 100.0], [100.0, 100.0], [100.0, 20.0]];
    let nested = [Region { outer: rect(0.0, 0.0, 120.0, 120.0), holes: vec![hole] }, part(rect(45.0, 45.0, 75.0, 75.0))];
    let p = ProfileParams { placed_tabs: vec![[45.0, 60.0], [20.0, 60.0], [0.0, 60.0]], ..quarter_inch() };
    assert_eq!(trouble(&nested, &p), [None; 3]);
}

#[test]
fn an_ordinary_corner_or_curve_is_no_trouble() {
    let shapes = [rect(0.0, 0.0, 60.0, 50.0), circle([0.0, 0.0], 15.0)];
    for final_pass in [0.0, 0.5] {
        for outer in &shapes {
            let first = outer[0];
            for along in [0.0, 1.0, 2.0, 4.0, 7.0, 12.0] {
                let at = if outer.len() > 4 { first } else { [along, 0.0] };
                let p = ProfileParams { final_pass, placed_tabs: vec![at], ..quarter_inch() };
                assert_eq!(trouble(&[part(outer.clone())], &p), [None], "{at:?} of {} points", outer.len());
            }
        }
        // Inside a square corner, a little away from it.
        for along in [7.0, 9.0, 12.0] {
            let p = ProfileParams { side: Side::Inside, final_pass, placed_tabs: vec![[along, 0.0]], ..quarter_inch() };
            assert_eq!(trouble(&[part(shapes[0].clone())], &p), [None], "inside, {along} from the corner");
        }
    }
}

#[test]
fn a_tab_a_corner_leaves_little_of_is_named() {
    let square = rect(0.0, 0.0, 40.0, 30.0);
    let sharp = vec![[0.0, 0.0], [44.0, 0.0], [22.0, 38.0]];
    // A notch in the top edge, 9.5 and 12.5 wide: tabs at its closed end.
    let notch = |w: f64| vec![[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [15.0 + w, 30.0], [15.0 + w, 12.0], [15.0, 12.0], [15.0, 30.0], [0.0, 30.0]];
    let corner: Vec<P2> = [0.0, 2.0, 4.0, 5.0, 6.5, 8.0, 10.0, 13.0, 17.0].map(|x| [x, 0.0]).to_vec();
    let end: Vec<P2> = [15.0, 17.0, 19.0].map(|x| [x, 12.0]).to_vec();
    let cases = [
        (square.clone(), Side::Inside, [20.0, 15.0], corner.clone()),
        (square.clone(), Side::Outside, [20.0, 15.0], corner.clone()),
        (sharp.clone(), Side::Inside, [22.0, 13.0], corner[4..].to_vec()),
        (sharp, Side::Outside, [22.0, 13.0], corner),
        (notch(9.5), Side::Outside, [7.0, 6.0], end.clone()),
        (notch(12.5), Side::Outside, [7.0, 6.0], end),
    ];
    let (mut named, mut quiet, mut wrong) = (0, 0, Vec::new());
    for (outline, side, middle, places) in cases {
        let r = [part(outline)];
        for tab_length in [1.5, 3.0, 6.0, 10.0] {
            for final_pass in [0.0, 0.5] {
                for &at in &places {
                    let p = ProfileParams { side, final_pass, tab_length, placed_tabs: vec![at], ..quarter_inch() };
                    let wide = bridge(&profile(&r, &p).unwrap(), -7.0, middle, [-12.0, -12.0]);
                    let t = trouble(&r, &p)[0];
                    let told = matches!(t, Some(Trouble::Narrow | Trouble::CutAway));
                    if told {
                        named += 1
                    } else {
                        quiet += 1
                    }
                    // A tab a sharp corner cuts into is named even where enough of it holds.
                    if if told { t == Some(Trouble::Narrow) && wide > tab_length * 0.5 + 0.35 } else { wide < tab_length * 0.5 - 0.35 } {
                        wrong.push(format!("{side:?} {:?} {tab_length} tab, {final_pass} final, at {at:?}: {t:?}, held by {wide:.2}", r[0].outer));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong of {}: {wrong:#?}", wrong.len(), named + quiet);
    assert!(named > 50 && quiet > 50, "{named} {quiet}");

    // The one that held nothing, and what is said of it; clear of the corner, nothing is.
    let at = |x: f64| ProfileParams { side: Side::Inside, tab_length: 3.0, placed_tabs: vec![[x, 0.0]], ..quarter_inch() };
    let r = [part(square)];
    assert_eq!(
        profile(&r, &at(4.0)).unwrap().warnings,
        ["placed tab 1 holds by less than half its length where the cut turns: move it away from the corner or make the tabs longer"]
    );
    assert!(profile(&r, &at(9.5)).unwrap().warnings.is_empty());
}

#[test]
fn no_tab_is_cut_into_without_a_word() {
    // Notches and slots of many widths, tabs level and not, measured on the toolpath itself.
    let mut named = 0;
    for w in [6.6, 8.0, 9.5, 12.5, 20.0] {
        for final_pass in [0.0, 0.5] {
            for (tab_shape, slip) in [TabShape::Flat, TabShape::Ramped].iter().flat_map(|s| [0.0, 0.7, 2.0, 5.0, 9.0, 30.0].map(|d| (*s, d))) {
                let slot = [part(rect(0.0, 0.0, 90.0, w))];
                for (r, side, at) in [
                    ([notched(w)], Side::Outside, vec![[60.0, 48.0], [60.0 + w, 48.0 + slip]]),
                    (slot, Side::Inside, vec![[30.0, 0.0], [30.0 + slip, w]]),
                ] {
                    let p = ProfileParams { side, tab_shape, final_pass, placed_tabs: at, ..quarter_inch() };
                    for (t, l) in trouble(&r, &p).into_iter().zip(left(&r, &p)) {
                        let what = format!("{side:?} {w} wide, {final_pass} final, {tab_shape:?}, {slip} apart: {t:?}, {l} left");
                        assert!(matches!(t, Some(Trouble::CutAway | Trouble::Narrow)) || l > 0.85, "{what}");
                        assert!(t != Some(Trouble::CutAway) || l < 0.97, "{what}");
                        named += usize::from(t == Some(Trouble::CutAway));
                    }
                }
            }
        }
    }
    assert!(named > 50, "{named}");
}

// -------------------------------------------------------- kept in a design ----

fn sketch(w: f64) -> Sketch {
    let s = serde_json::json!({"name": "S", "curves": [
        {"id": "a", "type": "line", "start_at": [0.0, 0.0], "end_at": [w, 0.0]},
        {"id": "b", "type": "line", "start_at": [w, 0.0], "end_at": [w, 30.0]},
        {"id": "c", "type": "line", "start_at": [w, 30.0], "end_at": [0.0, 30.0]},
        {"id": "d", "type": "line", "start_at": [0.0, 30.0], "end_at": [0.0, 0.0]}],
        "profiles": [{"index": 0, "curves": ["a", "b", "c", "d"], "holes": []}]});
    parse_sketch(&s.to_string()).unwrap()
}
fn def(p: ProfileParams, start_depth: f64) -> ToolpathDef {
    ToolpathDef {
        name: "Cut".into(),
        sketch: "S".into(),
        profiles: vec![0],
        follow: None,
        picked_from: None,
        curves: vec![],
        drawn: Some(false),
        form: None,
        start_depth,
        kind: Kind::Profile(p),
    }
}

#[test]
fn a_changed_shape_refuses_its_stale_tabs_by_number() {
    let d = def(ProfileParams { placed_tabs: vec![[0.0, 15.0], [40.0, 15.0], [20.0, 0.0]], ..params() }, 0.0);
    assert!(compute(&d, &sketch(40.0)).is_ok());
    let e = compute(&d, &sketch(45.0)).unwrap_err().0;
    assert!(e.contains("placed tab 2 of 3 is no longer on the outline") && e.contains("Profile Tabs"), "{e}");
    let regions = cut_shapes(&d, &sketch(45.0)).unwrap();
    assert_eq!([[0.0, 15.0], [40.0, 15.0]].map(|q| on_outline(&regions, q)), [true, false]);
}

#[test]
fn placed_tabs_are_saved_so_that_an_older_build_refuses_them() {
    let p = ProfileParams { placed_tabs: vec![[0.0, 15.0]], ..params() };
    for start in [0.0, 2.0] {
        let mut job = Job::default();
        job.upsert(def(p.clone(), start));
        let saved = job.metadata_value(&Setup::default());
        // Not a list, nor the start depth an earlier build knows.
        let inner = &saved["toolpaths"][PLACED_TABS_TAG];
        assert_eq!(saved["toolpaths"].as_object().unwrap().len(), 1);
        assert_eq!(inner.is_array(), start == 0.0, "{saved}");
        let meta = serde_json::json!({ METADATA_KEY: saved });
        let (read, _) = Job::from_metadata(&meta).unwrap();
        let Kind::Profile(back) = &read.toolpaths[0].kind else { panic!() };
        assert_eq!((&back.placed_tabs, read.toolpaths[0].start_depth), (&p.placed_tabs, start));
    }
    // Without any, the list is saved as before.
    let mut job = Job::default();
    job.upsert(def(params(), 0.0));
    assert!(job.metadata_value(&Setup::default())["toolpaths"].is_array());
}

#[test]
fn a_wrapped_job_keeps_its_axis_tag_inside() {
    use carvepath_engine::setup::{self, Dialect, MachineSetup, WrapAxis, dropped_wrap};
    let m = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), wrap_axis: WrapAxis::Y, ..Default::default() };
    let st = Setup { machine: Some(m), ..Default::default() };
    let mut job = Job::default();
    job.upsert(def(ProfileParams { placed_tabs: vec![[0.0, 15.0]], ..params() }, 0.0));
    let saved = job.metadata_value(&st);
    assert!(saved["toolpaths"][PLACED_TABS_TAG][rotary_tag(WrapAxis::Y)].is_array(), "{saved}");
    let meta = |s: &Setup| serde_json::json!({ METADATA_KEY: saved, setup::METADATA_KEY: s });
    assert_eq!(Job::from_metadata(&meta(&st)).unwrap().0.toolpaths.len(), 1);
    // The cylinder dropped: refused, with the way to restore it.
    let flat = Setup { machine: Some(MachineSetup { wrap_diameter: None, wrap_axis: WrapAxis::X, ..m }), ..st.clone() };
    assert!(setup::stored(&meta(&flat)).is_err());
    assert_eq!(dropped_wrap(&meta(&flat)).map(|d| d.0), Some(WrapAxis::Y));
}
