//! MASSO wrap post for Profiles, flat-bottom Pockets, or one open Quick Engrave. Input is the planner's developed paths
//! after datum placement, in cutting order. The cylinder lies along machine X or Y; the other
//! developed axis turns A. Every pass starts at clearance, so A only indexes there. Operations
//! with the same tool run on with the spindle on; a new tool stops the spindle, leaves inverse
//! time and pauses for a manual change with a MASSO screen cue.
use super::{Operation, Out, Pass, Tool, ToolKind, comment_text, spindle_on, startup};
use crate::setup::{Datum, MachineSetup, Post, Setup, Units, WrapAxis, ZZero};

/// What a wrapped toolpath is. A Pocket also promises that whatever it leaves standing
/// (walls, islands) stays standing, which only holds while its cut fits in one turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrapped {
    Profile,
    Pocket,
    QuickEngrave,
}

/// Refuse a cut that would come round onto itself. The span is of the developed coordinate that
/// turns A (Y on a cylinder along X, X on one along Y), measured over every move that is below
/// the surface (and the moves into and out of one), widened on both sides by the cutter's
/// half-width as the part sees it at the deepest point: a vertical cutter of radius r at radius
/// R - d spans R·asin(r / (R - d)) of surface either side of its centre, wider than r.
pub fn fits_one_turn(op: &Operation, diameter: f64, axis: WrapAxis) -> Result<(), String> {
    let (turning, label) = match axis {
        WrapAxis::X => (1, 'Y'),
        WrapAxis::Y => (0, 'X'),
    };
    let radius = diameter / 2.0;
    let (mut lo, mut hi, mut deepest) = (f64::INFINITY, f64::NEG_INFINITY, 0.0_f64);
    let mut take = |p: [f64; 3]| {
        lo = lo.min(p[turning]);
        hi = hi.max(p[turning]);
        deepest = deepest.max(-p[2]);
    };
    for pass in &op.passes {
        // The first move is the plunge from clearance straight above it.
        if let Some(first) = pass.moves.first().filter(|m| m.to[2] < 0.0) {
            take(first.to);
        }
        for w in pass.moves.windows(2) {
            if w[0].to[2] < 0.0 || w[1].to[2] < 0.0 {
                take(w[0].to);
                take(w[1].to);
            }
        }
    }
    if !lo.is_finite() {
        return Ok(());
    }
    let core = radius - deepest;
    let r = op.tool.radius();
    if !(r < core) {
        return Err(format!("a wrapped Pocket's {:.3} mm cutter is too wide for the {:.3} mm left at its depth", op.tool.diameter, 2.0 * core));
    }
    let span = hi - lo + 2.0 * radius * (r / core).asin();
    let turn = std::f64::consts::PI * diameter;
    if !(span <= turn) {
        let over = span - turn;
        return Err(format!(
            "{}: a wrapped Pocket must fit in one turn: its cut spans {span:.3} mm of developed {label} on a {turn:.3} mm circumference, exceeding one turn by {over:.3} mm ({:.3}°); the second turn would cut what it leaves standing",
            op.name,
            over / turn * 360.0
        ));
    }
    Ok(())
}

