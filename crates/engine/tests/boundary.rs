//! 3D roughing and finishing kept inside a machining boundary.

use carvepath_engine::Region;
use carvepath_engine::job::{Kind, ToolpathDef, compute_relief, compute_relief_in};
use carvepath_engine::job::{check_boundary_sketch, resolve_boundary_profiles};
use carvepath_engine::ops::{Operation, Tool, ToolKind};
use carvepath_engine::relief::*;

/// The "fill" witness's body in design XY: a 100 x 70 x 4 plate at (10, 5) with a truncated cone
/// (radius 20 to 10, 8 high) on it at (60, 40); 12 thick, its top at Z0, its bottom (the floor)
/// at Z-12.
fn plate_with_cone() -> Heightmap {
    let d = 1.0 / 6.0;
    let (nx, ny) = (601, 421);
    let mut z = Vec::with_capacity(nx * ny);
    for j in 0..ny {
        for i in 0..nx {
            let (x, y) = (10.0 + i as f64 * d, 5.0 + j as f64 * d);
            let r = (x - 60.0).hypot(y - 40.0);
            z.push(if r <= 10.0 {
                0.0
            } else if r <= 20.0 {
                -8.0 * (r - 10.0) / 10.0
            } else {
                -8.0
            });
        }
    }
    Heightmap { nx, ny, x0: 10.0, y0: 5.0, d, floor: -12.0, z }
}

fn rough() -> RoughParams {
    RoughParams {
        tool: Tool { kind: ToolKind::EndMill, diameter: 6.0, pass_depth: 2.0, stepover: 0.4, ..Tool::default() },
        allowance: 0.5,
        ..Default::default()
    }
}

fn finish() -> FinishParams {
    FinishParams { tool: Tool { kind: ToolKind::BallNose, diameter: 3.0, stepover: 0.2, ..Tool::default() }, ..Default::default() }
}

fn def(kind: Kind) -> ToolpathDef {
    ToolpathDef {
        name: "3D".into(),
        sketch: "Relief".into(),
        profiles: vec![],
        follow: None,
        picked_from: None,
        curves: vec![],
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind,
    }
}

fn with_boundary(kind: Kind, b: Boundary) -> Kind {
    match kind {
        Kind::Roughing3d(p) => Kind::Roughing3d(RoughParams { boundary: b, ..p }),
        Kind::Finishing3d(p) => Kind::Finishing3d(FinishParams { boundary: b, ..p }),
        k => k,
    }
}

fn both() -> [Kind; 2] {
    [Kind::Roughing3d(rough()), Kind::Finishing3d(finish())]
}

const FILL: [f64; 4] = [10.0, 5.0, 110.0, 75.0];

fn area(material: Option<[f64; 4]>, sketch: Option<Vec<Region>>) -> Area {
    Area { material, sketch }
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn cutting(op: &Operation) -> impl Iterator<Item = [f64; 3]> + '_ {
    op.passes.iter().flat_map(|p| p.moves.iter()).filter(|m| !m.rapid).map(|m| m.to)
}

/// [x0, y0, x1, y1] the cutting moves span, and the deepest Z.
fn extent(op: &Operation) -> ([f64; 4], f64) {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut deepest = 0.0_f64;
    for [x, y, z] in cutting(op) {
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        deepest = deepest.min(z);
    }
    (b, deepest)
}

fn within(b: [f64; 4], lim: [f64; 4]) -> bool {
    b[0] >= lim[0] - 1e-6 && b[1] >= lim[1] - 1e-6 && b[2] <= lim[2] + 1e-6 && b[3] <= lim[3] + 1e-6
}

/// Every cutting move's line, sampled, inside `inside`.
fn segments_inside(op: &Operation, inside: impl Fn([f64; 2]) -> bool) {
    for p in &op.passes {
        for w in p.moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            for k in 0..=8 {
                let t = k as f64 / 8.0;
                let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                assert!(inside(q), "{}: the move {a:?} -> {b:?} leaves the boundary at {q:?}", op.name);
            }
        }
    }
}

