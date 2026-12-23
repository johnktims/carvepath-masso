//! Flat-area clearing: where the depth cap stops a V-bit from reaching the
//! edges, a flat end mill pockets the floor and the V-bit traces the floor's
//! edge at the capped depth.

use cavalier_contours::polyline::{PlineSource, PlineSourceMut, Polyline, seg_arc_radius_and_center};
use cavalier_contours::shape_algorithms::{Shape, ShapeOffsetOptions};

use crate::{P2, signed_area};

fn pline(l: &[P2], ccw: bool) -> Polyline<f64> {
    let mut pts: Vec<P2> = l.to_vec();
    if (signed_area(&pts) > 0.0) != ccw {
        pts.reverse();
    }
    let mut p = Polyline::new_closed();
    for q in pts {
        p.add(q[0], q[1], 0.0);
    }
    // Repeated and collinear points make the offset's slice stitching trip over
    // zero-length pieces; drop them first.
    p.remove_redundant(1e-7).unwrap_or(p)
}

/// Flatten a closed polyline with arc segments (bulges) to points.
fn flatten_pline<P: PlineSource<Num = f64>>(p: &P, step: f64) -> Vec<P2> {
    let n = p.vertex_count();
    let mut out = Vec::new();
    for i in 0..n {
        let a = p.at(i);
        let b = p.at((i + 1) % n);
        out.push([a.x, a.y]);
        if a.bulge.abs() > 1e-9 {
            // Arc from a to b; included angle = 4 atan(bulge), signed (+ = CCW).
            let theta = 4.0 * a.bulge.atan();
            let (r, c) = seg_arc_radius_and_center(a, b);
            let (cx, cy) = (c.x, c.y);
            let a0 = (a.y - cy).atan2(a.x - cx);
            let segs = ((r * theta.abs()) / step).ceil().max(2.0) as usize;
            for k in 1..segs {
                let t = a0 + theta * k as f64 / segs as f64;
                out.push([cx + r * t.cos(), cy + r * t.sin()]);
            }
        }
    }
    // A large job keeps thousands of these at once, and the plugin's memory is short.
    out.shrink_to_fit();
    out
}

/// A region as filled loops (outer + holes), offset inward by `d` (negative: outward).
/// Returns the offset loops (outer boundaries and holes alike), flattened.
pub fn inset(outer: &[P2], holes: &[Vec<P2>], d: f64, step: f64) -> Vec<Vec<P2>> {
    let mut plines = vec![pline(outer, true)];
    plines.extend(holes.iter().map(|h| pline(h, false)));
    let shape = Shape::from_plines(plines);
    let off = if d.abs() < 1e-12 { shape } else { shape.parallel_offset(d, &ShapeOffsetOptions::default()) };
    off.ccw_plines.iter().chain(off.cw_plines.iter()).map(|ip| flatten_pline(&ip.polyline, step)).filter(|l| l.len() >= 3).collect()
}

/// Several regions (each an outer loop and its holes) offset together as one shape, so regions
/// that grow into each other merge. `d` > 0 grows them, `d` < 0 shrinks them. Returns the
/// loops, flattened: outer boundaries anticlockwise, holes clockwise, none overlapping.
pub fn grow_all(regions: &[(Vec<P2>, Vec<Vec<P2>>)], d: f64, step: f64) -> Vec<Vec<P2>> {
    let mut plines = Vec::new();
    for (outer, holes) in regions {
        plines.push(pline(outer, true));
        plines.extend(holes.iter().map(|h| pline(h, false)));
    }
    let shape = Shape::from_plines(plines);
    let off = shape.parallel_offset(-d, &ShapeOffsetOptions::default());
    let mut loops: Vec<Vec<P2>> = Vec::new();
    for (ip, ccw) in off.ccw_plines.iter().map(|p| (p, true)).chain(off.cw_plines.iter().map(|p| (p, false))) {
        let mut l = flatten_pline(&ip.polyline, step);
        if l.len() < 3 {
            continue;
        }
        if (signed_area(&l) > 0.0) != ccw {
            l.reverse();
        }
        loops.push(l);
    }
    loops
}

/// Concentric pocketing loops for a flat end mill of radius `r`, starting at
/// `start` inside the region (the floor's edge) and stepping `stepover` inward
/// until nothing is left. Innermost loops come first (cut from the middle out).
pub fn pocket(outer: &[P2], holes: &[Vec<P2>], start: f64, r: f64, stepover: f64, step: f64) -> Vec<Vec<P2>> {
    let mut rings: Vec<Vec<Vec<P2>>> = Vec::new();
    let mut d = start + r;
    for _ in 0..10_000 {
        let loops = inset(outer, holes, d, step);
        if loops.is_empty() {
            break;
        }
        rings.push(loops);
        d += stepover;
    }
    rings.into_iter().rev().flatten().collect()
}
