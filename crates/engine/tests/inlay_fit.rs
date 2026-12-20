//! Fit of a V-carve inlay, measured from the cutting moves themselves, not from the settings.
//!
//! Each blank is cut on a height map: every move of the V-bit (a cone) and of the clearing end mill
//! (a flat disc) lowers the cells under it. The plug's map is then turned over (mirrored back), set
//! face down at its seat depth, and compared with the pocket's map cell by cell:
//!
//! * clearance = how deep the pocket is there - how deep the plug reaches there. Negative is
//!   interference: wood in both parts at once, so the plug can't seat.
//! * taper sections: along lines across the motif, where the pocket's wall and the plug's wall
//!   cross each depth, signed (plug wall inside the pocket wall is positive: a gap).
//!
//! The motif is asymmetric under the mirror (an L with its counter off centre), so a plug cut
//! unmirrored or seated at the wrong depth shows up as interference.

use carvepath_engine::ops::*;
use carvepath_engine::{P2, Params, Region};

/// Grid spacing of the height maps, mm.
const CELL: f64 = 0.05;

fn densify(l: &[P2], step: f64) -> Vec<P2> {
    let mut out = Vec::new();
    for i in 0..l.len() {
        let (a, b) = (l[i], l[(i + 1) % l.len()]);
        let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / step).ceil().max(1.0) as usize;
        for k in 0..n {
            let t = k as f64 / n as f64;
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    out
}

/// An L, 34 wide and 26 tall, with a 5 x 12 counter off centre in its upright: no mirror maps it
/// onto itself. Sampled at 0.15 mm, as a sketch's outlines are.
fn motif() -> Vec<Region> {
    let outer = vec![[0.0, 0.0], [34.0, 0.0], [34.0, 10.0], [16.0, 10.0], [16.0, 26.0], [0.0, 26.0]];
    let counter = vec![[4.0, 4.0], [4.0, 16.0], [9.0, 16.0], [9.0, 4.0]];
    vec![Region { outer: densify(&outer, 0.15), holes: vec![densify(&counter, 0.15)] }]
}

struct Map {
    x0: f64,
    y0: f64,
    nx: usize,
    ny: usize,
    /// Top of the material at each cell, mm (0 = the blank's top, negative = cut).
    z: Vec<f64>,
}

impl Map {
    fn new(b: [f64; 4]) -> Map {
        let nx = ((b[2] - b[0]) / CELL).ceil() as usize + 1;
        let ny = ((b[3] - b[1]) / CELL).ceil() as usize + 1;
        Map { x0: b[0], y0: b[1], nx, ny, z: vec![0.0; nx * ny] }
    }
    fn at(&self, x: f64, y: f64) -> f64 {
        let i = ((x - self.x0) / CELL).round();
        let j = ((y - self.y0) / CELL).round();
        if i < 0.0 || j < 0.0 || i as usize >= self.nx || j as usize >= self.ny {
            return 0.0;
        }
        self.z[j as usize * self.nx + i as usize]
    }
    /// Lower the cells under one straight move of a tool from `a` to `b` (tip positions), exactly:
    /// a V-bit's cone (k = tan of its half angle) or an end mill's flat disc (radius `r`).
    fn sweep(&mut self, a: [f64; 3], b: [f64; 3], vbit: Option<f64>, r: f64) {
        let deepest = -a[2].min(b[2]);
        if deepest <= 0.0 {
            return; // in the air
        }
        let reach = vbit.map_or(r, |k| deepest * k);
        let (lo_x, hi_x) = (a[0].min(b[0]) - reach, a[0].max(b[0]) + reach);
        let (lo_y, hi_y) = (a[1].min(b[1]) - reach, a[1].max(b[1]) + reach);
        let (dx, dy, dz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
        let len = dx.hypot(dy);
        let (ux, uy) = if len > 1e-12 { (dx / len, dy / len) } else { (1.0, 0.0) };
        let i0 = ((lo_x - self.x0) / CELL).floor().max(0.0) as usize;
        let j0 = ((lo_y - self.y0) / CELL).floor().max(0.0) as usize;
        let i1 = (((hi_x - self.x0) / CELL).ceil().max(0.0) as usize).min(self.nx - 1);
        let j1 = (((hi_y - self.y0) / CELL).ceil().max(0.0) as usize).min(self.ny - 1);
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (x, y) = (self.x0 + i as f64 * CELL, self.y0 + j as f64 * CELL);
                // The cell in the move's frame: u along it, v across.
                let (cx, cy) = (x - a[0], y - a[1]);
                let u = cx * ux + cy * uy;
                let v = (-cx * uy + cy * ux).abs();
                let z_at = |t: f64| a[2] + t * dz;
                let d_at = |t: f64| (u - t * len).hypot(v);
                let low = match vbit {
                    Some(k) => {
                        // Lowest point of the cone over the move: z(t) + d(t) / k is convex in t.
                        let g = |t: f64| z_at(t) + d_at(t) / k;
                        let mut best = g(0.0).min(g(1.0));
                        if len > 1e-12 {
                            let m = k * dz / len;
                            if m.abs() < 1.0 {
                                let t = ((u - m * v / (1.0 - m * m).sqrt()) / len).clamp(0.0, 1.0);
                                best = best.min(g(t));
                            }
                        }
                        best
                    }
                    None => {
                        // The disc covers the cell for t where d(t) <= r; z is linear, so its
                        // lowest is at an end of that stretch.
                        if v > r {
                            continue;
                        }
                        if len <= 1e-12 {
                            if d_at(0.0) > r {
                                continue;
                            }
                            a[2].min(b[2])
                        } else {
                            let h = (r * r - v * v).sqrt();
                            let (t0, t1) = (((u - h) / len).max(0.0), ((u + h) / len).min(1.0));
                            if t0 > t1 {
                                continue;
                            }
                            z_at(t0).min(z_at(t1))
                        }
                    }
                };
                let c = &mut self.z[j * self.nx + i];
                *c = c.min(low);
            }
        }
    }
    /// Cut every move of the operations (rapids above the top cut nothing).
    fn cut(&mut self, ops: &[Operation]) {
        for o in ops {
            let t = &o.tool;
            let vbit = (t.kind == ToolKind::VBit).then(|| (t.angle_deg.to_radians() / 2.0).tan());
            for pass in &o.passes {
                let mut prev: Option<[f64; 3]> = None;
                for m in &pass.moves {
                    self.sweep(prev.unwrap_or(m.to), m.to, vbit, t.diameter / 2.0);
                    prev = Some(m.to);
                }
            }
        }
    }
}

