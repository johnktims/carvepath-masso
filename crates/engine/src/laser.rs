//! Laser cutting: the Laser Profile toolpath, the laser's output settings, and its G-code writer.
//!
//! A laser is another machine as well as another tool. It has no Z axis (the D1 Pro's focus is
//! set by hand), sets power with S (0 to `s_max`), runs M4 (power follows speed, off on G0), and
//! has no tool changes or spindle waits. So laser operations get a writer of their own, and the
//! exporter never puts them in a file with router moves: a router program on a laser fires it
//! at full power on every cutting move, and a laser program on a router cuts at whatever height
//! the bit starts.
//!
//! The geometry is Profile's: the same offsets (by half the kerf), loop direction and tab
//! placement, the tabs becoming bridges where the laser is off.

use serde::{Deserialize, Serialize};

use crate::ops::{self, Operation, Pass, Side, Tool, ToolKind};
use crate::{Error, P2, Region, err, point_in_loop};

// --------------------------------------------------------------- toolpath ----

/// The order passes go in when a shape is cut more than once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PassOrder {
    /// Each pass round every shape, then the next: shapes cool between passes.
    #[default]
    EachPass,
    /// Every pass on one shape, then the next shape.
    EachShape,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LaserParams {
    /// The laser: `diameter` its kerf, `feed` its speed, `power_pct`, `passes`, `air_assist`.
    pub tool: Tool,
    pub side: Side,
    /// Material left on the part, mm (negative cuts into it).
    pub allowance: f64,
    pub order: PassOrder,
    /// Bridges per closed shape (0: none), when `bridge_spacing` is 0.
    pub bridges: usize,
    /// One bridge every this far along each shape, mm (0: `bridges` per shape instead).
    pub bridge_spacing: f64,
    /// Uncut length of each bridge, mm.
    pub bridge_length: f64,
    /// Move bridges onto straight stretches, off corners and curves.
    pub bridge_avoid_corners: bool,
    pub step: f64,
}

impl Default for LaserParams {
    fn default() -> Self {
        LaserParams {
            tool: laser_tool(),
            side: Side::Outside,
            allowance: 0.0,
            order: PassOrder::EachPass,
            bridges: 0,
            bridge_spacing: 0.0,
            bridge_length: 0.5,
            bridge_avoid_corners: true,
            step: 0.15,
        }
    }
}

/// A laser with the values a new Laser Profile form starts from: a 10 W diode cutting 3 mm
/// plywood slowly, which is a starting point only.
pub fn laser_tool() -> Tool {
    Tool { kind: ToolKind::Laser, diameter: 0.1, feed: 300.0, power_pct: 100.0, passes: 2, flutes: 1, ..Tool::default() }
}

/// How deep a loop sits: the number of other loops around it.
pub(crate) fn depth_of(l: &[P2], loops: &[Vec<P2>]) -> usize {
    let Some(&p) = l.first() else { return 0 };
    loops.iter().filter(|o| !std::ptr::eq(o.as_slice(), l) && o.len() > 2 && point_in_loop(p, o)).count()
}

/// The pieces of a closed ring outside the bridges (arc-length intervals from its first point).
fn outside_bridges(ring: &[P2], intervals: &[(f64, f64)]) -> Vec<Vec<[f64; 3]>> {
    let closed = ops::ramp_closed(ring, 0.0, 0.0, 0.0);
    if intervals.is_empty() {
        return vec![closed];
    }
    // Profile's tabs, lifted to Z 1 over each bridge: what stays at Z 0 is cut.
    let lifted = ops::apply_tabs(&closed, ops::ring_length(ring), intervals, 1.0);
    let mut pieces: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut cur: Vec<[f64; 3]> = Vec::new();
    for w in lifted.windows(2) {
        let on = w[0][2].abs() < 1e-9 && w[1][2].abs() < 1e-9;
        if on {
            if cur.is_empty() {
                cur.push([w[0][0], w[0][1], 0.0]);
            }
            cur.push([w[1][0], w[1][1], 0.0]);
        } else if cur.len() > 1 {
            pieces.push(std::mem::take(&mut cur));
        } else {
            cur.clear();
        }
    }
    if cur.len() > 1 {
        pieces.push(cur);
    }
    // A piece running over the ring's start continues the first one: join them.
    if pieces.len() > 1
        && let (Some(last), Some(first)) = (pieces.last(), pieces.first())
        && let (Some(a), Some(b)) = (last.last(), first.first())
        && (a[0] - b[0]).abs() < 1e-9
        && (a[1] - b[1]).abs() < 1e-9
        && let Some(mut tail) = pieces.pop()
    {
        tail.extend(pieces[0].iter().skip(1));
        pieces[0] = tail;
    }
    pieces
}

