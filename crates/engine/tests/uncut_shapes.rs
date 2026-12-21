//! Picked shapes a toolpath leaves out whole because its tool does not fit in them are counted
//! and said: on the operation (its reply and G-code), and kept with the toolpath for the panel.

use carvepath_engine::Region;
use carvepath_engine::job::Job;
use carvepath_engine::laser::{self, LaserParams};
use carvepath_engine::ops::*;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Region {
    Region { outer: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]], holes: vec![] }
}
/// A circle sampled every 0.15 mm, as sketch regions are.
fn circle(c: [f64; 2], d: f64) -> Region {
    let r = d / 2.0;
    let n = ((2.0 * std::f64::consts::PI * r) / 0.15).ceil() as usize;
    let outer = (0..n)
        .map(|i| {
            let a = i as f64 / n as f64 * 2.0 * std::f64::consts::PI;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect();
    Region { outer, holes: vec![] }
}
/// The starter Tool Database's 1/4 in end mill, by name.
fn quarter_inch() -> Tool {
    Tool {
        kind: ToolKind::EndMill,
        diameter: 6.35,
        pass_depth: 3.2,
        number: Some(2),
        library_name: Some("1/4 in end mill".into()),
        ..Tool::default()
    }
}
fn xy(op: &Operation) -> Vec<[f64; 2]> {
    op.passes.iter().flat_map(|p| p.moves.iter().map(|m| [m.to[0], m.to[1]])).collect()
}

#[test]
fn inside_profile_says_which_holes_the_tool_does_not_fit() {
    // The audit's fixture: Ø5 at (50, 50) and Ø20 at (100, 50), 5 deep, 1/4 in end mill.
    let shapes = [circle([50.0, 50.0], 5.0), circle([100.0, 50.0], 20.0)];
    let p = ProfileParams { tool: quarter_inch(), depth: 5.0, side: Side::Inside, ..ProfileParams::default() };
    let op = profile(&shapes, &p).unwrap();
    assert_eq!(op.warnings, ["1 of 2 shapes not cut: the 1/4 in end mill does not fit"]);
    // Only the Ø20 is cut, as before.
    assert!(xy(&op).iter().all(|q| ((q[0] - 100.0).powi(2) + (q[1] - 50.0).powi(2)).sqrt() < 10.0));
    let alone = profile(&shapes[1..], &p).unwrap();
    assert_eq!(xy(&alone), xy(&op), "the motion is unchanged");
    assert!(alone.warnings.is_empty(), "{:?}", alone.warnings);
    // Named wherever tool warnings go: the reply and the G-code's first comments.
    assert_eq!(carvepath_engine::setup::check_tools(std::slice::from_ref(&op)), ["Profile: 1 of 2 shapes not cut: the 1/4 in end mill does not fit"]);
    // An outside cut fits round anything.
    assert!(profile(&shapes, &ProfileParams { side: Side::Outside, ..p }).unwrap().warnings.is_empty());
}

#[test]
fn every_hole_too_small_is_still_said_on_a_profile() {
    let shapes = [circle([50.0, 50.0], 5.0)];
    let p = ProfileParams { tool: quarter_inch(), depth: 5.0, side: Side::Inside, ..ProfileParams::default() };
    assert_eq!(profile(&shapes, &p).unwrap().warnings, ["1 of 1 shape not cut: the 1/4 in end mill does not fit"]);
}

#[test]
fn pocket_says_which_areas_the_tool_does_not_fit() {
    // 5 x 40 at (50, 50) and 40 x 40 at (80, 50), 5 deep.
    let shapes = [rect(50.0, 50.0, 55.0, 90.0), rect(80.0, 50.0, 120.0, 90.0)];
    let p = PocketParams { tool: quarter_inch(), depth: 5.0, ..PocketParams::default() };
    let op = pocket(&shapes, &p).unwrap();
    assert_eq!(op.warnings, ["1 of 2 shapes not cut: the 1/4 in end mill does not fit"]);
    let alone = pocket(&shapes[1..], &p).unwrap();
    assert_eq!(xy(&alone), xy(&op), "the motion is unchanged");
    assert!(alone.warnings.is_empty());
    // Nothing to cut is still refused.
    let e = pocket(&shapes[..1], &p).unwrap_err();
    assert!(e.0.contains("too large for every selected area"), "{e}");
    // A narrow neck the tool can't enter, in a shape it does cut, is not counted.
    let dumbbell = Region {
        outer: vec![
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 9.0],
            [40.0, 9.0],
            [40.0, 0.0],
            [60.0, 0.0],
            [60.0, 20.0],
            [40.0, 20.0],
            [40.0, 11.0],
            [20.0, 11.0],
            [20.0, 20.0],
            [0.0, 20.0],
        ],
        holes: vec![],
    };
    assert!(pocket(&[dumbbell], &p).unwrap().warnings.is_empty());
}

#[test]
fn the_warning_names_a_hand_set_tool_by_its_size() {
    let mut t = quarter_inch();
    t.library_name = None;
    let p = PocketParams { tool: t, depth: 5.0, ..PocketParams::default() };
    let op = pocket(&[rect(0.0, 0.0, 5.0, 40.0), rect(10.0, 0.0, 50.0, 40.0), rect(60.0, 0.0, 64.0, 4.0)], &p).unwrap();
    assert_eq!(op.warnings, ["2 of 3 shapes not cut: the 6.35 mm end mill does not fit"]);
}

#[test]
fn chamfer_inside_a_hole_smaller_than_the_tip() {
    let tool = Tool { kind: ToolKind::VBit, angle_deg: 90.0, diameter: 12.7, tip_diameter: 3.0, pass_depth: 3.0, ..Tool::default() };
    let p = ChamferParams { tool, width: 2.0, side: Side::Inside, ..ChamferParams::default() };
    let op = chamfer(&[circle([0.0, 0.0], 2.0), circle([20.0, 0.0], 20.0)], &p).unwrap();
    assert_eq!(op.warnings, ["1 of 2 shapes not cut: the 90deg V-bit (3 mm flat tip) does not fit"]);
    assert!(chamfer(&[circle([20.0, 0.0], 20.0)], &p).unwrap().warnings.is_empty());
}

#[test]
fn laser_inside_a_shape_smaller_than_the_kerf() {
    let tool = Tool { kind: ToolKind::Laser, diameter: 0.5, feed: 300.0, power_pct: 80.0, ..Tool::default() };
    let p = LaserParams { tool, side: Side::Inside, ..LaserParams::default() };
    let op = laser::profile(&[rect(0.0, 0.0, 0.3, 0.3), rect(10.0, 0.0, 30.0, 20.0)], &p).unwrap();
    assert_eq!(op.warnings, ["1 of 2 shapes not cut: the laser (0.5 mm kerf) does not fit"]);
    // Nothing at all is still refused.
    assert!(laser::profile(&[rect(0.0, 0.0, 0.3, 0.3)], &p).is_err());
}

#[test]
fn vcarve_clearing_says_which_floors_the_end_mill_does_not_fit() {
    // 90° V-bit capped at 1 mm: a floor 2 mm in from the walls. The 10 mm square's floor
    // (8 mm across) is too narrow for the 1/4 in end mill; the 40 mm square's is not.
    let params = carvepath_engine::Params {
        bit_angle_deg: 90.0,
        max_depth: 1.0,
        flat_tool_diameter: 6.35,
        stepover: 0.4,
        ..carvepath_engine::Params::default()
    };
    let v = Tool { kind: ToolKind::VBit, angle_deg: 90.0, diameter: 12.7, ..Tool::default() };
    let shapes = [rect(0.0, 0.0, 7.0, 7.0), rect(20.0, 0.0, 60.0, 40.0)];
    let tp = carvepath_engine::vcarve_regions(&shapes, &params).unwrap();
    assert_eq!(tp.stats.uncleared, 1);
    let ops = vcarve_operations(&tp, &params, &v, Some(&quarter_inch()), "V-carve 1");
    assert_eq!(ops[0].name, "V-carve 1 - clearing");
    assert_eq!(ops[0].warnings, ["1 of 2 shapes not cut: the 1/4 in end mill does not fit"]);
    assert!(ops[1].warnings.is_empty());
    // With no floor cleared at all, the V-bit's toolpath says it.
    let tp = carvepath_engine::vcarve_regions(&shapes[..1], &params).unwrap();
    let ops = vcarve_operations(&tp, &params, &v, Some(&quarter_inch()), "V-carve 1");
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].warnings, ["1 of 1 shape not cut: the 1/4 in end mill does not fit"]);
    // Every floor cleared: no warning.
    let tp = carvepath_engine::vcarve_regions(&shapes[1..], &params).unwrap();
    assert!(vcarve_operations(&tp, &params, &v, Some(&quarter_inch()), "V-carve 1").iter().all(|o| o.warnings.is_empty()));
}

