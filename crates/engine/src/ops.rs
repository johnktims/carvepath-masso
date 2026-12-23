//! Toolpath operations beyond V-carving (Profile, Pocket, Drilling, Chamfer,
//! V-carve inlay) and the job G-code writer that runs a list of them, grouped
//! by tool.
//!
//! Every operation works on regions (filled areas with holes) or circles from
//! a sketch, in sketch-plane millimetres, Z0 = top of the stock, cutting down
//! into negative Z.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;

use crate::clearing::{inset, pocket as concentric_loops};
use crate::track::Track;
use crate::{Error, P2, Region, err, point_in_loop, seg_dist, signed_area, simplify};

// ------------------------------------------------------------------ tools ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    EndMill,
    BallNose,
    /// An end mill with rounded corners (`corner_radius`).
    BullNose,
    /// A conical cutter with a ball tip (`tip_radius`, `angle_deg` the included taper angle).
    TaperedBallNose,
    VBit,
    Drill,
    ThreadMill,
    /// A laser: `diameter` is its kerf; it cuts with `power_pct` in `passes` at `feed`.
    Laser,
}

/// A cutter and the speeds it runs at.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Tool {
    pub kind: ToolKind,
    /// Cutting diameter, mm (for a V-bit: its widest diameter, informational).
    pub diameter: f64,
    /// V-bit included angle, degrees.
    pub angle_deg: f64,
    /// V-bit flat tip diameter, mm (0 = pointed).
    pub tip_diameter: f64,
    /// Feed, mm/min.
    pub feed: f64,
    /// Plunge feed, mm/min.
    pub plunge_feed: f64,
    /// Spindle speed, rpm (written as M3 S...).
    pub rpm: f64,
    /// Deepest cut per pass, mm.
    pub pass_depth: f64,
    /// Step-over as a fraction of the diameter; a tapered ball nose's, of its ball tip's
    /// diameter (`stepover_width`).
    pub stepover: f64,
    /// Number of cutting flutes (for chip load).
    pub flutes: u32,
    /// Cutting length, mm (0: not known). Cuts deeper than this are flagged.
    pub flute_length: f64,
    /// Bull nose: corner radius, mm.
    pub corner_radius: f64,
    /// Tapered ball nose: radius of the ball tip, mm.
    pub tip_radius: f64,
    /// The machine's tool number, from the tool library (None: numbered in running order).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    /// The tool library entry it came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_name: Option<String>,
    /// The stable id of the tool library entry it came from (names and numbers can be shared or
    /// change): a clearing tool is found again by it at export. Absent in tools saved before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_id: Option<String>,
    /// The material whose cutting data its feeds and speed are, when it came from the Tool
    /// Database: a G-code export for another material takes that material's instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// Laser: power, % of full.
    #[serde(skip_serializing_if = "is_zero")]
    pub power_pct: f64,
    /// Laser: times round each shape (0 reads as 1).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub passes: u32,
    /// Laser: air assist on while it cuts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub air_assist: bool,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

impl Default for Tool {
    fn default() -> Self {
        Tool {
            kind: ToolKind::EndMill,
            diameter: 3.175,
            angle_deg: 90.0,
            tip_diameter: 0.0,
            feed: 1000.0,
            plunge_feed: 300.0,
            rpm: 18000.0,
            pass_depth: 1.5,
            stepover: 0.4,
            flutes: 2,
            flute_length: 0.0,
            corner_radius: 0.0,
            tip_radius: 0.0,
            number: None,
            library_name: None,
            library_id: None,
            material: None,
            power_pct: 0.0,
            passes: 0,
            air_assist: false,
        }
    }
}

impl Tool {
    pub fn is_laser(&self) -> bool {
        self.kind == ToolKind::Laser
    }
    /// Laser: how many times round each shape.
    pub fn laser_passes(&self) -> u32 {
        self.passes.max(1)
    }
    pub fn radius(&self) -> f64 {
        self.diameter / 2.0
    }
    /// The width `stepover` is a fraction of, mm: a tapered ball nose's ball tip (its cutting
    /// diameter is the far wider taper end), otherwise the diameter.
    pub fn stepover_base(&self) -> f64 {
        if self.kind == ToolKind::TaperedBallNose && self.tip_radius > 0.0 { 2.0 * self.tip_radius } else { self.diameter }
    }
    /// Step-over, mm.
    pub fn stepover_width(&self) -> f64 {
        self.stepover * self.stepover_base()
    }
    pub fn tan_half(&self) -> f64 {
        (self.angle_deg.to_radians() / 2.0).tan()
    }
    /// Height of the cutter's surface above its tip at `r` from its axis, mm: its exact profile.
    /// Beyond the cutting diameter (or a V-bit's width) it is the height at the edge.
    pub fn profile_height(&self, r: f64) -> f64 {
        let big = self.radius().max(1e-9);
        let r = r.abs().min(big);
        match self.kind {
            ToolKind::BallNose => big - (big * big - r * r).max(0.0).sqrt(),
            ToolKind::BullNose => {
                let rc = self.corner_radius.clamp(0.0, big);
                let flat = big - rc;
                if r <= flat { 0.0 } else { rc - (rc * rc - (r - flat).powi(2)).max(0.0).sqrt() }
            }
            ToolKind::TaperedBallNose => {
                // A ball of radius rt, then a cone tangent to it at its half angle.
                let rt = self.tip_radius.max(1e-6);
                let half = (self.angle_deg / 2.0).to_radians().clamp(1e-4, 1.5);
                let r0 = rt * half.cos();
                if r <= r0 { rt - (rt * rt - r * r).max(0.0).sqrt() } else { rt - rt * half.sin() + (r - r0) / half.tan() }
            }
            ToolKind::VBit => {
                let t = self.tip_diameter / 2.0;
                if r <= t { 0.0 } else { (r - t) / self.tan_half().max(1e-9) }
            }
            _ => 0.0,
        }
    }
    /// Chip load, mm per tooth: feed / (rpm x flutes). None without speeds or flutes.
    pub fn chip_load(&self) -> Option<f64> {
        (self.rpm > 0.0 && self.flutes > 0).then(|| self.feed / (self.rpm * self.flutes as f64))
    }
    /// The deepest cut the tool can make: its flute length, and for a V-bit with a known diameter
    /// the depth at which it is full width. None when neither is known.
    pub fn max_cut_depth(&self) -> Option<f64> {
        let mut m = if self.flute_length > 0.0 { Some(self.flute_length) } else { None };
        if self.kind == ToolKind::VBit && self.diameter > self.tip_diameter && self.tan_half() > 0.0 {
            let full = (self.diameter - self.tip_diameter) / (2.0 * self.tan_half());
            m = Some(m.map_or(full, |x: f64| x.min(full)));
        }
        m
    }
    /// A name that tells tools apart in the job ("6.35 mm end mill").
    pub fn name(&self) -> String {
        if let Some(n) = &self.library_name {
            return n.clone();
        }
        match self.kind {
            ToolKind::BullNose => format!("{} mm bull nose (r{})", fmt_num(self.diameter), fmt_num(self.corner_radius)),
            ToolKind::TaperedBallNose => format!("{}deg tapered ball nose (r{} tip)", fmt_num(self.angle_deg), fmt_num(self.tip_radius)),
            ToolKind::EndMill => format!("{} mm end mill", fmt_num(self.diameter)),
            ToolKind::BallNose => format!("{} mm ball nose", fmt_num(self.diameter)),
            ToolKind::Drill => format!("{} mm drill", fmt_num(self.diameter)),
            ToolKind::ThreadMill => format!("{} mm thread mill", fmt_num(self.diameter)),
            ToolKind::Laser => format!("laser ({} mm kerf)", fmt_num(self.diameter)),
            ToolKind::VBit if self.tip_diameter > 0.0 => {
                format!("{}deg V-bit ({} mm flat tip)", fmt_num(self.angle_deg), fmt_num(self.tip_diameter))
            }
            ToolKind::VBit => format!("{}deg V-bit", fmt_num(self.angle_deg)),
        }
    }
    pub(crate) fn validate(&self, what: &str) -> Result<(), Error> {
        let bad = |m: &str| err(format!("{what}: {m}"));
        if self.kind == ToolKind::Laser {
            if !(self.diameter >= 0.0 && self.diameter < 5.0) {
                return bad("the kerf must be 0 to 5 mm");
            }
            if !(self.power_pct > 0.0 && self.power_pct <= 100.0) {
                return bad("laser power must be above 0 and at most 100%");
            }
            if !(self.feed > 0.0) {
                return bad("the laser's speed must be positive");
            }
            if self.passes > 100 {
                return bad("at most 100 passes");
            }
            return Ok(());
        }
        if !(self.diameter > 0.0) && self.kind != ToolKind::VBit {
            return bad("tool diameter must be positive");
        }
        if self.kind == ToolKind::VBit && !(1.0..179.0).contains(&self.angle_deg) {
            return bad("V-bit angle must be between 1 and 179 degrees");
        }
        if self.kind == ToolKind::BullNose && !(self.corner_radius >= 0.0 && self.corner_radius <= self.radius()) {
            return bad("the corner radius must be between 0 and the tool's radius");
        }
        if self.kind == ToolKind::TaperedBallNose && !(self.tip_radius > 0.0 && (0.1..90.0).contains(&self.angle_deg)) {
            return bad("a tapered ball nose needs a tip radius above 0 and a taper angle between 0.1 and 90 degrees");
        }
        if !(self.feed > 0.0 && self.plunge_feed > 0.0) {
            return bad("feeds must be positive");
        }
        if !(self.pass_depth > 0.0) {
            return bad("pass depth must be positive");
        }
        if !(0.05..=0.95).contains(&self.stepover) {
            return bad("step-over must be between 0.05 and 0.95 of the tool diameter");
        }
        Ok(())
    }
}

fn fmt_num(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ------------------------------------------------------------- operations ----

/// One move of the tool: a rapid (G0) or a cutting move (G1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Move {
    pub to: [f64; 3],
    pub rapid: bool,
}

/// A run of moves. The writer rapids to safe Z, then over the first point,
/// feeds down to it, and follows the moves; it lifts to safe Z between passes.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Pass {
    pub moves: Vec<Move>,
}

impl Pass {
    pub(crate) fn cut(points: impl IntoIterator<Item = [f64; 3]>) -> Pass {
        Pass { moves: points.into_iter().map(|to| Move { to, rapid: false }).collect() }
    }
    pub fn start(&self) -> Option<[f64; 3]> {
        self.moves.first().map(|m| m.to)
    }
}

/// A toolpath: one tool, its passes in cutting order.
#[derive(Debug, Clone, Serialize)]
pub struct Operation {
    pub name: String,
    pub tool: Tool,
    pub passes: Vec<Pass>,
    /// Pause at the bottom of each drilled hole, seconds.
    pub dwell_s: f64,
    /// What the operation couldn't do as asked, for the user and the G-code's comments
    /// (`setup::check_tools` puts the operation's name in front). No brackets.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// The warning for picked shapes a toolpath left out whole because `tool` does not fit in
/// them: `uncut` of the `of` shapes. None when every shape was cut.
pub fn uncut_warning(uncut: usize, of: usize, tool: &Tool) -> Option<String> {
    (uncut > 0).then(|| format!("{uncut} of {of} shape{} not cut: the {} does not fit", if of == 1 { "" } else { "s" }, tool.name()))
}

impl Operation {
    /// Cut by a laser: written by `laser::laser_gcode`, never with router moves.
    pub fn is_laser(&self) -> bool {
        self.tool.is_laser()
    }
    pub fn deepest(&self) -> f64 {
        self.passes.iter().flat_map(|p| p.moves.iter()).map(|m| -m.to[2]).fold(0.0, f64::max)
    }
    pub fn cut_length(&self) -> f64 {
        let mut total = 0.0;
        for p in &self.passes {
            for w in p.moves.windows(2) {
                if !w[1].rapid {
                    total += ((w[1].to[0] - w[0].to[0]).powi(2) + (w[1].to[1] - w[0].to[1]).powi(2) + (w[1].to[2] - w[0].to[2]).powi(2)).sqrt();
                }
            }
        }
        total
    }
}

/// Begin `ops` `start` mm below the material's top (a toolpath's start depth): every move goes
/// down by `start`, so the passes and their depths count from there, except a pass's opening
/// rapid, which stays where it was, above the top. The G-code writer reaches each pass from
/// clearance over its first point and feeds (never rapids) below the top, so the tool enters
/// at plunge feed straight down over a point of the toolpath itself, and travels only at
/// clearance. Drilling's peck retracts, straight up and down the hole it is drilling, come to
/// the same height above the start depth as they did above the top. Wherever the material
/// above the start depth is still there, it is cut at plunge feed.
pub fn lower(ops: &mut [Operation], start: f64) {
    if start == 0.0 {
        return;
    }
    for o in ops {
        for p in &mut o.passes {
            for (i, m) in p.moves.iter_mut().enumerate() {
                if !(i == 0 && m.rapid) {
                    m.to[2] -= start;
                }
            }
        }
    }
}

/// Equal pass depths (each ≤ pass_depth) from the top down to `depth`.
pub fn pass_depths(depth: f64, pass_depth: f64) -> Vec<f64> {
    let n = (depth / pass_depth - 1e-9).ceil().max(1.0) as usize;
    (1..=n).map(|k| depth * k as f64 / n as f64).collect()
}

fn len2(a: P2, b: P2) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

// ------------------------------------------------------------------ ramps ----

/// Cut once around a closed ring (first point not repeated) at depth z,
/// entering at start_z (the depth already cleared above, ≥ z) by ramping down
/// along the ring at `angle_deg` (lapping as often as needed), then a full lap
/// at depth so the ramp's shallow part is cut too. Angle 0: start at depth.
/// The result starts at ring[0] and follows the ring's direction.
pub fn ramp_closed(ring: &[P2], z: f64, start_z: f64, angle_deg: f64) -> Vec<[f64; 3]> {
    let n = ring.len();
    let perimeter: f64 = (0..n).map(|i| len2(ring[i], ring[(i + 1) % n])).sum();
    let at = |q: P2, z: f64| [q[0], q[1], z];
    if angle_deg <= 0.0 || n < 2 || perimeter < 1e-6 || start_z - z < 1e-9 {
        let mut out: Vec<[f64; 3]> = ring.iter().map(|&q| at(q, z)).collect();
        out.push(at(ring[0], z));
        return out;
    }
    let slope = angle_deg.to_radians().tan();
    let mut out = vec![at(ring[0], start_z)];
    let mut cur = out[0];
    let mut i = 0;
    loop {
        let next = ring[(i + 1) % n];
        let seg = len2([cur[0], cur[1]], next);
        let z_next = cur[2] - seg * slope;
        if z_next <= z {
            let t = if seg > 0.0 { (cur[2] - z) / slope / seg } else { 0.0 };
            cur = [cur[0] + (next[0] - cur[0]) * t, cur[1] + (next[1] - cur[1]) * t, z];
            out.push(cur);
            break;
        }
        cur = [next[0], next[1], z_next];
        out.push(cur);
        i = (i + 1) % n;
    }
    let end = cur;
    for k in 1..=n {
        out.push(at(ring[(i + k) % n], z));
    }
    out.push(end);
    out
}

/// Cut along an open polyline at depth z, entering from start_z by ramping
/// back and forth along its first segment, then returning to its start at
/// depth. Angle 0 (or a first segment shorter than 0.5 mm): start at depth.
pub fn ramp_open(poly: &[P2], z: f64, start_z: f64, angle_deg: f64) -> Vec<[f64; 3]> {
    let at = |q: P2, z: f64| [q[0], q[1], z];
    let plain = || poly.iter().map(|&q| at(q, z)).collect::<Vec<_>>();
    if angle_deg <= 0.0 || poly.len() < 2 || start_z - z < 1e-9 {
        return plain();
    }
    let (a, b) = (poly[0], poly[1]);
    let seg = len2(a, b);
    if seg < 0.5 {
        return plain();
    }
    let slope = angle_deg.to_radians().tan();
    let mut out = vec![at(a, start_z)];
    let mut zc = start_z;
    let mut forward = true;
    while zc > z + 1e-12 {
        let full_drop = seg * slope;
        let (from, to) = if forward { (a, b) } else { (b, a) };
        if zc - full_drop <= z {
            let t = (zc - z) / full_drop;
            out.push([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, z]);
            zc = z;
        } else {
            zc -= full_drop;
            out.push(at(to, zc));
        }
        forward = !forward;
    }
    out.push(at(a, z));
    out.extend(poly[1..].iter().map(|&q| at(q, z)));
    out
}

// ------------------------------------------------------------------- tabs ----

/// Holding tabs on a closed-loop pass: within each interval of arc length
/// (measured along the ring from its first point, modulo the perimeter) the
/// cut is held up at `tab_top`. Pass points must follow the ring from ring[0].
pub(crate) fn apply_tabs(pass: &[[f64; 3]], perimeter: f64, intervals: &[(f64, f64)], tab_top: f64) -> Vec<[f64; 3]> {
    if intervals.is_empty() || pass.len() < 2 || perimeter <= 0.0 {
        return pass.to_vec();
    }
    let in_tab = |s: f64| {
        let m = s.rem_euclid(perimeter);
        intervals.iter().any(|&(a, b)| (m > a && m < b) || (m + perimeter > a && m + perimeter < b))
    };
    let mut out: Vec<[f64; 3]> = Vec::new();
    let mut s = 0.0;
    for w in pass.windows(2) {
        let (p0, p1) = (w[0], w[1]);
        let l = len2([p0[0], p0[1]], [p1[0], p1[1]]);
        // Interval edges crossed on this segment.
        let mut cuts = vec![0.0, 1.0];
        if l > 0.0 {
            let laps = ((s + l) / perimeter).floor() as i64 + 1;
            for k in 0..=laps {
                for &(a, b) in intervals {
                    for e in [a, b] {
                        let se = e + k as f64 * perimeter;
                        if se > s && se < s + l {
                            cuts.push((se - s) / l);
                        }
                    }
                }
            }
        }
        cuts.sort_by(|x, y| x.total_cmp(y));
        for c in cuts.windows(2) {
            let (t0, t1) = (c[0], c[1]);
            if t1 - t0 < 1e-12 {
                continue;
            }
            let lerp = |t: f64| [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t, p0[2] + (p1[2] - p0[2]) * t];
            let (mut q0, mut q1) = (lerp(t0), lerp(t1));
            if in_tab(s + l * (t0 + t1) / 2.0) {
                q0[2] = q0[2].max(tab_top);
                q1[2] = q1[2].max(tab_top);
            }
            if out
                .last()
                .is_none_or(|&last: &[f64; 3]| (last[0] - q0[0]).abs() > 1e-9 || (last[1] - q0[1]).abs() > 1e-9 || (last[2] - q0[2]).abs() > 1e-9)
            {
                out.push(q0);
            }
            out.push(q1);
        }
        s += l;
    }
    out
}

/// The shape of a tab along the cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabShape {
    /// The tool stops, lifts straight up, crosses the tab and plunges again.
    #[default]
    Flat,
    /// The tool ramps up onto the tab and down the far side without stopping.
    Ramped,
}