/// Settings and tools as a shop would use them: a 60 degree V-bit and a 3 mm clearing end mill.
fn setup(ip: &InlayParams) -> (Params, Tool, Tool) {
    let base = Params { bit_angle_deg: 60.0, flat_tool_diameter: 3.0, stepover: 0.4, ..Params::default() };
    let v = Tool { kind: ToolKind::VBit, angle_deg: 60.0, diameter: 12.7, number: Some(8), ..Tool::default() };
    let c = Tool { kind: ToolKind::EndMill, diameter: 3.0, number: Some(3), ..Tool::default() };
    let _ = ip;
    (base, v, c)
}

struct Fit {
    pocket: Map,
    plug: Map,
    /// Mirror line of the plug, x.
    cx: f64,
    /// Depth of the plug's face in the pocket, mm.
    seat: f64,
    /// The area the plug blank keeps (its cleared box): outside it the blank is trimmed away.
    plug_box: [f64; 4],
}

impl Fit {
    fn cut(regions: &[Region], ip: &InlayParams, plug_angle: f64) -> Fit {
        let (base, v, c) = setup(ip);
        let (pocket_ops, _) = inlay(regions, ip, &base, &v, Some(&c)).unwrap();
        let plug_base = Params { bit_angle_deg: plug_angle, ..base };
        let plug_v = Tool { angle_deg: plug_angle, ..v.clone() };
        let (_, plug_ops) = inlay(regions, ip, &plug_base, &plug_v, Some(&c)).unwrap();
        let b = inlay_plug_box(regions, ip.margin);
        let grown = [b[0] - 8.0, b[1] - 8.0, b[2] + 8.0, b[3] + 8.0];
        let mut pocket = Map::new(grown);
        pocket.cut(&pocket_ops);
        let mut plug = Map::new(grown);
        plug.cut(&plug_ops);
        let xs: Vec<f64> = regions.iter().flat_map(|r| r.outer.iter().map(|q| q[0])).collect();
        let cx = (xs.iter().copied().fold(f64::MAX, f64::min) + xs.iter().copied().fold(f64::MIN, f64::max)) / 2.0;
        Fit { pocket, plug, cx, seat: ip.start_depth, plug_box: b }
    }
    /// How deep into the pocket blank the seated plug's wood reaches at (x, y) (None where the
    /// plug blank is trimmed away). `mirrored`: turn the plug over (as it must be).
    fn plug_reach(&self, x: f64, y: f64, mirrored: bool) -> Option<f64> {
        let px = if mirrored { 2.0 * self.cx - x } else { x };
        let b = self.plug_box;
        if px < b[0] || px > b[2] || y < b[1] || y > b[3] {
            return None;
        }
        // A cell `h` below the plug blank's top lies `seat + h` deep in the pocket blank.
        Some(self.seat + self.plug.at(px, y))
    }
    fn pocket_depth(&self, x: f64, y: f64) -> f64 {
        -self.pocket.at(x, y)
    }
    /// The least clearance over the plug's box, and where it is.
    fn worst(&self, mirrored: bool) -> (f64, [f64; 2]) {
        let b = self.plug_box;
        let mut worst = (f64::MAX, [0.0, 0.0]);
        let mut y = b[1];
        while y <= b[3] {
            let mut x = b[0];
            while x <= b[2] {
                if let Some(reach) = self.plug_reach(x, y, mirrored) {
                    let c = self.pocket_depth(x, y) - reach;
                    if c < worst.0 {
                        worst = (c, [x, y]);
                    }
                }
                x += CELL;
            }
            y += CELL;
        }
        worst
    }
    /// Along y = `y`, scanning x from `x_from` towards `x_to`: the first x where the pocket is
    /// `depth` deep, and where the seated plug's wood stops at that depth.
    fn walls(&self, y: f64, x_from: f64, x_to: f64, depth: f64) -> Option<(f64, f64)> {
        let dir = (x_to - x_from).signum();
        let mut x = x_from;
        let (mut pocket_wall, mut plug_wall) = (None, None);
        while (x_to - x) * dir > 0.0 {
            if pocket_wall.is_none() && self.pocket_depth(x, y) >= depth {
                pocket_wall = Some(x);
            }
            if plug_wall.is_none() && self.plug_reach(x, y, true).is_some_and(|r| r >= depth) {
                plug_wall = Some(x);
            }
            x += dir * CELL / 4.0;
        }
        Some((pocket_wall?, plug_wall?))
    }
}