#[test]
fn the_job_keeps_a_toolpaths_warning_until_it_is_made_without_one() {
    let shapes = [circle([50.0, 50.0], 5.0), circle([100.0, 50.0], 20.0)];
    let p = ProfileParams { tool: quarter_inch(), depth: 5.0, side: Side::Inside, ..ProfileParams::default() };
    let op = profile(&shapes, &p).unwrap();
    let mut job: Job =
        serde_json::from_value(serde_json::json!({ "toolpaths": [{ "name": "Profile 1", "sketch": "S", "type": "profile" }] })).unwrap();
    job.set_warnings("Profile 1", std::slice::from_ref(&op));
    assert_eq!(job.warning("Profile 1"), Some("1 of 2 shapes not cut: the 1/4 in end mill does not fit"));
    // Kept through a save and reopen.
    let back: Job = serde_json::from_value(serde_json::to_value(&job).unwrap()).unwrap();
    assert_eq!(back.warning("Profile 1"), job.warning("Profile 1"));
    // Made again with every shape cut: forgotten, and nothing extra saved.
    let fixed = profile(&shapes[1..], &p).unwrap();
    job.set_warnings("Profile 1", std::slice::from_ref(&fixed));
    assert_eq!(job.warning("Profile 1"), None);
    assert!(serde_json::to_value(&job).unwrap().get("warnings").is_none());
    job.set_warnings("Profile 1", std::slice::from_ref(&op));
    job.remove("Profile 1");
    assert!(job.warnings.is_empty());
}