/// The slope of a ramped tab's sides (rise over run): the steepest at which the tool, at its
/// feed rate, goes down no faster than its plunge rate, and never steeper than 45°.
fn tab_slope(tool: &Tool) -> f64 {
    let r = (tool.plunge_feed / tool.feed).clamp(0.01, 1.0);
    (r.asin().min(std::f64::consts::FRAC_PI_4)).tan()
}

/// Ramped tabs on a closed-loop pass: the cut is held up at `tab_top` within each interval
/// (as `apply_tabs`), and on either side rises to it at `slope`, so the tool never stops.
fn apply_ramped_tabs(pass: &[[f64; 3]], perimeter: f64, intervals: &[(f64, f64)], tab_top: f64, slope: f64) -> Vec<[f64; 3]> {
    if intervals.is_empty() || pass.len() < 2 || perimeter <= 0.0 || slope <= 0.0 {
        return pass.to_vec();
    }
    let deepest = pass.iter().map(|q| q[2]).fold(f64::MAX, f64::min);
    // Beyond this far from a tab its ramp is below the whole pass.
    let reach = ((tab_top - deepest) / slope).max(0.0);
    let mut out: Vec<[f64; 3]> = Vec::new();
    let mut s = 0.0;
    for w in pass.windows(2) {
        let (p0, p1) = (w[0], w[1]);
        let l = len2([p0[0], p0[1]], [p1[0], p1[1]]);
        // The tabs (as arc-length intervals on this lap or a neighbouring one) near this move.
        let laps = ((s + l) / perimeter).floor() as i64 + 1;
        let mut near: Vec<(f64, f64)> = Vec::new();
        let mut cuts = vec![0.0, 1.0];
        for k in -1..=laps {
            for &(a, b) in intervals {
                let (a, b) = (a + k as f64 * perimeter, b + k as f64 * perimeter);
                if b + reach < s || a - reach > s + l {
                    continue;
                }
                near.push((a, b));
                if l > 0.0 {
                    cuts.extend([a - reach, a, b, b + reach].into_iter().filter(|&e| e > s && e < s + l).map(|e| (e - s) / l));
                }
            }
        }
        if near.is_empty() {
            for q in [p0, p1] {
                if out.last() != Some(&q) {
                    out.push(q);
                }
            }
            s += l;
            continue;
        }
        // The height along the move: the pass's, or a tab's where that is higher. Each is linear
        // between the cuts, so the highest bends only where two of them cross.
        let pass_z = |t: f64| p0[2] + (p1[2] - p0[2]) * t;
        let tab_z = |(a, b): (f64, f64), t: f64| {
            let x = s + l * t;
            tab_top - slope * (a - x).max(x - b).max(0.0)
        };
        cuts.sort_by(|x, y| x.total_cmp(y));
        let mut ts = cuts.clone();
        for c in cuts.windows(2) {
            let (t0, t1) = (c[0], c[1]);
            if t1 - t0 < 1e-12 {
                continue;
            }
            let lines: Vec<(f64, f64)> =
                std::iter::once((pass_z(t0), pass_z(t1))).chain(near.iter().map(|&iv| (tab_z(iv, t0), tab_z(iv, t1)))).collect();
            for i in 0..lines.len() {
                for j in i + 1..lines.len() {
                    let (d0, d1) = (lines[i].0 - lines[j].0, lines[i].1 - lines[j].1);
                    if d0 * d1 < 0.0 {
                        ts.push(t0 + (t1 - t0) * d0 / (d0 - d1));
                    }
                }
            }
        }
        ts.sort_by(|x, y| x.total_cmp(y));
        for t in ts {
            let z = near.iter().map(|&iv| tab_z(iv, t)).fold(pass_z(t), f64::max);
            let q = [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t, z];
            if out
                .last()
                .is_none_or(|&last: &[f64; 3]| (last[0] - q[0]).abs() > 1e-9 || (last[1] - q[1]).abs() > 1e-9 || (last[2] - q[2]).abs() > 1e-9)
            {
                out.push(q);
            }
        }
        s += l;
    }
    out
}

// ---------------------------------------------------------------- profile ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Cut outside the region (the region is the part).
    Outside,
    /// Cut inside the region (the region is a hole or opening).
    Inside,
    /// Tool centre on the outline.
    On,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Climb,
    Conventional,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ProfileParams {
    pub tool: Tool,
    /// Cut depth, mm (to the bottom of the material for a cut-out).
    pub depth: f64,
    pub side: Side,
    pub direction: Direction,
    /// Material left on the part, mm (negative cuts into it).
    pub allowance: f64,
    /// Ramp-in angle along the path, degrees (0: plunge).
    pub ramp_angle_deg: f64,
    /// Holding tabs per closed loop (0: none), when `tab_spacing` is 0.
    pub tabs: usize,
    /// One tab every this far along each loop, mm (0: `tabs` per loop instead).
    pub tab_spacing: f64,
    pub tab_shape: TabShape,
    /// Move each tab, where there is room, onto a straight stretch of the cut, off corners and
    /// curves, where it is easier to clean up.
    pub tab_avoid_corners: bool,
    /// Tab length along the cut (the material left), mm.
    pub tab_length: f64,
    /// Tab thickness (height left above the bottom of the cut), mm.
    pub tab_thickness: f64,
    /// Tabs placed one by one, besides the automatic ones: points on the shapes' outlines, in the
    /// sketch's coordinates (see [`crate::placed_tabs`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub placed_tabs: Vec<P2>,
    /// Material left on the wall by the passes down, then cut away by one last pass at full
    /// depth, mm (0: none). Inside and outside only.
    pub final_pass: f64,
    pub step: f64,
}

impl Default for ProfileParams {
    fn default() -> Self {
        ProfileParams {
            tool: Tool::default(),
            depth: 6.0,
            side: Side::Outside,
            direction: Direction::Climb,
            allowance: 0.0,
            ramp_angle_deg: 3.0,
            tabs: 0,
            tab_spacing: 0.0,
            tab_shape: TabShape::Flat,
            tab_avoid_corners: false,
            tab_length: 6.0,
            tab_thickness: 1.5,
            placed_tabs: Vec::new(),
            final_pass: 0.0,
            step: 0.15,
        }
    }
}

/// Orient a loop for the cutting direction. With a clockwise spindle, climb
/// milling keeps the material on the tool's right. `material_inside` says
/// whether the material is inside this loop (to its left when the loop runs
/// counter-clockwise).
pub(crate) fn orient(mut ring: Vec<P2>, material_inside: bool, dir: Direction) -> Vec<P2> {
    if runs_other_way(&ring, material_inside, dir) {
        ring.reverse();
    }
    ring
}

/// Whether a loop runs against the direction it is to be cut in.
fn runs_other_way(ring: &[P2], material_inside: bool, dir: Direction) -> bool {
    let ccw = signed_area(ring) > 0.0;
    // Material on the right when the material is inside a clockwise loop, or
    // outside a counter-clockwise one.
    let material_right = material_inside != ccw;
    let want_right = dir == Direction::Climb;
    material_right != want_right
}

/// Offset loops for a cut on `side` of the region at tool-centre distance d,
/// each with whether the material is inside it.
pub(crate) fn side_loops(region: &Region, side: Side, d: f64, step: f64) -> Vec<(Vec<P2>, bool)> {
    let signed = match side {
        Side::Outside | Side::On => -d,
        Side::Inside => d,
    };
    let loops = if side == Side::On && d.abs() < 1e-12 {
        region.loops().cloned().collect::<Vec<_>>()
    } else {
        inset(&region.outer, &region.holes, signed, step)
    };
    loops
        .into_iter()
        .map(|l| {
            // Loops of the offset shape run CCW around filled area, CW around
            // holes. Outside: the material is the region, inside the filled
            // area. Inside: the material is outside the region.
            let ccw = signed_area(&l) > 0.0;
            let material_inside = match side {
                Side::Outside | Side::On => ccw,
                Side::Inside => !ccw,
            };
            (l, material_inside)
        })
        .collect()
}

/// A Profile's tabs on its cut, mm.
struct TabPlan {
    /// The height the cut is held up at.
    top: f64,
    /// The slope of a ramped tab's sides.
    slope: f64,
    /// The stretch held up: the tab plus the tool's width.
    lift: f64,
    /// The same with a ramped tab's ramps either side.
    span: f64,
}

impl TabPlan {
    fn of(p: &ProfileParams) -> TabPlan {
        let lift = p.tab_length + p.tool.diameter;
        let slope = tab_slope(&p.tool);
        let span = lift + if p.tab_shape == TabShape::Ramped { 2.0 * p.tab_thickness / slope } else { 0.0 };
        TabPlan { top: -(p.depth - p.tab_thickness), slope, lift, span }
    }
    /// The automatic tabs asked for on a loop this long.
    fn wanted(&self, perimeter: f64, p: &ProfileParams) -> usize {
        if p.tab_spacing > 0.0 { ((perimeter / p.tab_spacing).round() as usize).max(1) } else { p.tabs }
    }
    /// As many as fit with some cut between them: a loop too short for all of them gets fewer.
    fn fit(&self, perimeter: f64, p: &ProfileParams) -> usize {
        self.wanted(perimeter, p).min(((perimeter / self.span).ceil() as usize).saturating_sub(1))
    }
    /// The automatic tabs' centres on a loop, evenly spaced.
    fn even(&self, ring: &[P2], p: &ProfileParams) -> Vec<P2> {
        tab_centres(ring, self.fit(ring_length(ring), p), self.span, p.tab_avoid_corners)
    }
}

/// How far the tool's centre runs outside a Profile's outline, mm.
fn side_offset(p: &ProfileParams) -> f64 {
    if p.side == Side::On { 0.0 } else { p.tool.radius() + p.allowance }
}

/// Where a Profile's placed tabs go on its cut, in their order, and what is wrong with any that
/// can't be cut as asked: what [`profile`] cuts and warns of.
pub fn tab_spots(regions: &[Region], p: &ProfileParams) -> Vec<crate::placed_tabs::Spot> {
    if p.placed_tabs.is_empty() {
        return Vec::new();
    }
    let cuts: Vec<ShapeCut> = regions.iter().map(|r| ShapeCut::of(r, p)).collect();
    check_tabs(regions, p, &cuts).0
}

/// One shape's loops in a Profile, and its automatic tabs on them.
struct ShapeCut {
    /// The outline cut last, each loop with whether the material is inside it.
    finals: Vec<(Vec<P2>, bool)>,
    /// The automatic tabs on each loop of it.
    tabs: Vec<Vec<P2>>,
    /// The outline the passes down follow, `final_pass` further out or the same, its loops in the
    /// direction they are cut.
    down: Vec<Vec<P2>>,
    /// Which of those loops that turned round.
    turned: Vec<bool>,
    /// With a final pass, the stretches of `down` lifted beside the automatic tabs.
    beside: Vec<Vec<(f64, f64)>>,
}

impl ShapeCut {
    fn of(region: &Region, p: &ProfileParams) -> ShapeCut {
        let plan = TabPlan::of(p);
        let (d, last) = (side_offset(p), if p.side == Side::On { 0.0 } else { p.final_pass });
        let finals = side_loops(region, p.side, d, p.step);
        let rough = if last > 0.0 { side_loops(region, p.side, d + last, p.step) } else { finals.clone() };
        let turned: Vec<bool> = rough.iter().map(|(ring, inside)| runs_other_way(ring, *inside, p.direction)).collect();
        let down: Vec<Vec<P2>> = rough.into_iter().map(|(ring, inside)| orient(ring, inside, p.direction)).collect();
        // Spaced from a loop's first point, which turning it round changes: without a final pass
        // they are spaced along the loop as it is cut.
        let tabs: Vec<Vec<P2>> = if last > 0.0 {
            finals.iter().map(|(ring, _)| plan.even(ring, p)).collect()
        } else {
            down.iter().map(|ring| plan.even(ring, p)).collect()
        };
        let beside = if last > 0.0 {
            intervals_beside(&finals, &tabs, &down, plan.lift, p.tool.radius(), 6.0 * last + p.step)
        } else {
            vec![Vec::new(); down.len()]
        };
        ShapeCut { finals, tabs, down, turned, beside }
    }
}

/// What a Profile with tabs takes to calculate, to refuse one that is too large with what to do
/// about it: SolidCraft stops a plugin that goes over its fuel (computation) or memory without
/// letting it say anything.
///
/// The rates were measured on the plugin's build, on circles, wavy shapes and squares of several
/// sizes, numbers of tabs and passes. For fuel they are out by up to a quarter either way, so a job
/// is refused well before the limit; for memory they are much nearer.
struct Work {
    shapes: usize,
    /// Of the loops followed, on the final pass and the passes down.
    points: f64,
    /// Those points again for each time they are cut.
    cut: f64,
    tabs: f64,
    /// Each tab's loop's points, all together.
    looked_at: f64,
    final_pass: bool,
}

/// The most of the plugin's 100,000,000,000 fuel and 128 MiB a Profile with tabs may be expected to
/// take. The rest is for its drawing and for being out.
const MOST_FUEL: f64 = 78e9;
const MOST_MEMORY: f64 = 116.0 * 1024.0 * 1024.0;

impl Work {
    fn of(cuts: &[ShapeCut], p: &ProfileParams) -> Work {
        let finals = cuts.iter().flat_map(|c| &c.finals).map(|f| f.0.len()).sum::<usize>() as f64;
        let down = cuts.iter().flat_map(|c| &c.down).map(Vec::len).sum::<usize>() as f64;
        let final_pass = p.side != Side::On && p.final_pass > 0.0;
        let loops = cuts.iter().map(|c| c.finals.len()).sum::<usize>().max(1) as f64;
        let on_loops = cuts.iter().flat_map(|c| c.finals.iter().zip(&c.tabs)).map(|(f, tabs)| f.0.len() * tabs.len()).sum::<usize>() as f64;
        let placed = p.placed_tabs.len() as f64;
        Work {
            shapes: cuts.len(),
            points: finals + down,
            cut: down * pass_depths(p.depth, p.tool.pass_depth).len() as f64 + if final_pass { finals } else { 0.0 },
            tabs: placed + cuts.iter().flat_map(|c| &c.tabs).map(Vec::len).sum::<usize>() as f64,
            looked_at: on_loops + placed * finals / loops,
            final_pass,
        }
    }

    /// Refuses the job if it is too large, with the `moves` that `done` of its shapes take.
    fn check(&self, moves: usize, done: usize) -> Result<(), Error> {
        let either = |without: f64, with: f64| if self.final_pass { with } else { without };
        let share = |moves: f64| {
            let fuel = self.points * either(16_000.0, 27_800.0)
                + self.cut * 1_850.0
                + self.looked_at * either(410.0, 2_480.0)
                + self.tabs * 3.6e6
                + moves * 22_000.0;
            let memory = (self.points * either(40.0, 56.0)).max(moves * 84.0);
            (fuel / MOST_FUEL).max(memory / MOST_MEMORY)
        };
        if share(moves as f64) <= 1.0 {
            return Ok(());
        }
        // How many would fit, with the moves the rest are likely to take.
        let all = if done > 0 { moves as f64 * self.shapes as f64 / done as f64 } else { self.cut / 10.0 };
        let fit = (0.9 * self.shapes as f64 / share(all).max(1.0)) as usize;
        if fit == 0 || self.shapes == 1 {
            return err("profile: this is too much to calculate with tabs. Use fewer tabs or a deeper pass depth, or make the shape simpler");
        }
        err(format!(
            "profile: these {} shapes are too many to calculate at once with tabs. Pick about {fit} for this toolpath and cut the rest with more \
             Profile toolpaths, then export the G-code of one toolpath at a time",
            self.shapes
        ))
    }
}

