use carvepath_engine::ops::{Tool, ToolKind};
use carvepath_engine::relief::*;

/// A dome of radius 10 rising 4 mm from a floor at -5, centred at (15, 15),
/// on a 30 x 30 map.
fn dome() -> Heightmap {
    Heightmap::from_fn(301, 301, 0.0, 0.0, 0.1, |x, y| {
        let r2 = (x - 15.0).powi(2) + (y - 15.0).powi(2);
        if r2 < 100.0 { -5.0 + 4.0 * (1.0 - r2 / 100.0) } else { -5.0 }
    })
}

/// The lowest tip height a tool may reach at (x, y), worked out directly
/// from the analytic surface by brute force (fine sampling).
fn true_tip(hm: &Heightmap, tool: &Tool, allowance: f64, x: f64, y: f64) -> f64 {
    let r = tool.radius();
    let reach = r + allowance;
    let mut best = f64::MIN;
    let n = 40;
    for a in 0..=n {
        for b in 0..=n {
            let (dx, dy) = (-reach + 2.0 * reach * a as f64 / n as f64, -reach + 2.0 * reach * b as f64 / n as f64);
            let dist = dx.hypot(dy);
            if dist > reach {
                continue;
            }
            let lift = match tool.kind {
                ToolKind::BallNose => (reach * reach - dist * dist).sqrt() - r,
                _ => {
                    if dist <= r {
                        allowance
                    } else {
                        (allowance * allowance - (dist - r).powi(2)).max(0.0).sqrt()
                    }
                }
            };
            best = best.max(hm.sample(x + dx, y + dy) + lift);
        }
    }
    best
}

#[test]
fn contours_of_a_disc() {
    let hm = dome();
    // Where the dome is above -3: a disc of radius sqrt(50).
    let loops = contours(&hm, |i, j| -3.0 - hm.z[j * hm.nx + i]);
    assert_eq!(loops.len(), 1);
    let a = signed_area(&loops[0]);
    assert!((a - std::f64::consts::PI * 50.0).abs() < 0.5, "area {a}");
    // And its complement: the map minus the disc, as an outer box and a hole.
    let rest = contours(&hm, |i, j| hm.z[j * hm.nx + i] + 3.0);
    assert_eq!(rest.len(), 2);
    let areas: Vec<f64> = rest.iter().map(|l| signed_area(l)).collect();
    assert!(areas.iter().any(|&a| a > 890.0) && areas.iter().any(|&a| a < -150.0), "{areas:?}");
}

#[test]
fn compensation_matches_brute_force() {
    let hm = dome();
    for (kind, allowance) in [(ToolKind::BallNose, 0.0), (ToolKind::EndMill, 0.0), (ToolKind::EndMill, 0.5), (ToolKind::BallNose, 0.3)] {
        let tool = Tool { kind, diameter: 3.0, ..Tool::default() };
        let zc = hm.compensate(&tool, allowance);
        for &(x, y) in &[(15.0, 15.0), (6.0, 15.0), (4.5, 15.0), (15.0, 23.3), (2.0, 2.0)] {
            let got = zc.sample(x, y);
            let want = true_tip(&hm, &tool, allowance, x, y);
            assert!((got - want).abs() < 0.03, "{kind:?} +{allowance} at ({x},{y}): {got} vs {want}");
        }
    }
}

#[test]
fn roughing_stays_above_allowance_and_reaches_the_floor() {
    let hm = dome();
    let p = RoughParams { tool: Tool { diameter: 3.0, pass_depth: 1.5, stepover: 0.4, ..Tool::default() }, allowance: 0.3, ..Default::default() };
    let op = roughing(&hm, &p).unwrap();
    let zc = hm.compensate(&p.tool, p.allowance);
    let mut deepest: f64 = 0.0;
    for pass in &op.passes {
        for w in pass.moves.windows(2) {
            for k in 0..=10 {
                let t = k as f64 / 10.0;
                let q: Vec<f64> = (0..3).map(|i| w[0].to[i] + (w[1].to[i] - w[0].to[i]) * t).collect();
                assert!(q[2] >= zc.sample(q[0], q[1]) - 1e-6, "below the allowance at {q:?}");
                deepest = deepest.min(q[2]);
            }
        }
    }
    // Floor -5 plus the allowance.
    assert!((deepest + 4.7).abs() < 1e-6, "deepest {deepest}");
    // Levels: -1.5, -3, -4.5 and -4.7 (pass depth 1.5 over 4.7 mm: four equal steps).
    let mut levels: Vec<i64> = op.passes.iter().flat_map(|p| p.moves.iter()).map(|m| (m.to[2] * 1000.0).round() as i64).collect();
    levels.sort();
    levels.dedup();
    let flat: Vec<i64> = levels
        .iter()
        .copied()
        .filter(|&z| {
            op.passes.iter().flat_map(|p| p.moves.windows(2)).any(|w| {
                (w[0].to[2] * 1000.0).round() as i64 == z
                    && (w[1].to[2] * 1000.0).round() as i64 == z
                    && (w[0].to[0] - w[1].to[0]).hypot(w[0].to[1] - w[1].to[1]) > 0.05
                    && (w[0].to[2] - w[1].to[2]).abs() < 1e-9
            })
        })
        .collect();
    assert_eq!(flat, vec![-4700, -3525, -2350, -1175]);
}