/// Cut round the regions with a laser: on the line, or outside or inside offset by half the
/// kerf. Inner loops (holes, and parts inside them) are cut before the loops round them, so a
/// part never comes loose before its holes are cut.
pub fn profile(regions: &[Region], p: &LaserParams) -> Result<Operation, Error> {
    if p.tool.kind != ToolKind::Laser {
        return err("laser profile: the tool must be a laser");
    }
    p.tool.validate("laser profile")?;
    if !(p.bridge_spacing >= 0.0) {
        return err("laser profile: the bridge spacing can't be negative");
    }
    let bridges_on = p.bridges > 0 || p.bridge_spacing > 0.0;
    if bridges_on && !(p.bridge_length > 0.0) {
        return err("laser profile: bridges need a length");
    }
    let d = if p.side == Side::On { 0.0 } else { p.tool.radius() + p.allowance };
    // Every loop, oriented (the cut direction matters little to a laser; the same rule as
    // Profile's keeps drawings alike).
    let mut loops: Vec<Vec<P2>> = Vec::new();
    // Shapes smaller than the kerf leave no loop.
    let mut uncut = 0;
    for region in regions {
        let before = loops.len();
        for (ring, material_inside) in ops::side_loops(region, p.side, d, p.step) {
            if ring.len() > 2 {
                loops.push(ops::orient(ring, material_inside, ops::Direction::Climb));
            }
        }
        if loops.len() == before {
            uncut += 1;
        }
    }
    if loops.is_empty() {
        return err("laser profile: nothing to cut (the shapes are smaller than the kerf)");
    }
    // Inner loops first; otherwise in the order found.
    let depths: Vec<usize> = loops.iter().map(|l| depth_of(l, &loops)).collect();
    let mut order: Vec<usize> = (0..loops.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(depths[i]));

    // A bridge spans its length plus the kerf.
    let span = p.bridge_length + p.tool.diameter;
    let wanted = |perimeter: f64| if p.bridge_spacing > 0.0 { ((perimeter / p.bridge_spacing).round() as usize).max(1) } else { p.bridges };
    let mut bare = 0;
    let shapes: Vec<Vec<Vec<[f64; 3]>>> = order
        .iter()
        .map(|&i| {
            let ring = &loops[i];
            let perimeter = ops::ring_length(ring);
            let n = if bridges_on { wanted(perimeter).min((perimeter / (2.0 * span)).floor() as usize) } else { 0 };
            if bridges_on && n == 0 {
                bare += 1;
            }
            let centres = ops::tab_centres(ring, n, span, p.bridge_avoid_corners);
            let intervals = ops::tab_intervals(ring, &centres, 1e-6, span);
            outside_bridges(ring, &intervals)
        })
        .collect();

    let n = p.tool.laser_passes() as usize;
    let mut passes = Vec::new();
    match p.order {
        PassOrder::EachPass => {
            for _ in 0..n {
                for pieces in &shapes {
                    passes.extend(pieces.iter().map(|pc| Pass::cut(pc.iter().copied())));
                }
            }
        }
        PassOrder::EachShape => {
            for pieces in &shapes {
                for _ in 0..n {
                    passes.extend(pieces.iter().map(|pc| Pass::cut(pc.iter().copied())));
                }
            }
        }
    }
    let mut warnings: Vec<String> = ops::uncut_warning(uncut, regions.len(), &p.tool).into_iter().collect();
    if bare > 0 {
        let what = if bare == 1 { "1 shape is".to_string() } else { format!("{bare} shapes are") };
        warnings.push(format!("{what} too short for a bridge and will cut free"));
    }
    Ok(Operation { name: "Laser Profile".into(), tool: p.tool.clone(), passes, dwell_s: 0.0, warnings })
}

