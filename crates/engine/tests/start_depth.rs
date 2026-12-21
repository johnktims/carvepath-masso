//! A 2D toolpath that begins below the material's top, in the floor of a recess.

use carvepath_engine::job::*;
use carvepath_engine::ops::*;
use carvepath_engine::setup::{JobSetup, Setup};
use carvepath_engine::{Params, Sketch, parse_sketch};

/// A 10 x 30 mm rectangle at (60, 60), and a 6 mm circle beside it.
fn low() -> Sketch {
    let s = serde_json::json!({"name": "Low", "curves": [
        {"id": "a", "type": "line", "start_at": [60.0, 60.0], "end_at": [70.0, 60.0]},
        {"id": "b", "type": "line", "start_at": [70.0, 60.0], "end_at": [70.0, 90.0]},
        {"id": "c", "type": "line", "start_at": [70.0, 90.0], "end_at": [60.0, 90.0]},
        {"id": "d", "type": "line", "start_at": [60.0, 90.0], "end_at": [60.0, 60.0]},
        {"id": "h", "type": "circle", "center_at": [100.0, 75.0], "radius": 3.0}],
        "profiles": [{"index": 0, "curves": ["a", "b", "c", "d"], "holes": []},
                     {"index": 1, "curves": ["h"], "holes": []}]});
    parse_sketch(&s.to_string()).unwrap()
}

fn end_mill(d: f64, pass: f64) -> Tool {
    Tool { kind: ToolKind::EndMill, diameter: d, pass_depth: pass, ..Tool::default() }
}

fn def(kind: Kind, profiles: Vec<usize>, start_depth: f64) -> ToolpathDef {
    ToolpathDef {
        name: "T".into(),
        sketch: "Low".into(),
        profiles,
        follow: None,
        picked_from: None,
        curves: vec![],
        drawn: None,
        form: None,
        start_depth,
        kind,
    }
}

/// Every kind that takes a start depth, with depths that need more than one pass.
fn kinds() -> Vec<(&'static str, Kind, Vec<usize>)> {
    let vp = Params { max_depth: 3.0, flat_tool_diameter: 1.0, ..Params::default() };
    vec![
        (
            "v-carve",
            Kind::Vcarve { params: vp, v_tool: v_tool_for(&vp, 1000.0, 300.0, 18000.0), clear_tool: clear_tool_for(&vp, 1000.0, 300.0, 18000.0) },
            vec![0],
        ),
        ("profile", Kind::Profile(ProfileParams { tool: end_mill(3.175, 1.5), depth: 4.0, ..ProfileParams::default() }), vec![0]),
        (
            "profile, tabs and final pass",
            Kind::Profile(ProfileParams {
                tool: end_mill(3.175, 1.5),
                depth: 4.0,
                tabs: 2,
                final_pass: 0.3,
                ramp_angle_deg: 0.0,
                ..ProfileParams::default()
            }),
            vec![0],
        ),
        ("pocket", Kind::Pocket(PocketParams { tool: end_mill(3.175, 1.5), depth: 4.0, ..PocketParams::default() }), vec![0]),
        ("drilling, full retract", Kind::Drill(DrillParams { depth: 6.0, peck: 2.0, full_retract: true, ..DrillParams::default() }), vec![1]),
        ("drilling, chip break", Kind::Drill(DrillParams { depth: 6.0, peck: 2.0, full_retract: false, ..DrillParams::default() }), vec![1]),
        ("quick engrave", Kind::QuickEngrave(EngraveParams { depth: 0.5, ..EngraveParams::default() }), vec![0]),
    ]
}

#[test]
fn every_move_goes_down_by_the_start_depth_except_the_approach_above_the_top() {
    let sketch = low();
    for (what, kind, picks) in kinds() {
        let top = compute(&def(kind.clone(), picks.clone(), 0.0), &sketch).unwrap();
        let low = compute(&def(kind, picks, 5.0), &sketch).unwrap();
        assert_eq!(top.len(), low.len(), "{what}");
        for (a, b) in top.iter().zip(&low) {
            assert_eq!(a.passes.len(), b.passes.len(), "{what}");
            assert!((b.deepest() - a.deepest() - 5.0).abs() < 1e-9, "{what}: {} then {}", a.deepest(), b.deepest());
            for (pa, pb) in a.passes.iter().zip(&b.passes) {
                assert_eq!(pa.moves.len(), pb.moves.len(), "{what}");
                for (i, (ma, mb)) in pa.moves.iter().zip(&pb.moves).enumerate() {
                    assert_eq!(ma.rapid, mb.rapid, "{what}");
                    assert!((ma.to[0] - mb.to[0]).abs() < 1e-9 && (ma.to[1] - mb.to[1]).abs() < 1e-9, "{what}: XY moved");
                    let dz = if i == 0 && ma.rapid { 0.0 } else { -5.0 };
                    assert!((mb.to[2] - (ma.to[2] + dz)).abs() < 1e-9, "{what}: move {i} {:?} then {:?}", ma.to, mb.to);
                    // Nothing cuts above the start depth, nor is fed into before the pass begins.
                    if !mb.rapid {
                        assert!(mb.to[2] <= -5.0 + 1e-9, "{what}: cuts at {:?}", mb.to);
                    }
                }
            }
        }
    }
}