#[test]
fn roughing_clears_the_background() {
    // Simulate an end mill over the background: everything outside the dome's
    // footprint (grown by the tool and allowance) must come down to the floor.
    let hm = dome();
    let p = RoughParams { tool: Tool { diameter: 3.0, pass_depth: 2.0, stepover: 0.4, ..Tool::default() }, allowance: 0.3, ..Default::default() };
    let op = roughing(&hm, &p).unwrap();
    let r = p.tool.radius();
    let mut stock = vec![0.0f64; hm.z.len()];
    for pass in &op.passes {
        for w in pass.moves.windows(2) {
            let len = (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]);
            let n = (len / 0.05).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let q: Vec<f64> = (0..3).map(|i| w[0].to[i] + (w[1].to[i] - w[0].to[i]) * t).collect();
                let (ci, cj) = (((q[0] - hm.x0) / hm.d).round() as i64, ((q[1] - hm.y0) / hm.d).round() as i64);
                let k = (r / hm.d).ceil() as i64;
                for dj in -k..=k {
                    for di in -k..=k {
                        let (i, j) = (ci + di, cj + dj);
                        if i < 0 || j < 0 || i >= hm.nx as i64 || j >= hm.ny as i64 || hm.d * ((di * di + dj * dj) as f64).sqrt() > r {
                            continue;
                        }
                        let s = &mut stock[j as usize * hm.nx + i as usize];
                        *s = s.min(q[2]);
                    }
                }
            }
        }
    }
    let mut worst: f64 = 0.0;
    for j in 0..hm.ny {
        for i in 0..hm.nx {
            let (x, y) = (hm.x(i), hm.y(j));
            let from_centre = (x - 15.0).hypot(y - 15.0);
            if from_centre > 10.0 + 0.3 + 1.0 && x > 1.0 && y > 1.0 && x < 29.0 && y < 29.0 {
                worst = worst.max(stock[j * hm.nx + i] - (-5.0 + 0.3));
            }
        }
    }
    assert!(worst < 0.01, "background left {worst} mm above floor + allowance");
}

#[test]
fn finishing_follows_the_surface() {
    let hm = dome();
    let p = FinishParams { tool: Tool { kind: ToolKind::BallNose, diameter: 3.0, stepover: 0.1, ..Tool::default() }, ..Default::default() };
    let op = finishing(&hm, &p).unwrap();
    assert_eq!(op.passes.len(), 1);
    let mut worst_low: f64 = 0.0;
    let mut worst_high: f64 = 0.0;
    for w in op.passes[0].moves.windows(2) {
        for k in 0..=4 {
            let t = k as f64 / 4.0;
            let q: Vec<f64> = (0..3).map(|i| w[0].to[i] + (w[1].to[i] - w[0].to[i]) * t).collect();
            let want = true_tip(&hm, &p.tool, 0.0, q[0], q[1]);
            worst_low = worst_low.max(want - q[2]);
            worst_high = worst_high.max(q[2] - want);
        }
    }
    assert!(worst_low < 0.01, "cuts {worst_low} mm into the surface");
    assert!(worst_high < 0.1, "stays {worst_high} mm above the surface");
    // Lines 0.3 mm apart over 30 mm: 101 of them.
    let ys: std::collections::BTreeSet<i64> = op.passes[0].moves.iter().map(|m| (m.to[1] * 1000.0).round() as i64).filter(|y| y % 300 == 0).collect();
    assert!(ys.len() >= 101, "{} lines", ys.len());
    let xy = finishing(&hm, &FinishParams { direction: RasterDir::Xy, ..p.clone() }).unwrap();
    assert_eq!(xy.passes.len(), 2);
}

