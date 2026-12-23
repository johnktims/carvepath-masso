//! A Profile with tabs on many circles: SolidCraft gives the plugin only so much computation and
//! memory, so the work must not grow with a loop's points times its tabs or its passes' points.

use carvepath_engine::Region;
use carvepath_engine::ops::*;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// `n` circles 80 mm across, followed as closely as a sketch's are, in rows 94 mm apart.
fn circles(n: usize) -> Vec<Region> {
    let across = (n as f64).sqrt().ceil() as usize;
    let circle =
        |x: f64, y: f64| (0..1676).map(|k| k as f64 / 1676.0 * std::f64::consts::TAU).map(|t| [x + 40.0 * t.cos(), y + 40.0 * t.sin()]).collect();
    (0..n).map(|i| Region { outer: circle((i % across) as f64 * 94.0, (i / across) as f64 * 94.0), holes: vec![] }).collect()
}

fn params(tabs: usize, final_pass: f64) -> ProfileParams {
    let tool = Tool { kind: ToolKind::EndMill, diameter: 6.35, pass_depth: 3.0, ..Tool::default() };
    ProfileParams { tool, depth: 18.5, tabs, final_pass, tab_length: 6.0, tab_thickness: 1.5, ..ProfileParams::default() }
}

/// The least of a few goes, so that a busy machine doesn't tell.
fn time<T>(mut f: impl FnMut() -> T) -> Duration {
    let go = |_| {
        let start = Instant::now();
        std::hint::black_box(f());
        start.elapsed()
    };
    (0..5).map(go).min().unwrap()
}

#[test]
fn tabs_add_little_to_the_work_of_many_circles() {
    let parts = circles(8);
    for final_pass in [0.0, 0.5] {
        let bare = time(|| profile(&parts, &params(0, final_pass)).unwrap());
        let tabbed = time(|| profile(&parts, &params(4, final_pass)).unwrap());
        // With a final pass it was 15 times as long, and the plugin gave out at 26 circles.
        assert!(tabbed < 6 * bare, "final pass {final_pass}: {tabbed:?} with tabs, {bare:?} without");
    }
}

#[test]
fn writing_the_arcs_of_many_circles_takes_less_than_making_them() {
    let parts = circles(8);
    for final_pass in [0.0, 0.5] {
        let made = time(|| profile(&parts, &params(4, final_pass)).unwrap());
        let ops = [profile(&parts, &params(4, final_pass)).unwrap()];
        let written = time(|| job_gcode(&ops, "circles", 5.0, None));
        // Without a final pass it took longer than making them, for the plugin's time estimate too.
        assert!(written < made, "final pass {final_pass}: {written:?} to write, {made:?} to make");
    }
}

#[test]
fn many_circles_keep_every_tab() {
    for final_pass in [0.0, 0.5] {
        let op = profile(&circles(100), &params(4, final_pass)).unwrap();
        assert_eq!(op.warnings, Vec::<String>::new());
        let passes = if final_pass > 0.0 { 8 } else { 7 };
        assert_eq!(op.passes.len(), 100 * passes);
        // The last pass of each circle goes up onto its four tabs; onto one twice where it runs on
        // over the ramp it began with.
        for pass in op.passes.iter().skip(passes - 1).step_by(passes) {
            let up = pass.moves.windows(2).filter(|w| w[0].to[2] < -17.1 && w[1].to[2] > -17.1);
            let places: BTreeSet<[i64; 2]> = up.map(|w| [w[1].to[0], w[1].to[1]].map(|v| (v * 100.0).round() as i64)).collect();
            assert_eq!(places.len(), 4, "final pass {final_pass}");
        }
    }
}

#[test]
fn too_many_shapes_are_refused_with_what_to_do() {
    for final_pass in [0.0, 0.5] {
        let e = profile(&circles(600), &params(4, final_pass)).unwrap_err().to_string();
        assert!(e.contains("these 600 shapes are too many") && e.contains("export the G-code of one toolpath at a time"), "{e}");
        // As many as it says do fit.
        let fit: usize = e.split("Pick about ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        assert!((100..500).contains(&fit), "{e}");
        assert!(profile(&circles(fit), &params(4, final_pass)).is_ok(), "{fit}, final pass {final_pass}");
        // Without tabs there is less to do.
        assert!(profile(&circles(fit), &params(0, final_pass)).is_ok());
    }
}