/// Where the placed tabs go, as [`tab_spots`], and the automatic tabs that hold by too little.
fn check_tabs(regions: &[Region], p: &ProfileParams, cuts: &[ShapeCut]) -> (Vec<crate::placed_tabs::Spot>, crate::placed_tabs::Weak) {
    let plan = TabPlan::of(p);
    let d = side_offset(p);
    let last = if p.side == Side::On { 0.0 } else { p.final_pass };
    let loops: Vec<Vec<&[P2]>> = cuts.iter().map(|c| c.finals.iter().map(|(ring, _)| ring.as_slice()).collect()).collect();
    let automatic: Vec<Vec<Vec<P2>>> = cuts.iter().map(|c| c.tabs.clone()).collect();
    let down: Vec<Vec<&[P2]>> = if last > 0.0 { cuts.iter().map(|c| c.down.iter().map(Vec::as_slice).collect()).collect() } else { Vec::new() };
    let beside: Vec<Vec<Vec<(f64, f64)>>> = cuts.iter().map(|c| c.beside.clone()).collect();
    let cut = crate::placed_tabs::Cut {
        loops: &loops,
        down: &down,
        automatic: &automatic,
        beside: &beside,
        offset: if p.side == Side::Inside { -d } else { d },
        lift: plan.lift,
        span: plan.span,
        tool_diameter: p.tool.diameter,
        last,
        within: 6.0 * last + p.step,
        sheet_outside: p.side != Side::Inside,
    };
    crate::placed_tabs::spots(regions, &p.placed_tabs, &cut)
}

/// The placed tabs on the cut, and the weak automatic ones. A placed tab no longer on an outline is
/// refused: without it the part would be cut free where a tab was counted on.
fn place_tabs(regions: &[Region], p: &ProfileParams, cuts: &[ShapeCut]) -> Result<(Vec<crate::placed_tabs::Spot>, crate::placed_tabs::Weak), Error> {
    if p.tabs == 0 && p.tab_spacing <= 0.0 && p.placed_tabs.is_empty() {
        return Ok(Default::default());
    }
    let (spots, weak) = check_tabs(regions, p, cuts);
    let stale: Vec<usize> =
        spots.iter().enumerate().filter(|(_, s)| s.trouble == Some(crate::placed_tabs::Trouble::Stale)).map(|(i, _)| i + 1).collect();
    if !stale.is_empty() {
        return err(format!(
            "{} of {} no longer on the outline of a shape that is cut: the shapes, or which are picked, changed. Move or delete {} with Profile Tabs",
            crate::placed_tabs::numbered(&stale),
            if stale.len() == 1 { format!("{} is", spots.len()) } else { format!("{} are", spots.len()) },
            if stale.len() == 1 { "it" } else { "them" }
        ));
    }
    Ok((spots, weak))
}

/// Where a Profile's automatic tabs are, as points on the outlines, to place them one by one.
pub fn automatic_tabs(regions: &[Region], p: &ProfileParams) -> Vec<P2> {
    regions
        .iter()
        .flat_map(|region| {
            let centres: Vec<P2> = ShapeCut::of(region, p).tabs.concat();
            let outlines: Vec<Track> = region.loops().map(|ring| Track::new(ring)).collect();
            centres.into_iter().filter_map(|c| crate::placed_tabs::nearest_on(&outlines, c)).map(|(q, _)| q).collect::<Vec<_>>()
        })
        .collect()
}

pub fn profile(regions: &[Region], p: &ProfileParams) -> Result<Operation, Error> {
    p.tool.validate("profile")?;
    if !(p.depth > 0.0) {
        return err("profile: depth must be positive");
    }
    if !(p.tab_spacing >= 0.0) {
        return err("profile: the tab spacing can't be negative");
    }
    let tabs_on = p.tabs > 0 || p.tab_spacing > 0.0 || !p.placed_tabs.is_empty();
    if tabs_on && !(p.tab_thickness > 0.0 && p.tab_thickness < p.depth && p.tab_length > 0.0) {
        return err("profile: tabs need a length and a thickness less than the cut depth");
    }
    if !(p.final_pass >= 0.0) {
        return err("profile: the final pass can't be negative");
    }
    let last = if p.side == Side::On { 0.0 } else { p.final_pass };
    if p.side == Side::On && p.final_pass > 0.0 {
        return err("profile: a final pass needs Side inside or outside (on the line leaves nothing to take off)");
    }
    if last > 0.0 && last >= p.tool.radius() {
        return err("profile: the final pass must be less than the tool's radius");
    }
    let depths = pass_depths(p.depth, p.tool.pass_depth);
    let plan = TabPlan::of(p);
    let (tab_top, lift, slope, span) = (plan.top, plan.lift, plan.slope, plan.span);
    let wanted = |perimeter: f64| plan.wanted(perimeter, p);
    let fit = |perimeter: f64| plan.fit(perimeter, p);
    let with_tabs = |pts: Vec<[f64; 3]>, perimeter: f64, intervals: &[(f64, f64)]| match p.tab_shape {
        TabShape::Flat => apply_tabs(&pts, perimeter, intervals, tab_top),
        TabShape::Ramped => apply_ramped_tabs(&pts, perimeter, intervals, tab_top, slope),
    };
    let cuts: Vec<ShapeCut> = regions.iter().map(|r| ShapeCut::of(r, p)).collect();
    let work = tabs_on.then(|| Work::of(&cuts, p));
    if let Some(work) = &work {
        work.check(0, 0)?;
    }
    let (placed, weak) = place_tabs(regions, p, &cuts)?;
    // Loops with fewer tabs than asked (and the fewest any got), and loops with none.
    let (mut fewer, mut fewest, mut bare) = (0, usize::MAX, 0);
    // Each outline is cut to full depth before the next, a shape's holes before its outline.
    // With a final pass, the passes down follow an outline `last` further from the part, and the
    // final pass the outline itself, once at full depth. Tabs are placed on the final outline,
    // and the passes down lift beside them.
    let mut passes: Vec<Pass> = Vec::new();
    let mut moves = 0;
    // Shapes the tool does not fit in (an inside cut of a hole narrower than the tool).
    let mut uncut = 0;
    for (r, (region, cut)) in regions.iter().zip(cuts).enumerate() {
        let before = passes.len();
        let ShapeCut { finals, tabs, down, turned, beside: mut tabs_down } = cut;
        // As the outline has them.
        let rough: Vec<Vec<P2>> =
            down.iter().zip(turned).map(|(ring, turned)| if turned { ring.iter().rev().copied().collect() } else { ring.clone() }).collect();
        for (ring, _) in &finals {
            let perimeter = ring_length(ring);
            match (wanted(perimeter), fit(perimeter)) {
                (w, 0) if w > 0 => bare += 1,
                (w, n) if n < w => (fewer, fewest) = (fewer + 1, fewest.min(n)),
                _ => {}
            }
        }
        // The tabs placed on this shape, on the final outline's loops and on the passes down.
        let placed_on =
            |l: usize| -> Vec<P2> { placed.iter().flat_map(|s| &s.centres).filter(|c| (c.shape, c.ring) == (r, l)).map(|c| c.at).collect() };
        let mut placed_down: Vec<Vec<P2>> = if last > 0.0 { vec![Vec::new(); rough.len()] } else { (0..rough.len()).map(placed_on).collect() };
        if last > 0.0 && placed.iter().flat_map(|s| &s.centres).any(|c| c.shape == r) {
            let tracks: Vec<Track> = rough.iter().map(|ring| Track::new(ring)).collect();
            for c in placed.iter().flat_map(|s| &s.centres).filter(|c| c.shape == r).map(|c| c.at) {
                // Beside it, `last` further out: more in a sharp corner, where the loops meet.
                let beside = (0..rough.len()).map(|l| (l, tracks[l].nearest(c))).min_by(|x, y| x.1.1.total_cmp(&y.1.1));
                if let Some((l, (s, _))) = beside.filter(|b| b.1.1 <= 6.0 * last + p.step) {
                    placed_down[l].push(tracks[l].at(s));
                }
            }
        }
        // The shape's holes before its outline, so the part is still held while they are cut:
        // the most deeply nested loops first, each level's passes down and then its final pass.
        // A shape without holes keeps one level, and today's order, even where the cutter bridges
        // a narrow opening and its offset has a loop inside another.
        let nest = |rings: &[Vec<P2>]| -> Vec<usize> {
            if region.holes.is_empty() {
                return vec![0; rings.len()];
            }
            rings.iter().map(|r| crate::laser::depth_of(r, rings)).collect()
        };
        let (finals, final_inside): (Vec<Vec<P2>>, Vec<bool>) = finals.into_iter().unzip();
        let (rough_nest, final_nest) = (nest(&rough), nest(&finals));
        let mut levels: Vec<usize> = rough_nest.iter().chain(&final_nest).copied().collect();
        levels.sort_unstable_by(|a, b| b.cmp(a));
        levels.dedup();
        for level in levels {
            for (l, (ring, _)) in down.iter().zip(&rough_nest).enumerate().filter(|(_, (_, n))| **n == level) {
                let perimeter = ring_length(ring);
                let mut intervals = if last > 0.0 { std::mem::take(&mut tabs_down[l]) } else { tab_intervals(ring, &tabs[l], 1e-6, lift) };
                intervals.extend(intervals_once_round(ring, &placed_down[l], lift));
                let mut prev = 0.0;
                for &depth in &depths {
                    let pts = ramp_closed(ring, -depth, -prev, p.ramp_angle_deg);
                    let pts = if !intervals.is_empty() && -depth < tab_top { with_tabs(pts, perimeter, &intervals) } else { pts };
                    passes.push(Pass::cut(simplify(&pts, 0.002)));
                    prev = depth;
                }
            }
            if last > 0.0 {
                for (l, (ring, _)) in finals.iter().zip(&final_nest).enumerate().filter(|(_, (_, n))| **n == level) {
                    let ring = orient(ring.clone(), final_inside[l], p.direction);
                    let perimeter = ring_length(&ring);
                    let mut intervals = intervals_once_round(&ring, &tabs[l], lift);
                    intervals.extend(intervals_once_round(&ring, &placed_on(l), lift));
                    // Down the cleared slot beside the wall, then once round at full depth.
                    let pts = ramp_closed(&ring, -p.depth, -p.depth, 0.0);
                    let pts = if !intervals.is_empty() { with_tabs(pts, perimeter, &intervals) } else { pts };
                    passes.push(Pass::cut(simplify(&pts, 0.002)));
                }
            }
        }
        if passes.len() == before {
            uncut += 1;
        }
        if let Some(work) = &work {
            moves += passes[before..].iter().map(|pass| pass.moves.len()).sum::<usize>();
            work.check(moves, r + 1)?;
        }
    }
    let mut warnings: Vec<String> = uncut_warning(uncut, regions.len(), &p.tool).into_iter().collect();
    // No brackets: G-code comments can't hold them.
    let shapes = |n: usize| if n == 1 { "1 shape is".to_string() } else { format!("{n} shapes are") };
    if bare > 0 {
        warnings.push(format!("{} too short for a tab and will cut free: each tab takes {span:.1} mm of the cut", shapes(bare)));
    }
    if fewer > 0 {
        let had = if fewer == 1 { "1 shape has".to_string() } else { format!("{fewer} shapes have") };
        warnings.push(format!("{had} room for fewer tabs than asked, as few as {fewest}"));
    }
    warnings.extend(crate::placed_tabs::weak_warnings(weak, p.tab_avoid_corners));
    warnings.extend(crate::placed_tabs::warnings(&placed));
    Ok(Operation { name: "Profile".into(), tool: p.tool.clone(), passes, dwell_s: 0.0, warnings })
}

/// Within this of a straight line, a stretch of a loop counts as straight, mm. Sketch lines stay
/// exactly straight; an arc's first sample is further off than this even on a 25 mm radius
/// (0.15 mm steps put it 0.00045 mm off), so a tab doesn't creep onto it.
const STRAIGHT_TOL: f64 = 1e-4;

/// The straight stretches of a closed ring, as arc-length intervals from its first point (the
/// end may pass the perimeter when a stretch runs over the first point).
fn straight_stretches(ring: &[P2]) -> Vec<(f64, f64)> {
    let n = ring.len();
    if n < 3 {
        return Vec::new();
    }
    let at = |i: usize| ring[i % n];
    let mut cum = vec![0.0; n + 1];
    for i in 0..n {
        cum[i + 1] = cum[i] + len2(at(i), at(i + 1));
    }
    // Start at the sharpest turn, so that no straight stretch is split by the starting point.
    let turn = |i: usize| {
        let (a, b, c) = (at(i + n - 1), at(i), at(i + 1));
        let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
        (u[0] * v[1] - u[1] * v[0]).atan2(u[0] * v[0] + u[1] * v[1]).abs()
    };
    let start = (0..n).max_by(|&a, &b| turn(a).total_cmp(&turn(b))).unwrap_or(0);
    // Arc length of the k-th point from `start`, measured from ring[0].
    let s_of = |k: usize| {
        let i = start + k;
        if i <= n { cum[i] } else { cum[n] + cum[i - n] }
    };
    let off_line = |a: P2, b: P2, q: P2| {
        let l = len2(a, b);
        if l == 0.0 { len2(a, q) } else { ((b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])).abs() / l }
    };
    let mut out = Vec::new();
    let mut k0 = 0;
    while k0 < n {
        // Grow the stretch from point k0 while every point between stays on the line.
        let mut k1 = k0 + 1;
        while k1 < n && (k0 + 1..=k1).all(|k| off_line(at(start + k0), at(start + k1 + 1), at(start + k)) <= STRAIGHT_TOL) {
            k1 += 1;
        }
        out.push((s_of(k0), s_of(k1)));
        k0 = k1;
    }
    out
}

/// Where `n` tabs go on a closed ring: evenly spaced, and with `avoid_corners` each moved onto
/// the nearest straight stretch that holds its whole `span`. A tab moves at most half the room
/// its neighbours leave it, so tabs never meet; one with no such stretch in reach stays put.
pub(crate) fn tab_centres(ring: &[P2], n: usize, span: f64, avoid_corners: bool) -> Vec<P2> {
    let track = Track::new(ring);
    let perimeter = track.length();
    if n == 0 || perimeter <= 0.0 {
        return Vec::new();
    }
    let even = (0..n).map(|k| perimeter * (k as f64 + 0.5) / n as f64);
    if !avoid_corners {
        return even.map(|s| track.at(s)).collect();
    }
    let room: Vec<(f64, f64)> =
        straight_stretches(ring).into_iter().filter(|&(a, b)| b - a >= span).map(|(a, b)| (a + span / 2.0, b - span / 2.0)).collect();
    let reach = ((perimeter / n as f64 - span) / 2.0).max(0.0);
    even.map(|s| {
        let moved = room
            .iter()
            .flat_map(|&(a, b)| [-perimeter, 0.0, perimeter].map(|k| s.clamp(a + k, b + k)))
            .min_by(|x, y| (x - s).abs().total_cmp(&(y - s).abs()))
            .filter(|c| (c - s).abs() <= reach + 1e-9);
        track.at(moved.unwrap_or(s).rem_euclid(perimeter))
    })
    .collect()
}

pub(crate) fn ring_length(ring: &[P2]) -> f64 {
    let n = ring.len();
    (0..n).map(|i| len2(ring[i], ring[(i + 1) % n])).sum()
}

/// The stretches of `ring` (arc length) lifted for the tabs centred at `centres`, `lift` long:
/// those of the centres within `within` of the ring.
pub(crate) fn tab_intervals(ring: &[P2], centres: &[P2], within: f64, lift: f64) -> Vec<(f64, f64)> {
    if centres.is_empty() {
        return Vec::new();
    }
    let track = Track::new(ring);
    centres.iter().map(|&c| track.nearest(c)).filter(|&(_, dist)| dist <= within).map(|(at, _)| (at - lift / 2.0, at + lift / 2.0)).collect()
}

/// [`tab_intervals`] for tabs whose centres are on `ring` but anywhere along it.
fn intervals_once_round(ring: &[P2], centres: &[P2], lift: f64) -> Vec<(f64, f64)> {
    at_both_ends(tab_intervals(ring, centres, 1e-6, lift), ring_length(ring))
}

/// A tab can lie over the ring's first point, either way: it is given at both ends of the ring, so
/// that a pass once round lifts for the part of it at each.
fn at_both_ends(mut v: Vec<(f64, f64)>, perimeter: f64) -> Vec<(f64, f64)> {
    let before = v.iter().filter(|i| i.0 < 0.0).map(|i| (i.0 + perimeter, i.1 + perimeter));
    let after = v.iter().filter(|i| i.1 > perimeter).map(|i| (i.0 - perimeter, i.1 - perimeter));
    let over: Vec<(f64, f64)> = before.chain(after).collect();
    v.extend(over);
    v
}

/// From `a` to `b` along a closed ring, the short way round: negative against its direction.
fn short_way(a: f64, b: f64, perimeter: f64) -> f64 {
    let d = (b - a).rem_euclid(perimeter);
    if d > perimeter / 2.0 { d - perimeter } else { d }
}

