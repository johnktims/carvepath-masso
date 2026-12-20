use carvepath_engine::ops::{Move, Operation, Pass, Tool, Wrapped, wrapped_program, wrapped_tool_keys};
use carvepath_engine::setup::{Datum, Dialect, JobSetup, JobType, MachineSetup, Setup, ToolChange, Units, WrapAxis, ZZero};

#[test]
fn open_engraving_crosses_the_seam_in_both_mounts_and_units() {
    use carvepath_engine::Path;
    use carvepath_engine::ops::{EngraveParams, Fill, ToolKind, quick_engrave};
    let c = std::f64::consts::PI * 40.0;
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let path = |axial: f64, turn0: f64, turn1: f64| Path {
            points: if axis == WrapAxis::X { vec![[axial, turn0], [axial, turn1]] } else { vec![[turn0, axial], [turn1, axial]] },
            closed: false,
        };
        let tool = Tool { kind: ToolKind::EndMill, diameter: 1.0, pass_depth: 0.3, feed: 700.0, plunge_feed: 200.0, rpm: 18000.0, ..Tool::default() };
        let params = EngraveParams { tool, depth: 0.25, fill: Fill::None, ..EngraveParams::default() };
        let op = quick_engrave(&[path(40.0, c - 3.0, c + 3.0), path(48.0, c - 1.0, c + 1.0)], &[], &params).unwrap();
        for (units, scale, mode) in [(Units::Mm, 1.0, "G21"), (Units::Inch, 25.4, "G20")] {
            let mut s = setup();
            s.job.as_mut().unwrap().width = 400.0;
            s.job.as_mut().unwrap().height = 400.0;
            let m = s.machine.as_mut().unwrap();
            m.wrap_axis = axis;
            m.wrap_diameter = Some(40.0);
            m.units = units;
            let text = wrapped_program(std::slice::from_ref(&op), "SEAM", &s, &[Wrapped::QuickEngrave]).unwrap();
            assert!(text.contains(&format!("{mode} G90 G17\nM05\nG94\nG0 Z{:.8}\nM3 S18000", 5.0 / scale)), "{text}");
            assert_eq!(text.matches("G93").count(), 1);
            assert_eq!(text.matches("G94").count(), 2);
            let axial = if axis == WrapAxis::X { 'X' } else { 'Y' };
            let blocks = endpoints(&text, axial, scale);
            assert_eq!(blocks.len(), 9, "{text}");
            assert_eq!(blocks[1].0, "G0");
            assert!((blocks[1].1[0] - 40.0).abs() < 1e-6);
            assert!((blocks[1].1[1] + 351.405633).abs() < 1e-6);
            assert_eq!(blocks[2].0, "G1");
            assert!((blocks[2].1[2] + 0.25).abs() < 1e-6);
            assert!((blocks[2].2.unwrap() - 200.0 / 5.25).abs() < 1e-7);
            assert_eq!(blocks[3].0, "G1");
            assert!((blocks[3].1[1] + 368.594367).abs() < 1e-6);
            assert!((blocks[3].2.unwrap() - 700.0 / 6.0).abs() < 1e-7);
            assert_eq!(blocks[4].0, "G0");
            assert!((blocks[4].1[2] - 5.0).abs() < 1e-6);
            assert_eq!(blocks[5].0, "G0", "second stroke indexes only after retract");
            assert!((blocks[5].1[0] - 48.0).abs() < 1e-6);
            assert!(text.ends_with("M05\nG94\nM30\n"));
            let e = wrapped_program(&[op.clone(), op.clone()], "mixed", &s, &[Wrapped::QuickEngrave, Wrapped::Profile]).unwrap_err();
            assert!(e.contains("only toolpath"), "{e}");
        }
    }
}

fn setup() -> Setup {
    Setup {
        job: Some(JobSetup { height: 400.0, ..Default::default() }),
        machine: Some(MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() }),
        ..Default::default()
    }
}

fn path(points: &[[f64; 3]]) -> Operation {
    Operation {
        name: "Profile".into(),
        tool: Tool { feed: 600.0, plunge_feed: 180.0, rpm: 12000.0, ..Default::default() },
        passes: vec![Pass { moves: points.iter().map(|&to| Move { to, rapid: false }).collect() }],
        dwell_s: 0.0,
        warnings: vec![],
    }
}

#[test]
fn axis_zero_translates_every_posted_z_without_changing_rotary_motion_or_feeds() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for (units, scale) in [(Units::Mm, 1.0), (Units::Inch, 25.4)] {
            let mut s = setup();
            s.machine.as_mut().unwrap().wrap_axis = axis;
            s.machine.as_mut().unwrap().units = units;
            let points = |z| if axis == WrapAxis::X { [[25.0, 40.0, z], [125.0, 40.0, z]] } else { [[40.0, 25.0, z], [40.0, 125.0, z]] };
            let mut op = path(&points(-1.2));
            op.passes.push(path(&points(-2.4)).passes.remove(0));
            for kind in [Wrapped::Profile, Wrapped::Pocket, Wrapped::QuickEngrave] {
                let surface = wrapped_program(&[op.clone()], "Witness", &s, &[kind]).unwrap();
                s.job.as_mut().unwrap().z_zero = ZZero::Axis;
                let axis_code = wrapped_program(&[op.clone()], "Witness", &s, &[kind]).unwrap();
                let old = surface.lines().filter(|line| !line.starts_with('(')).collect::<Vec<_>>();
                let new = axis_code.lines().filter(|line| !line.starts_with('(')).collect::<Vec<_>>();
                assert_eq!(old.len(), new.len());
                let mut z_count = 0;
                for (a, b) in old.iter().zip(new) {
                    let (a_words, b_words) = (a.split_whitespace().collect::<Vec<_>>(), b.split_whitespace().collect::<Vec<_>>());
                    assert_eq!(a_words.len(), b_words.len());
                    for (aw, bw) in a_words.iter().zip(b_words) {
                        if let (Some(az), Some(bz)) = (aw.strip_prefix('Z'), bw.strip_prefix('Z')) {
                            let (az, bz) = (az.parse::<f64>().unwrap(), bz.parse::<f64>().unwrap());
                            assert!(((bz - az) * scale - 25.4).abs() < 3e-7, "{a} vs {b}");
                            z_count += 1;
                        } else {
                            assert_eq!(aw, &bw, "{a} vs {b}");
                        }
                    }
                }
                assert!(z_count >= 7);
                assert!(axis_code.contains(&format!("G0 Z{:.8}", 30.4 / scale)));
                assert!(axis_code.contains(&format!("G1 Z{:.8}", 24.2 / scale)));
                assert!(axis_code.contains(&format!("G1 Z{:.8}", 23.0 / scale)));
                assert!(axis_code.contains("axis Z0"));
                s.job.as_mut().unwrap().z_zero = ZZero::Surface;
            }
        }
    }
}

#[test]
fn seam_in_both_directions_with_diagonal_and_reindex() {
    let mut op = path(&[[1., 158., -1.], [4., 162., -1.], [1., 158., -1.]]);
    op.passes.push(op.passes[0].clone());
    let text = wrapped_program(&[op], "", &setup(), &[Wrapped::Profile]).unwrap();
    let motion: Vec<_> = text.lines().filter(|l| l.starts_with("G0 ") || l.starts_with("G1 ")).collect();
    assert_eq!(motion.len(), 11);
    for pass in motion.windows(6).step_by(5) {
        assert_eq!(pass[0], "G0 Z5.00000000");
        assert!(pass[1].starts_with("G0 X1.00000000 A-356."));
        assert!(pass[2].starts_with("G1 Z-1."));
        assert!(pass[3].contains("A-365."));
        assert!(pass[4].contains("A-356."));
        for l in &pass[3..5] {
            assert!(l.ends_with(" F120.0000000000"));
        }
        assert_eq!(pass[5], pass[0]);
    }
}

#[test]
fn invalid_setup_or_motion_cannot_produce_a_program() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let mut s = setup();
        s.machine.as_mut().unwrap().wrap_axis = axis;
        invalid_for(s);
    }
}