#[test]
fn heightmap_from_samples_places_the_model() {
    let src = ReliefSource { scale: 2.0, top_offset: 0.5, ..Default::default() };
    let (min, max) = ([10.0, 20.0, 1.0], [20.0, 25.0, 3.0]);
    let g = src.grid(min, max, 3.0).unwrap();
    assert!(g.d > 0.0 && g.nx >= 2 && g.ny >= 2);
    // Model top 3 -> Z -0.5; bottom 1 -> -(2 * 2) - 0.5; no hit -> the floor.
    let samples: Vec<Option<f64>> = (0..g.count())
        .map(|k| match k % 3 {
            0 => Some(3.0),
            1 => Some(2.0),
            _ => None,
        })
        .collect();
    let hm = src.heightmap(&g, min, max, &samples).unwrap();
    assert!((hm.z[0] + 0.5).abs() < 1e-9);
    assert!((hm.z[1] + 2.5).abs() < 1e-9);
    assert!((hm.z[2] + 4.5).abs() < 1e-9 && (hm.floor + 4.5).abs() < 1e-9);
    // Scaled about the box's lowest corner.
    assert!((hm.x0 - (10.0 + (g.x0 - 10.0) * 2.0)).abs() < 1e-9);
    assert!((hm.d - g.d * 2.0).abs() < 1e-12);
    assert!(src.heightmap(&g, min, max, &vec![None; g.count()]).is_err());
}

#[test]
fn pick_replies_keep_the_named_body() {
    let reply = serde_json::json!({ "frame": "rays", "hits": [
        [ { "body": "Stock", "point": [0, 0, 9.0] }, { "body": "Relief", "point": [0, 0, 2.5] } ],
        [],
        null,
        { "body": "Relief", "point": [1, 1, 1.25] }
    ]});
    let z = parse_pick(&reply, "Relief", 4).unwrap();
    assert_eq!(z, vec![Some(2.5), None, None, Some(1.25)]);
    assert!(parse_pick(&reply, "Relief", 3).is_err());
}

#[test]
fn meshes_are_sampled_from_above() {
    // A square pyramid 10 x 10, 4 high, apex at (5, 5), plus a triangle
    // hidden under it (it must not show) and one standing on edge.
    let pos = vec![
        [0.0, 0.0, 0.0],
        [10.0, 0.0, 0.0],
        [10.0, 10.0, 0.0],
        [0.0, 10.0, 0.0],
        [5.0, 5.0, 4.0],
        [2.0, 2.0, -1.0],
        [8.0, 2.0, -1.0],
        [5.0, 8.0, -1.0],
        [1.0, 1.0, 0.0],
        [1.0, 1.0, 3.0],
    ];
    let tris = vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4], [5, 6, 7], [8, 9, 0]];
    let src = ReliefSource::default();
    let (min, max) = ([0.0, 0.0, -1.0], [10.0, 10.0, 4.0]);
    let g = src.grid(min, max, 2.0).unwrap();
    let s = sample_mesh(&g, &pos, &tris);
    assert_eq!(s.len(), g.count());
    for (k, got) in s.iter().enumerate() {
        let p = g.point(k);
        let want = 4.0 * (1.0 - ((p[0] - 5.0).abs().max((p[1] - 5.0).abs()) / 5.0));
        let got = got.expect("every point is under the pyramid");
        assert!((got - want).abs() < 1e-6, "at {p:?}: {got} vs {want}");
    }
    // Shifted in the design: moved onto the world box.
    let mut moved = pos.clone();
    for p in &mut moved {
        p[0] -= 100.0;
    }
    assert!(place_mesh(&mut moved, min, max, 0.0).is_some());
    assert!((moved[4][0] - 5.0).abs() < 1e-9);
    // Turned: refused.
    let mut turned: Vec<[f64; 3]> = pos.iter().map(|p| [p[0] * 0.5, p[1] * 2.0, p[2]]).collect();
    assert!(place_mesh(&mut turned, min, max, 0.0).is_none());
    // A curved solid's triangles fall short of its exact box by up to the chord tolerance:
    // still placed as it is, not refused as turned, and not shifted.
    let mut short: Vec<[f64; 3]> = pos.iter().map(|p| [5.0 + (p[0] - 5.0) * 0.99, 5.0 + (p[1] - 5.0) * 0.99, p[2]]).collect();
    assert!(place_mesh(&mut short.clone(), min, max, 0.0).is_none(), "0.1 mm short with no slack");
    assert!(place_mesh(&mut short, min, max, 0.06).is_some(), "within the chord tolerance");
    assert!((short[4][0] - 5.0).abs() < 1e-9, "not shifted");
}

