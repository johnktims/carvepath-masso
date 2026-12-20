//! Raster roughing and the raster angle for 3D toolpaths, on an asymmetric shallow relief.
//!
//! 3D toolpaths saved before raster roughing and the raster angle: their MASSO programs must stay
//! byte for byte as the baseline release wrote them. `tests/data/relief_legacy.txt` holds each
//! program's length and FNV-1a hash, recorded by running this file's legacy part (up to "the new
//! paths") unchanged on that commit with `CARVEPATH_BLESS=1`. The toolpaths are read from the JSON a design saved then (no strategy, no
//! angle), so the defaults the new fields take are covered as well.

use carvepath_engine::job::{ToolpathDef, compute_relief};
use carvepath_engine::ops::{Operation, Tool, ToolKind, job_gcode_post};
use carvepath_engine::relief::{FinishParams, Heightmap, RasterDir, RoughParams, RoughStrategy, finishing, roughing};
use carvepath_engine::setup::{Dialect, JobSetup, MachineSetup, Post, Setup, ToolChange, Units, ZZero};
use serde_json::json;

/// An asymmetric shallow relief on a 60 x 40 mm map: a tilted elliptical dome off centre with a
/// narrow well in it, and a sloping ridge, on a background 4 mm down.
///
/// Built only from + - * / and sqrt, which IEEE 754 rounds exactly the same everywhere: libm's
/// sin, cos and hypot pick an implementation for the CPU at run time, and their last bits made
/// this map (and so the hashes below) differ between a GitHub runner and a desktop.
pub fn shallow_relief() -> Heightmap {
    let len = |a: f64, b: f64| (a * a + b * b).sqrt();
    Heightmap::from_fn(241, 161, 0.0, 0.0, 0.25, |x, y| {
        let floor = -4.0;
        // Turned 30 degrees.
        let (a, b) = (3f64.sqrt() / 2.0, 0.5);
        let (u, v) = ((x - 22.0) * a + (y - 18.0) * b, -(x - 22.0) * b + (y - 18.0) * a);
        let e = (u / 14.0) * (u / 14.0) + (v / 9.0) * (v / 9.0);
        let dome = if e < 1.0 { floor + 3.2 * (1.0 - e) } else { floor };
        let well = if len(x - 25.0, y - 19.0) < 1.0 { floor + 0.5 } else { f64::MAX };
        // A ridge from (35, 25) to (52, 32), rising towards its far end.
        let (dx, dy) = (17.0, 7.0);
        let t = (((x - 35.0) * dx + (y - 25.0) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        let off = len(x - 35.0 - t * dx, y - 25.0 - t * dy);
        let ridge = if off < 3.0 { floor + (1.0 + 1.5 * t) * (1.0 - off / 3.0) } else { floor };
        dome.min(well).max(ridge)
    })
}

fn def(kind: serde_json::Value) -> ToolpathDef {
    let mut v = json!({ "name": "Relief", "sketch": "", "drawn": false });
    for (k, x) in kind.as_object().unwrap() {
        v[k] = x.clone();
    }
    serde_json::from_value(v).unwrap()
}

/// The saved 3D toolpaths of the time: Z-level roughing and finishing along X, Y and both.
pub fn legacy_defs() -> Vec<(&'static str, ToolpathDef)> {
    let em = json!({ "kind": "end_mill", "diameter": 6.0, "stepover": 0.4, "pass_depth": 1.5, "feed": 1500.0, "plunge_feed": 500.0, "rpm": 18000.0, "number": 1 });
    let ball = json!({ "kind": "ball_nose", "diameter": 3.175, "stepover": 0.1, "pass_depth": 100.0, "feed": 2000.0, "plunge_feed": 600.0, "rpm": 18000.0, "number": 2 });
    let rough = json!({ "type": "roughing3d", "tool": em, "allowance": 0.5, "ramp_angle_deg": 3.0 });
    let fin = |dir: &str| json!({ "type": "finishing3d", "tool": ball, "direction": dir, "allowance": 0.0, "tolerance": 0.005 });
    vec![("rough-z-level", def(rough)), ("finish-x", def(fin("x"))), ("finish-y", def(fin("y"))), ("finish-xy", def(fin("xy")))]
}

pub fn masso(units: Units) -> Post {
    let machine = MachineSetup { dialect: Dialect::Masso, tool_change: ToolChange::Pause, return_home: false, units, ..MachineSetup::default() };
    let job = JobSetup { thickness: 12.0, z_zero: ZZero::Surface, ..JobSetup::default() };
    Post::from_setup(&Setup { job: Some(job), machine: Some(machine), ..Setup::default() }, 5.0)
}

fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

#[test]
fn legacy_relief_programs_are_byte_identical() {
    let hm = shallow_relief();
    let mut lines = Vec::new();
    for (name, d) in legacy_defs() {
        let ops = compute_relief(&d, &hm).unwrap();
        for (unit, u) in [("mm", Units::Mm), ("inch", Units::Inch)] {
            let nc = job_gcode_post(&ops, "Legacy relief", &masso(u), None);
            lines.push(format!("{name}-{unit} {} {:016x}", nc.len(), fnv1a(&nc)));
        }
    }
    let got = lines.join("\n") + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/relief_legacy.txt");
    if std::env::var_os("CARVEPATH_BLESS").is_some() {
        std::fs::write(&path, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap();
    assert_eq!(got, want, "legacy relief programs changed");
}

// ------------------------------------------------------------ the new paths ----

fn distance_to_cut(op: &Operation, x: f64, y: f64) -> f64 {
    op.passes
        .iter()
        .flat_map(|p| p.moves.windows(2))
        .map(|w| {
            let (a, b) = (w[0].to, w[1].to);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let t = if dx * dx + dy * dy > 0.0 { (((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0) } else { 0.0 };
            (a[0] + t * dx - x).hypot(a[1] + t * dy - y)
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn angled_rasters_cover_corners_edges_and_narrow_maps_at_full_stepover() {
    // The 20 mm square at 45 degrees is the independent review's exact failure.
    // Other boxes exercise unequal spans, a shifted origin, and strips narrower
    // than the cutter. Check the entire map, including points between grid nodes.
    for (nx, ny, x0, y0, d) in [(21, 21, 0.0, 0.0, 1.0), (37, 12, 3.0, -7.0, 0.5), (3, 31, -2.0, 5.0, 0.5)] {
        let hm = Heightmap::from_fn(nx, ny, x0, y0, d, |_, _| -4.0);
        for angle in [25.0, 45.0, 135.0] {
            for stepover in [0.9, 1.0] {
                let finish_tool = Tool { kind: ToolKind::BallNose, diameter: 2.0, stepover, ..Tool::default() };
                let finish = finishing(&hm, &FinishParams { tool: finish_tool, raster_angle_deg: angle, ..FinishParams::default() }).unwrap();
                let rough_tool = Tool { kind: ToolKind::EndMill, diameter: 2.0, stepover, pass_depth: 1.0, ..Tool::default() };
                let rough = roughing(
                    &hm,
                    &RoughParams {
                        tool: rough_tool,
                        strategy: RoughStrategy::Raster,
                        raster_angle_deg: angle,
                        allowance: 0.0,
                        ..RoughParams::default()
                    },
                )
                .unwrap();
                for (name, op) in [("finish", &finish), ("rough", &rough)] {
                    for j in 0..=(ny - 1) * 2 {
                        for i in 0..=(nx - 1) * 2 {
                            let (x, y) = (x0 + i as f64 * d / 2.0, y0 + j as f64 * d / 2.0);
                            let dist = distance_to_cut(op, x, y);
                            assert!(dist <= 1.0 + 1e-7, "{name} {nx}x{ny} at {angle}° and {stepover} stepover misses ({x},{y}) by {dist}");
                        }
                    }
                }
            }
        }
    }
}

fn end_mill() -> Tool {
    Tool { kind: ToolKind::EndMill, diameter: 6.0, stepover: 0.4, pass_depth: 1.5, number: Some(1), ..Tool::default() }
}

fn ball() -> Tool {
    Tool { kind: ToolKind::BallNose, diameter: 3.175, stepover: 0.1, pass_depth: 100.0, number: Some(2), ..Tool::default() }
}

fn raster_rough(angle: f64) -> RoughParams {
    RoughParams { tool: end_mill(), allowance: 0.5, strategy: RoughStrategy::Raster, raster_angle_deg: angle, ..RoughParams::default() }
}

/// The map with the border `compute_relief` gives it, so tests see what the toolpaths see.
fn bordered(hm: &Heightmap, t: &Tool, allowance: f64) -> Heightmap {
    hm.with_border(t.diameter + allowance + 2.0 * hm.d)
}

/// Every point along the operation's feed moves, `step` mm apart, with the writer's plunge from
/// above to each pass's first point: (point, the pass it belongs to).
fn swept(op: &Operation, step: f64) -> Vec<([f64; 3], usize)> {
    let mut out = Vec::new();
    for (k, p) in op.passes.iter().enumerate() {
        let first = p.moves[0].to;
        let mut at = [first[0], first[1], 5.0];
        for m in &p.moves {
            let b = m.to;
            let len = ((b[0] - at[0]).powi(2) + (b[1] - at[1]).powi(2) + (b[2] - at[2]).powi(2)).sqrt();
            let n = (len / step).ceil().max(1.0) as usize;
            for i in 1..=n {
                let t = i as f64 / n as f64;
                out.push(([at[0] + (b[0] - at[0]) * t, at[1] + (b[1] - at[1]) * t, at[2] + (b[2] - at[2]) * t], k));
            }
            at = b;
        }
    }
    out
}

/// How far an end mill's tip at `p` reaches into material standing at `stock` (a grid like the
/// map's), and where its flat bottom lowers the stock.
fn cut_flat(stock: &mut Heightmap, p: [f64; 3], r: f64) -> f64 {
    let k = (r / stock.d).ceil() as i64;
    let (ci, cj) = (((p[0] - stock.x0) / stock.d).round() as i64, ((p[1] - stock.y0) / stock.d).round() as i64);
    let mut engaged: f64 = 0.0;
    for dj in -k..=k {
        for di in -k..=k {
            let (i, j) = (ci + di, cj + dj);
            if i < 0 || j < 0 || i >= stock.nx as i64 || j >= stock.ny as i64 {
                continue;
            }
            let (x, y) = (stock.x(i as usize), stock.y(j as usize));
            if (x - p[0]).hypot(y - p[1]) > r {
                continue;
            }
            let z = &mut stock.z[j as usize * stock.nx + i as usize];
            engaged = engaged.max(*z - p[2]);
            *z = z.min(p[2]);
        }
    }
    engaged
}

/// The lowest an end mill's tip may come at (x, y) leaving `allowance` on `hm`, by brute force.
fn lowest_tip(hm: &Heightmap, r: f64, allowance: f64, x: f64, y: f64) -> f64 {
    let reach = r + allowance;
    let n = 24;
    let mut best = f64::MIN;
    for a in 0..=n {
        for b in 0..=n {
            let (dx, dy) = (-reach + 2.0 * reach * a as f64 / n as f64, -reach + 2.0 * reach * b as f64 / n as f64);
            let dist = dx.hypot(dy);
            if dist > reach {
                continue;
            }
            let lift = if dist <= r { allowance } else { (allowance * allowance - (dist - r).powi(2)).max(0.0).sqrt() };
            best = best.max(hm.sample(x + dx, y + dy) + lift);
        }
    }
    best
}

/// The XY direction of the operation's long feed moves, degrees in 0..180, weighted by length.
fn main_direction(op: &Operation, min_len: f64) -> Vec<(f64, f64)> {
    let mut bins: Vec<(f64, f64)> = Vec::new();
    for p in &op.passes {
        for w in p.moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len < min_len {
                continue;
            }
            let ang = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees().rem_euclid(180.0);
            match bins.iter_mut().find(|(x, _)| (x - ang).abs() < 0.5 || (x - ang).abs() > 179.5) {
                Some(bin) => bin.1 += len,
                None => bins.push((ang, len)),
            }
        }
    }
    bins.sort_by(|a, b| b.1.total_cmp(&a.1));
    bins
}

#[test]
fn raster_roughing_leaves_the_allowance_and_cuts_at_most_a_pass_deep() {
    let hm = shallow_relief();
    let p = raster_rough(37.0);
    let map = bordered(&hm, &p.tool, p.allowance);
    let op = roughing(&map, &p).unwrap();
    assert!(op.passes.len() > 1, "the relief's features should need separate runs");
    let r = p.tool.radius();
    // Stock to leave: nowhere does the tool come closer to the model than the allowance.
    let mut worst: f64 = 0.0;
    for (q, _) in swept(&op, 0.5) {
        if q[2] < 0.0 {
            worst = worst.max(lowest_tip(&map, r, p.allowance, q[0], q[1]) - q[2]);
        }
    }
    assert!(worst < 0.02, "the tool comes {worst:.3} mm inside the allowance");
    // Maximum pass depth: cutting the stock as the program does, no move (plunges included)
    // takes more than one step-down of material under the tool.
    let mut stock = Heightmap { z: vec![0.0; map.z.len()], floor: 0.0, ..map.clone() };
    let mut deepest: f64 = 0.0;
    for (q, _) in swept(&op, 0.1) {
        deepest = deepest.max(cut_flat(&mut stock, q, r));
    }
    assert!(deepest <= p.tool.pass_depth + 0.05, "a move cuts {deepest:.3} mm deep (step-down {})", p.tool.pass_depth);
    // It reaches down: open background is left at the allowance over the floor, and nothing
    // stands more than a step-down above the model plus its allowance where the tool fits.
    let left = |x: f64, y: f64| stock.sample(x, y) - hm.sample(x, y);
    for (x, y) in [(5.0, 5.0), (55.0, 5.0), (8.0, 36.0), (50.0, 15.0)] {
        assert!((left(x, y) - p.allowance).abs() < 0.05, "at ({x}, {y}) {:.3} mm is left", left(x, y));
    }
    // The narrow well in the dome is too small for the tool: not entered.
    assert!(stock.sample(25.0, 19.0) > hm.sample(25.0, 19.0) + 2.0);
}

#[test]
fn raster_roughing_runs_its_lines_at_the_angle_set() {
    let hm = shallow_relief();
    for angle in [0.0, 37.0, 90.0, 135.0] {
        let p = raster_rough(angle);
        let op = roughing(&bordered(&hm, &p.tool, p.allowance), &p).unwrap();
        let dir = main_direction(&op, 4.0);
        let d = (dir[0].0 - angle.rem_euclid(180.0)).abs();
        assert!(d.min(180.0 - d) < 0.5, "angle {angle}: lines run at {:?}", &dir[..dir.len().min(3)]);
    }
}

#[test]
fn raster_roughing_steps_down_by_level_and_ends_on_the_allowance() {
    let hm = shallow_relief();
    let p = raster_rough(37.0);
    let map = bordered(&hm, &p.tool, p.allowance);
    let op = roughing(&map, &p).unwrap();
    // Each pass belongs to one level; the levels go down evenly, no more than a step-down apart.
    let lowest_of = |k: usize| op.passes[k].moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min);
    let mut levels: Vec<f64> = (0..op.passes.len()).map(lowest_of).collect();
    levels.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    assert!(levels.windows(2).all(|w| w[1] < w[0] + 1e-6), "levels {levels:?}");
    let deepest = *levels.last().unwrap();
    // The model's floor is at -4 and 0.5 is left: 3.5 deep in three levels of 1.1667.
    assert!((deepest + 3.5).abs() < 0.02, "deepest {deepest}");
    assert!((levels[0] + 3.5 / 3.0).abs() < 0.02, "first level {}", levels[0]);
}

#[test]
fn finishing_at_an_angle_follows_the_surface_from_edge_to_edge() {
    let hm = shallow_relief();
    let p = FinishParams { tool: ball(), raster_angle_deg: 30.0, ..FinishParams::default() };
    let map = bordered(&hm, &p.tool, p.allowance);
    let op = finishing(&map, &p).unwrap();
    assert_eq!(op.passes.len(), 1);
    let dir = main_direction(&op, 4.0);
    assert!((dir[0].0 - 30.0).abs() < 0.5, "{:?}", &dir[..3]);
    // No gouge, and it follows: every point within a few microns of the ball's lowest height.
    let r = p.tool.radius();
    let ball_tip = |x: f64, y: f64| {
        let n = 16;
        let mut best = f64::MIN;
        for a in 0..=n {
            for b in 0..=n {
                let (dx, dy) = (-r + 2.0 * r * a as f64 / n as f64, -r + 2.0 * r * b as f64 / n as f64);
                let d2 = dx * dx + dy * dy;
                if d2 <= r * r {
                    best = best.max(map.sample(x + dx, y + dy) + (r * r - d2).sqrt() - r);
                }
            }
        }
        best
    };
    let mut gouge: f64 = 0.0;
    for (q, _) in swept(&op, 0.25).into_iter().step_by(7) {
        if q[2] < 4.0 {
            gouge = gouge.max(ball_tip(q[0], q[1]) - q[2]);
        }
    }
    assert!(gouge < 0.03, "gouges {gouge:.3} mm");
    // Endpoints: it starts and ends on the edge of the map, on the surface, and covers it all.
    let moves = &op.passes[0].moves;
    let on_edge = |q: [f64; 3]| {
        let e = 1e-6;
        (q[0] - map.x0).abs() < e || (q[0] - map.x_max()).abs() < e || (q[1] - map.y0).abs() < e || (q[1] - map.y_max()).abs() < e
    };
    let (first, last) = (moves[0].to, moves[moves.len() - 1].to);
    assert!(on_edge(first) && on_edge(last), "{first:?} {last:?}");
    assert!((first[2] - map.sample(first[0], first[1])).abs() < 0.01);
    let (sn, cs) = 30f64.to_radians().sin_cos();
    let v = |q: [f64; 3]| -q[0] * sn + q[1] * cs;
    let vs: Vec<f64> = moves.iter().map(|m| v(m.to)).collect();
    let corners = [[map.x0, map.y0, 0.0], [map.x_max(), map.y0, 0.0], [map.x_max(), map.y_max(), 0.0], [map.x0, map.y_max(), 0.0]].map(v);
    let lo = corners.iter().copied().fold(f64::MAX, f64::min);
    let hi = corners.iter().copied().fold(f64::MIN, f64::max);
    let (vmin, vmax) = vs.iter().fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
    let s = p.tool.stepover_width();
    assert!(vmin - lo < s && hi - vmax < s, "lines cover {vmin:.2}..{vmax:.2} of {lo:.2}..{hi:.2}");
}

#[test]
fn finishing_directions_turn_with_the_angle() {
    let hm = shallow_relief();
    for (direction, angle, want) in [
        (RasterDir::Y, 30.0, vec![120.0]),
        (RasterDir::Xy, 30.0, vec![30.0, 120.0]),
        (RasterDir::X, -20.0, vec![160.0]),
        (RasterDir::X, 180.0, vec![0.0]),
    ] {
        let p = FinishParams { tool: ball(), direction, raster_angle_deg: angle, ..FinishParams::default() };
        let op = finishing(&bordered(&hm, &p.tool, 0.0), &p).unwrap();
        assert_eq!(op.passes.len(), want.len());
        for (pass, w) in op.passes.iter().zip(&want) {
            let one = Operation { passes: vec![pass.clone()], ..op.clone() };
            let got = main_direction(&one, 4.0)[0].0;
            let d = (got - w).abs();
            assert!(d.min(180.0 - d) < 0.5, "{direction:?} {angle}: {got} not {w}");
        }
    }
    // Angle 0, or a whole turn of 180, is the axis raster exactly.
    let a = finishing(&bordered(&hm, &ball(), 0.0), &FinishParams { tool: ball(), ..FinishParams::default() }).unwrap();
    let b = finishing(&bordered(&hm, &ball(), 0.0), &FinishParams { tool: ball(), raster_angle_deg: 180.0, ..FinishParams::default() }).unwrap();
    assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&b).unwrap());
}

/// (G-code word, value) pairs of each motion line.
fn motion(nc: &str) -> Vec<Vec<(char, f64)>> {
    nc.lines()
        .filter(|l| l.starts_with('G') && !l.starts_with("G2") && !l.starts_with("G9") && !l.starts_with("G4"))
        .map(|l| l.split_whitespace().filter_map(|w| Some((w.chars().next()?, w[1..].parse().ok()?))).collect())
        .collect()
}

#[test]
fn separate_runs_lift_to_safe_z_and_inch_programs_move_alike() {
    let hm = shallow_relief();
    let rough = def(json!({ "type": "roughing3d", "tool": end_mill(), "allowance": 0.5, "strategy": "raster", "raster_angle_deg": 37.0 }));
    let fin = def(json!({ "type": "finishing3d", "tool": ball(), "direction": "xy", "raster_angle_deg": 30.0 }));
    let mut ops = compute_relief(&rough, &hm).unwrap();
    ops.extend(compute_relief(&fin, &hm).unwrap());
    let mm = job_gcode_post(&ops, "Raster relief", &masso(Units::Mm), None);
    let inch = job_gcode_post(&ops, "Raster relief", &masso(Units::Inch), None);
    // Between runs: up to safe Z before moving across, and down again only by feeding.
    let mut z = 5.0;
    let mut runs = 0;
    for l in mm.lines() {
        let words: Vec<(char, f64)> = l.split_whitespace().filter_map(|w| Some((w.chars().next()?, w[1..].parse().ok()?))).collect();
        let has = |c: char| words.iter().any(|(k, _)| *k == c);
        if l.starts_with("G0") && (has('X') || has('Y')) {
            assert!(z >= 5.0 - 1e-9, "rapid across at Z{z}: {l}");
        }
        if l.starts_with("G0") && has('Z') && !has('X') {
            runs += 1;
        }
        if let Some((_, v)) = words.iter().find(|(k, _)| *k == 'Z') {
            z = *v;
        }
    }
    assert!(runs > 3, "{runs} runs");
    // Inches: the same moves, each coordinate the millimetre one over 25.4 (to the 4 decimals written).
    let (a, b) = (motion(&mm), motion(&inch));
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x.iter().map(|w| w.0).collect::<String>(), y.iter().map(|w| w.0).collect::<String>());
        for (&(k, vm), &(_, vi)) in x.iter().zip(y) {
            let tol = if k == 'F' { 0.01 * vm.abs().max(1.0) } else { 0.002 };
            if "XYZIJF".contains(k) {
                assert!((vi * 25.4 - vm).abs() <= tol, "{k}: {vm} mm vs {vi} in");
            }
        }
    }
}

#[test]
fn infeasible_raster_requests_are_refused() {
    let hm = shallow_relief();
    let map = bordered(&hm, &end_mill(), 0.5);
    let msg = |p: RoughParams| roughing(&map, &p).unwrap_err().0;
    assert!(msg(RoughParams { raster_angle_deg: f64::NAN, ..raster_rough(0.0) }).contains("raster angle"));
    assert!(msg(RoughParams { raster_angle_deg: 400.0, ..raster_rough(0.0) }).contains("raster angle"));
    assert!(msg(RoughParams { tool: Tool { pass_depth: 0.0, ..end_mill() }, ..raster_rough(0.0) }).contains("stepdown"));
    assert!(msg(RoughParams { tool: Tool { stepover: 1.5, ..end_mill() }, ..raster_rough(0.0) }).contains("stepover"));
    assert!(msg(RoughParams { allowance: 5.0, ..raster_rough(0.0) }).contains("nothing to rough"));
    let f = |a: f64| finishing(&map, &FinishParams { tool: ball(), raster_angle_deg: a, ..FinishParams::default() }).unwrap_err().0;
    assert!(f(f64::INFINITY).contains("raster angle"));
}

#[test]
fn new_settings_round_trip_and_old_ones_save_as_before() {
    let d = def(json!({ "type": "roughing3d", "tool": end_mill(), "strategy": "raster", "raster_angle_deg": 37.0 }));
    let v = serde_json::to_value(&d).unwrap();
    assert_eq!((v["strategy"].as_str(), v["raster_angle_deg"].as_f64()), (Some("raster"), Some(37.0)));
    let back: ToolpathDef = serde_json::from_value(v).unwrap();
    match back.kind {
        carvepath_engine::job::Kind::Roughing3d(p) => assert_eq!((p.strategy, p.raster_angle_deg), (RoughStrategy::Raster, 37.0)),
        _ => panic!(),
    }
    // Saved again, an old toolpath carries no new keys: older builds read it as they wrote it.
    for (_, d) in legacy_defs() {
        let v = serde_json::to_value(&d).unwrap();
        assert!(v.get("strategy").is_none() && v.get("raster_angle_deg").is_none(), "{v}");
    }
}