/// D 4, glue gap 0.3, surface clearance 1.5, margin wide enough for the full clearance.
fn shop_settings() -> InlayParams {
    InlayParams::from_gaps(4.0, 0.3, 1.5, 4.0)
}

#[test]
fn a_mirrored_plug_seats_without_interference_and_leaves_the_glue_gap() {
    let ip = shop_settings();
    let fit = Fit::cut(&motif(), &ip, 60.0);
    let (worst, at) = fit.worst(true);
    eprintln!("least clearance {worst:+.4} mm at {at:?}");
    // Cells are 0.05 mm: a cell beside a wall reads its wall's height up to a cell off.
    assert!(worst > -0.01, "the plug interferes by {:.3} mm at {at:?}", -worst);

    // Under the plug's face (well inside the motif), the gap is the glue gap.
    for (x, y) in [(8.0, 20.0), (25.0, 5.0)] {
        let gap = fit.pocket_depth(x, y) - fit.plug_reach(x, y, true).unwrap();
        assert!((gap - ip.glue_gap()).abs() < 0.02, "glue gap {gap:.3} at ({x}, {y})");
    }
    // Outside the motif, the plug's carved floor stays the surface clearance above the pocket's top.
    for (x, y) in [(-2.0, 13.0), (25.0, 20.0)] {
        let gap = fit.pocket_depth(x, y) - fit.plug_reach(x, y, true).unwrap();
        assert!((gap - ip.surface_clearance()).abs() < 0.02, "surface clearance {gap:.3} at ({x}, {y})");
    }
}