#[test]
fn drilling_retracts_to_its_clearance_above_the_start_depth() {
    let sketch = low();
    let kind = Kind::Drill(DrillParams { depth: 6.0, peck: 2.0, full_retract: true, ..DrillParams::default() });
    let ops = compute(&def(kind, vec![1], 5.0), &sketch).unwrap();
    let moves = &ops[0].passes[0].moves;
    // Approach above the top, then pecks to 7, 9 and 11, each lifting to 1 mm above the start depth
    // and coming back quickly to 0.5 mm above the last peck.
    let z: Vec<f64> = moves.iter().map(|m| (m.to[2] * 1000.0).round() / 1000.0).collect();
    assert_eq!(z, vec![1.0, -7.0, -4.0, -6.5, -9.0, -4.0, -8.5, -11.0], "{moves:?}");
}

#[test]
fn a_profile_in_the_floor_of_a_recess_spends_no_pass_above_it() {
    // Through the 13 mm left under a 5 mm recess, 3.175 mm a pass.
    let sketch = low();
    let kind = Kind::Profile(ProfileParams { tool: end_mill(6.35, 3.175), depth: 13.5, ramp_angle_deg: 0.0, ..ProfileParams::default() });
    let ops = compute(&def(kind, vec![0], 5.0), &sketch).unwrap();
    let levels: Vec<f64> = ops[0].passes.iter().map(|p| p.moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min)).collect();
    assert!(levels[0] >= -8.175 - 1e-9 && levels[0] < -5.0, "{levels:?}");
    assert!(levels.iter().all(|z| *z < -5.0), "{levels:?}");
    assert!((ops[0].deepest() - 18.5).abs() < 1e-9);
    // Its bed warning gives the true depth.
    let job = JobSetup { thickness: 18.0, ..JobSetup::default() };
    let notes = carvepath_engine::setup::check_against(&ops, &job);
    assert!(notes.iter().any(|n| n.contains("cuts 0.50 mm into the bed")), "{notes:?}");
    // So does the reach warning of a tool too short for it.
    let mut short = ops.clone();
    short[0].tool.flute_length = 15.0;
    let notes = carvepath_engine::setup::check_tools(&short);
    assert!(notes.iter().any(|n| n.contains("cuts 18.50 mm deep")), "{notes:?}");
}

#[test]
fn the_deepest_point_counts_the_start_depth() {
    let kind = Kind::Pocket(PocketParams { depth: 3.0, ..PocketParams::default() });
    assert_eq!(def(kind.clone(), vec![], 0.0).deepest(), Some(3.0));
    assert_eq!(def(kind, vec![], 5.0).deepest(), Some(8.0));
}

#[test]
fn a_start_depth_is_refused_where_it_cannot_be_cut() {
    let sketch = low();
    let chamfer = Kind::Chamfer(ChamferParams::default());
    let e = compute(&def(chamfer, vec![0], 5.0), &sketch).unwrap_err();
    assert!(e.0.contains("can't have a start depth"), "{}", e.0);
    let profile = Kind::Profile(ProfileParams { tool: end_mill(3.175, 1.5), ..ProfileParams::default() });
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        let e = compute(&def(profile.clone(), vec![0], bad), &sketch).unwrap_err();
        assert!(e.0.contains("0 or more"), "{bad}: {}", e.0);
    }
}

fn profile_job(start_depth: f64) -> Job {
    let kind = Kind::Profile(ProfileParams { tool: end_mill(3.175, 1.5), ..ProfileParams::default() });
    Job { toolpaths: vec![def(kind, vec![0], start_depth)], ..Job::default() }
}

#[test]
fn a_design_without_start_depths_is_saved_as_before() {
    let saved = profile_job(0.0).metadata_value(&Setup::default());
    assert!(saved["toolpaths"].is_array(), "{saved}");
    assert!(saved["toolpaths"][0].get("start_depth").is_none(), "{saved}");
    // And a saved one without the key opens at the top.
    let meta = serde_json::json!({ METADATA_KEY: saved });
    let (job, _) = Job::from_metadata(&meta).unwrap();
    assert_eq!(job.toolpaths[0].start_depth, 0.0);
}

#[test]
fn a_start_depth_is_saved_where_an_older_build_refuses_the_list() {
    let setup = Setup::default();
    let saved = profile_job(5.0).metadata_value(&setup);
    // Older builds read only a plain array or a rotary or underside tag here.
    let list = &saved["toolpaths"][START_DEPTH_TAG];
    assert!(list.is_array() && saved["toolpaths"].as_object().unwrap().len() == 1, "{saved}");
    assert_eq!(list[0]["start_depth"], 5.0);
    let meta = serde_json::json!({ METADATA_KEY: saved });
    let (job, _) = Job::from_metadata(&meta).unwrap();
    assert_eq!(job.toolpaths[0].start_depth, 5.0);
    assert_eq!(job.metadata_value(&setup), meta[METADATA_KEY], "saved again the same");
}

#[test]
fn a_start_depth_tag_wraps_the_underside_tag() {
    use carvepath_engine::relief::{CutSide, FinishParams};
    let setup = Setup::default();
    let mut job = profile_job(5.0);
    let mut finish = FinishParams::default();
    finish.source.side = CutSide::Two;
    job.toolpaths.push(ToolpathDef { name: "Under".into(), ..def(Kind::Finishing3d(finish), vec![], 0.0) });
    let saved = job.metadata_value(&setup);
    assert!(saved["toolpaths"][START_DEPTH_TAG][UNDERSIDE_TAG].is_array(), "{saved}");
    let meta = serde_json::json!({ METADATA_KEY: saved });
    let (back, _) = Job::from_metadata(&meta).unwrap();
    assert_eq!(back.toolpaths.len(), 2);
    assert_eq!(back.toolpaths[0].start_depth, 5.0);
}