#[test]
fn axis_zero_refuses_axis_contact_and_invalid_setup() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let mut s = setup();
        s.machine.as_mut().unwrap().wrap_axis = axis;
        s.job.as_mut().unwrap().z_zero = ZZero::Axis;
        s.job.as_mut().unwrap().thickness = 30.0;
        let points = |z| if axis == WrapAxis::X { [[25.0, 40.0, z], [125.0, 40.0, z]] } else { [[40.0, 25.0, z], [40.0, 125.0, z]] };
        for depth in [-25.4, -26.0, -25.4 + 1e-9] {
            let error = wrapped_program(&[path(&points(depth))], "", &s, &[Wrapped::Profile]).unwrap_err();
            assert!(error.contains("axis"), "{error}");
        }
        let mut invalid = s.clone();
        invalid.machine.as_mut().unwrap().wrap_diameter = None;
        assert!(invalid.check_axis_zero().is_err());
        invalid = s.clone();
        invalid.job.as_mut().unwrap().datum = Datum::Center;
        assert!(invalid.check_axis_zero().is_err());
        invalid = s.clone();
        invalid.job.as_mut().unwrap().job_type = JobType::DoubleSided;
        assert!(invalid.check_axis_zero().is_err());
    }
}

fn invalid_for(s: Setup) {
    let j = s.job.unwrap();
    let m = s.machine.unwrap();
    let op = path(&[[1., 10., -1.], [4., 12., -1.]]);
    let write = |s: &Setup| wrapped_program(std::slice::from_ref(&op), "", s, &[Wrapped::Profile]);
    assert!(write(&s).is_ok());
    for job in [
        JobSetup { z_zero: ZZero::Bed, ..j },
        JobSetup { datum: Datum::Center, ..j },
        JobSetup { use_offset: true, ..j },
        JobSetup { job_type: JobType::DoubleSided, ..j },
    ] {
        assert!(write(&Setup { job: Some(job), ..s.clone() }).is_err());
    }
    for machine in [
        MachineSetup { dialect: Dialect::Grbl, ..m },
        MachineSetup { tool_change: ToolChange::M6, ..m },
        MachineSetup { return_home: true, ..m },
        MachineSetup { safe_z: 0., ..m },
        MachineSetup { wrap_diameter: Some(f64::NAN), ..m },
        MachineSetup { wrap_diameter: Some(0.), ..m },
    ] {
        assert!(write(&Setup { machine: Some(machine), ..s.clone() }).is_err());
    }
    // Past the cylinder's length, before the seam at A0, past two turns, through the material
    // or not a number.
    let beyond = match m.wrap_axis {
        WrapAxis::X => [[301., 1., -1.], [2., -1., -1.], [1., 320., -1.]],
        WrapAxis::Y => [[320., 1., -1.], [-1., 2., -1.], [1., 401., -1.]],
    };
    for point in beyond.into_iter().chain([[1., 1., -19.], [1., 1., f64::NAN]]) {
        assert!(wrapped_program(&[path(&[[1., 10., -1.], point])], "", &s, &[Wrapped::Profile]).is_err());
    }
    let narrow = MachineSetup { wrap_diameter: Some(10.), ..m };
    assert!(wrapped_program(&[path(&[[1., 10., -5.], [3., 12., -5.]])], "", &Setup { machine: Some(narrow), ..s }, &[Wrapped::Profile]).is_err());
}

// ------------------------------------------------------------ wrapped pocket ----

use carvepath_engine::Region;
use carvepath_engine::ops::{PocketParams, PocketStyle, pocket};

const D: f64 = 50.8;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// Outer X40–110 by developed Y140–180, across the seam at π × 50.8 = 159.59 mm, with an island
/// X65–85, Y152–168 left standing. 6 mm end mill, 3 mm deep in two 1.5 mm passes.
fn ring_pocket(style: PocketStyle, ramp: f64, final_pass: f64) -> Operation {
    let mut hole = rect(65., 152., 85., 168.);
    hole.reverse();
    let region = Region { outer: rect(40., 140., 110., 180.), holes: vec![hole] };
    let tool = Tool { diameter: 6.0, feed: 1000.0, plunge_feed: 300.0, rpm: 12000.0, pass_depth: 1.5, stepover: 0.4, ..Default::default() };
    let p = PocketParams { tool, depth: 3.0, style, ramp_angle_deg: ramp, final_pass, ..Default::default() };
    pocket(&[region], &p).unwrap()
}

/// Every moving line of a wrapped program as developed (x, y, z) in mm, with its feed mode, and
/// checks that hold for any of them: G0 only at clearance, G1 F equal to the feed over the
/// developed length.
fn developed(text: &str, inch: bool, feed: f64, plunge: f64) -> Vec<(bool, [f64; 3])> {
    developed_along(text, WrapAxis::X, inch, feed, plunge)
}

/// [`developed`] for either cylinder axis: the axial letter is X or Y, and A turns the other.
fn developed_along(text: &str, axis: WrapAxis, inch: bool, feed: f64, plunge: f64) -> Vec<(bool, [f64; 3])> {
    let (along, axial, turning) = match axis {
        WrapAxis::X => ('X', 0, 1),
        WrapAxis::Y => ('Y', 1, 0),
    };
    let k = if inch { 25.4 } else { 1.0 };
    let safe = 5.0;
    let mut at = [f64::NAN, f64::NAN, f64::NAN];
    let mut out = Vec::new();
    // After a tool-change prompt the operator touches off Z: from its M0 on, Z is unknown until
    // the program sets it again.
    let mut touch_off = false;
    for line in text.lines() {
        if line.contains("change to the") {
            touch_off = true;
        } else if line == "M0" && touch_off {
            (at[2], touch_off) = (f64::NAN, false);
        }
        if !(line.starts_with("G0 ") || line.starts_with("G1 ")) {
            continue;
        }
        let mut words = line.split_whitespace();
        let rapid = words.next() == Some("G0");
        let mut to = at;
        let mut f = None;
        let mut indexes = false;
        for w in words {
            let v: f64 = w[1..].parse().unwrap();
            match w.chars().next().unwrap() {
                c if c == along => (to[axial], indexes) = (v * k, true),
                'A' => (to[turning], indexes) = (-v * D * std::f64::consts::PI / 360.0, true),
                'Z' => to[2] = v * k,
                'F' => f = Some(v),
                other => panic!("unexpected word {other} in {line}"),
            }
        }
        if rapid {
            assert!(f.is_none());
            if indexes {
                assert!((at[2] - safe).abs() < 1e-6, "{line} indexes A or moves X below clearance (Z {})", at[2]);
            }
        } else {
            let (dx, dy, dz) = (to[0] - at[0], to[1] - at[1], to[2] - at[2]);
            let planar = dx.hypot(dy);
            let want = if planar < 1e-6 { plunge } else { feed };
            let minutes = 1.0 / f.unwrap();
            assert!((planar.hypot(dz) / minutes - want).abs() < 1e-3 * want, "{line}: {} mm/min", planar.hypot(dz) / minutes);
        }
        out.push((rapid, to));
        at = to;
    }
    out
}

/// Distance from a point to a rectangle (0 inside).
fn rect_distance([x, y]: [f64; 2], [x0, y0, x1, y1]: [f64; 4]) -> f64 {
    let dx = (x0 - x).max(0.0).max(x - x1);
    let dy = (y0 - y).max(0.0).max(y - y1);
    dx.hypot(dy)
}