/// The stretches of each of the `down` loops (arc length) to lift beside the tabs centred at
/// `centres` on each of the `finals`, so that the passes down leave as much of a tab as the final
/// pass does: all that runs beside the stretch the final pass lifts for (longer round an outer
/// corner), at least the plan's `lift` (an inside corner is shorter), and on until the cutter
/// is as clear of the tab as in the final pass. A `down` loop further than `within` from the
/// final one does not run beside it.
fn intervals_beside(finals: &[(Vec<P2>, bool)], centres: &[Vec<P2>], down: &[Vec<P2>], lift: f64, radius: f64, within: f64) -> Vec<Vec<(f64, f64)>> {
    const STEP: f64 = 0.25;
    let tracks: Vec<Track> = down.iter().map(|ring| Track::new(ring)).collect();
    let beside = |q: P2| {
        let near = tracks.iter().map(|track| track.nearest(q)).enumerate().min_by(|x, y| x.1.1.total_cmp(&y.1.1));
        near.filter(|(_, (_, d))| *d <= within).map(|(l, (s, _))| (l, s))
    };
    let mut out = vec![Vec::new(); down.len()];
    for ((ring, _), centres) in finals.iter().zip(centres) {
        let track = Track::new(ring);
        let perimeter = track.length();
        for &c in centres {
            let middle = track.nearest(c).0;
            // Evenly along `length` of the final loop, the tab in the middle.
            let along = |length: f64| -> Vec<P2> {
                let n = (length / STEP).ceil().max(1.0) as usize;
                (0..=n).map(|k| track.at((middle + length * (k as f64 / n as f64 - 0.5)).rem_euclid(perimeter))).collect()
            };
            let (lifted, tab) = (along(lift), along(lift - 2.0 * radius));
            let clear = |q: P2| tab.iter().map(|&t| len2(t, q)).fold(f64::MAX, f64::min);
            let ends = [lifted[0], lifted[lifted.len() - 1]];
            // On each loop: the first and last place beside the tab, and the latest looked at.
            let mut found: Vec<Option<(f64, f64, f64)>> = vec![None; down.len()];
            for (l, s) in lifted.iter().filter_map(|&q| beside(q)) {
                let (a, b, before) = found[l].unwrap_or((s, s, s));
                let s = before + short_way(before, s, tracks[l].length());
                found[l] = Some((a.min(s), b.max(s), s));
            }
            let centre = beside(c);
            for (l, f) in found.into_iter().enumerate() {
                let Some((mut a, mut b, _)) = f else { continue };
                let length = tracks[l].length();
                if let Some((_, s)) = centre.filter(|c| c.0 == l) {
                    let s = (a + b) / 2.0 + short_way((a + b) / 2.0, s, length);
                    (a, b) = (a.min(s - lift / 2.0), b.max(s + lift / 2.0));
                }
                for (end, way) in [(&mut a, -1.0), (&mut b, 1.0)] {
                    let at = |s: f64| tracks[l].at(s.rem_euclid(length));
                    let start = at(*end);
                    let finals_end = if len2(start, ends[0]) < len2(start, ends[1]) { ends[0] } else { ends[1] };
                    let wanted = clear(finals_end).min(radius) - 0.01;
                    // No further than right past the tab's end.
                    let more = (0..=(2.0 * radius / STEP) as usize).map(|k| k as f64 * STEP).find(|m| clear(at(*end + way * m)) >= wanted);
                    *end += way * more.unwrap_or(2.0 * radius);
                }
                // Counted from the loop's first point.
                let lap = ((a + b) / 2.0).div_euclid(length) * length;
                out[l].extend(at_both_ends(vec![(a - lap, b - lap)], length));
            }
        }
    }
    out
}

// ----------------------------------------------------------------- pocket ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PocketStyle {
    /// Concentric loops following the outline.
    Offset,
    /// Back-and-forth lines at `raster_angle_deg`, then a pass around the edge.
    Raster,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct PocketParams {
    pub tool: Tool,
    pub depth: f64,
    pub style: PocketStyle,
    pub raster_angle_deg: f64,
    /// Material left on the walls, mm.
    pub allowance: f64,
    pub ramp_angle_deg: f64,
    /// Material left on the walls by the clearing, then cut away by one last lap of each wall
    /// at full depth, mm (0: none). The floor is cleared as before.
    pub final_pass: f64,
    pub step: f64,
}

impl Default for PocketParams {
    fn default() -> Self {
        PocketParams {
            tool: Tool::default(),
            depth: 3.0,
            style: PocketStyle::Offset,
            raster_angle_deg: 0.0,
            allowance: 0.0,
            ramp_angle_deg: 3.0,
            final_pass: 0.0,
            step: 0.15,
        }
    }
}

fn region_loops_contain(loops: &[Vec<P2>], q: P2) -> bool {
    // Even-odd over all loops of an offset shape; a point on a loop (within 1 µm) counts as in,
    // so a move along the edge of the area, as a raster's join between rows is, stays in.
    loops.iter().filter(|l| point_in_loop(q, l)).count() % 2 == 1
        || loops.iter().any(|l| (0..l.len()).any(|i| seg_dist(q, l[i], l[(i + 1) % l.len()]) <= 1e-3))
}

