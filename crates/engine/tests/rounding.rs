use carvepath_engine::ops::{RoundingParams, rounding_plan, rounding_program, square_radius};
use carvepath_engine::setup::{Dialect, JobSetup, JobUnits, MachineSetup, Setup, SpindleStart, Units, WrapAxis, ZZero};

fn setup(axis: WrapAxis, units: Units) -> Setup {
    let mut j = JobSetup { z_zero: ZZero::Axis, thickness: 45.0, ..Default::default() };
    j.width = if axis == WrapAxis::X { 80.0 } else { std::f64::consts::PI * 40.0 };
    j.height = if axis == WrapAxis::Y { 80.0 } else { std::f64::consts::PI * 40.0 };
    j.units = if units == Units::Inch { JobUnits::In } else { JobUnits::Mm };
    Setup {
        job: Some(j),
        machine: Some(MachineSetup { dialect: Dialect::Masso, return_home: false, units, wrap_diameter: Some(40.0), ..Default::default() }),
        ..Default::default()
    }
}

#[test]
fn square_witness_is_within_quality_engagement_and_clearance_limits() {
    let p = RoundingParams::default();
    let corner = 45.0 / std::f64::consts::SQRT_2;
    assert!((square_radius(45.0, std::f64::consts::FRAC_PI_4) - corner).abs() < 1e-12);
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for units in [Units::Mm, Units::Inch] {
            let s = setup(axis, units);
            let plan = rounding_plan(&p, &s).unwrap();
            assert!((plan.clearance - 36.8198051534).abs() < 1e-9);
            assert_eq!(plan.levels.last().copied(), Some(20.0));
            assert!(plan.levels.first().is_some_and(|h| corner - h <= 2.0));
            assert!(plan.levels.windows(2).all(|w| w[0] - w[1] <= 2.0));
            // Independent flat Ø6 cutter sweep, sampled at 0.1° around the stock.
            // Radial intersections are solved exactly for each indexed angle.
            let mut worst_residual = 0.0_f64;
            let mut deepest_cut = f64::INFINITY;
            let mut worst_engagement = 0.0_f64;
            for degree in 0..3600 {
                let theta = (degree as f64 / 10.0).to_radians();
                let stock = square_radius(45.0, theta);
                let mut left = stock;
                for &h in &plan.levels {
                    let before = left;
                    // A cutter disk swept axially over the whole 80 mm useful length.
                    // At theta, an indexed pass can remove down to h/cos(delta) iff its
                    // tangential distance from that point is inside the cutter radius.
                    for &a in &plan.angles {
                        let delta = theta - a;
                        let (sin, cos) = delta.sin_cos();
                        if cos <= 0.0 {
                            continue;
                        }
                        let floor = h / cos;
                        if floor * sin.abs() <= p.tool.diameter / 2.0 + 1e-12 {
                            left = left.min(floor);
                        }
                    }
                    worst_engagement = worst_engagement.max(before - left);
                }
                worst_residual = worst_residual.max(left - 20.0);
                deepest_cut = deepest_cut.min(left);
            }
            assert!(worst_engagement <= 2.0, "engagement {worst_engagement}");
            assert!(worst_residual <= 0.25, "residual {worst_residual}");
            assert!(deepest_cut >= 19.95, "undershoot {deepest_cut}");
            let code = rounding_program(&p, "Witness", &s).unwrap();
            let scale = if units == Units::Inch { 25.4 } else { 1.0 };
            let posted = ((plan.clearance / scale) * 1e8).ceil() / 1e8;
            assert!(posted * scale >= corner + 5.0);
            let safe = format!("G0 Z{posted:.8}");
            assert!(code.contains(&safe));
            assert!(code.contains(if units == Units::Inch { "G20 G90" } else { "G21 G90" }));
            assert!(code.contains("G93\n"));
            assert!(code.ends_with("M05\nG94\nM30\n"));
            // Every potentially traversing X/Y/A index follows a full uncut-stock retract.
            let mut at_safe = true;
            let mut indexes = 0;
            let mut previous: Option<(f64, f64)> = None;
            for line in code.lines() {
                if line == safe {
                    at_safe = true;
                }
                if (line.starts_with("G0 X") || line.starts_with("G0 Y") || line.starts_with("G1 X") || line.starts_with("G1 Y"))
                    && line.contains(" A")
                {
                    assert!(at_safe, "index below original square corner: {line}");
                    let a = line.split_whitespace().find_map(|w| w.strip_prefix('A')).unwrap().parse::<f64>().unwrap();
                    let axial =
                        line.split_whitespace().find_map(|w| w.strip_prefix('X').or_else(|| w.strip_prefix('Y'))).unwrap().parse::<f64>().unwrap()
                            * scale;
                    assert!((-720.0..=0.0).contains(&a));
                    if let Some((old_axial, old_a)) = previous {
                        let f = line.split_whitespace().find_map(|w| w.strip_prefix('F')).unwrap().parse::<f64>().unwrap();
                        let motion = (axial - old_axial).hypot(plan.clearance * (a - old_a).to_radians());
                        assert!((f * motion - p.tool.feed).abs() < 1e-6, "index feed at full clearance radius: {line}");
                    } else {
                        assert!(line.starts_with("G0"));
                    }
                    previous = Some((plan.length - axial, a));
                    indexes += 1;
                    at_safe = false;
                }
            }
            assert_eq!(indexes, plan.levels.len() * plan.angles.len());
            let saved = serde_json::to_string(&p).unwrap();
            let reopened: RoundingParams = serde_json::from_str(&saved).unwrap();
            assert_eq!(rounding_program(&reopened, "Witness", &s).unwrap(), code);
        }
    }
}