fn nearest_feed_segment(op: &Operation, point: [f64; 2]) -> f64 {
    op.passes
        .iter()
        .flat_map(|pass| pass.moves.windows(2))
        .map(|w| {
            let (a, b) = (w[0].to, w[1].to);
            let d = [b[0] - a[0], b[1] - a[1]];
            let len2 = d[0] * d[0] + d[1] * d[1];
            let t = if len2 > 0.0 { (((point[0] - a[0]) * d[0] + (point[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
            (point[0] - a[0] - t * d[0]).hypot(point[1] - a[1] - t * d[1])
        })
        .fold(f64::MAX, f64::min)
}

#[test]
fn the_model_boundary_stops_at_the_material() {
    let hm = plate_with_cone();
    for kind in both() {
        let rough = matches!(kind, Kind::Roughing3d(_));
        let op = compute_relief_in(&def(kind), &hm, &area(Some(FILL), None)).unwrap().remove(0);
        let (b, deepest) = extent(&op);
        assert!(within(b, FILL), "{b:?} outside the material");
        // Nothing comes down past the plate's top (plus roughing's allowance) beside it.
        let want = if rough { -7.5 } else { -8.0 };
        assert!((deepest - want).abs() < 1e-3, "deepest {deepest}, not {want}");
        // And the whole material is still worked: right up to its edge for finishing, within
        // the margin for roughing.
        let reach = if rough { rough_margin(hm.d) + 1e-6 } else { 1e-6 };
        assert!(b[0] <= FILL[0] + reach && b[2] >= FILL[2] - reach && b[1] <= FILL[1] + reach && b[3] >= FILL[3] - reach, "{b:?}");
    }
}

#[test]
fn without_a_material_or_inside_a_larger_one_the_model_boundary_changes_nothing() {
    let hm = plate_with_cone();
    for kind in both() {
        let before = format!("{:?}", compute_relief(&def(kind.clone()), &hm).unwrap());
        // A legacy toolpath, read from a design saved before the boundary existed.
        let legacy = compute_relief_in(&def(kind.clone()), &hm, &area(None, None)).unwrap();
        assert_eq!(format!("{legacy:?}"), before);
        // The "inset" witness: 140 x 110 material at (-10, -15) round the 100 x 70 body at (10, 5).
        let inset = compute_relief_in(&def(kind.clone()), &hm, &area(Some([0.0, -10.0, 140.0, 100.0]), None)).unwrap();
        assert_eq!(format!("{inset:?}"), before);
    }
}

#[test]
fn the_material_boundary_machines_the_whole_blank_down_to_the_floor() {
    let hm = plate_with_cone();
    let blank = [0.0, -10.0, 140.0, 100.0];
    let b = Boundary { kind: BoundaryKind::Material, ..Default::default() };
    for kind in both() {
        let rough = matches!(kind, Kind::Roughing3d(_));
        let op = compute_relief_in(&def(with_boundary(kind, b.clone())), &hm, &area(Some(blank), None)).unwrap().remove(0);
        let (ext, deepest) = extent(&op);
        assert!(within(ext, blank), "{ext:?}");
        let reach = if rough { rough_margin(hm.d) + 1e-6 } else { 1e-6 };
        assert!(ext[0] <= blank[0] + reach && ext[2] >= blank[2] - reach, "{ext:?}");
        // Outside the body's box the surface is the floor.
        let want = if rough { -11.5 } else { -12.0 };
        assert!((deepest - want).abs() < 1e-3, "deepest {deepest}");
        let corner = cutting(&op).filter(|p| p[0] < 5.0 && p[1] < 0.0).map(|p| p[2]).fold(0.0, f64::min);
        assert!((corner - want).abs() < 1e-3, "beside the body {corner}");
    }
    // Without a Job Setup there is no material to machine.
    let e = compute_relief_in(&def(with_boundary(Kind::Roughing3d(rough()), b)), &hm, &area(None, None)).unwrap_err();
    assert!(e.0.contains("Job Setup"), "{}", e.0);
}

#[test]
fn a_sketch_boundary_and_its_offset() {
    let hm = plate_with_cone();
    let shapes = vec![Region { outer: rect(30.0, 15.0, 90.0, 65.0), holes: vec![] }];
    for (offset, lim) in [(0.0, [30.0, 15.0, 90.0, 65.0]), (2.0, [28.0, 13.0, 92.0, 67.0]), (-2.0, [32.0, 17.0, 88.0, 63.0])] {
        let b = Boundary { kind: BoundaryKind::Sketch, offset, sketch: "Boundary".into(), ..Default::default() };
        for kind in both() {
            let rough = matches!(kind, Kind::Roughing3d(_));
            let op = compute_relief_in(&def(with_boundary(kind, b.clone())), &hm, &area(Some(FILL), Some(shapes.clone()))).unwrap().remove(0);
            let (ext, _) = extent(&op);
            assert!(within(ext, lim), "offset {offset}: {ext:?} outside {lim:?}");
            let reach = if rough { rough_margin(hm.d) + 0.01 } else { 1e-6 };
            // A grown corner is rounded: the sides still reach the limits.
            assert!(
                ext[0] <= lim[0] + reach && ext[2] >= lim[2] - reach && ext[1] <= lim[1] + reach && ext[3] >= lim[3] - reach,
                "offset {offset}: {ext:?}"
            );
            if offset > 0.0 {
                // Round the corners, by the offset.
                let corner = [lim[0] + offset, lim[1] + offset];
                for p in cutting(&op) {
                    if p[0] < corner[0] && p[1] < corner[1] {
                        assert!((p[0] - corner[0]).hypot(p[1] - corner[1]) <= offset + 1e-3, "offset {offset}: {p:?} past the rounded corner");
                    }
                }
            }
        }
    }
}

#[test]
fn a_partly_outside_sketch_stays_in_the_material_after_offset() {
    let hm = plate_with_cone();
    // This is the review witness: the selected profile extends beyond the blank on all sides.
    let shapes = vec![Region { outer: rect(0.0, -5.0, 120.0, 85.0), holes: vec![] }];
    for offset in [0.0, 2.0, -2.0] {
        let b = Boundary { kind: BoundaryKind::Sketch, offset, sketch: "Boundary".into(), ..Default::default() };
        for kind in both() {
            let op = compute_relief_in(&def(with_boundary(kind, b.clone())), &hm, &area(Some(FILL), Some(shapes.clone()))).unwrap().remove(0);
            let (ext, _) = extent(&op);
            assert!(within(ext, FILL), "offset {offset}: {ext:?} outside the material");
            segments_inside(&op, |q| within([q[0], q[1], q[0], q[1]], FILL));
        }
    }
}

#[test]
fn a_sketch_boundarys_holes_are_left_alone() {
    let hm = plate_with_cone();
    let hole = [36.0, 22.0, 48.0, 32.0];
    let shapes = vec![Region { outer: rect(30.0, 15.0, 90.0, 65.0), holes: vec![rect(hole[0], hole[1], hole[2], hole[3])] }];
    let b = Boundary { kind: BoundaryKind::Sketch, sketch: "Boundary".into(), ..Default::default() };
    for kind in both() {
        let op = compute_relief_in(&def(with_boundary(kind, b.clone())), &hm, &area(Some(FILL), Some(shapes.clone()))).unwrap().remove(0);
        let in_hole = |q: [f64; 2]| q[0] > hole[0] + 1e-6 && q[0] < hole[2] - 1e-6 && q[1] > hole[1] + 1e-6 && q[1] < hole[3] - 1e-6;
        segments_inside(&op, |q| !in_hole(q) && within([q[0], q[1], q[0], q[1]], [30.0, 15.0, 90.0, 65.0]));
        // Round the hole it still cuts.
        assert!(cutting(&op).any(|p| p[0] > hole[0] - 2.0 && p[0] <= hole[0] + 1e-6 && p[1] > hole[1] - 1.0 && p[1] < hole[3] + 1.0), "{}", op.name);
    }
}

#[test]
fn finishing_two_separate_shapes_goes_up_between_them() {
    let hm = plate_with_cone();
    let (a, c) = ([20.0, 10.0, 45.0, 70.0], [75.0, 10.0, 100.0, 70.0]);
    let shapes = vec![Region { outer: rect(a[0], a[1], a[2], a[3]), holes: vec![] }, Region { outer: rect(c[0], c[1], c[2], c[3]), holes: vec![] }];
    let b = Boundary { kind: BoundaryKind::Sketch, sketch: "Boundary".into(), ..Default::default() };
    for kind in both() {
        let op = compute_relief_in(&def(with_boundary(kind, b.clone())), &hm, &area(Some(FILL), Some(shapes.clone()))).unwrap().remove(0);
        // Each pass (cut from a retract at clearance) stays in one of the shapes.
        let mut seen = [false; 2];
        for p in &op.passes {
            let pts: Vec<[f64; 3]> = p.moves.iter().map(|m| m.to).collect();
            let which = [a, c].iter().position(|r| pts.iter().all(|q| within([q[0], q[1], q[0], q[1]], *r)));
            let Some(which) = which else { panic!("{}: a pass crosses between the shapes", op.name) };
            seen[which] = true;
        }
        assert_eq!(seen, [true, true], "{}: both shapes are cut", op.name);
        if matches!(op.name.as_str(), "3D Finishing") {
            assert_eq!(op.passes.len(), 2, "one zig-zag per shape");
        }
    }
}

#[test]
fn angled_rasters_and_perimeter_sweeps_stay_in_disjoint_stock_clipped_shapes() {
    let hm = plate_with_cone();
    let shapes = vec![
        Region { outer: rect(0.0, -5.0, 50.0, 85.0), holes: vec![rect(20.0, 20.0, 30.0, 30.0)] },
        Region { outer: rect(70.0, -5.0, 120.0, 85.0), holes: vec![] },
    ];
    let area = area(Some(FILL), Some(shapes));
    let boundary = Boundary { kind: BoundaryKind::Sketch, sketch: "Boundary".into(), ..Default::default() };
    let limit = boundary.limit(&area, [0.0, -10.0, 120.0, 90.0]).unwrap().unwrap();
    let mut rough = rough();
    rough.strategy = RoughStrategy::Raster;
    rough.raster_angle_deg = 45.0;
    rough.tool.stepover = 1.0;
    let mut finish = finish();
    finish.raster_angle_deg = 45.0;
    finish.tool.stepover = 1.0;
    for kind in [Kind::Roughing3d(rough), Kind::Finishing3d(finish)] {
        let op = compute_relief_in(&def(with_boundary(kind, boundary.clone())), &hm, &area).unwrap().remove(0);
        assert!(!op.passes.is_empty());
        segments_inside(&op, |q| limit.contains(q));
        let (ext, _) = extent(&op);
        assert!(within(ext, FILL), "{}: {ext:?}", op.name);
        assert!(cutting(&op).any(|p| p[0] < 50.0) && cutting(&op).any(|p| p[0] > 70.0));
        for x in [10.0, 50.0, 70.0, 110.0] {
            for y in [5.0, 75.0] {
                let distance = nearest_feed_segment(&op, [x, y]);
                assert!(distance <= op.tool.diameter / 2.0 + 1e-6, "{}: corner ({x},{y}) missed by {distance} mm", op.name);
            }
        }
    }
}

#[test]
fn near_vertical_high_stepover_rasters_stay_in_a_narrow_asymmetric_sketch() {
    let hm = plate_with_cone();
    let shapes = vec![Region { outer: rect(30.0, 12.0, 37.0, 63.0), holes: vec![] }];
    let area = area(Some(FILL), Some(shapes));
    let boundary = Boundary { kind: BoundaryKind::Sketch, sketch: "Narrow".into(), ..Default::default() };
    let limit = boundary.limit(&area, hm.rect()).unwrap().unwrap();
    let mut rough = rough();
    rough.strategy = RoughStrategy::Raster;
    rough.raster_angle_deg = 89.99;
    rough.tool.stepover = 1.0;
    let mut finish = finish();
    finish.raster_angle_deg = 89.99;
    finish.tool.stepover = 1.0;
    for kind in [Kind::Roughing3d(rough), Kind::Finishing3d(finish)] {
        let op = compute_relief_in(&def(with_boundary(kind, boundary.clone())), &hm, &area).unwrap().remove(0);
        assert!(!op.passes.is_empty());
        segments_inside(&op, |q| limit.contains(q));
        assert!(within(extent(&op).0, [30.0, 12.0, 37.0, 63.0]));
    }
}

#[test]
fn angled_perimeters_cover_asymmetric_and_tiny_components() {
    let hm = Heightmap { nx: 101, ny: 101, x0: 0.0, y0: 0.0, d: 0.2, floor: -2.0, z: vec![-1.0; 101 * 101] };
    let triangle = vec![[2.0, 3.0], [16.0, 4.0], [7.0, 17.0]];
    let tiny = rect(18.2, 18.2, 18.35, 18.4);
    let degenerate = vec![[19.0, 19.0], [19.0, 19.0], [19.0, 19.0]];
    let limit = Limit::new(vec![triangle.clone(), tiny.clone(), degenerate], Some([0.0, 0.0, 20.0, 20.0]));
    let mut rough = rough();
    rough.strategy = RoughStrategy::Raster;
    rough.raster_angle_deg = 37.0;
    rough.tool.stepover = 1.0;
    let mut finish = finish();
    finish.raster_angle_deg = 37.0;
    finish.tool.stepover = 1.0;
    for op in [roughing_in(&hm, &rough, Some(&limit)).unwrap(), finishing_in(&hm, &finish, Some(&limit)).unwrap()] {
        segments_inside(&op, |q| limit.contains(q));
        for corner in triangle.iter().chain(tiny.iter()) {
            let reach = nearest_feed_segment(&op, *corner);
            assert!(reach <= op.tool.diameter / 2.0 + 1e-6, "{}: {corner:?} missed by {reach} mm", op.name);
        }
    }
}

#[test]
fn tessellated_straight_edges_add_only_true_corner_runs() {
    let mut loop_ = Vec::new();
    for i in 0..100 {
        loop_.push([i as f64 / 10.0, 0.0]);
    }
    for i in 0..100 {
        loop_.push([10.0, i as f64 / 10.0]);
    }
    for i in 0..100 {
        loop_.push([10.0 - i as f64 / 10.0, 10.0]);
    }
    for i in 0..100 {
        loop_.push([0.0, 10.0 - i as f64 / 10.0]);
    }
    let limit = Limit::new(vec![loop_], None);
    let runs = limit.corner_lines(1.0);
    assert_eq!(runs.len(), 8, "one short run on each side of the four corners");
    assert!(limit.perimeter_lines(6.0).is_empty(), "straight tessellation needs corner coverage only");
    for corner in [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]] {
        assert!(runs.iter().any(|line| line.contains(&corner)));
    }
}

#[test]
fn round_sketch_roughing_reaches_all_sides_of_the_fill_body() {
    let hm = Heightmap::from_fn(401, 281, 10.0, 5.0, 0.25, |x, y| {
        let r = (x - 60.0).hypot(y - 40.0);
        if r <= 10.0 {
            0.0
        } else if r <= 20.0 {
            -8.0 * (r - 10.0) / 10.0
        } else {
            -8.0
        }
    });
    let circle: Vec<_> = (0..720)
        .map(|i| {
            let a = 2.0 * std::f64::consts::PI * i as f64 / 720.0;
            [60.0 + 30.0 * a.cos(), 40.0 + 30.0 * a.sin()]
        })
        .collect();
    let limit = Limit::new(vec![circle], Some(FILL));
    let mut p = rough();
    p.strategy = RoughStrategy::Raster;
    p.raster_angle_deg = 45.0;
    p.tool.stepover = 1.0;
    let op = roughing_in(&hm, &p, Some(&limit)).unwrap();
    for deg in 0..360 {
        let a = (deg as f64).to_radians();
        let point = [60.0 + 30.0 * a.cos(), 40.0 + 30.0 * a.sin()];
        let reach = nearest_feed_segment(&op, point);
        assert!(reach <= 3.01, "angle {deg}: roughing misses circle by {reach}");
    }
}

#[test]
fn clipped_45_degree_perimeter_sweeps_reach_all_four_corners() {
    let hm = Heightmap { nx: 41, ny: 41, x0: 0.0, y0: 0.0, d: 0.5, floor: -2.0, z: vec![-1.0; 41 * 41] };
    let limit = Limit::rect([0.0, 0.0, 20.0, 20.0]);
    let mut rough = rough();
    rough.strategy = RoughStrategy::Raster;
    rough.raster_angle_deg = 45.0;
    rough.allowance = 0.0;
    rough.tool.diameter = 2.0;
    rough.tool.stepover = 1.0;
    let mut finish = finish();
    finish.raster_angle_deg = 45.0;
    finish.tool.diameter = 2.0;
    finish.tool.stepover = 1.0;
    for op in [roughing_in(&hm, &rough, Some(&limit)).unwrap(), finishing_in(&hm, &finish, Some(&limit)).unwrap()] {
        for corner in [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]] {
            let reach = cutting(&op).map(|p| (p[0] - corner[0]).hypot(p[1] - corner[1])).fold(f64::MAX, f64::min);
            assert!(reach <= 1.0 + 1e-6, "{}: corner {corner:?} is {reach} mm from the nearest centre", op.name);
        }
        segments_inside(&op, |q| limit.contains(q));
    }
}

#[test]
fn an_empty_boundary_is_refused() {
    let hm = plate_with_cone();
    // A sketch wholly off the model.
    let off = vec![Region { outer: rect(200.0, 200.0, 240.0, 240.0), holes: vec![] }];
    let b = Boundary { kind: BoundaryKind::Sketch, sketch: "Boundary".into(), ..Default::default() };
    for kind in both() {
        let e = compute_relief_in(&def(with_boundary(kind.clone(), b.clone())), &hm, &area(Some(FILL), Some(off.clone()))).unwrap_err();
        assert!(e.0.contains("leaves nothing to machine"), "{}", e.0);
        // An offset that removes the whole area.
        let shrunk = Boundary { kind: BoundaryKind::Material, offset: -40.0, ..Default::default() };
        let e = compute_relief_in(&def(with_boundary(kind, shrunk)), &hm, &area(Some(FILL), None)).unwrap_err();
        assert!(e.0.contains("leaves nothing to machine"), "{}", e.0);
    }
}

#[test]
fn toolpaths_saved_before_the_boundary_read_as_the_model_with_no_offset() {
    // As a design saved before the boundary existed keeps it.
    let old = r#"{"name":"Rough","sketch":"Relief","type":"roughing3d","tool":{"kind":"end_mill","diameter":6.0},"allowance":0.5}"#;
    let def: ToolpathDef = serde_json::from_str(old).unwrap();
    assert!(matches!(def.kind, Kind::Roughing3d(_)));
    let b = def.kind.boundary().unwrap();
    assert_eq!(*b, Boundary::default());
    assert_eq!(b.kind, BoundaryKind::Model);
    assert_eq!(b.offset, 0.0);
    // And a default boundary isn't written, so a design's list is unchanged until one is set.
    let p: RoughParams = serde_json::from_str(r#"{"allowance":0.5}"#).unwrap();
    assert!(p.boundary.is_default());
    assert!(serde_json::to_value(&p).unwrap().get("boundary").is_none());
    let set = RoughParams { boundary: Boundary { kind: BoundaryKind::Material, offset: 1.5, ..Default::default() }, ..p };
    let back: RoughParams = serde_json::from_value(serde_json::to_value(&set).unwrap()).unwrap();
    assert_eq!(back.boundary, set.boundary);
}

#[test]
fn a_reordered_saved_profile_keeps_its_selected_geometry() {
    let sketch: carvepath_engine::Sketch = serde_json::from_value(serde_json::json!({
        "name": "Boundary",
        "curves": [{"id":"a","type":"circle"},{"id":"b","type":"circle"}],
        "profiles": [{"index":0,"curves":["b"]},{"index":1,"curves":["a"]}]
    }))
    .unwrap();
    assert_eq!(resolve_boundary_profiles(&sketch, &[0], &[vec!["a".into()]]).unwrap(), vec![1]);
    assert_eq!(resolve_boundary_profiles(&sketch, &[0], &[]).unwrap(), vec![0]);
    let error = resolve_boundary_profiles(&sketch, &[0], &[vec!["gone".into()]]).unwrap_err();
    assert!(error.0.contains("pick its profiles again"), "{}", error.0);
    let saved = Boundary {
        kind: BoundaryKind::Sketch,
        sketch: "Boundary".into(),
        profiles: vec![0],
        profile_curves: vec![vec!["a".into()]],
        sketch_id: Some(4),
        sketch_profile_count: 2,
        ..Default::default()
    };
    let current = serde_json::json!({"id": 7, "profiles": [{"index": 0}, {"index": 1}]});
    assert!(check_boundary_sketch(&saved, &current).unwrap_err().0.contains("pick its profiles again"));
    let same_feature = serde_json::json!({"id": 4, "profiles": [{"index": 0}, {"index": 1}]});
    check_boundary_sketch(&saved, &same_feature).unwrap();
}

#[test]
fn limits_spans_and_segments() {
    // A square with a square hole, and a second square overlapping the first (their union).
    let l = Limit::new(vec![rect(0.0, 0.0, 10.0, 10.0), rect(3.0, 3.0, 7.0, 7.0).into_iter().rev().collect(), rect(8.0, 2.0, 14.0, 8.0)], None);
    assert_eq!(l.spans(false, 5.0), vec![(0.0, 3.0), (7.0, 14.0)]);
    assert!(l.contains([1.0, 1.0]) && l.contains([0.0, 5.0]) && l.contains([12.0, 5.0]));
    assert!(!l.contains([5.0, 5.0]) && !l.contains([12.0, 9.0]));
    assert!(l.holds_segment([1.0, 1.0], [12.0, 2.5], 0.1));
    assert!(!l.holds_segment([1.0, 1.0], [12.0, 5.0], 0.1), "across the hole's corner");
    assert!(!l.holds_segment([1.0, 5.0], [9.0, 5.0], 0.1), "through the hole");
    // The overlap's inner edges don't count as edges.
    assert!((l.edge_distance([9.0, 5.0]) - 2.0).abs() < 1e-9);
    let clipped = Limit::new(vec![rect(0.0, 0.0, 10.0, 10.0)], Some([5.0, -5.0, 20.0, 20.0]));
    assert_eq!(clipped.spans(false, 5.0), vec![(5.0, 10.0)]);
    assert_eq!(clipped.bbox(), [5.0, 0.0, 10.0, 10.0]);
    let runs = l.clipped_line(&[[-1.0, 5.0], [15.0, 5.0]]);
    assert_eq!(runs.len(), 2);
    assert!((runs[0][0][0] - 0.0).abs() < 1e-8 && (runs[0].last().unwrap()[0] - 3.0).abs() < 1e-8);
    assert!((runs[1][0][0] - 7.0).abs() < 1e-8 && (runs[1].last().unwrap()[0] - 14.0).abs() < 1e-8);
}