#[test]
fn bodies_within_the_budget_are_read_as_meshes() {
    let measure = serde_json::json!({ "bodies": [ { "name": "Relief", "measured_by": "mesh", "kernel": { "faces": 2 },
        "bbox": { "min": [0.0, 0.0, 0.0], "max": [10.0, 10.0, 2.0] } } ] });
    let mesh = serde_json::json!({ "positions": [[0, 0, 0], [10, 0, 2], [10, 10, 2], [0, 10, 0]], "triangles": [[0, 1, 2], [0, 2, 3]] });
    let mut calls = Vec::new();
    let r = read_body(&ReliefSource::default(), "Relief", 3.0, &serde_json::Value::Null, |cmd, _| {
        calls.push(cmd.to_string());
        Ok(if cmd == "inspect.measure" { measure.clone() } else { mesh.clone() })
    })
    .unwrap();
    let (hm, top, by) = (r.map, r.top, r.by);
    assert_eq!(by, ReadBy::Mesh);
    assert_eq!(calls, vec!["inspect.measure", "model.mesh"]);
    assert_eq!(top, [10.0, 10.0, 2.0]);
    // A ramp rising 2 mm along X: Z0 at the high end, -2 at the low end.
    assert!((hm.sample(10.0, 5.0)).abs() < 1e-6 && (hm.sample(0.0, 5.0) + 2.0).abs() < 1e-6);
    // Too many triangles: rays instead.
    let big = serde_json::json!({ "bodies": [ { "name": "Relief", "measured_by": "mesh", "kernel": { "faces": 200000 },
        "bbox": { "min": [0.0, 0.0, 0.0], "max": [10.0, 10.0, 2.0] } } ] });
    let mut picks = 0;
    let r = read_body(&ReliefSource { resolution: 0.2, ..Default::default() }, "Relief", 3.0, &serde_json::Value::Null, |cmd, p| {
        if cmd == "inspect.measure" {
            return Ok(big.clone());
        }
        assert_eq!(cmd, "view.pick");
        picks += 1;
        let n = p["rays"].as_array().unwrap().len();
        Ok(serde_json::json!({ "hits": vec![serde_json::json!([{ "body": "Relief", "point": [0, 0, 1.0] }]); n] }))
    })
    .unwrap();
    assert_eq!(r.by, ReadBy::Rays);
    assert_eq!(picks, 3); // 51 x 51 points, 1024 a call
    assert!(r.note.is_none());
    // Kept in the design, it isn't read again.
    let mut kept = serde_json::Value::Null;
    let v = cache_with(&kept, &r.key, &r.map);
    carvepath_engine::store::apply(&mut kept, &v);
    let again = read_body(&ReliefSource { resolution: 0.2, ..Default::default() }, "Relief", 3.0, &kept, |cmd, _| {
        assert_eq!(cmd, "inspect.measure");
        Ok(big.clone())
    })
    .unwrap();
    assert_eq!(again.by, ReadBy::Cache);
    assert!(again.map.z.iter().zip(&r.map.z).all(|(a, b)| (a - b).abs() < 1e-6));
    // An automatic resolution is coarsened to bound the rays, with a note.
    let mut rays = 0;
    let auto = read_body(&ReliefSource::default(), "Relief", 0.1, &serde_json::Value::Null, |cmd, p| {
        if cmd == "inspect.measure" {
            return Ok(big.clone());
        }
        let n = p["rays"].as_array().unwrap().len();
        rays += n;
        Ok(serde_json::json!({ "hits": vec![serde_json::json!([{ "body": "Relief", "point": [0, 0, 1.0] }]); n] }))
    })
    .unwrap();
    assert!(rays <= AUTO_RAY_LIMIT && rays > AUTO_RAY_LIMIT / 2, "{rays}");
    assert!(auto.note.unwrap().contains("200000 triangles"));
}