#[test]
fn wrapped_pocket_keeps_its_island_crosses_the_seam_and_indexes_only_at_clearance() {
    for (style, ramp, final_pass) in [(PocketStyle::Offset, 0.0, 0.0), (PocketStyle::Raster, 0.0, 0.0), (PocketStyle::Offset, 3.0, 0.5)] {
        let op = ring_pocket(style, ramp, final_pass);
        let text = wrapped_program(std::slice::from_ref(&op), "Pocket", &setup(), &[Wrapped::Pocket]).unwrap();
        assert!(text.contains("G21 G90 G17\nM05\nG94\nG0 Z5.00000000\nM3 S12000"));
        assert!(text.ends_with("G0 Z5.00000000\nM05\nG94\nM30\n"));
        assert_eq!(text.matches("G93").count(), 1);
        let moves = developed(&text, false, 1000.0, 300.0);
        // One A index per planned pass, each at clearance, and nothing else rapid.
        assert!(moves.iter().filter(|(rapid, _)| *rapid).all(|(_, to)| (to[2] - 5.0).abs() < 1e-9), "{style:?}: every rapid at clearance");
        assert_eq!(text.lines().filter(|l| l.starts_with("G0 X")).count(), op.passes.len());
        let cuts: Vec<[f64; 3]> = moves.iter().filter(|(rapid, _)| !rapid).map(|(_, to)| *to).collect();
        let deepest = cuts.iter().map(|p| p[2]).fold(f64::MAX, f64::min);
        assert!((deepest + 3.0).abs() < 1e-9 && cuts.iter().all(|p| p[2] <= 0.0 && p[2] >= -3.0 - 1e-9));
        // The flat floor is at full depth on both sides of the seam.
        let floor: Vec<_> = cuts.iter().filter(|p| (p[2] + 3.0).abs() < 1e-9).collect();
        let circumference = std::f64::consts::PI * D;
        assert!(floor.iter().any(|p| p[1] < circumference - 10.0) && floor.iter().any(|p| p[1] > circumference + 10.0));
        // Each cutting segment keeps the cutter in the pocket and off the island.
        let mut last = moves[0].1;
        for &(rapid, to) in &moves {
            if !rapid && to[2] < 0.0 && last[2] < 0.0 {
                for i in 0..=20 {
                    let t = i as f64 / 20.0;
                    let q = [last[0] + (to[0] - last[0]) * t, last[1] + (to[1] - last[1]) * t];
                    assert!(rect_distance(q, [65., 152., 85., 168.]) >= 3.0 - 1e-3, "{style:?}: {q:?} cuts into the island");
                    assert!(
                        q[0] >= 43.0 - 1e-3 && q[0] <= 107.0 + 1e-3 && q[1] >= 143.0 - 1e-3 && q[1] <= 177.0 + 1e-3,
                        "{style:?}: {q:?} cuts a wall"
                    );
                }
            }
            last = to;
        }
    }
}

#[test]
fn wrapped_pocket_minutes_match_its_developed_length_in_both_units() {
    let op = ring_pocket(PocketStyle::Offset, 0.0, 0.0);
    let minutes = |text: &str| -> f64 {
        text.lines().filter(|l| l.starts_with("G1 ")).map(|l| 1.0 / l.rsplit_once(" F").unwrap().1.parse::<f64>().unwrap()).sum()
    };
    let mm = wrapped_program(std::slice::from_ref(&op), "", &setup(), &[Wrapped::Pocket]).unwrap();
    let mut s = setup();
    s.machine.as_mut().unwrap().units = Units::Inch;
    let inch = wrapped_program(std::slice::from_ref(&op), "", &s, &[Wrapped::Pocket]).unwrap();
    // Plunges from clearance at plunge feed (no plunge gap is set), everything else at the
    // cutting feed.
    assert_eq!(setup().machine.unwrap().plunge_gap, None);
    let mut expected = 0.0;
    for pass in &op.passes {
        let first = pass.moves[0].to;
        expected += (5.0 - first[2]) / 300.0;
        for w in pass.moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            expected += ((b[0] - a[0]).hypot(b[1] - a[1])).hypot(b[2] - a[2]) / 1000.0;
        }
    }
    assert!((minutes(&mm) - expected).abs() < 1e-6, "{} vs {expected}", minutes(&mm));
    assert!((minutes(&inch) - minutes(&mm)).abs() < 1e-9);
    let a = developed(&mm, false, 1000.0, 300.0);
    let b = developed(&inch, true, 1000.0, 300.0);
    assert_eq!(a.len(), b.len());
    for ((ra, pa), (rb, pb)) in a.iter().zip(&b) {
        assert_eq!(ra, rb);
        for i in 0..3 {
            assert!(pa[i].is_nan() && pb[i].is_nan() || (pa[i] - pb[i]).abs() < 2e-6);
        }
    }
}

#[test]
fn wrapped_pocket_refuses_unsupported_geometry_before_output() {
    let s = setup();
    let m = s.machine.unwrap();
    let ok = ring_pocket(PocketStyle::Offset, 0.0, 0.0);
    assert!(wrapped_program(std::slice::from_ref(&ok), "", &s, &[Wrapped::Pocket]).is_ok());
    // The same pocket twice with one tool runs on without a stop.
    let twice = wrapped_program(&[ok.clone(), ok.clone()], "", &s, &[Wrapped::Pocket; 2]).unwrap();
    assert_eq!((twice.matches("G93").count(), twice.matches("change to the").count()), (1, 0));
    // Deeper than the stock, through the axis, or past two turns of A.
    let mut deep = ok.clone();
    for pass in &mut deep.passes {
        for mv in &mut pass.moves {
            mv.to[2] *= 10.0;
        }
    }
    assert!(wrapped_program(std::slice::from_ref(&deep), "", &s, &[Wrapped::Pocket]).is_err());
    let narrow = MachineSetup { wrap_diameter: Some(5.0), ..m };
    assert!(wrapped_program(std::slice::from_ref(&ok), "", &Setup { machine: Some(narrow), ..s.clone() }, &[Wrapped::Pocket]).is_err());
    let small = MachineSetup { wrap_diameter: Some(25.0), ..m };
    let e = wrapped_program(std::slice::from_ref(&ok), "", &Setup { machine: Some(small), ..s.clone() }, &[Wrapped::Pocket]).unwrap_err();
    assert!(e.contains("-720"), "{e}");
    // A planner rapid inside a pass has no safe wrapped meaning.
    let mut rapid = ok.clone();
    rapid.passes[0].moves[1].rapid = true;
    assert!(wrapped_program(&[rapid], "", &s, &[Wrapped::Pocket]).is_err());
}

#[test]
fn steps_below_output_precision_are_dropped_without_losing_feed_time() {
    let op = path(&[[25.0, 40.0, -1.0], [25.0 + 1e-10, 40.0, -1.0], [125.0, 40.0, -1.0]]);
    let text = wrapped_program(&[op], "", &setup(), &[Wrapped::Profile]).unwrap();
    assert!(text.contains("G1 Z-1.00000000 F30.0000000000\nG1 X125.00000000 A-90.2295740364 Z-1.00000000 F6.0000000000\n"));
}

fn pocket_with_island(outer: [f64; 4], island: [f64; 4], tool_diameter: f64) -> Operation {
    let mut hole = rect(island[0], island[1], island[2], island[3]);
    hole.reverse();
    let region = Region { outer: rect(outer[0], outer[1], outer[2], outer[3]), holes: vec![hole] };
    let tool = Tool { diameter: tool_diameter, feed: 1000.0, plunge_feed: 300.0, rpm: 12000.0, pass_depth: 1.5, ..Default::default() };
    pocket(&[region], &PocketParams { tool, depth: 3.0, ramp_angle_deg: 0.0, ..Default::default() }).unwrap()
}

/// witness: 200 mm of developed Y on a 159.59 mm circumference. Turn two would clear
/// the island at Y20–40 at full depth, so no program is written.
#[test]
fn a_wrapped_pocket_longer_than_one_turn_is_refused_before_it_recuts_its_island() {
    let s = setup();
    let long = pocket_with_island([40., 0., 110., 200.], [65., 20., 85., 40.], 6.0);
    let e = wrapped_program(std::slice::from_ref(&long), "", &s, &[Wrapped::Pocket]).unwrap_err();
    assert!(e.contains("one turn") && e.contains("159.593"), "{e}");
    // Posted as a Profile, the same closed loops meet per-pass rule instead: a closed
    // path past one turn cuts over itself. Both guards run; an open path may still run past a
    // turn (only A's −720..0 limit applies).
    let e = wrapped_program(std::slice::from_ref(&long), "", &s, &[Wrapped::Profile]).unwrap_err();
    assert!(e.contains("would cut over itself"), "{e}");
    assert!(wrapped_program(&[path(&[[60., 0., -1.], [60., 200., -1.]])], "", &s, &[Wrapped::Profile]).is_ok());
    // The seam-crossing witness still fits: 34 mm of centre travel plus the cutter.
    let short = ring_pocket(PocketStyle::Offset, 0.0, 0.0);
    assert!(carvepath_engine::ops::fits_one_turn(&short, D, WrapAxis::X).is_ok());
    assert!(wrapped_program(std::slice::from_ref(&short), "", &s, &[Wrapped::Pocket]).is_ok());
}