/// Raster lines over the area inside `loops` (an offset shape's loops), at
/// `angle_deg`, `spacing` apart, joined into zig-zags where the link between
/// line ends stays inside the area.
fn raster_paths(loops: &[Vec<P2>], angle_deg: f64, spacing: f64) -> Vec<Vec<P2>> {
    let (c, s) = (angle_deg.to_radians().cos(), angle_deg.to_radians().sin());
    let rot = |q: P2| [q[0] * c + q[1] * s, -q[0] * s + q[1] * c]; // into the raster frame
    let unrot = |q: P2| [q[0] * c - q[1] * s, q[0] * s + q[1] * c];
    let rl: Vec<Vec<P2>> = loops.iter().map(|l| l.iter().map(|&q| rot(q)).collect()).collect();
    let (ymin, ymax) = rl.iter().flatten().fold((f64::MAX, f64::MIN), |(a, b), q| (a.min(q[1]), b.max(q[1])));
    if ymin >= ymax {
        return Vec::new();
    }
    let lines = (((ymax - ymin) / spacing).ceil().max(1.0)) as usize;
    let step = (ymax - ymin) / lines as f64;
    // Segments per scan line (sorted by x).
    let mut rows: Vec<Vec<(f64, f64)>> = Vec::new();
    for k in 0..=lines {
        let y = (ymin + step * k as f64).clamp(ymin + 1e-6, ymax - 1e-6);
        let mut xs = Vec::new();
        for l in &rl {
            let n = l.len();
            for i in 0..n {
                let (a, b) = (l[i], l[(i + 1) % n]);
                if (a[1] > y) != (b[1] > y) {
                    xs.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        rows.push(xs.chunks(2).filter(|c| c.len() == 2 && c[1] - c[0] > 1e-6).map(|c| (c[0], c[1])).collect());
    }
    let ys: Vec<f64> = (0..=lines).map(|k| (ymin + step * k as f64).clamp(ymin + 1e-6, ymax - 1e-6)).collect();
    // Greedy zig-zag: start a path at the first unused segment of the lowest
    // row; extend to an overlapping segment on the next row if the link is inside.
    let mut used: Vec<Vec<bool>> = rows.iter().map(|r| vec![false; r.len()]).collect();
    let inside = |a: P2, b: P2| {
        (1..8).all(|k| {
            let t = k as f64 / 8.0;
            region_loops_contain(&rl, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
        })
    };
    let mut paths = Vec::new();
    for r0 in 0..rows.len() {
        for s0 in 0..rows[r0].len() {
            if used[r0][s0] {
                continue;
            }
            let mut path: Vec<P2> = Vec::new();
            let (mut r, mut si, mut left_to_right) = (r0, s0, true);
            loop {
                used[r][si] = true;
                let (x0, x1) = rows[r][si];
                let (a, b) = if left_to_right { ([x0, ys[r]], [x1, ys[r]]) } else { ([x1, ys[r]], [x0, ys[r]]) };
                path.push(a);
                path.push(b);
                if r + 1 >= rows.len() {
                    break;
                }
                // Next row: an unused segment whose span covers the end we are at.
                let end = b;
                // The link runs from this row's end to the next segment's near
                // end; it must stay inside the area along its whole length.
                let next = rows[r + 1].iter().enumerate().find(|&(j, &(u0, u1))| {
                    let start_next = if left_to_right { [u1, ys[r + 1]] } else { [u0, ys[r + 1]] };
                    !used[r + 1][j] && end[0] >= u0 - 1e-9 && end[0] <= u1 + 1e-9 && inside(end, start_next)
                });
                match next {
                    Some((j, _)) => {
                        r += 1;
                        si = j;
                        left_to_right = !left_to_right;
                    }
                    None => break,
                }
            }
            paths.push(path.into_iter().map(&unrot).collect());
        }
    }
    paths
}

pub fn pocket(regions: &[Region], p: &PocketParams) -> Result<Operation, Error> {
    p.tool.validate("pocket")?;
    if !(p.depth > 0.0) {
        return err("pocket: depth must be positive");
    }
    if !(p.final_pass >= 0.0) {
        return err("pocket: the final pass can't be negative");
    }
    if p.final_pass > 0.0 && p.final_pass >= p.tool.radius() {
        return err("pocket: the final pass must be less than the tool's radius");
    }
    let r = p.tool.radius();
    // With a final pass the clearing stops that much short of the walls.
    let clear = p.allowance + p.final_pass;
    let spacing = p.tool.stepover_width();
    let depths = pass_depths(p.depth, p.tool.pass_depth);
    // Each pocket is cleared to full depth before the next; within one, depth by depth.
    let mut passes: Vec<Pass> = Vec::new();
    let mut uncut = 0;
    for region in regions {
        let before = passes.len();
        let edge = inset(&region.outer, &region.holes, r + clear, p.step);
        if edge.is_empty() {
            uncut += 1; // the tool does not fit
            continue;
        }
        // What one depth cuts, in order: loops (innermost first, out to the edge) or raster runs
        // then a lap of the edge to clean the scallops off. Climb: material on the right.
        let mut pieces: Vec<Piece> = Vec::new();
        let lap = |ring: Vec<P2>| {
            let island = signed_area(&ring) < 0.0;
            Piece::Closed(orient(ring, island, Direction::Climb))
        };
        match p.style {
            PocketStyle::Offset => {
                pieces.extend(concentric_loops(&region.outer, &region.holes, clear, r, spacing, p.step).into_iter().map(lap));
            }
            PocketStyle::Raster => {
                pieces.extend(raster_paths(&edge, p.raster_angle_deg, spacing).into_iter().map(Piece::Open));
                pieces.extend(edge.iter().cloned().map(lap));
            }
        }
        let mut prev = 0.0;
        for &depth in &depths {
            passes.extend(stay_down(&pieces, -depth, -prev, p.ramp_angle_deg, &edge, 1.5 * spacing));
            prev = depth;
        }
        if p.final_pass > 0.0 {
            // Each wall once at full depth, in the cleared pocket beside it, starting where the
            // clearing ended: the tool goes straight there when it can, else down the cleared
            // part beside the wall.
            let walls = inset(&region.outer, &region.holes, r + p.allowance, p.step);
            let from = passes.last().and_then(|ps| ps.moves.last()).map(|m| [m.to[0], m.to[1]]);
            let mut laps: Vec<Piece> = walls.iter().cloned().map(lap).collect();
            if let (Some(from), Some(Piece::Closed(first))) = (from, laps.first_mut()) {
                *first = start_nearest(first, from);
            }
            passes.extend(stay_down(&laps, -p.depth, -p.depth, 0.0, &walls, 1.5 * spacing));
        }
        if passes.len() == before {
            uncut += 1;
        }
    }
    if passes.is_empty() {
        return err("pocket: the tool is too large for every selected area");
    }
    let warnings = uncut_warning(uncut, regions.len(), &p.tool).into_iter().collect();
    Ok(Operation { name: "Pocket".into(), tool: p.tool.clone(), passes, warnings, dwell_s: 0.0 })
}

/// One piece of a pocket's cut at one depth: an open run or a closed loop.
#[derive(Debug, Clone)]
enum Piece {
    Open(Vec<P2>),
    Closed(Vec<P2>),
}

/// One depth of a pocket: the first piece ramps in from `start_z`; each next piece is joined at
/// depth by a straight feed move when that move is at most `max_link` long and keeps the tool
/// centre in `area`, so the tool stays down. Otherwise the pass ends (the tool lifts) and the
/// piece starts a new pass with its own ramp. A loop is entered at its point nearest the tool; a
/// run from its nearer end.
fn stay_down(pieces: &[Piece], z: f64, start_z: f64, ramp_deg: f64, area: &[Vec<P2>], max_link: f64) -> Vec<Pass> {
    let mut passes = Vec::new();
    let mut current: Vec<[f64; 3]> = Vec::new();
    for piece in pieces {
        if let Some(&end) = current.last() {
            let from = [end[0], end[1]];
            let (pts, start) = match piece {
                Piece::Closed(ring) => {
                    let ring = start_nearest(ring, from);
                    let start = ring[0];
                    (ramp_closed(&ring, z, z, 0.0), start)
                }
                Piece::Open(run) => {
                    let run: Vec<P2> = match (run.first(), run.last()) {
                        (Some(&a), Some(&b)) if len2(b, from) < len2(a, from) => run.iter().rev().copied().collect(),
                        _ => run.clone(),
                    };
                    let start = run.first().copied().unwrap_or(from);
                    (ramp_open(&run, z, z, 0.0), start)
                }
            };
            if len2(from, start) <= max_link && link_stays_in(area, from, start) {
                current.extend(pts);
                continue;
            }
            passes.push(Pass::cut(simplify(&current, 0.002)));
        }
        current = match piece {
            Piece::Closed(ring) => ramp_closed(ring, z, start_z, ramp_deg),
            Piece::Open(run) => ramp_open(run, z, start_z, ramp_deg),
        };
    }
    if !current.is_empty() {
        passes.push(Pass::cut(simplify(&current, 0.002)));
    }
    passes
}

/// `ring` turned to start at its point nearest `p`: anywhere along it, a new corner if need be.
fn start_nearest(ring: &[P2], p: P2) -> Vec<P2> {
    let n = ring.len();
    if n < 2 {
        return ring.to_vec();
    }
    let mut best = (f64::MAX, 0, ring[0]);
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        let q = [a[0] + dx * t, a[1] + dy * t];
        let d = len2(q, p);
        if d < best.0 {
            best = (d, i, q);
        }
    }
    let (_, i, q) = best;
    // q, then round the ring from the corner after it back to the corner before it.
    let mut out = vec![q];
    for k in 1..=n {
        let v = ring[(i + k) % n];
        if len2(v, q) > 1e-9 {
            out.push(v);
        }
    }
    out
}

/// Whether the tool centre stays in `area` (loops, even-odd: an outline and its islands) along
/// the straight move from `a` to `b`, checked every 0.25 mm between the ends.
fn link_stays_in(area: &[Vec<P2>], a: P2, b: P2) -> bool {
    let steps = ((len2(a, b) / 0.25).ceil() as usize).max(2);
    (1..steps).all(|i| {
        let t = i as f64 / steps as f64;
        let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        region_loops_contain(area, q)
    })
}

// --------------------------------------------------------------- drilling ----

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DrillParams {
    pub tool: Tool,
    pub depth: f64,
    /// Depth of each peck, mm (0: drill in one go).
    pub peck: f64,
    /// After each peck: true lifts clear of the hole, false lifts 0.5 mm to break the chip.
    pub full_retract: bool,
    /// Pause at the bottom, seconds.
    pub dwell_s: f64,
    /// Only circles with a diameter in this range, mm (0: no limit).
    pub min_diameter: f64,
    pub max_diameter: f64,
}

impl Default for DrillParams {
    fn default() -> Self {
        DrillParams {
            tool: Tool { kind: ToolKind::Drill, diameter: 3.0, feed: 300.0, plunge_feed: 300.0, ..Tool::default() },
            depth: 6.0,
            peck: 2.0,
            full_retract: true,
            dwell_s: 0.0,
            min_diameter: 0.0,
            max_diameter: 0.0,
        }
    }
}

/// Above the stock before feeding into a hole, mm.
const DRILL_CLEARANCE: f64 = 1.0;

pub fn drill(circles: &[(P2, f64)], p: &DrillParams) -> Result<Operation, Error> {
    if !(p.depth > 0.0) || p.peck < 0.0 || p.dwell_s < 0.0 {
        return err("drilling: depth must be positive, peck and dwell not negative");
    }
    if !(p.tool.plunge_feed > 0.0) {
        return err("drilling: plunge feed must be positive");
    }
    let picked: Vec<P2> = circles
        .iter()
        .filter(|(_, rad)| {
            let d = rad * 2.0;
            (p.min_diameter <= 0.0 || d >= p.min_diameter - 1e-9) && (p.max_diameter <= 0.0 || d <= p.max_diameter + 1e-9)
        })
        .map(|(c, _)| *c)
        .collect();
    if picked.is_empty() {
        return err("drilling: no circles to drill (check the diameter limits)");
    }
    // Nearest-neighbour order from the origin.
    let mut left = picked;
    let mut order = Vec::new();
    let mut at = [0.0, 0.0];
    while !left.is_empty() {
        let (i, _) = left.iter().enumerate().fold((0, f64::MAX), |b, (i, q)| {
            let d = len2(at, *q);
            if d < b.1 { (i, d) } else { b }
        });
        at = left.swap_remove(i);
        order.push(at);
    }
    let depths = if p.peck > 0.0 { pass_depths(p.depth, p.peck) } else { vec![p.depth] };
    let mut passes = Vec::new();
    for c in order {
        let mut moves = vec![Move { to: [c[0], c[1], DRILL_CLEARANCE], rapid: true }];
        let mut prev = 0.0;
        for (k, &d) in depths.iter().enumerate() {
            if k > 0 {
                // Back down quickly to 0.5 mm above where the last peck ended.
                moves.push(Move { to: [c[0], c[1], 0.5 - prev], rapid: true });
            }
            moves.push(Move { to: [c[0], c[1], -d], rapid: false });
            if k + 1 < depths.len() {
                let up = if p.full_retract { DRILL_CLEARANCE } else { -(d - 0.5) };
                moves.push(Move { to: [c[0], c[1], up], rapid: true });
            }
            prev = d;
        }
        passes.push(Pass { moves });
    }
    let mut tool = p.tool.clone();
    tool.kind = ToolKind::Drill;
    Ok(Operation { name: "Drilling".into(), tool, passes, warnings: Vec::new(), dwell_s: p.dwell_s })
}

// ---------------------------------------------------------------- chamfer ----

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ChamferParams {
    /// A V-bit.
    pub tool: Tool,
    /// Width of the chamfer across the top face, mm.
    pub width: f64,
    /// Outside: chamfer the edges of a part (air outside the region).
    /// Inside: chamfer the edges of a hole or pocket (air inside the region).
    pub side: Side,
    pub direction: Direction,
    pub step: f64,
}

impl Default for ChamferParams {
    fn default() -> Self {
        ChamferParams {
            tool: Tool { kind: ToolKind::VBit, angle_deg: 90.0, diameter: 12.7, pass_depth: 3.0, ..Tool::default() },
            width: 1.0,
            side: Side::Outside,
            direction: Direction::Climb,
            step: 0.15,
        }
    }
}

/// Depth of a chamfer of `width` across the top with this V-bit.
pub fn chamfer_depth(p: &ChamferParams) -> f64 {
    (p.width - p.tool.tip_diameter / 2.0).max(0.0) / p.tool.tan_half()
}

pub fn chamfer(regions: &[Region], p: &ChamferParams) -> Result<Operation, Error> {
    let mut tool = p.tool.clone();
    tool.kind = ToolKind::VBit;
    tool.validate("chamfer")?;
    if p.side == Side::On {
        return err("chamfer: side must be outside or inside");
    }
    if !(p.width > tool.tip_diameter / 2.0) {
        return err("chamfer: width must be more than the V-bit's flat tip radius");
    }
    let t = tool.tan_half();
    let depth = chamfer_depth(p);
    let tip_r = tool.tip_diameter / 2.0;
    let mut passes = Vec::new();
    let mut uncut = 0;
    for region in regions {
        let before = passes.len();
        for d in pass_depths(depth, tool.pass_depth) {
            // The cone's flank lies on the chamfer face: the tool centre sits
            // (depth - d)·tan(θ/2) + tip radius out from the edge, on the air side.
            let off = (depth - d) * t + tip_r;
            for (ring, material_inside) in side_loops(region, p.side, off, p.step) {
                let ring = orient(ring, material_inside, p.direction);
                let pts = ramp_closed(&ring, -d, -d, 0.0);
                passes.push(Pass::cut(simplify(&pts, 0.002)));
            }
        }
        if passes.len() == before {
            uncut += 1;
        }
    }
    let warnings = uncut_warning(uncut, regions.len(), &tool).into_iter().collect();
    Ok(Operation { name: "Chamfer".into(), tool, passes, warnings, dwell_s: 0.0 })
}

// ------------------------------------------------------------ V-carve ops ----

/// V-carve toolpath as job operations: the flat clearing (if any), then the V-bit.
pub fn vcarve_operations(tp: &crate::Toolpath, p: &crate::Params, v_tool: &Tool, clear_tool: Option<&Tool>, name: &str) -> Vec<Operation> {
    let mut ops = Vec::new();
    // Floors the end mill does not fit in: said on the clearing, else (none cleared at all) on
    // the V-bit's toolpath.
    let mut uncleared: Vec<String> = clear_tool.and_then(|ct| uncut_warning(tp.stats.uncleared, tp.stats.regions, ct)).into_iter().collect();
    if let (Some(ct), false) = (clear_tool, tp.clearing.is_empty()) {
        let passes = tp
            .clearing
            .iter()
            .map(|pass| {
                let (start, moves) = crate::ramp_loop(pass, p);
                Pass::cut(std::iter::once(start).chain(moves))
            })
            .collect();
        ops.push(Operation { name: format!("{name} - clearing"), tool: ct.clone(), passes, warnings: std::mem::take(&mut uncleared), dwell_s: 0.0 });
    }
    let passes = v_levels(&tp.passes, p.v_pass_depth, p.simplify_tol).into_iter().chain(tp.passes.iter().cloned()).map(Pass::cut).collect();
    let mut vt = v_tool.clone();
    vt.kind = ToolKind::VBit;
    vt.angle_deg = p.bit_angle_deg;
    ops.push(Operation { name: name.to_string(), tool: vt, passes, warnings: uncleared, dwell_s: 0.0 });
    ops
}

/// The V-bit's earlier passes for a carve deeper than `pass_depth`: every pass lifted to each
/// level `pass_depth`, 2·`pass_depth`, … above its deepest point, level by level. A level keeps
/// only the stretches that go deeper than the level above it (the rest that level already cut),
/// so no move takes more than `pass_depth` of new depth; the final pass (the passes as they are)
/// takes the rest. Empty with `pass_depth` 0 or a carve no deeper than it.
pub fn v_levels(passes: &[Vec<[f64; 3]>], pass_depth: f64, tol: f64) -> Vec<Vec<[f64; 3]>> {
    let mut out = Vec::new();
    if !(pass_depth > 0.0) {
        return out;
    }
    let deepest = passes.iter().flatten().map(|q| -q[2]).fold(0.0, f64::max);
    let eps = 1e-6;
    let mut above = 0.0;
    let mut level = pass_depth;
    while level < deepest - eps {
        for pass in passes {
            let mut run: Vec<[f64; 3]> = Vec::new();
            let mut flush = |run: &mut Vec<[f64; 3]>| {
                if run.len() >= 2 {
                    out.push(crate::simplify(run, tol));
                }
                run.clear();
            };
            let lift = |q: [f64; 3]| [q[0], q[1], q[2].max(-level)];
            // The point where the segment a-b is at depth -z.
            let at = |a: [f64; 3], b: [f64; 3], z: f64| {
                let t = (z - a[2]) / (b[2] - a[2]);
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, z]
            };
            for (i, &q) in pass.iter().enumerate() {
                let below = -q[2] > above + eps;
                if i > 0 {
                    let a = pass[i - 1];
                    let was_below = -a[2] > above + eps;
                    // Where the segment crosses this level, the lifted path turns level; where it
                    // crosses the level above, the stretch starts or ends. Going down it meets the
                    // level above first, coming up this level.
                    let turns = (a[2] < -level) != (q[2] < -level);
                    if was_below != below && below {
                        run.push(at(a, q, -above));
                    }
                    if turns {
                        run.push(at(a, q, -level));
                    }
                    if was_below != below && !below {
                        run.push(at(a, q, -above));
                        flush(&mut run);
                    }
                }
                if below {
                    run.push(lift(q));
                }
            }
            flush(&mut run);
        }
        above = level;
        level += pass_depth;
    }
    out
}

// ------------------------------------------------------------------ inlay ----

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct InlayParams {
    /// Female pocket depth (flat depth of its V-carve), mm.
    pub pocket_depth: f64,
    /// Male start depth, mm: the male V-carve starts this far below the
    /// surface. The plug seats when its face is this deep in the pocket, so
    /// the gap under it is pocket_depth - start_depth.
    pub start_depth: f64,
    /// How far the male carve goes below its start depth, mm.
    pub male_depth: f64,
    /// Background around the male plug, mm.
    pub margin: f64,
}

impl Default for InlayParams {
    fn default() -> Self {
        InlayParams { pocket_depth: 5.0, start_depth: 2.5, male_depth: 5.0, margin: 5.0 }
    }
}

/// The plug fits the pocket as follows (k = tan of the V-bit's half angle). The pocket at depth z
/// below its surface is the shape inset by k·z. The plug's background is V-carved from
/// `start_depth` down, so the plug, at depth y below its blank's top, is the mirrored shape offset
/// by k·(y - start_depth). Turned over and pushed in until its face (the blank's top) is
/// `start_depth` deep, its section at pocket depth z is the shape inset by k·z: the same as the
/// pocket's, at every depth. So the plug's face stops `pocket_depth - start_depth` above the
/// pocket's floor (the glue gap), and its carved floor, `start_depth + male_depth` down its blank,
/// stays `male_depth` above the pocket's surface (the surface clearance, planed off later).
impl InlayParams {
    /// The settings that give a glue gap `glue` under the plug's face and a surface clearance
    /// `surface` between the plug's carved floor and the pocket's surface.
    pub fn from_gaps(pocket_depth: f64, glue: f64, surface: f64, margin: f64) -> Self {
        InlayParams { pocket_depth, start_depth: pocket_depth - glue, male_depth: surface, margin }
    }
    /// Gap between the plug's face and the pocket's floor, mm.
    pub fn glue_gap(&self) -> f64 {
        self.pocket_depth - self.start_depth
    }
    /// Gap between the plug's carved floor (its backing) and the pocket's surface, mm.
    pub fn surface_clearance(&self) -> f64 {
        self.male_depth
    }
    /// How deep the plug's cut reaches below its blank's top, mm: the plug blank must be thicker.
    pub fn plug_cut_depth(&self) -> f64 {
        self.start_depth + self.male_depth
    }
    /// Margin that lets the plug's walls reach the full surface clearance all round, mm: the
    /// V-bit carves the background from both the plug and the margin's edge.
    pub fn full_margin(&self, bit_angle_deg: f64) -> f64 {
        2.0 * self.male_depth * (bit_angle_deg.to_radians() / 2.0).tan()
    }

    /// Why an inlay with these settings, V-bit and clearing tool can't be cut to fit, else the
    /// warnings worth writing into its files. `checked_reach`: refuse depths the V-bit's cone
    /// can't reach (only when its diameter is known, from the Tool Database). A known cutting
    /// length is a separate limit for both selected cutters. Reach applies only to the blank(s)
    /// this toolpath emits; an older Female or Male may retain unused opposite-role settings.
    pub fn check(
        &self,
        base: &crate::Params,
        v_tool: &Tool,
        clear_tool: Option<&Tool>,
        checked_reach: bool,
        part: crate::job::InlayPart,
    ) -> Result<Vec<String>, Error> {
        let f = |v: f64| fmt_num(v);
        let ok = |v: f64| v.is_finite();
        if !(ok(self.pocket_depth) && ok(self.start_depth) && ok(self.male_depth) && ok(self.margin)) {
            return err("inlay: the depths, gaps and margin must be numbers");
        }
        if self.pocket_depth <= 0.0 {
            return err("inlay: the pocket depth must be more than 0");
        }
        let glue = self.glue_gap();
        if glue <= 0.0 || self.start_depth <= 0.0 {
            return err(format!(
                "inlay: the glue gap ({} mm) must be more than 0 and less than the pocket depth ({} mm)",
                f(glue),
                f(self.pocket_depth)
            ));
        }
        if self.male_depth <= 0.0 {
            return err("inlay: the surface clearance (the plug's depth below its face) must be more than 0");
        }
        if self.margin < 0.0 {
            return err("inlay: the margin can't be negative");
        }
        if v_tool.tip_diameter > 0.0 {
            return err(format!("inlay: the {} has a flat tip; the pocket and plug only match with a pointed V-bit", v_tool.name()));
        }
        // The deepest point of each part's cut, and the cone's widest cutting circle there.
        let k = (base.bit_angle_deg.to_radians() / 2.0).tan();
        let cuts = [
            ("pocket", self.pocket_depth, part != crate::job::InlayPart::Male),
            ("plug", self.plug_cut_depth(), part != crate::job::InlayPart::Female),
        ];
        if checked_reach && v_tool.diameter > 0.0 {
            let reach = v_tool.diameter / 2.0 / k;
            for (role, depth, emitted) in cuts {
                if emitted && depth > reach + 1e-9 {
                    return err(format!(
                        "inlay: the {role} is cut {} mm deep, but the {} ({} mm across) only cuts {} mm deep: \
                         use a wider V-bit or less depth",
                        f(depth),
                        v_tool.name(),
                        f(v_tool.diameter),
                        f(reach)
                    ));
                }
            }
        }
        for (tool, role) in [(v_tool, "V-bit"), (clear_tool.unwrap_or(v_tool), "clearing end mill")] {
            if role == "clearing end mill" && clear_tool.is_none() {
                continue;
            }
            if tool.flute_length > 0.0 {
                for (blank, depth, emitted) in cuts.into_iter().rev() {
                    if emitted && depth > tool.flute_length + 1e-9 {
                        return err(format!(
                            "inlay: the {blank} cuts {} mm deep, but the selected {role} {} has only {} mm of cutting length: use a longer cutter or less depth",
                            f(depth),
                            tool.name(),
                            f(tool.flute_length)
                        ));
                    }
                }
            }
        }
        if let Some(ct) = clear_tool {
            if ct.kind != ToolKind::EndMill {
                return err(format!("inlay: the clearing tool must be a flat end mill, not a {:?} ({})", ct.kind, ct.name()));
            }
            if ct.number.is_some() && ct.number == v_tool.number {
                return err(format!(
                    "inlay: the clearing end mill {} and V-bit {} both use T{}; give these distinct physical cutters different tool numbers",
                    ct.name(),
                    v_tool.name(),
                    ct.number.unwrap_or_default()
                ));
            }
            if base.flat_tool_diameter > 0.0 && base.floor_ridge + 1e-9 >= glue {
                return err(format!(
                    "inlay: the floor ridge ({} mm) must be less than the glue gap ({} mm), or ridges left on the \
                     pocket's floor could hold the plug up",
                    f(base.floor_ridge),
                    f(glue)
                ));
            }
        }
        let mut warnings = Vec::new();
        let full = self.full_margin(base.bit_angle_deg);
        if self.margin + 1e-9 < full {
            warnings.push(format!(
                "inlay margin {} mm is under {} mm: near the margin's edge the plug's walls stop short of the full surface \
                 clearance (it still fits, with less to plane off there)",
                f(self.margin),
                f(full)
            ));
        }
        Ok(warnings)
    }
}

fn bbox(regions: &[Region]) -> (f64, f64, f64, f64) {
    regions
        .iter()
        .flat_map(|r| r.outer.iter())
        .fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, q| (b.0.min(q[0]), b.1.min(q[1]), b.2.max(q[0]), b.3.max(q[1])))
}

/// Spacing of the points along the plug's margin box, mm: as a sketch's outlines are sampled.
const INLAY_BOX_STEP: f64 = 0.15;

/// Room between the pocket and the plug when one toolpath cuts both, mm.
pub const INLAY_PLUG_GAP: f64 = 10.0;

/// How far along +X an inlay that cuts both parts moves its plug, so the plug (and the block
/// of `margin` round it) clears the pocket by `INLAY_PLUG_GAP` instead of cutting over it.
pub fn inlay_plug_shift(regions: &[Region], margin: f64) -> f64 {
    let (x0, _, x1, _) = bbox(regions);
    (x1 - x0) + margin + INLAY_PLUG_GAP
}

/// Move every move of `ops` by `dx` along X.
pub fn shift_x(ops: &mut [Operation], dx: f64) {
    for m in ops.iter_mut().flat_map(|o| o.passes.iter_mut()).flat_map(|p| p.moves.iter_mut()) {
        m.to[0] += dx;
    }
}

/// The box the plug's background is cleared in, [x0, y0, x1, y1] (where the plug lies before any
/// shift): the shapes' box grown by `margin`. The plug blank must be trimmed inside it.
pub fn inlay_plug_box(regions: &[Region], margin: f64) -> [f64; 4] {
    let (x0, y0, x1, y1) = bbox(regions);
    [x0 - margin, y0 - margin, x1 + margin, y1 + margin]
}

/// The male plug's background: a margin rectangle around the mirrored shapes,
/// less the shapes; the shapes' holes (counters) are background too. The
/// mirror is about the shapes' vertical centre line, so the plug lies where
/// the pocket is.
pub fn inlay_male_regions(regions: &[Region], margin: f64) -> Vec<Region> {
    let (x0, y0, x1, y1) = bbox(regions);
    let cx = (x0 + x1) / 2.0;
    let mirror = |l: &Vec<P2>| -> Vec<P2> { l.iter().rev().map(|q| [2.0 * cx - q[0], q[1]]).collect() };
    let corners = [[x0 - margin, y0 - margin], [x1 + margin, y0 - margin], [x1 + margin, y1 + margin], [x0 - margin, y1 + margin]];
    // Sampled along its sides as a sketch's outline is, so the V-bit's centre line (from the
    // outline's points) follows the box's sides and reaches into its corners.
    let mut rect = Vec::new();
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let n = (((b[0] - a[0]).hypot(b[1] - a[1])) / INLAY_BOX_STEP).ceil().max(1.0) as usize;
        rect.extend((0..n).map(|j| {
            let t = j as f64 / n as f64;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        }));
    }
    let mut out = vec![Region { outer: rect, holes: regions.iter().map(|r| mirror(&r.outer)).collect() }];
    for r in regions {
        for h in &r.holes {
            out.push(Region { outer: mirror(h), holes: Vec::new() });
        }
    }
    out
}

/// V-carve inlay: the female pocket and the male plug, each as V-carve
/// operations (with flat clearing when `base.flat_tool_diameter` > 0).
pub fn inlay(
    regions: &[Region],
    ip: &InlayParams,
    base: &crate::Params,
    v_tool: &Tool,
    clear_tool: Option<&Tool>,
) -> Result<(Vec<Operation>, Vec<Operation>), Error> {
    inlay_with_female_floor(regions, ip, base, v_tool, clear_tool, true)
}