#[test]
fn height_maps_survive_encoding() {
    let hm = dome();
    let back = decode_heightmap(&encode_heightmap(&hm)).unwrap();
    assert_eq!((back.nx, back.ny), (hm.nx, hm.ny));
    let worst = hm.z.iter().zip(&back.z).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
    assert!(worst < 1e-4, "{worst}");
    // Newest first, at most CACHE_ENTRIES.
    let mut c = serde_json::Value::Null;
    for k in 0..6 {
        let v = cache_with(&c, &format!("k{k}"), &hm);
        carvepath_engine::store::apply(&mut c, &v);
    }
    let keys: Vec<&str> = c[CACHE_KEY]["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    // Newest first; as many as fit the budget (two of these 240 KB maps).
    assert_eq!(keys, vec!["k5"]); // newest only: the budget holds one big map
}

/// A block that fills its map, as a body's map does (the map ends at the body's box): top at
/// -2 over 20 x 20 mm, sides dropping to the floor at -8 just outside the map.
fn block_filling_its_map() -> Heightmap {
    Heightmap { nx: 201, ny: 201, x0: 0.0, y0: 0.0, d: 0.1, floor: -8.0, z: vec![-2.0; 201 * 201] }
}

fn def_for(kind: carvepath_engine::job::Kind) -> carvepath_engine::job::ToolpathDef {
    carvepath_engine::job::ToolpathDef {
        name: "3D".into(),
        sketch: "Relief".into(),
        profiles: vec![],
        follow: None,
        picked_from: None,
        curves: vec![],
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind,
    }
}

/// Where the tool's centre goes while cutting, and the deepest cut with the centre just past
/// `band` mm (the tool's reach) outside the map, where the tool no longer touches the block.
fn reach(op: &carvepath_engine::ops::Operation, band: f64) -> ([f64; 4], f64) {
    let mut b = [f64::MAX, f64::MIN, f64::MAX, f64::MIN];
    let mut outside = 0.0_f64;
    for m in op.passes.iter().flat_map(|p| p.moves.iter()).filter(|m| !m.rapid && m.to[2] < 0.0) {
        let [x, y, z] = m.to;
        b = [b[0].min(x), b[1].max(x), b[2].min(y), b[3].max(y)];
        if (-(band + 1.0)..-(band + 1e-6)).contains(&x) && (0.0..=20.0).contains(&y) {
            outside = outside.min(z);
        }
    }
    (b, outside)
}

#[test]
fn a_bodys_sides_are_cut_down_to_the_floor_all_round() {
    use carvepath_engine::job::{Kind, compute_relief};
    let hm = block_filling_its_map();
    let finish = FinishParams { tool: Tool { kind: ToolKind::BallNose, diameter: 3.175, stepover: 0.1, ..Tool::default() }, ..Default::default() };
    let rough =
        RoughParams { tool: Tool { diameter: 6.35, pass_depth: 3.0, stepover: 0.4, ..Tool::default() }, allowance: 0.3, ..Default::default() };
    for (kind, r, depth) in [(Kind::Finishing3d(finish.clone()), 1.5875, -8.0), (Kind::Roughing3d(rough.clone()), 3.175 + 0.3, -7.7)] {
        let op = compute_relief(&def_for(kind), &hm).unwrap().remove(0);
        let ([x0, x1, y0, y1], outside) = reach(&op, r);
        // The centre goes at least a tool radius (and the allowance) past the box on every side.
        for (got, want) in [(x0, -r), (-x1, -20.0 - r), (y0, -r), (-y1, -20.0 - r)] {
            assert!(got <= want + 1e-9, "{}: reaches {got}, needs {want}", op.name);
        }
        // Beside the block the tool comes down to the floor (plus the allowance), so its side is cut.
        assert!((outside - depth).abs() < 1e-6, "{}: deepest beside the block {outside}", op.name);
        // And it never cuts into the block: over the block's middle it stays on the top (plus the allowance).
        let top = depth + 6.0;
        for m in op.passes.iter().flat_map(|p| p.moves.iter()).filter(|m| (5.0..=15.0).contains(&m.to[0]) && (5.0..=15.0).contains(&m.to[1])) {
            assert!(m.to[2] >= top - 1e-6, "{}: into the block at {:?}", op.name, m.to);
        }
    }
}