/// The limit is the cutter's actual sweep at depth, not the drawing: at 3 mm deep on Ø50.8 a
/// 6 mm cutter spans 25.4·asin(3/22.4) = 3.411 mm of surface either side of its centre.
#[test]
fn the_one_turn_limit_uses_the_cutter_sweep_at_its_deepest() {
    let turn = std::f64::consts::PI * D;
    let half = 25.4 * (3.0f64 / 22.4).asin();
    // Outline length L gives a centre span of L − 6 (the cutter stays 3 mm inside each end).
    let fits = turn - 2.0 * half + 6.0 - 0.05;
    let over = turn - 2.0 * half + 6.0 + 0.05;
    let op = |len: f64| pocket_with_island([40., 10., 110., 10. + len], [65., 20., 85., 30.], 6.0);
    assert!(carvepath_engine::ops::fits_one_turn(&op(fits), D, WrapAxis::X).is_ok());
    let mut too_long = op(over);
    too_long.name = "Wide Pocket".into();
    let e = carvepath_engine::ops::fits_one_turn(&too_long, D, WrapAxis::X).unwrap_err();
    assert!(e.contains("Wide Pocket") && e.contains("one turn by 0.050 mm") && e.contains('°'), "{e}");
    // Centre span plus the drawn 6 mm diameter would have let the longer one through.
    let drawn_span = (over - 6.0) + 6.0;
    assert!(drawn_span < turn);
    // A cutter wider than what is left of the cylinder at depth can't be measured that way.
    let wide = pocket_with_island([40., 10., 110., 60.], [65., 20., 85., 30.], 6.0);
    assert!(carvepath_engine::ops::fits_one_turn(&wide, 8.0, WrapAxis::X).unwrap_err().contains("too wide"));
}

fn along_y(s: &mut Setup) {
    s.machine.as_mut().unwrap().wrap_axis = WrapAxis::Y;
}

/// Endpoints after each motion block: (G0/G1, axial, A, Z) in mm, and F when present.
fn endpoints(text: &str, along: char, scale: f64) -> Vec<(String, [f64; 3], Option<f64>)> {
    let mut at = [f64::NAN; 3];
    let mut out = vec![];
    for line in text.lines().filter(|l| l.starts_with("G0 ") || l.starts_with("G1 ")) {
        let mut words = line.split(' ');
        let mode = words.next().unwrap().to_string();
        let mut feed = None;
        for w in words {
            let v: f64 = w[1..].parse().unwrap();
            match w.chars().next().unwrap() {
                c if c == along => at[0] = v * scale,
                'A' => at[1] = v,
                'Z' => at[2] = v * scale,
                'F' => feed = Some(v),
                other => panic!("unexpected word {other} in {line}"),
            }
        }
        out.push((mode, at, feed));
    }
    out
}

#[test]
fn a_cylinder_along_y_transposes_the_x_program() {
    let points = [[1., 158., -1.], [4., 162., -1.], [30., 158., -0.5], [1., 158., -1.]];
    let swapped: Vec<_> = points.iter().map(|&[x, y, z]| [y, x, z]).collect();
    let mut x_op = path(&points);
    x_op.passes.push(x_op.passes[0].clone());
    let mut y_op = path(&swapped);
    y_op.passes.push(y_op.passes[0].clone());
    for units in [Units::Mm, Units::Inch] {
        let mut sx = setup();
        sx.job.as_mut().unwrap().width = 400.0;
        sx.machine.as_mut().unwrap().units = units;
        let mut sy = sx.clone();
        along_y(&mut sy);
        let x = wrapped_program(std::slice::from_ref(&x_op), "T", &sx, &[Wrapped::Profile]).unwrap();
        let y = wrapped_program(std::slice::from_ref(&y_op), "T", &sy, &[Wrapped::Profile]).unwrap();
        let x_lines: Vec<_> = x.lines().filter(|l| !l.starts_with('(')).collect();
        let y_lines: Vec<_> = y.lines().filter(|l| !l.starts_with('(')).collect();
        assert!(!x_lines.iter().any(|l| l.contains(" Y")) && !y_lines.iter().any(|l| l.contains(" X")));
        assert_eq!(x_lines.len(), y_lines.len());
        for (a, b) in x_lines.iter().zip(&y_lines) {
            assert_eq!(a.replace(" X", " Y"), *b);
        }
        // Each pass: index at clearance, plunge, cross the seam (A -360) both ways, retract.
        let motion = endpoints(&y, 'Y', if units == Units::Inch { 25.4 } else { 1.0 });
        assert_eq!(motion.len(), 13);
        for pass in motion.chunks(6).take(2) {
            assert_eq!(pass[0].0, "G0");
            assert_eq!(pass[1].0, "G0");
            assert!((pass[1].1[2] - 5.0).abs() < 1e-7, "indexes at clearance");
            assert!(pass[2..].iter().all(|m| m.0 == "G1" && m.1[2] <= 0.0 && m.2.is_some()));
            assert!(pass[2].1[1] > -360.0 && pass[3].1[1] < -360.0 && pass[5].1[1] > -360.0);
        }
        assert!(y.contains("G4 P") || y.contains("M0") || y.contains("M3 S12000\nG93"));
        assert_eq!(y.matches("G93").count(), 1);
        assert!(y.ends_with("M05\nG94\nM30\n"));
    }
}

#[test]
fn a_cylinder_along_y_bounds_a_by_developed_x() {
    let mut s = setup();
    along_y(&mut s);
    // 20 mm diameter: two turns are 125.66 mm of developed X.
    s.machine.as_mut().unwrap().wrap_diameter = Some(20.0);
    let ok = |p: [f64; 3]| wrapped_program(&[path(&[[1., 1., -1.], p])], "", &s, &[Wrapped::Profile]);
    assert!(ok([125., 1., -1.]).is_ok());
    assert!(ok([1., 190., -1.]).is_ok(), "axial Y is not limited by turns");
    assert!(ok([126., 1., -1.]).unwrap_err().contains("-720"));
    // The developed drawing still bounds both axes, and depth stays above the axis.
    for p in [[301., 1., -1.], [-1., 1., -1.], [1., 401., -1.], [1., -1., -1.], [2., 2., -10.]] {
        assert!(ok(p).is_err(), "{p:?}");
    }
}

/// The wrap post for a Profile, as the exporter calls it.
fn profile_post(ops: &[Operation], title: &str, s: &Setup) -> Result<String, String> {
    wrapped_program(ops, title, s, &vec![Wrapped::Profile; ops.len()])
}

/// The cases on a 50.8 mm cylinder (one turn 159.593 mm): an on-line profile of a
/// rectangle, two passes to 2.4 mm with the default ramp, as the Profile form makes it.
fn band(around: [f64; 2], axis: WrapAxis) -> Operation {
    use carvepath_engine::Region;
    use carvepath_engine::ops::{ProfileParams, Side, profile};
    let [lo, hi] = around;
    let rect = |a0: f64, a1: f64| match axis {
        WrapAxis::X => vec![[20., a0], [100., a0], [100., a1], [20., a1]],
        WrapAxis::Y => vec![[a0, 20.], [a1, 20.], [a1, 100.], [a0, 100.]],
    };
    let tool = Tool { diameter: 3.175, pass_depth: 1.2, feed: 2740.0, plunge_feed: 800.0, rpm: 18000.0, ..Default::default() };
    let p = ProfileParams { tool, depth: 2.4, side: Side::On, ..Default::default() };
    let mut op = profile(&[Region { outer: rect(lo, hi), holes: vec![] }], &p).unwrap();
    op.name = "Band".into();
    op
}

fn wrapped(axis: WrapAxis, height: f64) -> Setup {
    let mut s = setup();
    s.machine.as_mut().unwrap().wrap_axis = axis;
    // The developed sheet as typed, along X and Y; only the cylinder's length bounds the path.
    s.job = Some(JobSetup {
        width: if axis == WrapAxis::X { 152.4 } else { height },
        height: if axis == WrapAxis::X { height } else { 152.4 },
        ..s.job.unwrap()
    });
    s
}

fn a_range(text: &str) -> (f64, f64) {
    let a: Vec<f64> = text
        .lines()
        .filter(|l| l.starts_with("G1 "))
        .flat_map(|l| l.split(' ').filter_map(|w| w.strip_prefix('A')).map(|v| v.parse().unwrap()))
        .collect();
    (a.iter().copied().fold(f64::MIN, f64::max), a.iter().copied().fold(f64::MAX, f64::min))
}