// ------------------------------------------------------------------ setup ----

/// The laser's output settings (Machine Setup › Laser). Written for the xTool D1 Pro; any GRBL
/// laser in laser mode ($32=1) reads the same.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct LaserSetup {
    /// The S value for full power (GRBL's $30; 1000 on the D1 Pro).
    pub s_max: f64,
    /// M4, power following speed so corners don't burn, rather than M3's constant power.
    pub dynamic_power: bool,
    /// Start with M17 (motors on), which the D1 Pro needs when it runs a file offline.
    pub enable_steppers: bool,
    /// Write M8/M9 round toolpaths with air assist on.
    pub air_assist_codes: bool,
    /// Go back to X0 Y0 at the end.
    pub return_home: bool,
}

impl Default for LaserSetup {
    fn default() -> Self {
        LaserSetup { s_max: 1000.0, dynamic_power: true, enable_steppers: true, air_assist_codes: false, return_home: true }
    }
}

impl LaserSetup {
    pub fn check(&self) -> Result<(), String> {
        if !(self.s_max >= 1.0 && self.s_max <= 100_000.0) {
            return Err("the laser's full-power S must be 1 to 100000".into());
        }
        Ok(())
    }
}

// ----------------------------------------------------------------- writer ----

fn n4(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// Laser operations (in machine coordinates, see `setup::place`) as one program: mm, absolute,
/// no Z, no pauses. `notes` go first as comments. Operations that aren't the laser's are left
/// out; the exporter never sends them here.
pub fn laser_gcode(ops: &[Operation], title: &str, ls: &LaserSetup, notes: &[String]) -> String {
    let syntax = crate::setup::Syntax::GRBL;
    let mut out = ops::Out { g: String::new(), syntax: &syntax, n: 0 };
    let ops: Vec<&Operation> = ops.iter().filter(|o| o.is_laser()).collect();
    for n in notes {
        out.comment(n);
    }
    out.comment(title);
    out.comment("LASER program: Z is never moved, so set the focus by hand. Not for a router.");
    out.comment(&format!("generated by carvepath-engine; mm; full power S{}", n4(ls.s_max)));
    let estimate_at = out.g.len();
    for o in &ops {
        let t = &o.tool;
        out.comment(&format!(
            "{} - {}, {} pass{}, {}% at {} mm/min",
            o.name,
            t.name(),
            t.laser_passes(),
            if t.laser_passes() == 1 { "" } else { "es" },
            n4(t.power_pct),
            n4(t.feed)
        ));
    }
    out.line("G21 G90 G17");
    if ls.enable_steppers {
        out.line("M17");
    }
    let on = if ls.dynamic_power { "M4" } else { "M3" };
    out.line(&format!("{on} S0"));
    let mut air = false;
    for o in &ops {
        let t = &o.tool;
        out.comment(&format!("-- {} --", o.name));
        let want_air = ls.air_assist_codes && t.air_assist;
        if want_air != air {
            out.line(if want_air { "M8" } else { "M9" });
            air = want_air;
        }
        let s = (t.power_pct.clamp(0.0, 100.0) / 100.0 * ls.s_max).round();
        for pass in &o.passes {
            let Some(first) = pass.start() else { continue };
            out.line(&format!("G0 X{} Y{}", n4(first[0]), n4(first[1])));
            let mut at = [first[0], first[1], 0.0];
            let mut set = false;
            let mut k = 1;
            while k < pass.moves.len() {
                // Power and speed on the first cut of each pass: G0 between passes leaves them
                // as they were, but a reader starting mid-file sees them.
                let sf = if set { String::new() } else { format!(" S{s:.0} F{}", n4(t.feed)) };
                let run: Vec<[f64; 3]> =
                    std::iter::once(at).chain(pass.moves[k..].iter().take_while(|m| !m.rapid).map(|m| [m.to[0], m.to[1], 0.0])).collect();
                if let Some((e, c, ccw)) = ops::fit_arc(&run, ops::ARC_TOLERANCE_MM, ops::ARC_MIN_STEPS, ops::ARC_MAX_RADIUS_MM) {
                    let end = run[e];
                    out.line(&format!(
                        "{} X{} Y{} I{} J{}{sf}",
                        if ccw { "G3" } else { "G2" },
                        n4(end[0]),
                        n4(end[1]),
                        n4(c[0] - at[0]),
                        n4(c[1] - at[1])
                    ));
                    k += e;
                    at = end;
                } else {
                    let q = pass.moves[k].to;
                    let g = if pass.moves[k].rapid { "G0" } else { "G1" };
                    let sf = if g == "G1" { sf } else { String::new() };
                    out.line(&format!("{g} X{} Y{}{sf}", n4(q[0]), n4(q[1])));
                    k += 1;
                    at = [q[0], q[1], 0.0];
                    if g == "G0" {
                        continue;
                    }
                }
                set = true;
            }
        }
    }
    if air {
        out.line("M9");
    }
    out.line("M5 S0");
    if ls.return_home {
        out.line("G0 X0 Y0");
    }
    out.line("M2");
    let e = crate::estimate::estimate(&out.g, &syntax, crate::estimate::RAPID);
    let mut note = ops::Out { g: String::new(), syntax: &syntax, n: 0 };
    note.comment(&e.text());
    out.g.insert_str(estimate_at, &note.g);
    out.g
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, w: f64) -> Vec<P2> {
        vec![[x, y], [x + w, y], [x + w, y + w], [x, y + w]]
    }

    fn laser(passes: u32) -> Tool {
        Tool { kind: ToolKind::Laser, diameter: 0.2, feed: 600.0, power_pct: 80.0, passes, ..Tool::default() }
    }

    fn params(passes: u32) -> LaserParams {
        LaserParams { tool: laser(passes), ..LaserParams::default() }
    }

    fn bbox(o: &Operation) -> (f64, f64, f64, f64) {
        let pts = o.passes.iter().flat_map(|p| p.moves.iter().map(|m| m.to));
        pts.fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p[0]), b.1.min(p[1]), b.2.max(p[0]), b.3.max(p[1])))
    }

    #[test]
    fn outside_is_offset_by_half_the_kerf_and_stays_at_z0() {
        let r = Region { outer: square(0.0, 0.0, 20.0), holes: vec![] };
        let o = profile(&[r], &params(1)).unwrap();
        let (x0, y0, x1, y1) = bbox(&o);
        assert!((x0 + 0.1).abs() < 1e-3 && (y0 + 0.1).abs() < 1e-3 && (x1 - 20.1).abs() < 1e-3 && (y1 - 20.1).abs() < 1e-3, "{x0} {y0} {x1} {y1}");
        assert!(o.passes.iter().flat_map(|p| &p.moves).all(|m| m.to[2] == 0.0));
        assert!(o.is_laser());
    }

    #[test]
    fn holes_are_cut_before_their_outline_and_passes_repeat() {
        let r = Region { outer: square(0.0, 0.0, 40.0), holes: vec![square(10.0, 10.0, 10.0)] };
        let o = profile(&[r], &params(3)).unwrap();
        // Two loops, three passes each.
        assert_eq!(o.passes.len(), 6);
        // Each pass: the hole (inside 10..20) first, then the outline.
        for (k, pass) in o.passes.iter().enumerate() {
            let x = pass.moves[0].to[0];
            let inner = x > 5.0 && x < 25.0;
            assert_eq!(inner, k % 2 == 0, "pass {k} starts at x {x}");
        }
        let by_shape = profile(
            &[Region { outer: square(0.0, 0.0, 40.0), holes: vec![square(10.0, 10.0, 10.0)] }],
            &LaserParams { order: PassOrder::EachShape, ..params(3) },
        )
        .unwrap();
        let inner: Vec<bool> = by_shape.passes.iter().map(|p| p.moves[0].to[0] > 5.0 && p.moves[0].to[0] < 25.0).collect();
        assert_eq!(inner, vec![true, true, true, false, false, false]);
    }

    #[test]
    fn bridges_leave_gaps_of_their_length() {
        let r = Region { outer: square(0.0, 0.0, 40.0), holes: vec![] };
        let p = LaserParams { bridges: 4, bridge_length: 2.0, side: Side::On, ..params(1) };
        let o = profile(&[r], &p).unwrap();
        assert_eq!(o.passes.len(), 4, "four bridges split the loop in four");
        let cut: f64 = o.cut_length();
        // 160 mm round, less four bridges of 2 mm plus the kerf.
        assert!((cut - (160.0 - 4.0 * 2.2)).abs() < 0.05, "{cut}");
    }

    #[test]
    fn a_router_tool_is_refused() {
        let r = Region { outer: square(0.0, 0.0, 20.0), holes: vec![] };
        let p = LaserParams { tool: Tool::default(), ..LaserParams::default() };
        assert!(profile(&[r], &p).is_err());
    }

    #[test]
    fn the_program_never_moves_z_and_scales_power() {
        let r = Region { outer: square(0.0, 0.0, 20.0), holes: vec![] };
        let o = profile(&[r], &params(2)).unwrap();
        let g = laser_gcode(&[o], "test", &LaserSetup::default(), &[]);
        assert!(g.contains("LASER program"));
        assert!(g.contains("M17\nM4 S0\n"));
        // 80% of 1000.
        assert!(g.contains(" S800 F600"));
        let code: Vec<&str> = g.lines().filter(|l| !l.starts_with('(')).collect();
        assert!(!code.iter().any(|l| l.contains('Z')), "{g}");
        assert!(!code.iter().any(|l| l.starts_with("M3 ") || l.contains("M0") || l.contains("M6")));
        assert!(g.trim_end().ends_with("M5 S0\nG0 X0 Y0\nM2"));
        assert!(g.contains("Estimated"), "{g}");
    }

    #[test]
    fn circles_become_arcs() {
        let n = 400;
        let circle: Vec<P2> = (0..n)
            .map(|k| {
                let t = k as f64 / n as f64 * std::f64::consts::TAU;
                [30.0 + 10.0 * t.cos(), 30.0 + 10.0 * t.sin()]
            })
            .collect();
        let o = profile(&[Region { outer: circle, holes: vec![] }], &LaserParams { side: Side::On, ..params(1) }).unwrap();
        let g = laser_gcode(&[o], "c", &LaserSetup::default(), &[]);
        let arcs = g.lines().filter(|l| l.starts_with("G2 ") || l.starts_with("G3 ")).count();
        let lines = g.lines().filter(|l| l.starts_with("G1 ")).count();
        assert!((1..=4).contains(&arcs) && lines < 10, "arcs {arcs}, lines {lines}\n{g}");
    }

    #[test]
    fn air_assist_codes_only_when_set() {
        let r = Region { outer: square(0.0, 0.0, 10.0), holes: vec![] };
        let p = LaserParams { tool: Tool { air_assist: true, ..laser(1) }, ..LaserParams::default() };
        let o = profile(&[r], &p).unwrap();
        assert!(!laser_gcode(std::slice::from_ref(&o), "t", &LaserSetup::default(), &[]).contains("M8"));
        let g = laser_gcode(
            &[o],
            "t",
            &LaserSetup { air_assist_codes: true, enable_steppers: false, dynamic_power: false, ..LaserSetup::default() },
            &[],
        );
        assert!(g.contains("M8") && g.contains("M9") && g.contains("M3 S0") && !g.contains("M17"));
    }
}
