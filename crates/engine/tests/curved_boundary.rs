use carvepath_engine::boundary::Limit;
use carvepath_engine::ops::{Operation, Tool, ToolKind};
use carvepath_engine::relief::{FinishParams, Heightmap, RoughParams, RoughStrategy, finishing_in, roughing_in};

fn distance(op: &Operation, x: f64, y: f64) -> f64 {
    op.passes
        .iter()
        .flat_map(|p| p.moves.windows(2))
        .map(|w| {
            let a = w[0].to;
            let b = w[1].to;
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let den = dx * dx + dy * dy;
            let t = if den > 0.0 { (((x - a[0]) * dx + (y - a[1]) * dy) / den).clamp(0.0, 1.0) } else { 0.0 };
            (x - a[0] - t * dx).hypot(y - a[1] - t * dy)
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn tessellated_round_boundary_has_cutter_reach() {
    let hm = Heightmap::from_fn(101, 101, 0.0, 0.0, 1.0, |_, _| -4.0);
    let circle = (0..720)
        .map(|i| {
            let a = 2.0 * std::f64::consts::PI * i as f64 / 720.0;
            [50.0 + 30.0 * a.cos(), 50.0 + 30.0 * a.sin()]
        })
        .collect();
    let limit = Limit::new(vec![circle], None);
    let corner_runs = limit.corner_lines(3.0);
    assert_eq!(corner_runs.len(), 8);
    let finish = finishing_in(
        &hm,
        &FinishParams {
            tool: Tool { kind: ToolKind::BallNose, diameter: 3.0, stepover: 1.0, ..Tool::default() },
            raster_angle_deg: 45.0,
            ..FinishParams::default()
        },
        Some(&limit),
    )
    .unwrap();
    let rough = roughing_in(
        &hm,
        &RoughParams {
            tool: Tool { kind: ToolKind::EndMill, diameter: 6.0, stepover: 1.0, pass_depth: 1.0, ..Tool::default() },
            strategy: RoughStrategy::Raster,
            raster_angle_deg: 45.0,
            allowance: 0.0,
            ..RoughParams::default()
        },
        Some(&limit),
    )
    .unwrap();
    let mut problems = Vec::new();
    for op in [&finish, &rough] {
        let mut worst: (f64, usize) = (0.0, 0);
        for i in 0..360 {
            let a = 2.0 * std::f64::consts::PI * i as f64 / 360.0;
            let (x, y) = (50.0 + 30.0 * a.cos(), 50.0 + 30.0 * a.sin());
            let d = distance(op, x, y);
            if d > worst.0 {
                worst = (d, i);
            }
        }
        if worst.0 > op.tool.radius() + 0.01 {
            problems.push((op.name.clone(), worst));
        }
    }
    assert!(problems.is_empty(), "{problems:?}");
}

fn oval(cx: f64, cy: f64, rx: f64, ry: f64, angle: f64, n: usize) -> Vec<[f64; 2]> {
    let (sn, cs) = angle.sin_cos();
    (0..n)
        .map(|i| {
            let a = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
            [cx + rx * a.cos() * cs - ry * a.sin() * sn, cy + rx * a.cos() * sn + ry * a.sin() * cs]
        })
        .collect()
}

#[test]
fn rotated_oval_hole_and_disjoint_round_region_keep_reach_and_links() {
    let hm = Heightmap::from_fn(101, 101, 0.0, 0.0, 1.0, |_, _| -4.0);
    let outer = oval(30.0, 50.0, 22.0, 10.0, 0.45, 720);
    let mut hole = oval(30.0, 50.0, 7.0, 3.0, 0.45, 360);
    hole.reverse();
    let island = oval(75.0, 50.0, 8.0, 8.0, 0.0, 360);
    let limit = Limit::new(vec![outer.clone(), hole.clone(), island.clone()], None);
    let finish = finishing_in(
        &hm,
        &FinishParams {
            tool: Tool { kind: ToolKind::BallNose, diameter: 3.0, stepover: 1.0, ..Tool::default() },
            raster_angle_deg: 45.0,
            ..FinishParams::default()
        },
        Some(&limit),
    )
    .unwrap();
    let rough = roughing_in(
        &hm,
        &RoughParams {
            tool: Tool { kind: ToolKind::EndMill, diameter: 6.0, stepover: 1.0, pass_depth: 1.0, ..Tool::default() },
            strategy: RoughStrategy::Raster,
            raster_angle_deg: 45.0,
            allowance: 0.0,
            ..RoughParams::default()
        },
        Some(&limit),
    )
    .unwrap();
    for op in [&finish, &rough] {
        for path in [&outer, &hole, &island] {
            for p in path.iter().step_by(5) {
                let reach = distance(op, p[0], p[1]);
                assert!(reach <= op.tool.radius() + 0.01, "{}: {p:?} missed by {reach}", op.name);
            }
        }
        for pass in &op.passes {
            for w in pass.moves.windows(2) {
                let (a, b) = (w[0].to, w[1].to);
                for i in 0..=10 {
                    let t = i as f64 / 10.0;
                    let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                    assert!(
                        limit.contains(p),
                        "{}: {a:?} to {b:?} crosses excluded area at {p:?}, edge distance {}",
                        op.name,
                        limit.edge_distance(p)
                    );
                }
            }
        }
    }
}