#[test]
fn a_closed_shape_past_one_turn_is_refused_with_its_overlap() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let e = profile_post(&[band([10., 180.], axis)], "", &wrapped(axis, 190.)).unwrap_err();
        assert!(e.starts_with("Band: "), "{e}");
        assert!(e.contains("spans 170.000 mm") && e.contains("159.593 mm") && e.contains("by 10.407 mm (23.476°)"), "{e}");
        let short = profile_post(&[band([10., 169.], axis)], "", &wrapped(axis, 190.)).unwrap();
        let (first, last) = a_range(&short);
        assert_eq!((format!("{first:.3}"), format!("{last:.3}")), ("-22.557".into(), "-381.220".into()));
    }
}

#[test]
fn exactly_one_turn_and_open_paths_past_it_still_export() {
    let s = wrapped(WrapAxis::X, 190.);
    let c = std::f64::consts::PI * 50.8;
    assert!(profile_post(&[band([10., 10. + c], WrapAxis::X)], "", &s).is_ok(), "meets itself at the seam");
    assert!(profile_post(&[band([10., 10. + c + 0.01], WrapAxis::X)], "", &s).is_err());
    // A line once round and on: open, so not refused.
    let spiral = path(&[[20., 10., -1.], [60., 200., -1.]]);
    assert!(profile_post(&[spiral], "", &s).is_ok());
    // A line out and back on itself ends where it already cut: as closed as a loop.
    let back = path(&[[20., 10., -1.], [20., 180., -1.], [20., 10., -1.]]);
    assert!(profile_post(&[back], "", &s).unwrap_err().contains("by 10.407 mm"));
}

#[test]
fn the_typed_sheet_does_not_change_the_program() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        // Across the seam, past the derived one-turn sheet, as main exports it.
        let seam = band([140., 180.], axis);
        let at = |h: f64| profile_post(std::slice::from_ref(&seam), "T", &wrapped(axis, h)).unwrap();
        assert_eq!(at(190.), at(std::f64::consts::PI * 50.8));
        assert_eq!(at(190.), at(100.));
        let short = band([10., 60.], axis);
        let at = |h: f64| profile_post(std::slice::from_ref(&short), "T", &wrapped(axis, h)).unwrap();
        assert_eq!(at(100.), at(std::f64::consts::PI * 50.8));
    }
}

#[test]
fn the_sheet_around_the_cylinder_is_one_turn() {
    let s = wrapped(WrapAxis::X, 190.);
    let m = s.machine.unwrap();
    let c = std::f64::consts::PI * 50.8;
    assert_eq!(m.circumference(), Some(c));
    let sheet = s.sheet().unwrap();
    assert_eq!((sheet.width, sheet.height), (152.4, c));
    let y = wrapped(WrapAxis::Y, 190.);
    let sheet = y.sheet().unwrap();
    assert_eq!((sheet.width, sheet.height), (c, 152.4));
    let planar = Setup { machine: Some(MachineSetup::default()), ..s.clone() };
    assert_eq!(planar.sheet(), planar.job);
    assert_eq!(Setup { machine: None, ..s.clone() }.sheet(), s.job);
}

// ------------------------------------------------------- wrapped pocket along Y ----

/// The seam-crossing ring pocket drawn for a cylinder along Y: developed X turns A, so the outer
/// is X140–180 by Y40–110 and the island X152–168 by Y65–85.
fn ring_pocket_along_y() -> Operation {
    pocket_with_island([140., 40., 180., 110.], [152., 65., 168., 85.], 6.0)
}

#[test]
fn axis_zero_real_pockets_and_same_tool_groups_keep_the_surface_motion() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let pocket = if axis == WrapAxis::X { ring_pocket(PocketStyle::Offset, 0.0, 0.0) } else { ring_pocket_along_y() };
        let mut profile =
            if axis == WrapAxis::X { path(&[[20.0, 40.0, -1.0], [125.0, 40.0, -1.0]]) } else { path(&[[40.0, 20.0, -1.0], [40.0, 125.0, -1.0]]) };
        profile.tool = pocket.tool.clone();
        for units in [Units::Mm, Units::Inch] {
            let mut s = setup();
            s.machine.as_mut().unwrap().wrap_axis = axis;
            s.machine.as_mut().unwrap().units = units;
            let surface = wrapped_program(&[pocket.clone(), profile.clone()], "Both", &s, &[Wrapped::Pocket, Wrapped::Profile]).unwrap();
            s.job.as_mut().unwrap().z_zero = ZZero::Axis;
            let axis_code = wrapped_program(&[pocket.clone(), profile.clone()], "Both", &s, &[Wrapped::Pocket, Wrapped::Profile]).unwrap();
            assert_eq!(axis_code.matches("G93").count(), 1, "same tool runs on");
            assert_eq!(axis_code.matches("M3 S").count(), 1);
            let old = surface.lines().filter(|l| !l.starts_with('(')).collect::<Vec<_>>();
            let new = axis_code.lines().filter(|l| !l.starts_with('(')).collect::<Vec<_>>();
            assert_eq!(old.len(), new.len());
            for (a, b) in old.iter().zip(new) {
                for (x, y) in a.split_whitespace().zip(b.split_whitespace()) {
                    if let (Some(x), Some(y)) = (x.strip_prefix('Z'), y.strip_prefix('Z')) {
                        let k = if units == Units::Mm { 1.0 } else { 25.4 };
                        assert!(((y.parse::<f64>().unwrap() - x.parse::<f64>().unwrap()) * k - 25.4).abs() < 3e-7);
                    } else {
                        assert_eq!(x, y);
                    }
                }
            }
            let overlong = if axis == WrapAxis::X {
                pocket_with_island([40.0, 0.0, 110.0, 200.0], [65.0, 20.0, 85.0, 40.0], 6.0)
            } else {
                pocket_with_island([0.0, 40.0, 200.0, 110.0], [20.0, 65.0, 40.0, 85.0], 6.0)
            };
            let error = wrapped_program(&[overlong], "Pocket", &s, &[Wrapped::Pocket]).unwrap_err();
            assert!(error.contains("one turn"), "{error}");
        }
    }
}

#[test]
fn a_seam_crossing_pocket_on_a_cylinder_along_y_keeps_its_island_and_indexes_only_at_clearance() {
    let op = ring_pocket_along_y();
    let mut s = setup();
    along_y(&mut s);
    assert!(carvepath_engine::ops::fits_one_turn(&op, D, WrapAxis::Y).is_ok());
    let mm = wrapped_program(std::slice::from_ref(&op), "Pocket", &s, &[Wrapped::Pocket]).unwrap();
    s.machine.as_mut().unwrap().units = Units::Inch;
    let inch = wrapped_program(std::slice::from_ref(&op), "Pocket", &s, &[Wrapped::Pocket]).unwrap();
    assert!(mm.contains("( Y cylinder diameter 50.8 mm, surface Z0, X0 = A0, +X = -A,"));
    for (text, safe) in [(&mm, "Z5.00000000"), (&inch, "Z0.19685039")] {
        assert!(!text.lines().filter(|l| !l.starts_with('(')).any(|l| l.contains('X')), "no X words along Y");
        assert_eq!(text.matches("G93").count(), 1);
        assert!(text.ends_with(&format!("G0 {safe}\nM05\nG94\nM30\n")));
        assert_eq!(text.lines().filter(|l| l.starts_with("G0 Y")).count(), op.passes.len());
    }
    // developed_along checks every index is at clearance and every F is feed over developed length.
    let a = developed_along(&mm, WrapAxis::Y, false, 1000.0, 300.0);
    let b = developed_along(&inch, WrapAxis::Y, true, 1000.0, 300.0);
    assert_eq!(a.len(), b.len());
    for ((ra, pa), (rb, pb)) in a.iter().zip(&b) {
        assert_eq!(ra, rb);
        assert!((0..3).all(|i| pa[i].is_nan() && pb[i].is_nan() || (pa[i] - pb[i]).abs() < 2e-6));
    }
    let cuts: Vec<[f64; 3]> = a.iter().filter(|(rapid, _)| !rapid).map(|(_, p)| *p).collect();
    let turn = std::f64::consts::PI * D;
    let floor: Vec<_> = cuts.iter().filter(|p| (p[2] + 3.0).abs() < 1e-9).collect();
    assert!(floor.iter().any(|p| p[0] < turn - 10.0) && floor.iter().any(|p| p[0] > turn + 10.0), "floor on both sides of the seam");
    assert!(cuts.iter().all(|p| p[2] <= 0.0 && p[2] >= -3.0 - 1e-9));
    let mut last = a[0].1;
    for &(rapid, to) in &a {
        if !rapid && to[2] < 0.0 && last[2] < 0.0 {
            for i in 0..=20 {
                let t = i as f64 / 20.0;
                let q = [last[0] + (to[0] - last[0]) * t, last[1] + (to[1] - last[1]) * t];
                assert!(rect_distance(q, [152., 65., 168., 85.]) >= 3.0 - 1e-3, "{q:?} cuts into the island");
                assert!(q[0] >= 143.0 - 1e-3 && q[0] <= 177.0 + 1e-3 && q[1] >= 43.0 - 1e-3 && q[1] <= 107.0 + 1e-3, "{q:?} cuts a wall");
            }
        }
        last = to;
    }
}