/// A saved standalone female or one-blank inlay keeps its former pocket path. The denser floor
/// is specifically for a new two-blank Pair, where a ridge can hold the plug above its glue gap.
pub fn inlay_with_female_floor(
    regions: &[Region],
    ip: &InlayParams,
    base: &crate::Params,
    v_tool: &Tool,
    clear_tool: Option<&Tool>,
    dense_female_floor: bool,
) -> Result<(Vec<Operation>, Vec<Operation>), Error> {
    if !(ip.pocket_depth > 0.0 && ip.start_depth >= 0.0 && ip.start_depth < ip.pocket_depth && ip.male_depth > 0.0 && ip.margin >= 0.0) {
        return err("inlay: need pocket depth > start depth ≥ 0, a positive male depth and a margin ≥ 0");
    }
    // Both parts are carved exactly enough to match: no ridge left on a floor where a band of
    // V-bit passes was skipped (one would hold the plug up), and the bit's centre line carried
    // into every sharp corner (else the pocket's corners and the plug's face at the pocket's
    // inside corners are left a little full).
    let exact = crate::Exactness { dense_floor_bands: true, sharp_corners: true };
    let fp = crate::Params { max_depth: ip.pocket_depth, ..*base };
    let female = if dense_female_floor { crate::vcarve_regions_with(regions, &fp, exact)? } else { crate::vcarve_regions(regions, &fp)? };
    let female_ops = vcarve_operations(&female, &fp, v_tool, clear_tool, "Inlay pocket (female)");

    // The plug's background is V-carved as if its blank's top were `start_depth` down. Its
    // clearing goes down from the real top, in layers over the whole depth (with the stepdown),
    // ramping in from the top: material above the start depth is still there.
    let single = crate::Params { max_depth: ip.male_depth, stepdown: 0.0, ..*base };
    let male_regions = inlay_male_regions(regions, ip.margin);
    let mut male = crate::vcarve_regions_with(&male_regions, &single, exact)?;
    let full = crate::Params { max_depth: ip.plug_cut_depth(), ..*base };
    let layers = if base.stepdown > 0.0 { (full.max_depth / base.stepdown).ceil().max(1.0) as usize } else { 1 };
    let floor_loops: Vec<Vec<[f64; 3]>> = std::mem::take(&mut male.clearing);
    for k in 1..=layers {
        let z = -full.max_depth * k as f64 / layers as f64;
        for l in &floor_loops {
            male.clearing.push(l.iter().map(|q| [q[0], q[1], z]).collect());
        }
    }
    for pass in &mut male.passes {
        for q in pass.iter_mut() {
            q[2] -= ip.start_depth;
        }
    }
    let male_ops = vcarve_operations(&male, &full, v_tool, clear_tool, "Inlay plug (male)");
    Ok((female_ops, male_ops))
}

/// An identifier of a pair's cut: the same for a pocket and a plug made together from the same
/// shapes and settings, different once either's cutting moves change. Written in both files, so a
/// plug cut later can be checked against the pocket already cut.
pub fn inlay_pair_id(pocket: &[Operation], plug: &[Operation], ip: &InlayParams, bit_angle_deg: f64) -> String {
    // FNV-1a over the settings and every cutting move, to the micrometre.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |v: f64| {
        let q = (v * 1000.0).round() as i64;
        for b in q.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for v in [ip.pocket_depth, ip.start_depth, ip.male_depth, ip.margin, bit_angle_deg] {
        eat(v);
    }
    for o in pocket.iter().chain(plug) {
        eat(o.tool.diameter);
        for m in o.passes.iter().flat_map(|p| &p.moves) {
            eat(m.to[0]);
            eat(m.to[1]);
            eat(m.to[2]);
        }
        eat(-1.0e6); // between operations
    }
    format!("{:08X}", (h ^ (h >> 32)) as u32)
}

// -------------------------------------------------------------------- job ----

/// Arc output: points within this distance of one circle become one G2/G3 move (5 µm, well
/// under what a router holds), from at least this many steps, of at most this radius.
pub const ARC_TOLERANCE_MM: f64 = 0.005;
pub const ARC_MIN_STEPS: usize = 4;
pub const ARC_MAX_RADIUS_MM: f64 = 2000.0;
const ARC_MAX_POINTS: usize = 4096;

/// The program being written, a line at a time, spelled as `syntax` says.
pub(crate) struct Out<'a> {
    pub(crate) g: String,
    pub(crate) syntax: &'a crate::setup::Syntax,
    /// The last line number written.
    pub(crate) n: u32,
}

impl Out<'_> {
    /// One line of code (numbered when the syntax numbers lines).
    pub(crate) fn line(&mut self, code: &str) {
        if self.syntax.line_numbers {
            self.n += 10;
            self.g.push_str(&format!("N{} ", self.n));
        }
        self.g.push_str(code);
        self.g.push('\n');
    }
    /// A comment on a line of its own. Brackets in `text` (a tool's "(r1)", a design's name) are
    /// dropped: GRBL has no nested comments, and would read what follows the first `)` as code.
    pub(crate) fn comment(&mut self, text: &str) {
        use crate::setup::Comment;
        let text = comment_text(text);
        match self.syntax.comment {
            Comment::Paren => self.g.push_str(&format!("( {text} )\n")),
            Comment::Semicolon => self.g.push_str(&format!("; {text}\n")),
        }
    }
    /// Stop until the operator resumes, showing `msg` where the controller can.
    fn pause(&mut self, msg: &str) {
        use crate::setup::Pause;
        match self.syntax.pause {
            Pause::MsgM0 => {
                self.g.push_str(&format!("(MSG, {})\n", comment_text(msg)));
                self.line("M0");
            }
            Pause::M117M0 => {
                self.line(&format!("M117 {}", comment_text(msg)));
                self.line("M0");
            }
        }
    }
    /// Wait `s` seconds, written with `places` decimals.
    fn dwell(&mut self, s: f64, places: usize) {
        let code = self.syntax.dwell_code(s, places);
        self.line(&code);
    }
}

/// `text` made safe inside a comment or message: no brackets, no line breaks.
fn comment_text(text: &str) -> String {
    text.replace(['(', ')'], "").replace(['\n', '\r'], " ")
}

fn startup(out: &mut Out, post: &crate::setup::Post) {
    let inch = post.units == crate::setup::Units::Inch;
    let units = if inch { "G20" } else { "G21" };
    if post.syntax.one_code_per_line {
        out.line(units);
        out.line("G90");
    } else {
        out.line(&format!("{units} G90 G17"));
    }
    for code in post.syntax.start_codes {
        out.line(code);
    }
}

mod rotary;
pub use rotary::{Wrapped, fits_one_turn, self_overlap, wrapped_program, wrapped_tool_keys};
mod rounding;
pub use rounding::{RoundingParams, RoundingPlan, rounding_plan, rounding_program, square_radius};
mod rotary_relief;
pub use rotary_relief::{RadiusGrid, RotaryReliefParams, rotary_relief_program, rotary_relief_sample};

/// The stop for a manual tool change: what to load and where to re-zero Z (`rezero`), then M0.
fn change_pause(out: &mut Out, tool: &str, rezero: &str) {
    let msg = format!("change to the {tool}, re-zero Z on the {rezero}, then resume");
    match out.syntax.pause {
        // The comment, as GRBL programs have always had it.
        crate::setup::Pause::MsgM0 => {
            out.comment(&format!("==== {msg} ===="));
            out.line("M0");
        }
        // Shown on the screen, where a comment wouldn't be.
        _ => out.pause(&msg),
    }
}

/// Start the spindle (or change its speed) and give it time to reach speed, as the Machine Setup
/// says: a pause for the operator, a dwell, or nothing.
fn spindle_on(out: &mut Out, rpm: f64, post: &crate::setup::Post) {
    out.line(&format!("M3 S{rpm:.0}"));
    match post.spindle_start {
        crate::setup::SpindleStart::Pause => out.pause(&format!("Spindle starting at {rpm:.0} RPM: press Continue once it is up to speed")),
        crate::setup::SpindleStart::Wait if post.spindle_delay_s > 0.0 => out.dwell(post.spindle_delay_s, 1),
        _ => {}
    }
}

/// Write a list of operations as one G-code program (GRBL / LinuxCNC style,
/// mm, absolute, Z0 = stock top). Consecutive operations with the same tool
/// run together (a change of speed between them lifts to safe Z and sets the new speed);
/// between tools the spindle stops and M0 pauses for the change (GRBL rejects M6).
/// `only_tool`: write just the operations of that tool (as `Tool::name` gives it), for one file
/// per tool.
pub fn job_gcode(ops: &[Operation], title: &str, safe_z: f64, only_tool: Option<&str>) -> String {
    job_gcode_post(ops, title, &crate::setup::Post::plain(safe_z), only_tool)
}

/// [`job_gcode`] with the machine's own output choices: rapid height, home moves, units, tool
/// changes, spindle wait and the controller's syntax. Operations are in machine coordinates
/// (see `setup::place`).
pub fn job_gcode_post(ops: &[Operation], title: &str, post: &crate::setup::Post, only_tool: Option<&str>) -> String {
    job_gcode_notes(ops, title, post, only_tool, &[])
}

/// [`job_gcode_post`] with `notes` (warnings, say) as comments at the top, before the title.
pub fn job_gcode_notes(ops: &[Operation], title: &str, post: &crate::setup::Post, only_tool: Option<&str>, notes: &[String]) -> String {
    use crate::setup::{ToolChange, Units, ZZero};
    let inch = post.units == Units::Inch;
    // Lengths and feeds in the program's units.
    let u = |v: f64| if inch { v / 25.4 } else { v };
    let feed = |v: f64| if inch { format!("{:.1}", v / 25.4) } else { format!("{v:.0}") };
    let safe = if inch { format!("{:.4}", u(post.safe_z)) } else { format!("{:.3}", post.safe_z) };
    let zero = match post.z_zero {
        ZZero::Surface => "top of stock",
        ZZero::Bed => "machine bed",
        ZZero::Axis => "cylinder axis",
    };
    let rezero = match post.z_zero {
        ZZero::Surface => "stock top",
        ZZero::Bed => "machine bed",
        ZZero::Axis => "cylinder axis",
    };
    let ops: Vec<&Operation> = ops.iter().filter(|o| only_tool.is_none_or(|t| o.tool.name() == t)).collect();
    let mut out = Out { g: String::new(), syntax: &post.syntax, n: 0 };
    if post.syntax.percent {
        out.g.push_str("%\n");
    }
    for n in notes {
        out.comment(n);
    }
    out.comment(title);
    out.comment(&format!("generated by carvepath-engine; {}; Z0 = {zero}", if inch { "inches" } else { "mm" }));
    // The time estimate goes here once the program is written.
    let estimate_at = out.g.len();
    for o in &ops {
        let lowest = o.passes.iter().flat_map(|p| p.moves.iter()).map(|m| m.to[2]).fold(post.surface_z, f64::min);
        // In the program's units.
        let deepest = post.surface_z - lowest;
        let depth = if inch { format!("{:.4} in", deepest / 25.4) } else { format!("{deepest:.3} mm") };
        out.comment(&format!("{} - {}, deepest {depth}", o.name, o.tool.name()));
    }
    startup(&mut out, post);
    out.line(&format!("G0 Z{safe}"));
    if let Some(h) = post.home {
        out.line(&format!("G0 X{:.4} Y{:.4}", u(h[0]), u(h[1])));
    }
    let mut current: Option<String> = None;
    let mut tool_no = 0;
    // The speed last set, in whole rpm as written.
    let mut speed = f64::NAN;
    for o in &ops {
        let name = o.tool.name();
        let rpm = o.tool.rpm.round();
        if current.as_deref() == Some(name.as_str()) && rpm != speed {
            // The same tool at another speed: out of the material, then the new speed.
            out.line(&format!("G0 Z{safe}"));
            spindle_on(&mut out, rpm, post);
            speed = rpm;
        }
        if current.as_deref() != Some(name.as_str()) {
            tool_no += 1;
            if current.is_some() {
                out.line(&format!("G0 Z{safe}"));
                out.line("M5");
                if post.tool_change == ToolChange::Pause {
                    change_pause(&mut out, &name, rezero);
                }
            }
            // The machine's tool number from the library. A tool not in the library has none: a
            // made-up number could be another tool's in the machine's table, so it is loaded by
            // hand at a pause, even with M6 tool changes.
            match o.tool.number {
                Some(number) => {
                    out.comment(&format!("==== tool {number}: {name} ===="));
                    if post.tool_change == ToolChange::M6 {
                        if post.syntax.one_code_per_line {
                            out.line(&format!("T{number}"));
                            out.line("M6");
                        } else {
                            out.line(&format!("T{number} M6"));
                        }
                        if post.syntax.tool_offset {
                            out.line(&format!("G43 H{number}"));
                        }
                    }
                }
                None => {
                    out.comment(&format!("==== tool {tool_no} of this program: {name}, not in the tool database ===="));
                    if post.tool_change == ToolChange::M6 {
                        out.pause(&format!("Load the {name} by hand: it has no tool number"));
                    }
                }
            }
            spindle_on(&mut out, rpm, post);
            speed = rpm;
            current = Some(name);
        }
        out.comment(&format!("-- {} --", o.name));
        let dwell = if o.dwell_s > 0.0 { Some(o.dwell_s) } else { None };
        for (i, pass) in o.passes.iter().enumerate() {
            let Some(first) = pass.start() else { continue };
            out.line(&format!("G0 Z{safe}"));
            out.line(&format!("G0 X{:.4} Y{:.4}", u(first[0]), u(first[1])));
            let mut at = [first[0], first[1], post.safe_z];
            out.comment(&format!("pass {}", i + 1));
            let points: Vec<[f64; 3]> = pass.moves.iter().map(|m| m.to).collect();
            // The end of the run of cutting moves being written.
            let mut run_end = 0;
            let mut k = 0;
            while k < pass.moves.len() {
                let m = &pass.moves[k];
                let q = m.to;
                k += 1;
                if k == 1 {
                    if m.rapid {
                        out.line(&format!("G0 Z{:.4}", u(q[2])));
                    } else {
                        // Rapid down to the plunge gap (Z2), then feed in.
                        if let Some(z2) = post.plunge_z.filter(|z2| q[2] < *z2 && *z2 < post.safe_z) {
                            out.line(&format!("G0 Z{:.4}", u(z2)));
                        }
                        out.line(&format!("G1 Z{:.4} F{}", u(q[2]), feed(o.tool.plunge_feed)));
                    }
                    at = q;
                    continue;
                }
                let vertical_down = (q[0] - at[0]).abs() < 1e-9 && (q[1] - at[1]).abs() < 1e-9 && q[2] < at[2];
                // A run of cutting moves on one circle at one depth is one arc (G2/G3).
                if !m.rapid && post.arcs {
                    if run_end < k {
                        run_end = k + pass.moves[k..].iter().take_while(|m| !m.rapid).count();
                    }
                    // From where the last move ended.
                    let run = &points[k - 2..run_end.min(k - 1 + ARC_MAX_POINTS)];
                    if let Some((e, c, ccw)) = fit_arc(run, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM) {
                        let end = run[e];
                        out.line(&format!(
                            "{} X{:.4} Y{:.4} Z{:.4} I{:.4} J{:.4} F{}",
                            if ccw { "G3" } else { "G2" },
                            u(end[0]),
                            u(end[1]),
                            u(end[2]),
                            u(c[0] - at[0]),
                            u(c[1] - at[1]),
                            feed(o.tool.feed)
                        ));
                        k += e - 1;
                        at = end;
                        continue;
                    }
                }
                if m.rapid {
                    out.line(&format!("G0 X{:.4} Y{:.4} Z{:.4}", u(q[0]), u(q[1]), u(q[2])));
                } else {
                    let f = if vertical_down { o.tool.plunge_feed } else { o.tool.feed };
                    out.line(&format!("G1 X{:.4} Y{:.4} Z{:.4} F{}", u(q[0]), u(q[1]), u(q[2]), feed(f)));
                    if let (Some(s), true) = (dwell, vertical_down && o.tool.kind == ToolKind::Drill) {
                        let deepest_of_pass = pass.moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min);
                        if (q[2] - deepest_of_pass).abs() < 1e-9 {
                            out.dwell(s, 2);
                        }
                    }
                }
                at = q;
            }
        }
    }
    out.line(&format!("G0 Z{safe}"));
    out.line("M5");
    if let (Some(h), true) = (post.home, post.return_home) {
        out.line(&format!("G0 Z{:.4}", u(h[2].max(post.safe_z))));
        out.line(&format!("G0 X{:.4} Y{:.4}", u(h[0]), u(h[1])));
    }
    if let Some(end) = post.syntax.end {
        out.line(end);
    }
    if post.syntax.percent {
        out.g.push_str("%\n");
    }
    let e = crate::estimate::estimate(&out.g, &post.syntax, crate::estimate::RAPID);
    let mut note = Out { g: String::new(), syntax: &post.syntax, n: 0 };
    note.comment(&e.text());
    out.g.insert_str(estimate_at, &note.g);
    out.g
}

/// The tools a job uses, in the order they run.
pub fn job_tools(ops: &[Operation]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for o in ops {
        let n = o.tool.name();
        if out.last() != Some(&n) {
            out.push(n);
        }
    }
    out
}

/// Distance from p to the nearest edge of any loop (for tests and checks).
pub fn distance_to_loops(p: P2, loops: &[Vec<P2>]) -> f64 {
    loops.iter().flat_map(|l| (0..l.len()).map(move |i| (l[i], l[(i + 1) % l.len()]))).map(|(a, b)| seg_dist(p, a, b)).fold(f64::MAX, f64::min)
}