/// `kinds`: what each of `ops` is, in the same order.
pub fn wrapped_program(ops: &[Operation], title: &str, setup: &Setup, kinds: &[Wrapped]) -> Result<String, String> {
    let job = setup.job.ok_or("missing Job Setup")?;
    let m = setup.machine.ok_or("missing Machine Setup")?;
    job.check()?;
    m.check()?;
    let diameter = m.wrap_diameter.ok_or("missing wrap diameter")?;
    if job.double_sided() || job.use_offset || job.datum != Datum::LowerLeft || job.z_zero == ZZero::Bed {
        return Err("wrap needs single sided stock, lower left datum without offset and surface or axis Z0".into());
    }
    let Some(first) = ops.first() else { return Err("wrap needs a Profile, Pocket or open Quick Engrave".into()) };
    if kinds.len() != ops.len() {
        return Err("wrap needs the kind of every toolpath".into());
    }
    if ops.len() != 1 && kinds.contains(&Wrapped::QuickEngrave) {
        return Err("a wrapped Quick Engrave must be the job's only toolpath".into());
    }
    for op in ops {
        let tool = &op.tool;
        tool.validate("wrap").map_err(|e| e.0)?;
        if op.is_laser() || op.dwell_s != 0.0 || op.passes.is_empty() || !tool.rpm.is_finite() || tool.rpm.round() < 1.0 {
            return Err("wrap needs a router toolpath with positive spindle speed".into());
        }
    }
    if let Some(w) = crate::setup::check_tools(ops).into_iter().next() {
        return Err(w);
    }
    let tools: Vec<&Tool> = ops.iter().map(|o| &o.tool).collect();
    let tool_keys = wrapped_tool_keys(&tools)?;
    for (op, kind) in ops.iter().zip(kinds) {
        if *kind == Wrapped::Pocket {
            fits_one_turn(op, diameter, m.wrap_axis)?;
        }
    }

    // Developed (axial, around) and their letters. Only the axial word changes with units.
    let (along, around) = m.wrap_axis.letters();
    // Only the length along the cylinder bounds the drawing. Around it, the sheet is one turn
    // and paths may carry on past the seam, up to the two turns A allows.
    let length = if m.wrap_axis == WrapAxis::X { job.width } else { job.height };
    if let Some(e) = ops.iter().find_map(|o| self_overlap(o, &m)) {
        return Err(e);
    }

    let post = Post::from_setup(setup, m.safe_z);
    let scale = if m.units == Units::Inch { 25.4 } else { 1.0 };
    if m.safe_z / scale < 1e-8 {
        return Err("wrap clearance is below output precision".into());
    }
    let mut out = Out { g: String::new(), syntax: &post.syntax, n: 0 };
    out.comment(title);
    let radius = if job.z_zero == ZZero::Axis { diameter / 2.0 } else { 0.0 };
    let datum = if job.z_zero == ZZero::Axis { "axis Z0 (cut Z = radius - depth; retract Z = radius + clearance gap)" } else { "surface Z0" };
    out.comment(&format!("{along} cylinder diameter {diameter} mm, {datum}, {around}0 = A0, +{around} = -A, load {}", first.tool.name()));
    let retract = format!("G0 Z{:.8}", (radius + m.safe_z) / scale);
    startup(&mut out, &post);
    out.line(&retract);
    let mut current = &tool_keys[0];
    let mut speed = first.tool.rpm.round();
    spindle_on(&mut out, speed, &post);
    out.line("G93");
    let wrap = Wrap { job: &job, safe_z: m.safe_z, plunge_gap: m.plunge_gap, diameter, scale, axis: m.wrap_axis, length };
    for (op, key) in ops.iter().zip(&tool_keys) {
        // The previous operation ended retracted to clearance. A pause between them can leave Z
        // anywhere, so each restart below lifts to clearance again before the next index.
        let tool = &op.tool;
        let name = tool.name();
        if key != current {
            out.line("M05");
            out.line("G94");
            // MASSO ignores parenthesized comments while running. Give the operator a short
            // on-screen tool and Z cue at this new stop; keep the full name in the comment.
            let touch = if job.z_zero == ZZero::Axis { "the cylinder axis" } else { "the stock top" };
            out.comment(&format!("==== change to the {name}, re-zero Z on {touch}, then resume ===="));
            out.line(&rotary_tool_message(tool, job.z_zero)?);
            out.line("M0");
            // Touch-off may leave the cutter at Z0. Move it clear before starting the spindle.
            out.line(&retract);
            speed = tool.rpm.round();
            rotary_spindle_on(&mut out, speed, &post);
            out.line("G93");
            // A spindle-start pause can also let the operator jog Z.
            out.line(&retract);
            current = key;
        } else if tool.rpm.round() != speed {
            speed = tool.rpm.round();
            rotary_spindle_on(&mut out, speed, &post);
            // A spindle-start pause lets the operator jog: clearance again before indexing.
            out.line(&retract);
        }
        write_passes(&mut out, op, &wrap)?;
    }
    out.line("M05");
    out.line("G94");
    out.line("M30");
    Ok(out.g)
}