#[test]
fn invalid_rounding_never_produces_a_program() {
    let s = setup(WrapAxis::X, Units::Mm);
    for side in [f64::NAN, f64::INFINITY, -45.0, 39.0, 40.0] {
        let p = RoundingParams { blank_side: side, ..Default::default() };
        assert!(rounding_program(&p, "", &s).is_err());
    }
    let mut bad = s.clone();
    bad.job.as_mut().unwrap().z_zero = ZZero::Surface;
    assert!(rounding_program(&RoundingParams::default(), "", &bad).is_err());
    bad = s.clone();
    bad.machine.as_mut().unwrap().wrap_diameter = None;
    assert!(rounding_program(&RoundingParams::default(), "", &bad).is_err());
    bad = s.clone();
    bad.machine.as_mut().unwrap().safe_z = f64::NAN;
    assert!(rounding_program(&RoundingParams::default(), "", &bad).is_err());
    bad = s.clone();
    bad.machine.as_mut().unwrap().wrap_diameter = Some(46.0);
    assert!(rounding_program(&RoundingParams::default(), "", &bad).is_err());
    bad = s.clone();
    bad.job.as_mut().unwrap().thickness = 40.0;
    assert!(rounding_program(&RoundingParams::default(), "", &bad).is_err());
    let mut p = RoundingParams::default();
    p.tool.pass_depth = 2.1;
    assert!(rounding_program(&p, "", &s).is_err());
    p = RoundingParams::default();
    p.tool.stepover = 0.95;
    assert!(rounding_program(&p, "", &s).is_err());
    for bad_feed in [f64::NAN, f64::INFINITY, -1.0] {
        let mut p = RoundingParams::default();
        p.tool.feed = bad_feed;
        assert!(rounding_program(&p, "", &s).is_err());
    }
}

#[test]
fn spindle_pause_is_followed_by_full_blank_retract_before_index() {
    let mut s = setup(WrapAxis::X, Units::Mm);
    s.machine.as_mut().unwrap().spindle_start = Some(SpindleStart::Pause);
    let code = rounding_program(&RoundingParams::default(), "", &s).unwrap();
    assert!(code.contains("M0\nG0 Z36.81980516\nG93\nG0 X0.00000000 A-0.0000000000"), "{code}");
}

#[test]
fn finite_host_inputs_that_vanish_or_overflow_when_posted_are_refused() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for units in [Units::Mm, Units::Inch] {
            let s = setup(axis, units);
            let mut p = RoundingParams::default();
            p.tool.feed = 1e-9; // SolidCraft accepted this, then wrote F0.0000000000.
            assert!(rounding_program(&p, "tiny feed", &s).is_err());
            p.tool.feed = 1e-8; // Axial feed rounds up, but actual-radius index still rounds to zero.
            assert!(rounding_program(&p, "tiny index feed", &s).is_err());
            p.tool.feed = 1e-7; // Nonzero posted index feed still loses too much precision.
            assert!(rounding_program(&p, "imprecise index feed", &s).is_err());
            p.tool.feed = 700.0;
            p.tool.plunge_feed = 1e-10; // Plunge inverse feed also rounds to zero.
            assert!(rounding_program(&p, "tiny plunge feed", &s).is_err());

            let mut huge = s.clone();
            huge.machine.as_mut().unwrap().safe_z = 1e301; // SolidCraft wrote Zinf.
            assert!(rounding_program(&RoundingParams::default(), "huge clearance", &huge).is_err());
        }
    }
}

#[test]
fn every_posted_inverse_feed_and_coordinate_is_finite_and_clearance_is_conservative() {
    for axis in [WrapAxis::X, WrapAxis::Y] {
        for units in [Units::Mm, Units::Inch] {
            let code = rounding_program(&RoundingParams::default(), "", &setup(axis, units)).unwrap();
            let scale = if units == Units::Inch { 25.4 } else { 1.0 };
            for line in code.lines().filter(|line| line.starts_with("G0 ") || line.starts_with("G1 ")) {
                for word in line.split_whitespace().skip(1) {
                    if matches!(word.as_bytes().first(), Some(b'X' | b'Y' | b'Z' | b'A' | b'F')) {
                        let value: f64 = word[1..].parse().unwrap();
                        assert!(value.is_finite(), "{line}");
                        if word.starts_with('F') {
                            assert!(value > 0.0, "{line}");
                        }
                        if line.starts_with("G0 Z") && word.starts_with('Z') {
                            assert!(value * scale >= 45.0 / std::f64::consts::SQRT_2 + 5.0, "{line}");
                        }
                    }
                }
            }
        }
    }
}