// ----------------------------------------------------------- quick engrave ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Fill {
    /// Along the lines only.
    #[default]
    None,
    /// Closed shapes filled with loops following the outline.
    Offset,
    /// Closed shapes filled with back-and-forth lines.
    Raster,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct EngraveParams {
    /// A V-bit (or engraving cutter) or an end mill.
    pub tool: Tool,
    pub depth: f64,
    pub fill: Fill,
    /// Fill line spacing as a fraction of the cut's width at depth.
    pub fill_stepover: f64,
    pub raster_angle_deg: f64,
    pub step: f64,
}

impl Default for EngraveParams {
    fn default() -> Self {
        EngraveParams {
            tool: Tool { kind: ToolKind::VBit, angle_deg: 30.0, tip_diameter: 0.2, pass_depth: 1.0, ..Tool::default() },
            depth: 0.3,
            fill: Fill::None,
            fill_stepover: 0.5,
            raster_angle_deg: 0.0,
            step: 0.15,
        }
    }
}

/// Width of the cut a tool makes at a depth.
pub fn cut_width(tool: &Tool, depth: f64) -> f64 {
    match tool.kind {
        ToolKind::VBit => tool.tip_diameter + 2.0 * depth * tool.tan_half(),
        _ => tool.diameter,
    }
}

/// Quick Engrave: the tool follows every sketch line at a fixed depth (one
/// pass, plunging in, as engraving machines do); closed shapes can be filled.
pub fn quick_engrave(paths: &[crate::Path], regions: &[Region], p: &EngraveParams) -> Result<Operation, Error> {
    if !(p.depth > 0.0) {
        return err("quick engrave: depth must be positive");
    }
    if !(p.tool.feed > 0.0 && p.tool.plunge_feed > 0.0) {
        return err("quick engrave: feeds must be positive");
    }
    if p.tool.kind == ToolKind::VBit && !(1.0..179.0).contains(&p.tool.angle_deg) {
        return err("quick engrave: V-bit angle must be between 1 and 179 degrees");
    }
    if p.fill != Fill::None && !(0.05..=1.0).contains(&p.fill_stepover) {
        return err("quick engrave: fill step-over must be between 0.05 and 1 of the cut width");
    }
    let z = -p.depth;
    let mut passes = Vec::new();
    for path in paths {
        let mut pts: Vec<[f64; 3]> = path.points.iter().map(|q| [q[0], q[1], z]).collect();
        if path.closed {
            pts.push(pts[0]);
        }
        if pts.len() >= 2 {
            passes.push(Pass::cut(simplify(&pts, 0.002)));
        }
    }
    if p.fill != Fill::None {
        let w = cut_width(&p.tool, p.depth);
        if !(w > 0.0) {
            return err("quick engrave: the tool cuts no width at that depth");
        }
        let spacing = w * p.fill_stepover;
        for region in regions {
            match p.fill {
                Fill::Offset => {
                    for ring in concentric_loops(&region.outer, &region.holes, 0.0, w / 2.0, spacing, p.step) {
                        let mut pts: Vec<[f64; 3]> = ring.iter().map(|q| [q[0], q[1], z]).collect();
                        pts.push(pts[0]);
                        passes.push(Pass::cut(simplify(&pts, 0.002)));
                    }
                }
                Fill::Raster => {
                    let edge = inset(&region.outer, &region.holes, w / 2.0, p.step);
                    for path in raster_paths(&edge, p.raster_angle_deg, spacing) {
                        passes.push(Pass::cut(path.iter().map(|q| [q[0], q[1], z])));
                    }
                }
                Fill::None => {}
            }
        }
    }
    if passes.is_empty() {
        return err("quick engrave: the sketch has no lines to engrave");
    }
    Ok(Operation { name: "Quick Engrave".into(), tool: p.tool.clone(), passes, warnings: Vec::new(), dwell_s: 0.0 })
}

// ---------------------------------------------------------------- fluting ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FluteRamp {
    /// Full depth along the whole line.
    Full,
    /// Ramp down from the start.
    Start,
    /// Ramp up to the end.
    End,
    /// Both ends ramp: a flute that tapers in and out.
    #[default]
    Both,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct FluteParams {
    /// Usually a ball nose or a V-bit.
    pub tool: Tool,
    pub depth: f64,
    pub ramp: FluteRamp,
    /// Length of each ramp, mm (0: half the line, a full taper).
    pub ramp_length: f64,
    /// Smooth (eased) ramps instead of straight ones.
    pub smooth: bool,
    pub step: f64,
}

impl Default for FluteParams {
    fn default() -> Self {
        FluteParams {
            tool: Tool { kind: ToolKind::BallNose, diameter: 6.35, pass_depth: 3.0, ..Tool::default() },
            depth: 3.0,
            ramp: FluteRamp::Both,
            ramp_length: 0.0,
            smooth: true,
            step: 0.15,
        }
    }
}

/// Depth factor (0..1) at arc length s of a flute of length total.
fn flute_factor(s: f64, total: f64, p: &FluteParams) -> f64 {
    let both = p.ramp == FluteRamp::Both;
    let l = if p.ramp_length > 0.0 {
        p.ramp_length
    } else if both {
        total / 2.0
    } else {
        total
    };
    let l = if both { l.min(total / 2.0) } else { l.min(total) };
    let shape = |u: f64| {
        let u = u.clamp(0.0, 1.0);
        if p.smooth { (1.0 - (std::f64::consts::PI * u).cos()) / 2.0 } else { u }
    };
    let start = if matches!(p.ramp, FluteRamp::Start | FluteRamp::Both) && l > 0.0 { shape(s / l) } else { 1.0 };
    let end = if matches!(p.ramp, FluteRamp::End | FluteRamp::Both) && l > 0.0 { shape((total - s) / l) } else { 1.0 };
    start.min(end)
}

/// Fluting: the tool runs along each open line, its depth following the ramp
/// profile (in passes no deeper than the pass depth).
pub fn flute(paths: &[crate::Path], p: &FluteParams) -> Result<Operation, Error> {
    p.tool.validate("fluting")?;
    if !(p.depth > 0.0) || p.ramp_length < 0.0 {
        return err("fluting: depth must be positive and ramp length not negative");
    }
    let open: Vec<&crate::Path> = paths.iter().filter(|q| !q.closed).collect();
    if open.is_empty() {
        return err("fluting: the sketch has no open lines to flute along");
    }
    let mut passes = Vec::new();
    for path in open {
        // Fine points so ramps keep their shape.
        let mut pts: Vec<P2> = vec![path.points[0]];
        for w in path.points.windows(2) {
            let n = (len2(w[0], w[1]) / 0.5).ceil().max(1.0) as usize;
            for k in 1..=n {
                let t = k as f64 / n as f64;
                pts.push([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t]);
            }
        }
        let mut s = vec![0.0];
        for w in pts.windows(2) {
            s.push(crate::end(&s) + len2(w[0], w[1]));
        }
        let total = crate::end(&s);
        for d in pass_depths(p.depth, p.tool.pass_depth) {
            let pass: Vec<[f64; 3]> = pts.iter().zip(&s).map(|(q, &si)| [q[0], q[1], -d * flute_factor(si, total, p)]).collect();
            passes.push(Pass::cut(simplify(&pass, 0.002)));
        }
    }
    Ok(Operation { name: "Fluting".into(), tool: p.tool.clone(), passes, warnings: Vec::new(), dwell_s: 0.0 })
}

// ------------------------------------------------------------------ prism ----

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct PrismParams {
    /// A V-bit: its angle sets the bevel.
    pub tool: Tool,
    /// Depth of the bevel at the shape's edge, mm. 0: deep enough that the
    /// widest part of each shape peaks exactly at the surface.
    pub height: f64,
    pub direction: Direction,
    pub step: f64,
}

impl Default for PrismParams {
    fn default() -> Self {
        PrismParams {
            tool: Tool { kind: ToolKind::VBit, angle_deg: 90.0, diameter: 25.4, pass_depth: 3.0, ..Tool::default() },
            height: 0.0,
            direction: Direction::Climb,
            step: 0.15,
        }
    }
}

/// Prism carving: each shape becomes a raised bevelled prism. The V-bit's tip
/// runs along the shape's edge at the bevel depth (stepping in from outside
/// for shallower passes), so its flank cuts faces rising at the bit's angle
/// from the edge to a ridge along the shape's centre line.
pub fn prism(regions: &[Region], p: &PrismParams) -> Result<Operation, Error> {
    let mut tool = p.tool.clone();
    tool.kind = ToolKind::VBit;
    tool.validate("prism")?;
    if p.height < 0.0 {
        return err("prism: height must not be negative");
    }
    let t = tool.tan_half();
    let mut passes = Vec::new();
    for region in regions {
        let h = if p.height > 0.0 { p.height } else { crate::max_inscribed_radius(region)? / t };
        if !(h > 0.0) {
            continue;
        }
        let c =
            ChamferParams { tool: tool.clone(), width: h * t + tool.tip_diameter / 2.0, side: Side::Outside, direction: p.direction, step: p.step };
        passes.extend(chamfer(std::slice::from_ref(region), &c)?.passes);
    }
    Ok(Operation { name: "Prism".into(), tool, passes, warnings: Vec::new(), dwell_s: 0.0 })
}

// --------------------------------------------------------- thread milling ----

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ThreadParams {
    /// A single-form thread mill: its cutting diameter.
    pub tool: Tool,
    /// Thread pitch, mm.
    pub pitch: f64,
    /// Length of thread down from the top, mm.
    pub length: f64,
    /// Internal (a threaded hole; the circle is the hole) or external (a
    /// threaded boss; the circle is the boss).
    pub internal: bool,
    pub right_hand: bool,
    /// Major diameter, mm (0: the circle's diameter).
    pub major_diameter: f64,
    /// Radial thread depth, mm (0: 0.6134 × pitch, ISO metric).
    pub thread_depth: f64,
    /// Radial passes to reach full thread depth.
    pub radial_passes: usize,
    pub min_diameter: f64,
    pub max_diameter: f64,
}

impl Default for ThreadParams {
    fn default() -> Self {
        ThreadParams {
            tool: Tool { kind: ToolKind::ThreadMill, diameter: 4.0, feed: 300.0, plunge_feed: 200.0, ..Tool::default() },
            pitch: 1.0,
            length: 8.0,
            internal: true,
            right_hand: true,
            major_diameter: 0.0,
            thread_depth: 0.0,
            radial_passes: 2,
            min_diameter: 0.0,
            max_diameter: 0.0,
        }
    }
}

/// Thread milling: helical passes round each circle, climb milling. A
/// right-hand helix turns counter-clockwise as it rises, so internal threads
/// climb from the bottom up and external ones from the top down. Radial passes
/// step out (internal) or in (external) to full thread depth.
pub fn thread_mill(circles: &[(P2, f64)], p: &ThreadParams) -> Result<Operation, Error> {
    if !(p.pitch > 0.0 && p.length > 0.0 && p.tool.diameter > 0.0 && p.radial_passes >= 1) {
        return err("thread milling: pitch, length, tool diameter and radial passes must be positive");
    }
    if !(p.tool.feed > 0.0 && p.tool.plunge_feed > 0.0) {
        return err("thread milling: feeds must be positive");
    }
    let r_tool = p.tool.radius();
    let depth = if p.thread_depth > 0.0 { p.thread_depth } else { 0.6134 * p.pitch };
    let picked: Vec<(P2, f64)> = circles
        .iter()
        .copied()
        .filter(|(_, r)| {
            let d = r * 2.0;
            (p.min_diameter <= 0.0 || d >= p.min_diameter - 1e-9) && (p.max_diameter <= 0.0 || d <= p.max_diameter + 1e-9)
        })
        .collect();
    if picked.is_empty() {
        return err("thread milling: no circles to thread (check the diameter limits)");
    }
    let mut passes = Vec::new();
    for (c, r) in picked {
        let major_r = if p.major_diameter > 0.0 { p.major_diameter / 2.0 } else { r };
        // Tool-centre radius at full depth, and where the first pass starts.
        let (final_rc, first_rc) =
            if p.internal { (major_r - r_tool, major_r - depth - r_tool) } else { (major_r - depth + r_tool, major_r + r_tool) };
        if p.internal && final_rc <= 0.0 {
            return err(format!("thread milling: a {:.2} mm thread mill is too big for a {:.2} mm thread", p.tool.diameter, major_r * 2.0));
        }
        let turns = p.length / p.pitch;
        let segs = ((turns * 72.0).ceil() as usize).max(8);
        // Rising helix turns CCW for a right-hand thread.
        let ccw_rising = p.right_hand;
        // Climb milling (CW spindle): internal bottom-up, external top-down.
        let rising = p.internal;
        let dir = if ccw_rising == rising { 1.0 } else { -1.0 };
        for k in 1..=p.radial_passes {
            let rc = first_rc + (final_rc - first_rc) * k as f64 / p.radial_passes as f64;
            let (z0, z1) = if rising { (-p.length, 0.0) } else { (0.0, -p.length) };
            let at = |a: f64, rad: f64, z: f64| [c[0] + rad * a.cos(), c[1] + rad * a.sin(), z];
            let mut moves = Vec::new();
            if p.internal {
                // Down the middle of the hole, out to the helix, round and up, back to the middle.
                moves.push(Move { to: [c[0], c[1], DRILL_CLEARANCE], rapid: true });
                moves.push(Move { to: [c[0], c[1], z0], rapid: false });
                moves.push(Move { to: at(0.0, rc, z0), rapid: false });
            } else {
                // Down beside the boss, clear of it, then in to the helix.
                let out = major_r + r_tool + 1.0;
                moves.push(Move { to: at(0.0, out, DRILL_CLEARANCE), rapid: true });
                moves.push(Move { to: at(0.0, out, z0), rapid: false });
                moves.push(Move { to: at(0.0, rc, z0), rapid: false });
            }
            for i in 1..=segs {
                let f = i as f64 / segs as f64;
                let a = dir * std::f64::consts::TAU * turns * f;
                moves.push(Move { to: at(a, rc, z0 + (z1 - z0) * f), rapid: false });
            }
            let a_end = dir * std::f64::consts::TAU * turns;
            if p.internal {
                moves.push(Move { to: [c[0], c[1], z1], rapid: false });
            } else {
                moves.push(Move { to: at(a_end, major_r + r_tool + 1.0, z1), rapid: false });
            }
            passes.push(Pass { moves });
        }
    }
    let mut tool = p.tool.clone();
    tool.kind = ToolKind::ThreadMill;
    Ok(Operation { name: "Thread Milling".into(), tool, passes, warnings: Vec::new(), dwell_s: 0.0 })
}

// ------------------------------------------------------- direction ticks ----

/// Passes' points (each as drawn) joined into one line by the moves the machine makes between them:
/// straight up to `safe_z`, across at that height, and down to the next pass's start. A pass
/// starting where the last ended needs no move.
pub fn joined_by_travel(passes: &[Vec<[f64; 3]>], safe_z: f64) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = Vec::new();
    for pass in passes.iter().filter(|p| !p.is_empty()) {
        if let (Some(&last), Some(&first)) = (out.last(), pass.first()) {
            let same = (0..3).all(|i| (last[i] - first[i]).abs() < 1e-9);
            if !same {
                let up = safe_z.max(last[2]).max(first[2]);
                out.push([last[0], last[1], up]);
                out.push([first[0], first[1], up]);
            }
        }
        out.extend_from_slice(pass);
    }
    out
}

/// A pass's points for a preview, with a small arrowhead ("tick") drawn into the line every
/// `spacing` mm of feed travel, pointing the way the tool moves. Each tick is a detour from the
/// path: tip, one wing, back to the tip, the other wing, back to the tip, so the pass still draws
/// as one line. Wings lie in the cut plane (XY), `size` mm long, at the tip's depth. Rapids and
/// plunges get none. At most `budget` ticks are added; it is lowered by the number used.
pub fn with_direction_ticks(pass: &Pass, spacing: f64, size: f64, budget: &mut usize) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = Vec::with_capacity(pass.moves.len());
    let Some(first) = pass.moves.first() else { return out };
    out.push(first.to);
    // The first tick sits half a spacing in, so short closed loops still get one.
    let mut next = spacing / 2.0;
    let mut travelled = 0.0;
    for w in pass.moves.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if !w[1].rapid && len > 1e-6 {
            let (ux, uy) = (dx / len, dy / len);
            while *budget > 0 && travelled + len >= next {
                let t = (next - travelled) / len;
                let tip = [a[0] + dx * t, a[1] + dy * t, a[2] + (b[2] - a[2]) * t];
                let back = [tip[0] - ux * size, tip[1] - uy * size];
                let side = [-uy * size * 0.5, ux * size * 0.5];
                out.push(tip);
                out.push([back[0] + side[0], back[1] + side[1], tip[2]]);
                out.push(tip);
                out.push([back[0] - side[0], back[1] - side[1], tip[2]]);
                out.push(tip);
                *budget -= 1;
                next += spacing;
            }
            travelled += len;
        }
        out.push(b);
    }
    out
}

// ---------------------------------------------------------------- drawing ----

/// The most points a toolpath's drawing may have. SolidCraft keeps at most 20,000 3D curves in
/// one sketch, and each segment of a drawn line is a curve of its own; the rest is headroom.
pub const DRAWING_MAX_POINTS: usize = 19_900;

