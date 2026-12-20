//! Square stock preparation. Coordinates are axis Z0; all indexing takes place above the
//! *original* square's corner, including after lower radial levels have been cut.
use super::{Out, Tool, ToolKind, spindle_on, startup};
use crate::setup::{Datum, Post, Setup, Units, ZZero};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoundingParams {
    /// Measured side of a centered, square, uncut blank in mm.
    pub blank_side: f64,
    pub tool: Tool,
}

impl Default for RoundingParams {
    fn default() -> Self {
        Self { blank_side: 45.0, tool: Tool { diameter: 6.0, pass_depth: 2.0, stepover: 0.4, ..Tool::default() } }
    }
}

/// Exact radial envelope of the original square at a polar angle.
pub fn square_radius(side: f64, angle: f64) -> f64 {
    side / (2.0 * angle.cos().abs().max(angle.sin().abs()))
}

#[derive(Debug, Clone)]
pub struct RoundingPlan {
    pub levels: Vec<f64>,
    pub angles: Vec<f64>,
    pub clearance: f64,
    pub radius: f64,
    pub length: f64,
}

pub fn rounding_plan(p: &RoundingParams, setup: &Setup) -> Result<RoundingPlan, String> {
    let j = setup.job.ok_or("rounding needs Job Setup")?;
    let m = setup.machine.ok_or("rounding needs Machine Setup")?;
    j.check()?;
    m.check()?;
    setup.check_axis_zero()?;
    if j.z_zero != ZZero::Axis || j.double_sided() || j.datum != Datum::LowerLeft || j.use_offset {
        return Err("rounding needs a single-sided rotary job with lower-left datum and axis Z0".into());
    }
    let diameter = m.wrap_diameter.ok_or("rounding needs a wrap diameter")?;
    let radius = diameter / 2.0;
    let t = &p.tool;
    t.validate("rounding").map_err(|e| e.0)?;
    if ![t.diameter, t.feed, t.plunge_feed, t.rpm, t.pass_depth, t.stepover, t.flute_length].iter().all(|v| v.is_finite()) {
        return Err("rounding cutter settings must be finite numbers".into());
    }
    if t.kind != ToolKind::EndMill || !(t.rpm >= 1.0) || !(t.pass_depth > 0.0 && t.pass_depth <= 2.0) || !(t.stepover > 0.0 && t.stepover <= 1.0) {
        return Err("rounding needs one flat end mill, positive spindle speed and pass depth at most 2 mm".into());
    }
    if !(p.blank_side.is_finite() && p.blank_side > diameter && radius > t.radius()) {
        return Err("rounding needs a finite square blank larger than the target cylinder and cutter radius".into());
    }
    let corner = p.blank_side / std::f64::consts::SQRT_2;
    if t.flute_length > 0.0 && t.flute_length < corner - radius {
        return Err("rounding cutter flute length is shorter than the corner-to-target removal".into());
    }
    let length = if m.wrap_axis == crate::setup::WrapAxis::X { j.width } else { j.height };
    if !(length.is_finite() && length > t.diameter) || (j.thickness - p.blank_side).abs() > 0.05 {
        return Err("rounding needs positive usable length and Job Setup thickness matching the measured square side".into());
    }
    let clearance = corner + m.safe_z;
    if !clearance.is_finite() || clearance <= corner || clearance / if m.units == Units::Inch { 25.4 } else { 1.0 } < 1e-8 {
        return Err("rounding clearance must be above the original square corners at output precision".into());
    }
    // A small reserve keeps the engagement below 2 mm even at the angular midpoint.
    let stepdown = t.pass_depth.min(2.0) * 0.95;
    let mut levels = Vec::new();
    let mut level = corner;
    while level > radius + 1e-9 {
        level = (level - stepdown).max(radius);
        levels.push(level);
        if levels.len() > 10_000 {
            return Err("too many rounding levels".into());
        }
    }
    let step = t.diameter * t.stepover;
    let count = ((2.0 * std::f64::consts::PI * radius / step).ceil() as usize).max(8);
    if count > 10_000 {
        return Err("too many rounding angles".into());
    }
    let half = std::f64::consts::PI / count as f64;
    if corner * half.sin() > t.radius() || radius / half.cos() - radius > 0.25 || stepdown / half.cos() > 2.0 {
        return Err("rounding stepover cannot cover the square corners with at most 2 mm engagement and 0.25 mm target residual".into());
    }
    let angles = (0..=count).map(|i| 2.0 * std::f64::consts::PI * i as f64 / count as f64).collect();
    Ok(RoundingPlan { levels, angles, clearance, radius, length })
}

// Eight decimal places are meaningful through this deliberately generous machine-coordinate
// range (the f64 spacing at 1,000,000 is still below a hundredth of a posting increment).
const MAX_POST_COORDINATE: f64 = 1_000_000.0;