/// Shape data that must agree when two saved toolpaths claim the same physical cutter.
/// Feeds, speed, stepdown and stepover are operation settings and may differ.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CutterShape {
    kind: ToolKind,
    diameter: u64,
    angle: Option<u64>,
    tip_diameter: Option<u64>,
    corner_radius: Option<u64>,
    tip_radius: Option<u64>,
    flute_length: u64,
    flutes: u32,
}

impl CutterShape {
    fn of(tool: &Tool) -> Self {
        let bits = |n: f64| if n == 0.0 { 0 } else { n.to_bits() };
        Self {
            kind: tool.kind,
            diameter: bits(tool.diameter),
            angle: matches!(tool.kind, ToolKind::VBit | ToolKind::TaperedBallNose).then(|| bits(tool.angle_deg)),
            tip_diameter: (tool.kind == ToolKind::VBit).then(|| bits(tool.tip_diameter)),
            corner_radius: (tool.kind == ToolKind::BullNose).then(|| bits(tool.corner_radius)),
            tip_radius: (tool.kind == ToolKind::TaperedBallNose).then(|| bits(tool.tip_radius)),
            flute_length: bits(tool.flute_length),
            flutes: tool.flutes,
        }
    }
}

/// Stable for saved and newly created wrapped jobs. A number identifies a library cutter even
/// if its editable label changes; an unnumbered cutter needs both its label and physical shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrappedToolKey {
    number: Option<u32>,
    unnumbered_name: Option<String>,
    shape: CutterShape,
}

impl WrappedToolKey {
    /// An internal grouping key; never shown as a file name or machine instruction.
    pub fn group_key(&self) -> String {
        format!("{self:?}")
    }
}

/// Refuse identities that would hide a tool change. Call on the *whole* saved wrapped design
/// before filtering, then on each selected run for writing and file grouping.
pub fn wrapped_tool_keys(tools: &[&Tool]) -> Result<Vec<WrappedToolKey>, String> {
    let mut keys: Vec<WrappedToolKey> = Vec::with_capacity(tools.len());
    let mut labels: Vec<(String, String, String)> = Vec::with_capacity(tools.len());
    for tool in tools {
        let name = tool.name();
        // The first cutter in every file is identified by Out::comment, which removes
        // parentheses and line breaks. Compare what the operator can actually read.
        let emitted = comment_text(&name);
        let label = emitted.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        // Keep the pre-existing single-path acceptance and bytes. A multi-path job can
        // start a new file with any cutter, so none may have a blank printed cue.
        if tool.number.is_none() && name.trim().is_empty() {
            return Err("wrap: an unnumbered cutter needs a name before export".into());
        }
        if label.is_empty() && tools.len() > 1 {
            return Err(format!(
                "wrap: cutter '{name}' has no visible startup load label; give it a name that remains visible after parentheses are removed"
            ));
        }
        let shape = CutterShape::of(tool);
        for ((prior_name, prior_emitted, prior_label), key) in labels.iter().zip(&keys) {
            if let (Some(a), Some(b)) = (tool.number, key.number)
                && a == b
                && shape != key.shape
            {
                return Err(format!("wrap: T{a} has conflicting cutter geometry in this design; use distinct tool numbers"));
            }
            // A split or selected file has no tool-change MSG for its first cutter. Two
            // different cutters with the same printed label are ambiguous even if numbered.
            if label == *prior_label && (tool.number != key.number || shape != key.shape) {
                return Err(format!(
                    "wrap: cutters '{prior_name}' and '{name}' have ambiguous startup load labels ('{prior_emitted}' and '{emitted}'); give them distinct names that remain distinct after parentheses are removed"
                ));
            }
        }
        keys.push(WrappedToolKey { number: tool.number, unnumbered_name: tool.number.is_none().then_some(label.clone()), shape });
        labels.push((name, emitted, label));
    }
    Ok(keys)
}