#[test]
fn taper_sections_match_the_pocket_wall_at_every_depth() {
    let ip = shop_settings();
    let fit = Fit::cut(&motif(), &ip, 60.0);
    let k = 30f64.to_radians().tan();
    // Signed sections across the L's foot (y 5: outer walls at x 0 and 34) and across the
    // upright through the counter (y 10: walls at x 0, the counter's 4 and 9, and 16).
    // (y, from x, towards x, the drawn wall's x, +1 when the material is on the far side)
    let sections: &[(f64, f64, f64, f64)] = &[
        (5.0, -2.0, 4.0, 0.0),    // the L's left wall, scanning in
        (5.0, 36.0, 30.0, 34.0),  // the L's right wall
        (20.0, 18.0, 12.0, 16.0), // the upright's right wall
        (10.0, 6.5, 1.0, 4.0),    // the counter's left wall, from inside the counter
        (10.0, 6.5, 12.5, 9.0),   // the counter's right wall
    ];
    let mut report = Vec::new();
    let mut depth = 0.25;
    while depth < ip.start_depth - 0.1 {
        for &(y, from, to, drawn) in sections {
            let (pocket_x, plug_x) = fit.walls(y, from, to, depth).unwrap_or_else(|| panic!("no walls at y {y} depth {depth}"));
            // The pocket's wall is the drawn wall inset by k * depth.
            let want = drawn + (to - from).signum() * k * depth;
            let signed = (plug_x - pocket_x) * (to - from).signum();
            report.push(format!("y {y:>4} wall {drawn:>4} depth {depth:.2}: pocket {pocket_x:.3} (want {want:.3}), plug {signed:+.3}"));
            assert!((pocket_x - want).abs() < 0.08, "pocket wall {pocket_x:.3}, want {want:.3} (y {y}, depth {depth})");
            // The plug's wall meets it: no wood past it (negative) and no gap wider than sampling.
            assert!(signed > -0.06 && signed < 0.08, "plug wall {signed:+.3} from the pocket's (y {y}, depth {depth})");
        }
        depth += 0.5;
    }
    eprintln!("{}", report.join("\n"));
}

#[test]
fn the_fit_check_catches_an_unmirrored_plug_a_wrong_seat_and_another_bit() {
    let ip = shop_settings();
    let fit = Fit::cut(&motif(), &ip, 60.0);
    // The same plug, not turned over: the L's foot lands on solid wood.
    let (worst, _) = fit.worst(false);
    assert!(worst < -1.0, "an unmirrored plug should interfere, worst {worst:.3}");
    // A plug cut for a smaller glue gap than the pocket was (seated deeper than its face allows).
    let deep = Fit { seat: ip.start_depth + 0.5, ..Fit::cut(&motif(), &ip, 60.0) };
    assert!(deep.worst(true).0 < -0.2);
    // A plug cut with a 45 degree bit for a 60 degree pocket: its walls lean less, so it is too
    // full at depth.
    let other = Fit::cut(&motif(), &ip, 45.0);
    assert!(other.worst(true).0 < -0.2, "a 45 degree plug in a 60 degree pocket, worst {:.3}", other.worst(true).0);
}

#[test]
fn a_narrow_margin_still_fits_with_less_surface_clearance_at_its_edge() {
    // Margin under 2 k S: the background ridge rises before the full surface clearance.
    let ip = InlayParams::from_gaps(4.0, 0.3, 3.0, 2.0);
    let (base, v, c) = setup(&ip);
    let warnings = ip.check(&base, &v, Some(&c), true, carvepath_engine::job::InlayPart::Pair).unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let fit = Fit::cut(&motif(), &ip, 60.0);
    assert!(fit.worst(true).0 > -0.03);
}