/// The witness turned for a cylinder along Y: 200 mm of developed X with an island at
/// X20–40. The guard measures developed X there, and says so.
#[test]
fn an_overlong_pocket_on_a_cylinder_along_y_is_refused_by_its_developed_x() {
    let long_x = pocket_with_island([0., 40., 200., 110.], [20., 65., 40., 85.], 6.0);
    let long_y = pocket_with_island([40., 0., 110., 200.], [65., 20., 85., 40.], 6.0);
    let mut y = setup();
    along_y(&mut y);
    let e = wrapped_program(std::slice::from_ref(&long_x), "", &y, &[Wrapped::Pocket]).unwrap_err();
    assert!(e.contains("one turn") && e.contains("developed X") && e.contains("159.593"), "{e}");
    // 200 mm along the axis is fine on the same cylinder; the same shape is refused along X, where
    // that length turns A instead (and the X refusal names developed Y).
    assert!(wrapped_program(std::slice::from_ref(&long_y), "", &y, &[Wrapped::Pocket]).is_ok());
    let e = wrapped_program(std::slice::from_ref(&long_y), "", &setup(), &[Wrapped::Pocket]).unwrap_err();
    assert!(e.contains("developed Y"), "{e}");
    assert!(wrapped_program(std::slice::from_ref(&long_x), "", &setup(), &[Wrapped::Pocket]).is_ok());
    // As a Profile, its closed loops past one turn of developed X meet per-pass rule;
    // planar output has no turn at all.
    let e = wrapped_program(std::slice::from_ref(&long_x), "", &y, &[Wrapped::Profile]).unwrap_err();
    assert!(e.contains("would cut over itself"), "{e}");
    let flat = carvepath_engine::ops::job_gcode(std::slice::from_ref(&long_x), "", 5.0, None);
    assert!(flat.contains("Z-3.0000") && !flat.contains(" A"));
}

// ------------------------------------------------------- several wrapped toolpaths ----

/// `First` and `Second` from the witness on a 50.8 mm cylinder: two rectangles cut on
/// the line, 2.4 mm deep in two passes, each pass from clearance.
fn witness(name: &str, [x0, y0, x1, y1]: [f64; 4], diameter: f64) -> Operation {
    let ring = |z: f64| [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z], [x0, y0, z]];
    let pass = |z: f64| Pass { moves: ring(z).iter().map(|&to| Move { to, rapid: false }).collect() };
    Operation {
        name: name.into(),
        tool: Tool { diameter, feed: 2740.0, plunge_feed: 800.0, rpm: 18000.0, ..Default::default() },
        passes: vec![pass(-1.2), pass(-2.4)],
        dwell_s: 0.0,
        warnings: vec![],
    }
}

fn two_setup(units: Units) -> Setup {
    let mut s = setup();
    let m = s.machine.as_mut().unwrap();
    m.units = units;
    m.spindle_start = Some(carvepath_engine::setup::SpindleStart::Wait);
    m.spindle_delay_s = 2.5;
    m.plunge_gap = Some(2.0);
    s
}

/// The lines between `First`'s last cut and `Second`'s first plunge.
fn between(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let second = lines.iter().position(|l| l.starts_with("G0 X120.") || l.starts_with("G0 X4.72440945")).unwrap();
    let last_cut = lines[..second].iter().rposition(|l| l.starts_with("G1 ")).unwrap();
    lines[last_cut + 1..=second].to_vec()
}

#[test]
fn toolpaths_with_one_tool_run_on_in_inverse_time() {
    for units in [Units::Mm, Units::Inch] {
        let s = two_setup(units);
        let (a, b) = (witness("First", [20., 10., 60., 40.], 3.175), witness("Second", [120., 60., 80., 90.], 3.175));
        let text = wrapped_program(&[a.clone(), b.clone()], "Both", &s, &[Wrapped::Profile; 2]).unwrap();
        let safe = if units == Units::Mm { "5.00000000" } else { "0.19685039" };
        let gap = between(&text);
        assert_eq!(gap.len(), 2, "{gap:?}");
        assert_eq!(gap[0], format!("G0 Z{safe}"));
        assert!(gap[1].starts_with("G0 X") && gap[1].contains(" A-135.344"), "{gap:?}");
        assert_eq!(text.matches("G93").count(), 1);
        assert_eq!(text.matches("M0\n").count(), 0);
        assert_eq!(text.matches("M3 S").count(), 1);
        // M05 and G94 once in the start-up codes and once at the end.
        assert_eq!(text.matches("M05\n").count(), 2);
        assert!(text.ends_with(&format!("G0 Z{safe}\nM05\nG94\nM30\n")));
        // The whole job is the first program's body with the second's passes added before the end.
        let only = |op: &Operation| wrapped_program(std::slice::from_ref(op), "Both", &s, &[Wrapped::Profile]).unwrap();
        let (first, second) = (only(&a), only(&b));
        let tail = "M05\nG94\nM30\n";
        let passes_of = |p: &str| p[p.find("G93\n").unwrap() + 4..p.len() - tail.len()].to_string();
        assert_eq!(text, format!("{}{}{tail}", &first[..first.len() - tail.len()], passes_of(&second)));
        let feed = developed(&text, units == Units::Inch, 2740.0, 800.0);
        assert!(feed.iter().any(|(cut, _)| *cut));
    }
}

#[test]
fn a_new_tool_stops_leaves_inverse_time_and_pauses_at_clearance() {
    use carvepath_engine::setup::SpindleStart;
    let pause_msg = "MSG Wait for spindle speed";
    for (units, safe) in [(Units::Mm, "G0 Z5.00000000"), (Units::Inch, "G0 Z0.19685039")] {
        for start in [SpindleStart::Wait, SpindleStart::Pause] {
            let mut s = two_setup(units);
            s.machine.as_mut().unwrap().spindle_start = Some(start);
            let (a, b) = (witness("First", [20., 10., 60., 40.], 3.175), witness("Second", [120., 60., 80., 90.], 6.0));
            let text = wrapped_program(&[a, b.clone()], "Both", &s, &[Wrapped::Profile; 2]).unwrap();
            let gap = between(&text);
            let msg = format!("( ==== change to the {}, re-zero Z on the stock top, then resume ==== )", b.tool.name());
            let restart: &[&str] = if start == SpindleStart::Wait { &["G4 P2500"] } else { &[pause_msg, "M0"] };
            let mut want: Vec<String> = vec![
                safe.into(),
                "M05".into(),
                "G94".into(),
                msg,
                "MSG Load 6 mm end mill; Z0 top".into(),
                "M0".into(),
                safe.into(),
                "M3 S18000".into(),
            ];
            want.extend(restart.iter().map(|l| l.to_string()));
            // Z is unknown after a spindle pause: clearance again before the first index.
            want.extend(["G93".to_string(), safe.into()]);
            assert_eq!(gap[..want.len()], want[..], "{gap:?}");
            assert!(gap[want.len()].starts_with("G0 X") && gap[want.len()].contains(" A-135.344"), "{gap:?}");
            assert_eq!(gap.len(), want.len() + 1, "A and X move only after the change, at clearance");
            assert_eq!(text.matches("G93").count(), 2);
            assert!(text.ends_with(&format!("{safe}\nM05\nG94\nM30\n")));
            // Both tools' cuts keep F x developed length = feed, and every index is at a known clearance.
            assert!(developed(&text, units == Units::Inch, 2740.0, 800.0).iter().filter(|(cut, _)| *cut).count() > 10);
        }
    }
}