/// The coarsest tolerance [`drawing`] simplifies to, mm, before it gives up the direction ticks
/// and then cuts the drawing short.
const DRAWING_MAX_TOLERANCE: f64 = 2.0;

/// A toolpath's drawing: its passes as the tool goes, joined by the travel moves between them.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    /// The line's points, sketch-plane mm, no two neighbours the same (a 3D line needs length).
    pub points: Vec<[f64; 3]>,
    /// How far, mm, the line may stray from the cut path to fit (0: it is the path, point for point).
    pub tolerance: f64,
    /// Whether it has the direction ticks.
    pub ticks: bool,
    /// False when even simplified it would not fit and was cut short: it shows the start of the
    /// toolpath only.
    pub complete: bool,
}

/// The drawing of `ops`: every pass with its direction ticks — one every 20 mm of cut, fewer on
/// long jobs (at most 600 in all), sized to the tool — joined by travel moves up to `safe_z`, in
/// at most `max_points` points. A toolpath too dense for that is simplified: each pass loses the
/// points its line can do without while staying within a tolerance of the path, the smallest
/// tolerance that fits (from 5 µm, doubling). Past [`DRAWING_MAX_TOLERANCE`] the ticks go; if it
/// still does not fit it is cut short (`complete: false`).
pub fn drawing(ops: &[Operation], safe_z: f64, max_points: usize) -> Drawing {
    let max_points = max_points.max(2);
    for ticks in [true, false] {
        let mut tol = 0.0;
        while tol <= DRAWING_MAX_TOLERANCE {
            let points = drawing_points(ops, safe_z, tol, ticks, max_points);
            if points.len() <= max_points {
                return Drawing { points, tolerance: tol, ticks, complete: true };
            }
            tol = if tol == 0.0 { 0.005 } else { tol * 2.0 };
        }
    }
    let mut points = drawing_points(ops, safe_z, DRAWING_MAX_TOLERANCE, false, max_points);
    points.truncate(max_points);
    Drawing { points, tolerance: DRAWING_MAX_TOLERANCE, ticks: false, complete: false }
}

/// The drawing's points with each pass simplified to `tol` (0: as it is), with or without ticks: no
/// more passes of it than it takes to have over `max_points`, as a large job's whole path takes
/// much of the plugin's memory.
fn drawing_points(ops: &[Operation], safe_z: f64, tol: f64, ticks: bool, max_points: usize) -> Vec<[f64; 3]> {
    let mut budget = if ticks { 600usize } else { 0 };
    let total: f64 = if ticks { ops.iter().map(|o| o.cut_length()).sum() } else { 0.0 };
    let spacing = (total / 600.0).max(20.0);
    let mut pts: Vec<[f64; 3]> = Vec::new();
    // Where the last pass ended.
    let mut at: Option<[f64; 3]> = None;
    for (op, pass) in ops.iter().flat_map(|op| op.passes.iter().map(move |pass| (op, pass))) {
        let size = (op.tool.diameter * 0.5).clamp(1.5, 5.0);
        let pass = if tol > 0.0 { Cow::Owned(simplified(pass, tol)) } else { Cow::Borrowed(pass) };
        let line = with_direction_ticks(&pass, spacing, size, &mut budget);
        let from = at.map(|q| vec![q]).unwrap_or_default();
        for q in joined_by_travel(&[from, line], safe_z) {
            if pts.last().is_none_or(|l| (0..3).any(|i| (l[i] - q[i]).abs() > 1e-6)) {
                pts.push(q);
            }
            at = Some(q);
        }
        if pts.len() > max_points {
            break;
        }
    }
    pts
}

/// The pass with the moves its line can do without left out: every point of it stays within
/// `tol` mm of the line through the moves kept. Rapid moves, and the move each starts from, are
/// always kept, so feed and rapid stay told apart.
fn simplified(pass: &Pass, tol: f64) -> Pass {
    let m = &pass.moves;
    let n = m.len();
    if n <= 2 {
        return pass.clone();
    }
    // The ends of every rapid move split the pass into runs of feed moves, simplified one by one.
    let mut fixed: Vec<usize> = (0..n).filter(|&i| i == 0 || i == n - 1 || m[i].rapid || m.get(i + 1).is_some_and(|x| x.rapid)).collect();
    fixed.dedup();
    let pts: Vec<[f64; 3]> = m.iter().map(|x| x.to).collect();
    let mut keep = vec![false; n];
    for w in fixed.windows(2) {
        for i in simplify_indices(&pts[w[0]..=w[1]], tol) {
            keep[w[0] + i] = true;
        }
    }
    Pass { moves: (0..n).filter(|&i| keep[i]).map(|i| m[i]).collect() }
}

/// The indices of `pts` a line needs to stay within `tol` of every point (Douglas–Peucker, in
/// 3D): the first and last always, in order.
pub fn simplify_indices(pts: &[[f64; 3]], tol: f64) -> Vec<usize> {
    let n = pts.len();
    if n <= 2 {
        return (0..n).collect();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    // A stack, not recursion: a pass can have hundreds of thousands of points.
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (mut far, mut worst) = (a, -1.0f64);
        for (i, p) in pts.iter().enumerate().take(b).skip(a + 1) {
            let d = dist_to_segment(*p, pts[a], pts[b]);
            if d > worst {
                (far, worst) = (i, d);
            }
        }
        if worst > tol {
            keep[far] = true;
            stack.push((a, far));
            stack.push((far, b));
        }
    }
    (0..n).filter(|&i| keep[i]).collect()
}

/// The distance from `p` to the segment `a`–`b`, in 3D.
pub fn dist_to_segment(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let d = [ap[0] - ab[0] * t, ap[1] - ab[1] * t, ap[2] - ab[2] * t];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

// ------------------------------------------------------------- arc fitting ----

/// The longest arc starting at `pts[0]`: how many points it covers after the start, its centre
/// (XY) and whether it turns counter-clockwise about that centre. Every point of a run lies within `tol` mm of one
/// circle, turning one way by less than half a turn a step, with a depth that is the start's or
/// changes steadily with the angle turned (a helix, as a ramp makes), and each chord
/// between neighbours bows less than `tol` from the arc, so the arc is the path the points
/// trace. A run must have at least `min_steps` steps, sweep less than a full turn and have a
/// radius of at most `max_r`; straight runs and anything else give `None`.
pub fn fit_arc(pts: &[[f64; 3]], tol: f64, min_steps: usize, max_r: f64) -> Option<(usize, [f64; 2], bool)> {
    let p0 = *pts.first()?;
    let mut best = None;
    let mut e = min_steps;
    // Each circle tried is hardly another than the last, so what is known of the run about one of
    // them mostly settles it without going through all of it again.
    let mut known: Option<Turning> = None;
    let mut again = 0;
    while e < pts.len() {
        let Some((c, r)) = circle_through(p0, pts[e / 2], pts[e]) else { break };
        // The way the run goes round the centre, not the bend of its first three points: on a
        // gentle arc those can bend the other way within the tolerance, and the wrong G2/G3 makes
        // the controller go the long way round the circle.
        if !(r <= max_r) {
            break;
        }
        let sure = known.as_mut().and_then(|k| {
            k.go_on(&pts[..=e]);
            k.turn(c, r, tol)
        });
        let ccw = match sure {
            Some(ccw) => ccw,
            None => {
                let Some(ccw) = run_turn(&pts[..=e], c, r, tol) else { break };
                // Again about this circle, but not at every point where that settles nothing.
                if e >= again {
                    known = Some(Turning::about(c, &pts[..=e]));
                    again = e + e / 8 + 1;
                }
                ccw
            }
        };
        best = Some((e, c, ccw));
        e += 1;
    }
    best
}

/// The circle in XY through three points, or `None` when they are (nearly) in a line.
fn circle_through(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<([f64; 2], f64)> {
    let (bx, by, cx, cy) = (b[0] - a[0], b[1] - a[1], c[0] - a[0], c[1] - a[1]);
    let d = 2.0 * (bx * cy - by * cx);
    if d.abs() < 1e-12 {
        return None;
    }
    let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
    let ux = (cy * b2 - by * c2) / d;
    let uy = (bx * c2 - cx * b2) / d;
    let r = (ux * ux + uy * uy).sqrt();
    r.is_finite().then_some(([a[0] + ux, a[1] + uy], r))
}

/// What is known of a run of points about one centre, to tell without looking at them again that
/// they turn about another near it as an arc does.
struct Turning {
    c: P2,
    /// How many of the points it has been told of, and the last.
    n: usize,
    last: [f64; 3],
    /// The least and most of: the points' distances from `c`, and the cross products of each two
    /// neighbours seen from it.
    far: [f64; 2],
    cross: [f64; 2],
    /// The longest step, and the angle turned.
    step: f64,
    swept: f64,
    /// The depth of the first point, how fast it is taken to change with the angle turned, and the
    /// most any point is off that.
    from: f64,
    rate: f64,
    off: f64,
}

/// How deep a helix's points may be off it, mm.
const HELIX_TOLERANCE_MM: f64 = 1e-4;

impl Turning {
    fn about(c: P2, run: &[[f64; 3]]) -> Turning {
        let first = run[0];
        let d = len2(c, [first[0], first[1]]);
        let mut t =
            Turning { c, n: 1, last: first, far: [d; 2], cross: [f64::MAX, f64::MIN], step: 0.0, swept: 0.0, from: first[2], rate: 0.0, off: 0.0 };
        let turned: Vec<f64> = (2..=run.len())
            .map(|n| {
                t.go_on(&run[..n]);
                t.swept
            })
            .collect();
        if t.swept > 0.0 {
            t.rate = (t.last[2] - t.from) / t.swept;
            t.off = run[1..].iter().zip(&turned).map(|(q, turned)| (q[2] - (t.from + t.rate * turned)).abs()).fold(0.0, f64::max);
        }
        t
    }

    /// Told of the rest of `run`, which starts with the points it knows.
    fn go_on(&mut self, run: &[[f64; 3]]) {
        let widen = |r: &mut [f64; 2], v: f64| *r = [r[0].min(v), r[1].max(v)];
        for &q in &run[self.n..] {
            let (u, v) = ([self.last[0] - self.c[0], self.last[1] - self.c[1]], [q[0] - self.c[0], q[1] - self.c[1]]);
            let cross = u[0] * v[1] - u[1] * v[0];
            widen(&mut self.cross, cross);
            widen(&mut self.far, (v[0] * v[0] + v[1] * v[1]).sqrt());
            self.step = self.step.max(((q[0] - self.last[0]).powi(2) + (q[1] - self.last[1]).powi(2)).sqrt());
            self.swept += cross.atan2(u[0] * v[0] + u[1] * v[1]).abs();
            self.off = self.off.max((q[2] - (self.from + self.rate * self.swept)).abs());
            self.last = q;
        }
        self.n = run.len();
    }

    /// What [`run_turn`] says of the points, where that is certain: when each of its tests is
    /// passed with room to spare, by the most that moving the centre can change it. None when it
    /// has to be asked.
    fn turn(&self, c: P2, r: f64, tol: f64) -> Option<bool> {
        const ROOM: f64 = 1e-7;
        let moved = len2(self.c, c);
        let (inner, outer) = (r - tol, r + tol);
        let on_circle = self.far[0] - moved >= inner + ROOM && self.far[1] + moved <= outer - ROOM;
        // Steps shorter than the radius turn less than a sixth of the way round, and the centre
        // moves across none of them.
        if !on_circle || !(self.step < inner && moved + self.step < self.far[0]) {
            return None;
        }
        // Each two neighbours' cross product, seen from `c`, is out by no more than this.
        let out = moved * self.step;
        let ccw = self.cross[0] > 0.0;
        let (least, most) = if ccw { (self.cross[0], self.cross[1]) } else { (-self.cross[1], -self.cross[0]) };
        // All turn one way by a visible amount (an angle is more than its sine).
        if !(least - out > 1e-8 * outer * outer) {
            return None;
        }
        // The most any turns: up to a half, an angle is less than its sine times this.
        let sine = (most + out) / (inner * inner);
        let angle = sine * (1.0 + 0.2 * sine * sine);
        let bow = r * angle * angle / 8.0;
        // Only the ends' directions change the angle turned, to any of the points.
        let aside = 4.0 * moved / self.far[0];
        // A depth is off by what it is off the rate assumed, what the rate now found makes of the
        // whole angle, and what the angles being out makes of both the rate and the point.
        let drop = self.last[2] - self.from;
        let steady = drop == 0.0 && self.rate == 0.0 && self.off == 0.0
            || aside < 0.5 * self.swept
                && self.off + (drop - self.rate * self.swept).abs() + 2.0 * drop.abs() * aside / (self.swept - aside) <= HELIX_TOLERANCE_MM - 1e-8;
        let part_way = self.swept + aside < std::f64::consts::TAU - 1e-3 - 1e-6;
        (sine <= 0.5 && bow <= tol - ROOM && moved <= 0.5 * self.far[0] && part_way && steady).then_some(ccw)
    }
}

/// Whether `run` traces an arc of the circle `c`, `r` (see [`fit_arc`]): `Some(true)` when it
/// turns counter-clockwise about `c`, `Some(false)` clockwise, `None` when it is no such arc.
fn run_turn(run: &[[f64; 3]], c: [f64; 2], r: f64, tol: f64) -> Option<bool> {
    let angle = |p: [f64; 3]| (p[1] - c[1]).atan2(p[0] - c[0]);
    let mut swept = 0.0;
    let mut sign = 0.0;
    // The angle turned at each point, to check the depth against.
    let mut turned = Vec::with_capacity(run.len());
    turned.push(0.0);
    for w in run.windows(2) {
        let (p, q) = (w[0], w[1]);
        if ((q[0] - c[0]).hypot(q[1] - c[1]) - r).abs() > tol {
            return None;
        }
        let mut d = angle(q) - angle(p);
        if d > std::f64::consts::PI {
            d -= std::f64::consts::TAU;
        } else if d < -std::f64::consts::PI {
            d += std::f64::consts::TAU;
        }
        // Each step turns the same way, by a visible amount.
        if d.abs() < 1e-9 || (sign != 0.0 && d.signum() != sign) {
            return None;
        }
        sign = d.signum();
        // The chord's bow from the arc (its sagitta) stays within tolerance.
        if r * (1.0 - (d.abs() / 2.0).cos()) > tol {
            return None;
        }
        swept += d.abs();
        turned.push(swept);
    }
    if swept >= std::f64::consts::TAU - 1e-3 {
        return None;
    }
    // Depth: level, or changing in step with the angle (a helix); anything else stays lines.
    let (z0, z1) = (run[0][2], run[run.len() - 1][2]);
    let helical = run.iter().zip(&turned).all(|(p, t)| (p[2] - (z0 + (z1 - z0) * t / swept)).abs() <= HELIX_TOLERANCE_MM);
    helical.then_some(sign > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`fit_arc`] going through the whole run for every circle.
    fn plainly(pts: &[[f64; 3]], tol: f64) -> Option<(usize, [f64; 2], bool)> {
        let mut best = None;
        for e in ARC_MIN_STEPS..pts.len() {
            let Some((c, r)) = circle_through(pts[0], pts[e / 2], pts[e]) else { break };
            let Some(ccw) = (r <= ARC_MAX_RADIUS_MM).then(|| run_turn(&pts[..=e], c, r, tol)).flatten() else { break };
            best = Some((e, c, ccw));
        }
        best
    }

    /// Arcs, helices and what is nearly one, by up to a few times each tolerance, are fitted as by
    /// going through every point for every circle.
    #[test]
    fn an_arc_is_fitted_as_by_looking_at_every_point() {
        let mut seed = 11u64;
        let mut random = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        let mut fitted = 0;
        for case in 0..3000 {
            let r = 10f64.powf(3.3 * random());
            let (x, y) = (1000.0 * random(), 1000.0 * random());
            let bow = 0.007 * random();
            let turn = 2.0 * (1.0 - bow / r).max(-1.0).acos() * if random() < 0.5 { 1.0 } else { -1.0 };
            let n = ((std::f64::consts::TAU * 1.1 / turn.abs()) as usize).min(5 + (random() * 300.0) as usize);
            let (off, wave) = ([0.0, 0.0, 0.002, 0.008][case % 4] * random(), random());
            let (drop, off_drop) = ([0.0, 0.0, 0.01, 2e-4 * random()][case / 4 % 4], [0.0, 3e-4][case / 16 % 2] * random());
            let uneven = if case % 5 == 0 { 0.6 } else { 0.0 };
            let (mut t, mut z) = (random() * 6.0, -random());
            let mut pts: Vec<[f64; 3]> = (0..n)
                .map(|i| {
                    let step = turn * (1.0 - uneven * random());
                    t += step;
                    z -= drop * (step / turn);
                    let r = r + off * if case % 3 == 0 { (i as f64 * wave).sin() } else { random() - 0.5 };
                    [x + r * t.cos(), y + r * t.sin(), z + off_drop * (random() - 0.5)]
                })
                .collect();
            // Straight on, or back, or the same point again.
            if case % 7 == 0 && n > 8 {
                let k = 6 + (random() * (n - 7) as f64) as usize;
                pts[k] = [pts[k - 1], [x, y, z], pts[k - 2]][case / 7 % 3];
            }
            let (new, old) = (fit_arc(&pts, ARC_TOLERANCE_MM, ARC_MIN_STEPS, ARC_MAX_RADIUS_MM), plainly(&pts, ARC_TOLERANCE_MM));
            assert_eq!(new, old, "case {case}");
            fitted += old.is_some() as usize;
        }
        assert!((1000..2990).contains(&fitted), "{fitted} fitted");
    }
}