fn posted_coordinate(mm: f64, scale: f64, ceiling: bool, name: &str) -> Result<String, String> {
    let units = mm / scale;
    if !units.is_finite() || units.abs() > MAX_POST_COORDINATE {
        return Err(format!("rounding {name} exceeds finite NC coordinate range"));
    }
    let units = if ceiling { (units * 1e8).ceil() / 1e8 } else { units };
    let posted = format!("{units:.8}");
    let parsed = posted.parse::<f64>().map_err(|_| format!("rounding {name} cannot be posted"))?;
    if !parsed.is_finite() || (mm != 0.0 && parsed == 0.0) || (ceiling && parsed * scale < mm) {
        return Err(format!("rounding {name} loses uncut-stock clearance at NC precision"));
    }
    Ok(posted)
}

fn posted_angle(angle: f64) -> Result<String, String> {
    let degrees = -angle.to_degrees();
    if !degrees.is_finite() || !(-360.0000000001..=0.0000000001).contains(&degrees) {
        return Err("rounding A coordinate is outside one finite turn".into());
    }
    Ok(format!("{degrees:.10}"))
}

fn posted_inverse_feed(feed: f64, distance: f64, name: &str) -> Result<String, String> {
    if !(feed.is_finite() && feed > 0.0 && distance.is_finite() && distance > 0.0) {
        return Err(format!("rounding {name} has an invalid inverse-feed distance"));
    }
    let value = feed / distance;
    if !value.is_finite() || value <= 0.0 {
        return Err(format!("rounding {name} inverse feed is outside finite NC range"));
    }
    let posted = format!("{value:.10}");
    // A nonzero decimal can still change an extremely small inverse feed substantially.
    // Keep posting error below 0.1% rather than silently speeding up an index.
    if !posted.parse::<f64>().is_ok_and(|v| v.is_finite() && v > 0.0 && (v / value - 1.0).abs() <= 0.001) {
        return Err(format!("rounding {name} inverse feed loses NC precision"));
    }
    Ok(posted)
}

/// Posts one axial raster per angle and radial level. Every A/axial index is preceded by the
/// full blank-corner retract; the final repeat at 360° closes the witness without an A reset.
pub fn rounding_program(p: &RoundingParams, title: &str, setup: &Setup) -> Result<String, String> {
    let plan = rounding_plan(p, setup)?;
    let m = setup.machine.ok_or("rounding needs Machine Setup")?;
    let post = Post::from_setup(setup, m.safe_z);
    let scale = if m.units == Units::Inch { 25.4 } else { 1.0 };
    // Decimal posting must never round the original-corner clearance downward.
    let posted_clearance = posted_coordinate(plan.clearance, scale, true, "clearance")?;
    let (along, _) = m.wrap_axis.letters();
    let mut out = Out { g: String::new(), syntax: &post.syntax, n: 0 };
    out.comment(title);
    out.comment(&format!(
        "square stock {} mm, target Ø{} mm, axis Z0; full uncut-corner clearance Z{:.6} mm; {}0=A0",
        p.blank_side,
        plan.radius * 2.0,
        plan.clearance,
        along
    ));
    startup(&mut out, &post);
    out.line(&format!("G0 Z{posted_clearance}"));
    spindle_on(&mut out, p.tool.rpm.round(), &post);
    // A spindle-start Pause permits a manual jog. Restore the full stock-aware clearance
    // before the first axial/A move, just as the established wrapped writer does.
    out.line(&format!("G0 Z{posted_clearance}"));
    out.line("G93");
    let mut previous: Option<(f64, f64)> = None;
    for level in &plan.levels {
        for (index, angle) in plan.angles.iter().enumerate() {
            let start = if index % 2 == 0 { 0.0 } else { plan.length };
            let end = plan.length - start;
            let start_nc = posted_coordinate(start, scale, false, "axial start")?;
            let end_nc = posted_coordinate(end, scale, false, "axial end")?;
            let angle_nc = posted_angle(*angle)?;
            if let Some((old_axial, old_angle)) = previous {
                // A feed index at clearance is timed at the cutter's actual radial distance,
                // including the full-turn reverse between radial levels. Developed motion at
                // the target radius would understate this distance and run the A axis faster.
                let distance = (start - old_axial).hypot(plan.clearance * (angle - old_angle));
                let feed_nc = posted_inverse_feed(p.tool.feed, distance, "index")?;
                out.line(&format!("G1 {along}{start_nc} A{angle_nc} F{feed_nc}"));
            } else {
                out.line(&format!("G0 {along}{start_nc} A{angle_nc}"));
            }
            let plunge = plan.clearance - level;
            let level_nc = posted_coordinate(*level, scale, false, "radial level")?;
            let plunge_nc = posted_inverse_feed(p.tool.plunge_feed, plunge, "plunge")?;
            let axial_feed_nc = posted_inverse_feed(p.tool.feed, plan.length, "axial")?;
            out.line(&format!("G1 Z{level_nc} F{plunge_nc}"));
            out.line(&format!("G1 {along}{end_nc} F{axial_feed_nc}"));
            out.line(&format!("G0 Z{posted_clearance}"));
            previous = Some((end, *angle));
        }
    }
    out.line("M05");
    out.line("G94");
    out.line("M30");
    Ok(out.g)
}