#[test]
fn axis_zero_tool_change_recovers_clearance_after_manual_touch_off() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for (units, safe) in [(Units::Mm, "G0 Z30.40000000"), (Units::Inch, "G0 Z1.19685039")] {
            let mut s = two_setup(units);
            s.machine.as_mut().unwrap().wrap_axis = axis;
            s.job.as_mut().unwrap().z_zero = ZZero::Axis;
            let a = witness("First", [20., 10., 60., 40.], 3.175);
            let b = witness("Second", [120., 60., 80., 90.], 6.0);
            let code = wrapped_program(&[a, b], "Both", &s, &[Wrapped::Profile; 2]).unwrap();
            let lines: Vec<_> = code.lines().collect();
            let cue = lines.iter().position(|line| line.starts_with("MSG Load") && line.contains("Z0 axis")).unwrap();
            assert_eq!(lines[cue - 4], safe);
            assert_eq!(lines[cue - 3], "M05");
            assert_eq!(lines[cue - 2], "G94");
            assert_eq!(lines[cue - 1], "( ==== change to the 6 mm end mill, re-zero Z on the cylinder axis, then resume ==== )");
            assert_eq!(lines[cue + 1], "M0");
            assert_eq!(lines[cue + 2], safe);
            assert!(lines[cue + 3].starts_with("M3 S"));
            assert_eq!(lines[cue + 5], "G93");
            assert_eq!(lines[cue + 6], safe);
            assert!(lines[cue + 7].starts_with(if axis == WrapAxis::X { "G0 X" } else { "G0 Y" }));
        }
    }
}

#[test]
fn a_tool_change_cue_fits_massos_screen_and_identifies_a_numbered_cutter() {
    let s = two_setup(Units::Mm);
    let a = witness("First", [20., 10., 60., 40.], 3.175);
    let mut b = witness("Second", [120., 60., 80., 90.], 6.0);
    b.tool.library_name = Some("A long library cutter name that cannot fit on the MASSO screen".into());
    let error = wrapped_program(&[a.clone(), b.clone()], "Both", &s, &[Wrapped::Profile; 2]).unwrap_err();
    assert!(error.contains("34-character tool-change message"), "{error}");
    b.tool.number = Some(42);
    let code = wrapped_program(&[a, b], "Both", &s, &[Wrapped::Profile; 2]).unwrap();
    assert!(code.contains("MSG Load T42; Z0 stock top\nM0\nG0 Z5.00000000\nM3"));
}

#[test]
fn duplicate_cutter_labels_refuse_and_distinct_numbered_cutters_change_safely() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for (units, safe) in [(Units::Mm, "G0 Z5.00000000"), (Units::Inch, "G0 Z0.19685039")] {
            let mut s = two_setup(units);
            s.machine.as_mut().unwrap().wrap_axis = axis;
            let mut a = witness("First", [20., 10., 60., 40.], 3.175);
            let mut b = witness("Second", [80., 60., 120., 90.], 6.0);
            for (op, number) in [(&mut a, 1), (&mut b, 2)] {
                op.tool.number = Some(number);
                op.tool.library_name = Some("Shared cutter label".into());
                op.tool.rpm = 12000.0;
            }
            let error = wrapped_program(&[a.clone(), b.clone()], "Both", &s, &[Wrapped::Profile; 2]).unwrap_err();
            assert!(error.contains("ambiguous"), "{error}");
            b.tool.library_name = Some("Second cutter label".into());
            let code = wrapped_program(&[a, b], "Both", &s, &[Wrapped::Profile; 2]).unwrap();
            assert_eq!(code.matches("M3 S12000").count(), 2);
            assert_eq!(code.matches("G93").count(), 2);
            assert!(code.contains(&format!("MSG Load T2; Z0 stock top\nM0\n{safe}\nM3 S12000")), "{code}");
            assert!(code.contains(&format!("MSG Load T2; Z0 stock top\nM0\n{safe}\nM3 S12000\nG4 P2500\nG93\n{safe}")), "{code}");
            let axial = if axis == WrapAxis::X { "X80.00000000" } else { "Y60.00000000" };
            let axial_inch = if axis == WrapAxis::X { "X3.14960630" } else { "Y2.36220472" };
            assert!(code.contains(&format!("G0 {}", if units == Units::Mm { axial } else { axial_inch })), "{code}");
        }
    }
}

#[test]
fn numbered_identity_survives_label_edits_and_ambiguous_saved_tools_refuse() {
    let mut a = witness("First", [20., 10., 60., 40.], 3.175);
    let mut b = witness("Second", [80., 60., 120., 90.], 3.175);
    a.tool.number = Some(7);
    b.tool.number = Some(7);
    b.tool.library_name = Some("Renamed library cutter".into());
    let code = wrapped_program(&[a.clone(), b.clone()], "Both", &two_setup(Units::Mm), &[Wrapped::Profile; 2]).unwrap();
    assert_eq!(code.matches("M3 S18000").count(), 1, "same numbered cutter runs on");
    assert!(!code.contains("MSG Load"));

    b.tool.diameter = 6.0;
    let error = wrapped_tool_keys(&[&a.tool, &b.tool]).unwrap_err();
    assert!(error.contains("T7") && error.contains("conflicting cutter geometry"), "{error}");
    assert!(wrapped_program(&[a.clone(), b.clone()], "Both", &two_setup(Units::Mm), &[Wrapped::Profile; 2]).is_err());

    a.tool.number = None;
    b.tool.number = None;
    a.tool.library_name = Some("Shared label".into());
    b.tool.library_name = Some("Shared label".into());
    let error = wrapped_tool_keys(&[&a.tool, &b.tool]).unwrap_err();
    assert!(error.contains("ambiguous"), "{error}");
    b.tool.number = Some(8);
    assert!(wrapped_tool_keys(&[&a.tool, &b.tool]).unwrap_err().contains("ambiguous"));

    b.tool.number = None;
    b.tool.diameter = a.tool.diameter;
    b.tool.library_name = Some(" shared  LABEL ".into());
    let code = wrapped_program(&[a, b], "Both", &two_setup(Units::Mm), &[Wrapped::Profile; 2]).unwrap();
    assert_eq!(code.matches("M3 S18000").count(), 1, "same unnumbered cutter runs on");
}

#[test]
fn startup_cue_uses_the_printed_label_for_every_wrapped_file() {
    let mut a = witness("First", [20., 10., 60., 40.], 3.175);
    let mut b = witness("Second", [80., 60., 120., 90.], 6.0);
    a.tool.number = Some(1);
    b.tool.number = Some(2);
    a.tool.library_name = Some("A(B)".into());
    b.tool.library_name = Some("AB".into());
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for units in [Units::Mm, Units::Inch] {
            let mut setup = two_setup(units);
            setup.machine.as_mut().unwrap().wrap_axis = axis;
            let error = wrapped_program(&[a.clone(), b.clone()], "Both", &setup, &[Wrapped::Profile; 2]).unwrap_err();
            assert!(error.contains("ambiguous startup load labels"), "{error}");
            assert!(error.contains("'A(B)' and 'AB'") && error.contains("'AB' and 'AB'"), "{error}");
            assert!(error.contains("distinct names") && !error.contains("tool numbers"), "{error}");
        }
    }
    assert!(wrapped_tool_keys(&[&a.tool, &b.tool]).is_err());
    b.tool.library_name = Some("Different cutter".into());
    assert_ne!(wrapped_tool_keys(&[&a.tool, &b.tool]).unwrap()[0], wrapped_tool_keys(&[&a.tool, &b.tool]).unwrap()[1]);
    b.tool.library_name = Some("(())".into());
    assert!(wrapped_tool_keys(&[&a.tool, &b.tool]).unwrap_err().contains("no visible startup load label"));
    assert!(wrapped_tool_keys(&[&b.tool]).is_ok(), "legacy single-path acceptance is unchanged");
}

#[test]
fn the_same_tool_at_another_speed_changes_speed_at_clearance() {
    let s = two_setup(Units::Mm);
    let a = witness("First", [20., 10., 60., 40.], 3.175);
    let mut b = witness("Second", [120., 60., 80., 90.], 3.175);
    b.tool.rpm = 16000.0;
    let text = wrapped_program(&[a, b], "Both", &s, &[Wrapped::Profile; 2]).unwrap();
    assert_eq!(between(&text)[..4], ["G0 Z5.00000000", "M3 S16000", "G4 P2500", "G0 Z5.00000000"]);
    assert_eq!(text.matches("M0\n").count(), 0);
    assert_eq!(text.matches("G93").count(), 1);
}