/// MASSO displays only 34 characters of MSG text. A numbered library cutter is identified by
/// its tool number; an unnumbered cutter must fit by name or the job is refused.
fn rotary_tool_message(tool: &Tool, zero: ZZero) -> Result<String, String> {
    let cue = if zero == ZZero::Axis {
        if let Some(number) = tool.number { format!("Load T{number}; Z0 axis") } else { format!("Load {}; Z0 axis", comment_text(&tool.name())) }
    } else if let Some(number) = tool.number {
        format!("Load T{number}; Z0 stock top")
    } else {
        format!("Load {}; Z0 top", comment_text(&tool.name()))
    };
    if cue.chars().count() > 34 {
        return Err("wrap tool name is too long for MASSO's 34-character tool-change message; number the tool or shorten its name".into());
    }
    Ok(format!("MSG {cue}"))
}

/// Preserve the established startup bytes; only new inter-operation spindle pauses get a
/// controller-visible MASSO message.
fn rotary_spindle_on(out: &mut Out, rpm: f64, post: &crate::setup::Post) {
    if post.spindle_start == crate::setup::SpindleStart::Pause {
        out.line(&format!("M3 S{rpm:.0}"));
        out.line("MSG Wait for spindle speed");
        out.line("M0");
    } else {
        spindle_on(out, rpm, post);
    }
}

/// What the passes of every operation share: the stock, clearance and plunge gap, the cylinder,
/// its axis and the output's length unit (mm per unit).
struct Wrap<'a> {
    job: &'a crate::setup::JobSetup,
    safe_z: f64,
    plunge_gap: Option<f64>,
    diameter: f64,
    scale: f64,
    axis: WrapAxis,
    length: f64,
}

/// One operation's passes, each from clearance and back to it.
fn write_passes(out: &mut Out, op: &Operation, w: &Wrap) -> Result<(), String> {
    let Wrap { job, diameter, scale, .. } = *w;
    let tool = &op.tool;
    let linear = |mm: f64| format!("{:.8}", mm / scale);
    let radius = if job.z_zero == ZZero::Axis { diameter / 2.0 } else { 0.0 };
    let posted_z = |z: f64| linear(z + radius);
    let angle = |turn: f64| -(turn / diameter) * (360.0 / std::f64::consts::PI);
    // Only the axial word changes with units.
    let (along, _) = w.axis.letters();
    let split = |[x, y, _]: [f64; 3]| if w.axis == WrapAxis::X { (x, y) } else { (y, x) };
    let axis = |p: [f64; 3]| {
        let (axial, turn) = split(p);
        format!("{along}{} A{:.10}", linear(axial), angle(turn))
    };
    let retract = format!("G0 Z{}", posted_z(w.safe_z));
    for pass in &op.passes {
        let first = pass.start().ok_or("empty wrapped pass")?;
        let (first_axial, first_turn) = split(first);
        if !(0.0..=w.length).contains(&first_axial) || !(-720.0..=0.0).contains(&angle(first_turn)) {
            return Err("wrap start is outside stock or A -720..0 degrees".into());
        }
        out.line(&format!("G0 {}", axis(first)));
        let mut at = [first[0], first[1], w.safe_z];
        if let Some(gap) = w.plunge_gap.filter(|&g| g > 0.0 && g < w.safe_z && g / scale >= 1e-8) {
            out.line(&format!("G0 Z{}", posted_z(gap)));
            at[2] = gap;
        }
        let mut travelled = false;
        for mv in &pass.moves {
            let [x, y, z] = mv.to;
            let (axial, turn) = split(mv.to);
            if mv.rapid
                || !(0.0..=w.length).contains(&axial)
                || !(-720.0..=0.0).contains(&angle(turn))
                || !(-job.thickness..=0.0).contains(&z)
                || z <= -diameter / 2.0
            {
                return Err("wrap requires feed moves within stock, A -720..0 degrees and depth above the axis".into());
            }
            if job.z_zero == ZZero::Axis && (z + radius) / scale < 0.00000001 {
                return Err("wrap cut would reach the axis at output precision".into());
            }
            // Time in minutes uses developed millimetres, including the radial part of ramps.
            let planar = (x - at[0]).hypot(y - at[1]);
            let length = planar.hypot(z - at[2]);
            if length == 0.0 {
                continue;
            }
            let plunge = planar == 0.0;
            let f = if plunge { tool.plunge_feed } else { tool.feed } / length;
            if !f.is_finite() || f < 1e-10 {
                return Err("invalid wrap inverse time".into());
            }
            let axes = if plunge { String::new() } else { format!("{} ", axis(mv.to)) };
            // A step too small to show in the output (a pocket's loop joins can leave one): the
            // machine stays where the last written line put it, and so does `at`.
            if (plunge || axis(at) == axis(mv.to)) && posted_z(z) == posted_z(at[2]) {
                continue;
            }
            out.line(&format!("G1 {axes}Z{} F{f:.10}", posted_z(z)));
            travelled |= !plunge;
            at = mv.to;
        }
        if !travelled {
            return Err("wrapped pass has no cutting motion".into());
        }
        out.line(&retract);
    }
    Ok(())
}

