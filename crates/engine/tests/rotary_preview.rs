//! The wrapped preview: the posted MASSO program read back and drawn on the cylinder.
use carvepath_engine::ops::{Move, Operation, Pass, Tool, Wrapped, wrapped_program};
use carvepath_engine::setup::{Dialect, JobSetup, MachineSetup, Setup, Units, WrapAxis, ZZero};
use carvepath_engine::wrap_preview::{
    Cylinder, Motion, around_for, cylinder_outline, posted_motion, posted_motion_with_datum, seam_line, wrapped_drawing,
};

const D: f64 = 50.8;
const R: f64 = D / 2.0;
/// Where the developed drawing's X0 Y0 sits in the design.
const ORIGIN: [f64; 2] = [10.0, 5.0];
const TOOL: f64 = 3.175;

fn setup(diameter: f64, axis: WrapAxis) -> Setup {
    let (width, height) = if axis == WrapAxis::X { (152.4, 190.0) } else { (190.0, 152.4) };
    Setup {
        job: Some(JobSetup { width, height, thickness: 25.4, x: ORIGIN[0], y: ORIGIN[1], ..Default::default() }),
        machine: Some(MachineSetup {
            dialect: Dialect::Masso,
            return_home: false,
            wrap_diameter: Some(diameter),
            wrap_axis: axis,
            plunge_gap: Some(2.0),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The seam case: a closed on-vector profile from (20,140) to (80,180) developed (along,
/// around), two passes to −2.4 mm, crossing A −360° both ways on Ø50.8. Along Y, developed X and
/// Y swap.
fn seam_profile(axis: WrapAxis) -> Operation {
    let corners = [[20., 140.], [100., 140.], [80., 180.], [20., 180.], [20., 140.]];
    let pass = |z: f64| Pass {
        moves: corners
            .iter()
            .map(|&[along, around]| Move { to: if axis == WrapAxis::X { [along, around, z] } else { [around, along, z] }, rapid: false })
            .collect(),
    };
    Operation {
        name: "Profile".into(),
        tool: Tool { diameter: TOOL, feed: 2740.0, plunge_feed: 800.0, rpm: 18000.0, ..Default::default() },
        passes: vec![pass(-1.2), pass(-2.4)],
        dwell_s: 0.0,
        warnings: vec![],
    }
}

fn cylinder(diameter: f64, axis: WrapAxis) -> Cylinder {
    Cylinder { axis, origin: ORIGIN, diameter, length: 152.4 }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// A world point's distance from the axis and its turn from the top, degrees in 0..360, towards
/// the drawing's side (world +Y for a cylinder along X, world +X along Y).
fn polar(p: [f64; 3], diameter: f64, axis: WrapAxis) -> (f64, f64) {
    let side = if axis == WrapAxis::X { p[1] - ORIGIN[1] } else { p[0] - ORIGIN[0] };
    let dz = p[2] + diameter / 2.0;
    (side.hypot(dz), side.atan2(dz).to_degrees().rem_euclid(360.0))
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn axis_zero_program_redraws_the_same_physical_path() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for units in [Units::Mm, Units::Inch] {
            let mut s = setup(D, axis);
            s.machine.as_mut().unwrap().units = units;
            let op = seam_profile(axis);
            let surface = wrapped_program(std::slice::from_ref(&op), "", &s, &[Wrapped::Profile]).unwrap();
            s.job.as_mut().unwrap().z_zero = ZZero::Axis;
            let axis_code = wrapped_program(&[op], "", &s, &[Wrapped::Profile]).unwrap();
            let old = posted_motion(&surface, axis, D).unwrap();
            let new = posted_motion_with_datum(&axis_code, axis, D, ZZero::Axis).unwrap();
            assert_eq!(old.len(), new.len());
            for (a, b) in old.iter().zip(&new) {
                assert_eq!(a.rapid, b.rapid);
                for (a, b) in a.to.iter().zip(b.to) {
                    assert!((a - b).abs() < 3e-7);
                }
            }
            let drawing = wrapped_drawing(&new, &cylinder(D, axis), TOOL, false, 20_000);
            assert!(drawing.complete);
            assert!(drawing.cuts.iter().flatten().any(|&p| close(polar(p, D, axis).0, R - 2.4, 1e-5)));
        }
    }
}

/// Posted G1 endpoints as (axial, A, Z), mm, carrying modal words.
fn posted_feeds(program: &str, axial: char) -> Vec<[f64; 3]> {
    let mut at: [Option<f64>; 3] = [None; 3];
    let scale = if program.contains("G20 ") { 25.4 } else { 1.0 };
    let mut out = Vec::new();
    for line in program.lines().filter(|l| l.starts_with("G0 ") || l.starts_with("G1 ")) {
        for w in line.split_whitespace().skip(1) {
            let v: f64 = w[1..].parse().unwrap();
            match w.chars().next().unwrap() {
                c if c == axial => at[0] = Some(v * scale),
                'A' => at[1] = Some(v),
                'Z' => at[2] = Some(v * scale),
                _ => {}
            }
        }
        if let (true, [Some(x), Some(a), Some(z)]) = (line.starts_with("G1 "), at) {
            out.push([x, a, z]);
        }
    }
    out
}

/// Where an independent reading puts a posted (axial, A, Z) in the world.
fn expected(axis: WrapAxis, [along, a, z]: [f64; 3], diameter: f64) -> [f64; 3] {
    let r = diameter / 2.0;
    let turn = (-a).to_radians();
    let (side, down) = ((r + z) * turn.sin(), -r + (r + z) * turn.cos());
    match axis {
        WrapAxis::X => [ORIGIN[0] + along, ORIGIN[1] + side, down],
        WrapAxis::Y => [ORIGIN[0] + side, ORIGIN[1] + along, down],
    }
}

#[test]
fn the_sheet_rolls_onto_the_cylinder_from_its_zero_edge() {
    let quarter = std::f64::consts::PI * D / 4.0;
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let c = cylinder(D, axis);
        // The zero edge is the top line at Z0, where the tool is at A0.
        assert_eq!(c.point([0.0, 0.0, 0.0]), [10.0, 5.0, 0.0]);
        // A quarter turn round is beside the axis on the drawing's side, half a turn under it.
        let q = c.point([30.0, quarter, 0.0]);
        let want = if axis == WrapAxis::X { [40.0, 5.0 + R, -R] } else { [10.0 + R, 35.0, -R] };
        assert!(dist(q, want) < 1e-9, "{axis:?} {q:?}");
        let h = c.point([0.0, 2.0 * quarter, -1.0]);
        assert!(dist(h, [10.0, 5.0, -2.0 * R + 1.0]) < 1e-9, "{h:?}");
        // Near the zero edge a step round goes the way the flat drawing goes (world +Y along X,
        // +X along Y), so the wrapped drawing reads as drawn, seen from outside.
        let n = c.point([0.0, 0.01, 0.0]);
        let side = if axis == WrapAxis::X { n[1] - 5.0 } else { n[0] - 10.0 };
        assert!(side > 0.0099 && n[2].abs() < 1e-5);
    }
    // Round distance and A as the post writes it: A = -360 × around / (π × D).
    assert!(close(around_for(-315.803_509_127_2, D), 140.0, 1e-9));
}

#[test]
fn the_known_seam_crossing_profile_is_drawn_where_the_post_cuts_on_both_axes() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for units in [Units::Mm, Units::Inch] {
            let mut s = setup(D, axis);
            s.machine.as_mut().unwrap().units = units;
            let op = seam_profile(axis);
            let program = wrapped_program(std::slice::from_ref(&op), "", &s, &[Wrapped::Profile]).unwrap();
            let letter = if axis == WrapAxis::X { 'X' } else { 'Y' };
            let motion = posted_motion(&program, axis, D).unwrap();
            let c = cylinder(D, axis);
            let d = wrapped_drawing(&motion, &c, TOOL, false, 20_000);
            assert!(d.complete && d.tolerance == 0.0);
            assert_eq!((d.cuts.len(), d.rapids.len()), (2, 3), "a run of cuts per pass; approach, re-index, final retract");
            // Every posted G1 endpoint is on a cut line, where an independent reading puts it.
            let feeds = posted_feeds(&program, letter);
            assert_eq!(feeds.len(), 10);
            for f in &feeds {
                let w = expected(axis, *f, D);
                assert!(d.cuts.iter().flatten().any(|&p| dist(p, w) < 1e-5), "{axis:?} {units:?} {f:?}");
            }
            for (k, run) in d.cuts.iter().enumerate() {
                let depth = [-1.2, -2.4][k];
                // From the plunge gap straight down, then at depth the whole way round.
                assert!(close(polar(run[0], D, axis).0, R + 2.0, 1e-5));
                assert!(run[1..].iter().all(|&p| close(polar(p, D, axis).0, R + depth, 1e-5)));
                // Continuous: no drawn step turns more than 1° (straight runs are axial).
                for w in run.windows(2) {
                    let step = (polar(w[1], D, axis).1 - polar(w[0], D, axis).1 + 540.0).rem_euclid(360.0) - 180.0;
                    assert!(step.abs() <= 1.0 + 1e-6, "{step}");
                }
                // It crosses the seam (the top line) out and back.
                let turns: Vec<f64> = run.iter().map(|&p| polar(p, D, axis).1).collect();
                assert_eq!(turns.windows(2).filter(|w| (w[0] - w[1]).abs() > 180.0).count(), 2);
            }
            // Cutting stays on the stock; rapids rise radially and index at the clearance, R + 5.
            let index = &d.rapids[1];
            assert!(close(polar(index[0], D, axis).0, R - 1.2, 1e-5), "retract from the first pass's depth");
            assert!(index[1..index.len() - 1].iter().all(|&p| close(polar(p, D, axis).0, R + 5.0, 1e-5)));
            assert!(close(polar(*index.last().unwrap(), D, axis).0, R + 2.0, 1e-5));
            assert!(close(polar(*d.rapids[2].last().unwrap(), D, axis).0, R + 5.0, 1e-5));
            // The corners: 140 round is A −315.8035° (turned 315.8035°), 180 round A −406.0331°.
            let (r, turn) = polar(c.point([20.0, 140.0, -1.2]), D, axis);
            assert!(close(r, 24.2, 1e-9) && close(turn, 315.803_509_127_2, 1e-6));
        }
    }
}

#[test]
fn a_new_diameter_redraws_at_its_radius_and_angles() {
    let op = seam_profile(WrapAxis::X);
    let program = wrapped_program(std::slice::from_ref(&op), "", &setup(60.0, WrapAxis::X), &[Wrapped::Profile]).unwrap();
    let d = wrapped_drawing(&posted_motion(&program, WrapAxis::X, 60.0).unwrap(), &cylinder(60.0, WrapAxis::X), TOOL, false, 20_000);
    for f in posted_feeds(&program, 'X') {
        assert!(d.cuts.iter().flatten().any(|&p| dist(p, expected(WrapAxis::X, f, 60.0)) < 1e-5));
    }
    assert!(close(polar(d.cuts[0][1], 60.0, WrapAxis::X).0, 30.0 - 1.2, 1e-5));
    // A cylinder too small for two turns is refused by the post, so it has no program to draw.
    assert!(wrapped_program(std::slice::from_ref(&op), "", &setup(20.0, WrapAxis::X), &[Wrapped::Profile]).unwrap_err().contains("-720"));
}

#[test]
fn reading_the_program_keeps_only_motion_and_refuses_the_wrong_axis() {
    let program =
        "( c )\nG21 G90 G17\nM05\nG94\nG0 Z5.0\nM3 S100\nG4 P2500\nG93\nG0 X1 A-10\nG0 Z2\nG1 Z-1 F3\nG1 X2 A-20 Z-1 F4\nG0 Z5\nM05\nG94\nM30\n";
    let m = posted_motion(program, WrapAxis::X, D).unwrap();
    let a = |deg: f64| around_for(deg, D);
    assert_eq!(
        m,
        vec![
            Motion { to: [1.0, a(-10.0), 5.0], rapid: true },
            Motion { to: [1.0, a(-10.0), 2.0], rapid: true },
            Motion { to: [1.0, a(-10.0), -1.0], rapid: false },
            Motion { to: [2.0, a(-20.0), -1.0], rapid: false },
            Motion { to: [2.0, a(-20.0), 5.0], rapid: true },
        ]
    );
    assert!(posted_motion(program, WrapAxis::Y, D).is_err(), "an X program read as along Y");
    assert!(posted_motion("G0 X1 A-1 Z1\nG1 Xq", WrapAxis::X, D).is_err());
}

#[test]
fn ticks_wrap_with_the_cut_and_dense_paths_are_simplified_to_fit() {
    let op = seam_profile(WrapAxis::X);
    let program = wrapped_program(std::slice::from_ref(&op), "", &setup(D, WrapAxis::X), &[Wrapped::Profile]).unwrap();
    let motion = posted_motion(&program, WrapAxis::X, D).unwrap();
    let c = cylinder(D, WrapAxis::X);
    let plain = wrapped_drawing(&motion, &c, TOOL, false, 20_000);
    let ticked = wrapped_drawing(&motion, &c, TOOL, true, 20_000);
    let n = |l: &[Vec<[f64; 3]>]| l.iter().map(Vec::len).sum::<usize>();
    assert!(n(&ticked.cuts) > n(&plain.cuts));
    // Ticks lie on the surface at the cut's depth: each point stays at a pass's radius.
    assert!(ticked.cuts.iter().flatten().all(|&p| [R + 2.0, R - 1.2, R - 2.4].iter().any(|&r| close(polar(p, D, WrapAxis::X).0, r, 1e-5))));
    assert_eq!(ticked.rapids, plain.rapids);
    let tight = wrapped_drawing(&motion, &c, TOOL, false, 200);
    assert!(tight.complete && tight.tolerance > 0.0 && n(&tight.cuts) <= 200 && n(&tight.rapids) <= 200);
    let short = wrapped_drawing(&motion, &c, TOOL, false, 5);
    assert!(!short.complete && n(&short.cuts) <= 5);
}

#[test]
fn the_cylinder_seam_and_axis_are_drawn_where_the_path_wraps() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let c = cylinder(D, axis);
        let k = if axis == WrapAxis::X { 0 } else { 1 };
        let outline = cylinder_outline(&c);
        // End circles at the zero end and the far end, on the surface.
        for (ring, at) in [(&outline[0], ORIGIN[k]), (&outline[1], ORIGIN[k] + 152.4)] {
            assert!(ring.iter().all(|&p| close(p[k], at, 1e-9) && close(polar(p, D, axis).0, R, 1e-9)));
            assert!(dist(ring[0], *ring.last().unwrap()) < 1e-9, "closed");
        }
        // The axis runs out past both ends.
        let line = outline.iter().find(|l| l.len() == 2 && l.iter().all(|&p| close(polar(p, D, axis).0, 0.0, 1e-9))).unwrap();
        assert!(line[0][k] < ORIGIN[k] && line[1][k] > ORIGIN[k] + 152.4);
        // The seam: the top line, A0, from the zero end to the far end on the surface (Z0).
        let mut far = [ORIGIN[0], ORIGIN[1], 0.0];
        far[k] += 152.4;
        assert_eq!(seam_line(&c)[0], vec![[10.0, 5.0, 0.0], far]);
        // The direction arrow turns from the top towards the drawing's side, as the path wraps.
        let arc = &outline[outline.len() - 2];
        let (t0, t1) = (polar(arc[0], D, axis).1, polar(*arc.last().unwrap(), D, axis).1);
        assert!(t0 < t1 && t1 - t0 > 80.0);
    }
}