#[test]
fn every_toolpath_is_checked_before_any_output() {
    let s = two_setup(Units::Mm);
    let a = witness("First", [20., 10., 60., 40.], 3.175);
    let mut b = witness("Second", [120., 60., 80., 90.], 3.175);
    b.passes[1].moves[2].to[0] = 400.0;
    assert!(wrapped_program(&[a.clone(), b], "", &s, &[Wrapped::Profile; 2]).is_err(), "the second leaves the stock");
    let mut c = witness("Third", [120., 60., 80., 90.], 3.175);
    c.tool.rpm = 0.0;
    assert!(wrapped_program(&[a.clone(), c], "", &s, &[Wrapped::Profile; 2]).is_err());
    assert!(wrapped_program(&[], "", &s, &[]).is_err());
    assert!(wrapped_program(&[a.clone(), a.clone()], "", &s, &[Wrapped::Profile]).is_err(), "a kind for every toolpath");
    // A pocket longer than one turn is refused beside a Profile, as it is alone.
    let long = pocket_with_island([40., 0., 110., 200.], [65., 20., 85., 40.], 6.0);
    let e = wrapped_program(&[a, long], "", &setup(), &[Wrapped::Profile, Wrapped::Pocket]).unwrap_err();
    assert!(e.contains("one turn"), "{e}");
}

#[test]
fn a_later_closed_operation_cannot_overlap_but_an_open_seam_crossing_can_follow() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let mut s = two_setup(Units::Mm);
        s.machine.as_mut().unwrap().wrap_axis = axis;
        let first = witness("First", [20., 10., 60., 40.], 3.175);
        let overlap =
            if axis == WrapAxis::X { witness("Overlap", [80., 10., 120., 180.], 3.175) } else { witness("Overlap", [10., 80., 180., 120.], 3.175) };
        let e = wrapped_program(&[first.clone(), overlap], "", &s, &[Wrapped::Profile; 2]).unwrap_err();
        assert!(e.starts_with("Overlap:") && e.contains("would cut over itself by 10.407 mm"), "{e}");

        let mut seam = if axis == WrapAxis::X { path(&[[80., 158., -1.], [120., 162., -1.]]) } else { path(&[[158., 80., -1.], [162., 120., -1.]]) };
        seam.name = "Open seam".into();
        let code = wrapped_program(&[first, seam], "", &s, &[Wrapped::Profile; 2]).unwrap();
        assert!(code.contains("A-365.429"), "the second operation crosses the seam: {axis:?}");
    }
}

// ------------------------------------------ several wrapped toolpaths along Y ----

/// A seam-crossing Pocket then a Profile with another tool, on a cylinder along Y, in both units
/// and both spindle starts: the change happens at clearance, Y and A index only there, and the
/// spindle restarts (with the operator's pause when Machine Setup asks for one) before G93.
#[test]
fn a_pocket_then_a_profile_along_y_change_tools_at_clearance() {
    use carvepath_engine::setup::SpindleStart;
    let pocket_op = ring_pocket_along_y();
    let mut profile = path(&[[20., 20., -1.], [60., 20., -1.], [60., 50., -1.], [20., 50., -1.], [20., 20., -1.]]);
    profile.tool = Tool { diameter: 3.175, feed: 1000.0, plunge_feed: 300.0, rpm: 16000.0, ..Default::default() };
    for (units, safe) in [(Units::Mm, "G0 Z5.00000000"), (Units::Inch, "G0 Z0.19685039")] {
        for start in [SpindleStart::Pause, SpindleStart::Wait] {
            let mut s = setup();
            along_y(&mut s);
            let m = s.machine.as_mut().unwrap();
            (m.units, m.spindle_start, m.spindle_delay_s) = (units, Some(start), 2.5);
            let ops = [pocket_op.clone(), profile.clone()];
            let text = wrapped_program(&ops, "Both", &s, &[Wrapped::Pocket, Wrapped::Profile]).unwrap();
            assert!(!text.lines().filter(|l| !l.starts_with('(')).any(|l| l.contains('X')), "no X words along Y");
            let lines: Vec<&str> = text.lines().collect();
            let prompt = lines.iter().position(|l| l.contains("change to the 3.175 mm end mill")).unwrap();
            assert_eq!(lines[prompt - 3..prompt], [safe, "M05", "G94"]);
            let restart: &[&str] = match start {
                SpindleStart::Pause => {
                    &["MSG Load 3.175 mm end mill; Z0 top", "M0", safe, "M3 S16000", "MSG Wait for spindle speed", "M0", "G93", safe]
                }
                _ => &["MSG Load 3.175 mm end mill; Z0 top", "M0", safe, "M3 S16000", "G4 P2500", "G93", safe],
            };
            assert_eq!(&lines[prompt + 1..prompt + 1 + restart.len()], restart);
            assert!(lines[prompt + 1 + restart.len()].starts_with("G0 Y0.787") || lines[prompt + 1 + restart.len()].starts_with("G0 Y20."));
            assert_eq!(text.matches("G93").count(), 2);
            assert!(text.ends_with(&format!("{safe}\nM05\nG94\nM30\n")));
            // Every index at clearance, every F the feed over the developed length, both tools.
            let moves = developed_along(&text, WrapAxis::Y, units == Units::Inch, 1000.0, 300.0);
            assert!(moves.iter().filter(|(rapid, _)| !rapid).count() > 100);
        }
    }
    // The pocket's one-turn guard still runs on the cylinder's own turning axis beside a Profile.
    let mut s = setup();
    along_y(&mut s);
    let long = pocket_with_island([0., 40., 200., 110.], [20., 65., 40., 85.], 6.0);
    let e = wrapped_program(&[profile, long], "", &s, &[Wrapped::Profile, Wrapped::Pocket]).unwrap_err();
    assert!(e.contains("one turn") && e.contains("developed X"), "{e}");
}

/// The checker forgets Z at a tool change's M0, so an index straight after it fails even though
/// the program retracted before the stop.
#[test]
#[should_panic(expected = "below clearance")]
fn an_index_right_after_a_touch_off_fails_the_clearance_check() {
    let text = "G0 Z5.00000000\nG93\nG0 X1.00000000 A-1.0000000000\nG1 Z-1.00000000 F30.0000000000\nG0 Z5.00000000\n\
                M05\nG94\n( ==== change to the 6 mm end mill, re-zero Z on the stock top, then resume ==== )\nM0\nM3 S18000\n\
                G4 P2500\nG93\nG0 X2.00000000 A-2.0000000000\n";
    developed(text, false, 600.0, 180.0);
}

#[test]
fn a_wrapped_setup_is_saved_with_one_turn_and_keeps_its_typed_size() {
    let c = std::f64::consts::PI * 50.8;
    let typed = JobSetup { width: 152.4, height: 190.0, ..Default::default() };
    let x = setup().machine.unwrap();
    let y = MachineSetup { wrap_axis: WrapAxis::Y, ..x };
    let flat = MachineSetup { wrap_diameter: None, ..x };
    // Along X the saved height is one turn, the bound an exporter from before this change reads.
    let on_x = typed.saved_for(Some(&x));
    assert_eq!((on_x.width, on_x.height, on_x.typed_size), (152.4, c, Some([152.4, 190.0])));
    // Switching axis keeps each typed length; so does saving again, and going planar restores both.
    let on_y = on_x.saved_for(Some(&y));
    assert_eq!((on_y.width, on_y.height), (c, 190.0));
    assert_eq!(on_y.saved_for(Some(&x)), on_x);
    assert_eq!(on_x.saved_for(Some(&x)), on_x);
    assert_eq!(on_y.saved_for(Some(&flat)), typed);
    assert_eq!(on_x.saved_for(None), typed);
    assert_eq!(typed.saved_for(Some(&flat)), typed, "planar saves are unchanged");
    // A saved sheet reads back as it was written, and what the post uses is the same either way.
    let back: JobSetup = serde_json::from_value(serde_json::to_value(on_x).unwrap()).unwrap();
    assert_eq!(back, on_x);
    assert!(serde_json::to_value(typed).unwrap().get("typed_size").is_none());
    let saved = Setup { job: Some(on_x), ..setup() };
    let legacy = Setup { job: Some(typed), ..setup() };
    assert_eq!(saved.sheet(), Some(on_x));
    let seam = band([140., 180.], WrapAxis::X);
    assert_eq!(profile_post(std::slice::from_ref(&seam), "T", &saved).unwrap(), profile_post(std::slice::from_ref(&seam), "T", &legacy).unwrap());
    assert!(JobSetup { typed_size: Some([0.0, 1.0]), ..on_x }.check().is_err());
}