/// A closed path more than one turn around the cylinder runs over itself: the part past the
/// seam cuts through the start of the same shape. The message names the toolpath and by how
/// much, for its widest closed pass. Open paths may run on past a turn. This is a geometry rule
/// for every wrapped toolpath, measured on the tool centre; it is separate from, and runs beside,
/// any cutter-sweep limit a toolpath kind adds (a wrapped Pocket's).
pub fn self_overlap(op: &Operation, m: &MachineSetup) -> Option<String> {
    let c = m.circumference()?;
    let around = if m.wrap_axis == WrapAxis::X { 1 } else { 0 };
    let span = op
        .passes
        .iter()
        .filter(|p| closed(p))
        .map(|p| {
            let (lo, hi) = p.moves.iter().fold((f64::MAX, f64::MIN), |(lo, hi), mv| (lo.min(mv.to[around]), hi.max(mv.to[around])));
            hi - lo
        })
        .fold(0.0, f64::max);
    let over = span - c;
    // Exactly one turn meets itself at the seam without crossing.
    (over > 1e-3).then(|| {
        format!(
            "{}: a closed shape spans {span:.3} mm around the {} mm cylinder, more than one turn ({c:.3} mm), and would cut over itself by {over:.3} mm ({:.3}°). Keep closed shapes within one turn",
            op.name,
            m.wrap_diameter.unwrap_or_default(),
            over / c * 360.0
        )
    })
}

/// Whether a pass closes on itself: it ends on a point it already cut through, as a profile's
/// loop does (back at its start, or where a ramp reached depth).
fn closed(p: &Pass) -> bool {
    let pts: Vec<[f64; 2]> = p.moves.iter().map(|m| [m.to[0], m.to[1]]).collect();
    let Some((&end, before)) = pts.split_last() else { return false };
    // Leave out the last segment, which ends there.
    let earlier = &before[..before.len().saturating_sub(1)];
    match earlier {
        [] => false,
        [only] => (only[0] - end[0]).hypot(only[1] - end[1]) < 1e-3,
        _ => earlier.windows(2).any(|w| distance_to_segment(end, w[0], w[1]) < 1e-3),
    }
}

fn distance_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}
