use carvepath_engine::job::*;
use carvepath_engine::ops::*;
use carvepath_engine::{Params, parse_sketch};

fn ob() -> carvepath_engine::Sketch {
    parse_sketch(include_str!("data/ob_sketch.json")).unwrap()
}

#[test]
fn job_round_trips_through_json_and_computes() {
    let mut job = Job::default();
    let p = Params { max_depth: 1.0, flat_tool_diameter: 1.0, ..Params::default() };
    job.upsert(ToolpathDef {
        name: "Letters".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Vcarve { params: p, v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0), clear_tool: clear_tool_for(&p, 800.0, 200.0, 18000.0) },
    });
    let em = Tool { diameter: 3.0, pass_depth: 2.0, ..Tool::default() };
    job.upsert(ToolpathDef {
        name: job.fresh_name("Profile"),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Profile(ProfileParams { tool: em, depth: 4.0, ..ProfileParams::default() }),
    });
    job.upsert(ToolpathDef {
        name: "Inlay".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Inlay {
            inlay: InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 3.0 },
            params: p,
            v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0),
            clear_tool: None,
            part: InlayPart::Female,
        },
    });
    let json = serde_json::to_string(&job).unwrap();
    assert!(json.contains(r#""type":"profile""#) && json.contains(r#""type":"vcarve""#));
    let back: Job = serde_json::from_str(&json).unwrap();
    assert_eq!(back.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["Letters", "Profile 1", "Inlay"]);

    let sketch = ob();
    let mut ops = Vec::new();
    for t in &back.toolpaths {
        ops.extend(compute(t, &sketch).unwrap());
    }
    let names: Vec<&str> = ops.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, vec!["Letters (clearing)", "Letters", "Profile 1", "Inlay - pocket"]);
    assert_eq!(job_tools(&ops), vec!["1 mm end mill", "60deg V-bit", "3 mm end mill", "60deg V-bit"]);
}

#[test]
fn partial_settings_fill_from_defaults() {
    // What a plugin form sends: only some fields.
    let def: ToolpathDef = serde_json::from_str(r#"{"name":"P","sketch":"S","type":"pocket","depth":2.5,"tool":{"diameter":6}}"#).unwrap();
    match def.kind {
        Kind::Pocket(p) => {
            assert_eq!(p.depth, 2.5);
            assert_eq!(p.tool.diameter, 6.0);
            assert_eq!(p.tool.kind, ToolKind::EndMill);
            assert_eq!(p.style, PocketStyle::Offset);
        }
        _ => panic!(),
    }
}

#[test]
fn list_editing() {
    let mut job = Job::default();
    for n in ["A", "B", "C"] {
        job.upsert(ToolpathDef {
            name: n.into(),
            sketch: "S".into(),
            profiles: Vec::new(),
            follow: None,
            picked_from: None,
            curves: Vec::new(),
            drawn: None,
            form: None,
            start_depth: 0.0,
            kind: Kind::Drill(DrillParams::default()),
        });
    }
    assert!(job.move_to("C", 0));
    assert!(job.remove("B"));
    assert!(!job.remove("nope"));
    assert_eq!(job.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["C", "A"]);
    assert_eq!(job.fresh_name("A"), "A 1");
}

#[test]
fn deleting_a_drawing_deletes_its_toolpath() {
    let mut job = Job::default();
    // Drawn, drawn in an older design (no flag), and saved with Draw the toolpath off.
    for (n, drawn) in [("Drawn", Some(true)), ("Old", None), ("Undrawn", Some(false)), ("Kept", Some(true))] {
        job.upsert(ToolpathDef {
            name: n.into(),
            sketch: "S".into(),
            profiles: Vec::new(),
            follow: None,
            picked_from: None,
            curves: Vec::new(),
            drawn,
            form: None,
            start_depth: 0.0,
            kind: Kind::Drill(DrillParams::default()),
        });
    }
    let sketches = vec!["S".to_string(), "Kept toolpath".to_string()];
    assert_eq!(job.drop_undrawn(&sketches), vec!["Drawn", "Old"]);
    assert_eq!(job.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["Undrawn", "Kept"]);
    // The flag is kept in the design only when known.
    let v = serde_json::to_value(&job.toolpaths[0]).unwrap();
    assert_eq!(v["drawn"], serde_json::json!(false));
}

#[test]
fn to_machine_needs_an_xy_plane() {
    let sketch = ob();
    let def = ToolpathDef {
        name: "P".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Chamfer(ChamferParams::default()),
    };
    let mut ops = compute(&def, &sketch).unwrap();
    let before = ops[0].passes[0].moves[0].to;
    to_machine(&mut ops, [100.0, 50.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
    let after = ops[0].passes[0].moves[0].to;
    assert_eq!([after[0] - before[0], after[1] - before[1], after[2] - before[2]], [100.0, 50.0, 0.0]);
    assert!(to_machine(&mut ops, [0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).is_err());
}

#[test]
fn an_inlay_cutting_both_parts_puts_the_plug_beside_the_pocket() {
    let sketch = ob();
    let p = Params { bit_angle_deg: 60.0, flat_tool_diameter: 2.0, ..Params::default() };
    let inlay = InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 3.0 };
    let def = |part| ToolpathDef {
        name: "Inlay".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Inlay {
            inlay: inlay.clone(),
            params: p,
            v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0),
            clear_tool: clear_tool_for(&p, 800.0, 200.0, 18000.0),
            part,
        },
    };
    let xs = |ops: &[Operation], what: &str| -> (f64, f64) {
        let pts: Vec<f64> =
            ops.iter().filter(|o| o.name.contains(what)).flat_map(|o| o.passes.iter()).flat_map(|p| p.moves.iter()).map(|m| m.to[0]).collect();
        (pts.iter().copied().fold(f64::MAX, f64::min), pts.iter().copied().fold(f64::MIN, f64::max))
    };
    let both = compute(&def(InlayPart::Both), &sketch).unwrap();
    let alone = compute(&def(InlayPart::Male), &sketch).unwrap();
    let (_, pocket_right) = xs(&both, "pocket");
    let (plug_left, _) = xs(&both, "plug");
    let (alone_left, _) = xs(&alone, "plug");
    // Cut on its own the plug stays where it is drawn; with the pocket it moves clear of it.
    assert!(alone_left < pocket_right, "the plug alone overlaps the pocket's place");
    assert!(plug_left > pocket_right + INLAY_PLUG_GAP - 3.0, "plug from {plug_left}, pocket to {pocket_right}");
}

#[test]
fn a_v_bit_toolpath_takes_its_bit_s_diameter_from_the_library() {
    // V-carve, inlay, chamfer, prism and photo V-carve forms have no diameter field, so the
    // library's diameter is the bit's: a 12.7 mm 90 deg V-bit reaches 6.35 mm, not 1.59.
    let p = Params { bit_angle_deg: 90.0, ..Params::default() };
    let mut kind = Kind::Vcarve { params: p, v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0), clear_tool: None };
    let lib = Tool { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 90.0, number: Some(9), ..Tool::default() };
    kind.use_library_tool(&lib).unwrap();
    let t = kind.tool();
    assert_eq!(t.diameter, 12.7);
    assert_eq!(t.number, Some(9));
    assert!((t.max_cut_depth().unwrap() - 6.35).abs() < 1e-9);
    // A form with its own diameter field keeps the form's.
    let mut profile = Kind::Profile(ProfileParams { tool: Tool { diameter: 3.0, ..Tool::default() }, ..ProfileParams::default() });
    profile.use_library_tool(&Tool { diameter: 6.35, number: Some(2), ..Tool::default() }).unwrap();
    assert_eq!(profile.tool().diameter, 3.0);
}

#[test]
fn an_inlay_refuses_known_cutting_lengths_on_either_blank() {
    let p = Params { bit_angle_deg: 90.0, flat_tool_diameter: 3.0, floor_ridge: 0.1, ..Params::default() };
    let inlay = InlayParams::from_gaps(3.0, 0.2, 1.0, 8.0);
    let v = Tool { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 90.0, number: Some(9), ..Tool::default() };
    let clear = Tool { diameter: 3.0, number: Some(1), ..Tool::default() };
    assert!(inlay.check(&p, &v, Some(&clear), true, InlayPart::Pair).is_ok(), "unknown reach keeps its prior meaning");
    for cutter in ["V-bit", "clearing end mill"] {
        let (mut bit, mut mill) = (v.clone(), clear.clone());
        if cutter == "V-bit" {
            bit.flute_length = 2.0;
        } else {
            mill.flute_length = 2.0;
        }
        let e = inlay.check(&p, &bit, Some(&mill), true, InlayPart::Pair).unwrap_err().0;
        assert!(e.contains("plug cuts 3.8 mm") && e.contains(cutter) && e.contains("2 mm of cutting length"), "{e}");
        if cutter == "V-bit" {
            bit.flute_length = 3.8;
        } else {
            mill.flute_length = 3.8;
        }
        assert!(inlay.check(&p, &bit, Some(&mill), true, InlayPart::Pair).is_ok(), "exact reach is safe");
    }
    let deeper_pocket = InlayParams::from_gaps(4.0, 0.2, 0.1, 8.0);
    let short = Tool { flute_length: 3.9, ..v };
    assert!(deeper_pocket.check(&p, &short, Some(&clear), true, InlayPart::Pair).unwrap_err().0.contains("pocket cuts 4 mm"));
}

#[test]
fn inlay_reach_checks_only_the_emitted_role() {
    let p = Params { bit_angle_deg: 90.0, flat_tool_diameter: 3.0, floor_ridge: 0.1, ..Params::default() };
    let v = Tool { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 90.0, number: Some(9), ..Tool::default() };
    let clear = Tool { diameter: 3.0, number: Some(1), ..Tool::default() };
    let female = InlayParams { pocket_depth: 5.0, start_depth: 2.5, male_depth: 5.0, margin: 8.0 };
    assert!(female.check(&p, &v, Some(&clear), true, InlayPart::Female).is_ok());
    let female_ops = compute(&inlay_def("Saved female", female.clone(), p, v.clone(), Some(clear.clone()), InlayPart::Female), &l_sketch()).unwrap();
    assert!(female_ops.iter().all(|op| op.name.contains("pocket")), "a saved female emits no plug");
    for part in [InlayPart::Pair, InlayPart::Both] {
        assert!(female.check(&p, &v, Some(&clear), true, part).unwrap_err().0.contains("plug is cut 7.5 mm"));
    }
    let wide = Tool { diameter: 20.0, ..v.clone() };
    let short = Tool { flute_length: 6.0, ..wide.clone() };
    assert!(female.check(&p, &short, Some(&clear), true, InlayPart::Female).is_ok());
    assert!(female.check(&p, &short, Some(&clear), true, InlayPart::Pair).unwrap_err().0.contains("plug cuts 7.5 mm"));
    let mill = Tool { flute_length: 6.0, ..clear.clone() };
    assert!(female.check(&p, &wide, Some(&mill), true, InlayPart::Female).is_ok());
    assert!(female.check(&p, &wide, Some(&mill), true, InlayPart::Pair).unwrap_err().0.contains("plug cuts 7.5 mm"));

    // The pocket is hypothetical in a male-only cut. Its bit and mill can reach the plug.
    let male = InlayParams { pocket_depth: 8.0, start_depth: 2.0, male_depth: 3.0, margin: 8.0 };
    assert!(male.check(&p, &v, Some(&clear), true, InlayPart::Male).is_ok());
    let male_ops = compute(&inlay_def("Saved male", male.clone(), p, v.clone(), Some(clear.clone()), InlayPart::Male), &l_sketch()).unwrap();
    assert!(male_ops.iter().all(|op| op.name.contains("plug")), "a saved male emits no pocket");
    assert!(male.check(&p, &v, Some(&clear), true, InlayPart::Both).unwrap_err().0.contains("pocket is cut 8 mm"));
    let bit6 = Tool { flute_length: 6.0, ..wide };
    let mill6 = Tool { flute_length: 6.0, ..clear };
    assert!(male.check(&p, &bit6, Some(&mill6), true, InlayPart::Male).is_ok());
    assert!(male.check(&p, &bit6, Some(&mill6), true, InlayPart::Pair).is_err());
}

#[test]
fn inlay_plug_needs_a_clearing_tool_and_then_clears_its_background() {
    let sketch = ob();
    let p = Params { bit_angle_deg: 60.0, ..Params::default() };
    let inlay = InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 3.0 };
    let def = |params: Params, clear: Option<Tool>| ToolpathDef {
        name: "Plug".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Inlay {
            inlay: inlay.clone(),
            params,
            v_tool: v_tool_for(&params, 1000.0, 300.0, 18000.0),
            clear_tool: clear,
            part: InlayPart::Male,
        },
    };
    let e = compute(&def(p, None), &sketch).unwrap_err();
    assert!(e.0.contains("needs a flat end mill"), "{}", e.0);

    let pc = Params { flat_tool_diameter: 2.0, ..p };
    let ops = compute(&def(pc, clear_tool_for(&pc, 800.0, 200.0, 18000.0)), &sketch).unwrap();
    let clearing = ops.iter().find(|o| o.name.contains("clearing")).expect("a clearing operation");
    assert_eq!(clearing.tool.name(), "2 mm end mill");
    // The background floor (start depth + male depth) is cleared, and the
    // clearing never cuts into a letter: every clearing point lies outside the
    // mirrored letters by at least the wall offset plus the tool radius.
    let w = 3.0 * (30f64).to_radians().tan();
    let regions = carvepath_engine::sketch_regions(&sketch, 0.15).unwrap().0;
    let male = inlay_male_regions(&regions, 3.0);
    let letters: Vec<Vec<[f64; 2]>> = male[0].holes.clone();
    for pass in &clearing.passes {
        for m in &pass.moves {
            let q = m.to;
            // It ramps in from the blank's top (the stock above the start depth is still there).
            assert!(q[2] >= -4.5 - 1e-9 && q[2] <= 1e-9, "clearing depth {q:?}");
            let d = distance_to_loops([q[0], q[1]], &letters);
            let inside_letter = letters.iter().any(|l| {
                let mut c = false;
                let n = l.len();
                let mut j = n - 1;
                for i in 0..n {
                    let (a, b) = (l[i], l[j]);
                    if (a[1] > q[1]) != (b[1] > q[1]) && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0] {
                        c = !c;
                    }
                    j = i;
                }
                c
            });
            // Counters of the letters are background too; skip points inside letter outlines' holes.
            if inside_letter {
                continue;
            }
            assert!(d >= w + 1.0 - 0.02, "clearing {d:.3} mm from a letter at {q:?}");
        }
    }
    assert!(clearing.deepest() > 4.49, "background cleared to start + male depth");
}

#[test]
fn picked_profiles_pocket_only_those() {
    let sketch = ob();
    let em = Tool { diameter: 1.0, pass_depth: 1.0, ..Tool::default() };
    let def = |profiles: Vec<usize>| ToolpathDef {
        name: "Pocket".into(),
        sketch: "Lettering".into(),
        profiles,
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Pocket(PocketParams { tool: em.clone(), depth: 1.0, ..PocketParams::default() }),
    };
    let all: usize = compute(&def(Vec::new()), &sketch).unwrap().iter().map(|o| o.passes.len()).sum();
    let first = sketch.profiles[0].index;
    let one: usize = compute(&def(vec![first]), &sketch).unwrap().iter().map(|o| o.passes.len()).sum();
    assert!(one > 0 && one < all, "one {one} all {all}");
    let e = compute(&def(vec![999]), &sketch).unwrap_err();
    assert!(e.0.contains("no longer in sketch"), "{}", e.0);
}

/// A board outline drawn around two 25 mm squares, in one sketch.
fn squares_in_a_board() -> carvepath_engine::Sketch {
    let line =
        |id: &str, a: [f64; 2], b: [f64; 2]| format!(r#"{{"id":"{id}","type":"line","start_at":[{},{}],"end_at":[{},{}]}}"#, a[0], a[1], b[0], b[1]);
    let rect = |p: &str, x0: f64, y0: f64, x1: f64, y1: f64| {
        vec![
            line(&format!("{p}1"), [x0, y0], [x1, y0]),
            line(&format!("{p}2"), [x1, y0], [x1, y1]),
            line(&format!("{p}3"), [x1, y1], [x0, y1]),
            line(&format!("{p}4"), [x0, y1], [x0, y0]),
        ]
    };
    let mut curves = rect("b", 0.0, 0.0, 300.0, 250.0);
    curves.extend(rect("s", 25.0, 25.0, 50.0, 50.0));
    curves.extend(rect("t", 75.0, 25.0, 100.0, 50.0));
    let json = format!(
        r#"{{"name":"Sketch1","curves":[{}],"profiles":[
            {{"index":0,"curves":["b1","b2","b3","b4"],"holes":[["s1","s2","s3","s4"],["t1","t2","t3","t4"]]}},
            {{"index":1,"curves":["s1","s2","s3","s4"],"holes":[]}},
            {{"index":2,"curves":["t1","t2","t3","t4"],"holes":[]}}]}}"#,
        curves.join(",")
    );
    parse_sketch(&json).unwrap()
}

#[test]
fn an_outside_profile_of_a_picked_square_runs_outside_it() {
    let sketch = squares_in_a_board();
    let em = Tool { diameter: 6.35, pass_depth: 6.0, ..Tool::default() };
    let def = ToolpathDef {
        name: "Square".into(),
        sketch: "Sketch1".into(),
        profiles: vec![1],
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Profile(ProfileParams { tool: em, depth: 6.0, side: Side::Outside, ..ProfileParams::default() }),
    };
    let ops = compute(&def, &sketch).unwrap();
    let cuts: Vec<[f64; 3]> =
        ops.iter().flat_map(|o| o.passes.iter()).flat_map(|p| p.moves.iter()).filter(|m| !m.rapid && m.to[2] < -0.01).map(|m| m.to).collect();
    assert!(!cuts.is_empty());
    for p in &cuts {
        // The cutter's centre is a radius outside the square, and nowhere near the board's edge
        // or the other square.
        let dx = (25.0 - p[0]).max(p[0] - 50.0).max(0.0);
        let dy = (25.0 - p[1]).max(p[1] - 50.0).max(0.0);
        assert!(dx.hypot(dy) > 3.1, "cut closer than the cutter's radius to the square at {p:?}");
        assert!(p[0] > 15.0 && p[0] < 60.0 && p[1] > 15.0 && p[1] < 60.0, "cut away from the picked square at {p:?}");
    }
}

#[test]
fn a_sketch_plane_maps_to_the_world_and_knows_its_side() {
    use carvepath_engine::job::Plane;
    let up =
        Plane::of_sketch(&serde_json::json!({ "world_plane": { "origin": [10.0, 20.0, 0.0], "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0] } }))
            .unwrap();
    assert_eq!(up.to_world([1.0, 2.0, -3.0]), [11.0, 22.0, -3.0]);
    assert!(!up.faces_down());
    // The underside: X flipped, the normal pointing down, so a depth goes up in the world.
    let down = Plane { origin: [0.0, 0.0, -18.0], x_dir: [-1.0, 0.0, 0.0], y_dir: [0.0, 1.0, 0.0] };
    assert!(down.faces_down());
    assert_eq!(down.to_world([5.0, 0.0, -2.0]), [-5.0, 0.0, -16.0]);
    assert_eq!(Plane::xy(4.0).to_world([0.0, 0.0, -1.0]), [0.0, 0.0, 3.0]);
    assert!(Plane::of_sketch(&serde_json::json!({ "world_plane": { "origin": [0.0, 0.0] } })).is_none());
}

#[test]
fn each_toolpath_keeps_its_time_until_it_goes() {
    use carvepath_engine::setup::{Setup, Side, estimate_ops};
    let em = Tool { diameter: 3.0, pass_depth: 2.0, ..Tool::default() };
    let def = |name: &str| ToolpathDef {
        name: name.into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: Some(true),
        form: None,
        start_depth: 0.0,
        kind: Kind::Profile(ProfileParams { tool: em.clone(), depth: 4.0, ..ProfileParams::default() }),
    };
    let ops = compute(&def("A"), &ob()).unwrap();
    // At least the cutting at the feed rate.
    let fast = estimate_ops(&ops, &Setup::default(), Side::One).seconds;
    let cut: f64 = ops
        .iter()
        .flat_map(|o| o.passes.iter())
        .flat_map(|p| p.moves.windows(2))
        .filter(|w| !w[1].rapid)
        .map(|w| {
            let d = [w[1].to[0] - w[0].to[0], w[1].to[1] - w[0].to[1], w[1].to[2] - w[0].to[2]];
            d[0].hypot(d[1]).hypot(d[2])
        })
        .sum::<f64>()
        / em.feed.max(1.0)
        * 60.0;
    assert!(fast > 1.0 && fast >= cut * 0.9, "{fast} {cut}");

    let mut job = Job::default();
    for n in ["A", "B", "C"] {
        job.upsert(def(n));
        job.seconds.insert(n.into(), fast);
    }
    let back: Job = serde_json::from_str(&serde_json::to_string(&job).unwrap()).unwrap();
    assert_eq!(back.time("B"), Some(fast));
    job.remove("A");
    assert_eq!(job.drop_undrawn(&["C toolpath".into()]), vec!["B".to_string()]);
    assert_eq!((job.time("A"), job.time("B"), job.time("C")), (None, None, Some(fast)));
    assert_eq!(job.seconds.len(), 1);
    // Designs saved before times were kept read as having none.
    let old: Job = serde_json::from_str(r#"{"version":1,"toolpaths":[]}"#).unwrap();
    assert!(old.seconds.is_empty());
}

#[test]
fn a_toolpath_is_out_of_date_when_its_sketch_body_or_setup_changes() {
    use carvepath_engine::job::{Job, sources_fingerprint};
    use carvepath_engine::setup::{JobSetup, Setup};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    let sketch = |x: f64, solved: bool| {
        json!({
            "curves": [{"type": "line", "start_at": [0.0, 0.0], "end_at": [x, 0.0], "fixed": solved, "fully_constrained": solved}],
            "profiles": [{"index": 0, "curves": ["l1"]}], "world_plane": {"origin": [0.0, 0.0, 0.0]},
            "dof": if solved { 0 } else { 4 }, "status": "solved"
        })
    };
    let def = ToolpathDef {
        name: "Profile 1".into(),
        sketch: "Part".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: Some(true),
        form: None,
        start_depth: 0.0,
        kind: Kind::Profile(ProfileParams::default()),
    };
    let st = Setup::default();
    let print = |reply: Value, st: &Setup| {
        let mut calls = 0;
        let f = sources_fingerprint(&def, st, &mut HashMap::new(), |cmd, _| {
            calls += 1;
            assert_eq!(cmd, "sketch.inspect");
            Ok(reply.clone())
        })
        .unwrap();
        (f, calls)
    };
    let (made, calls) = print(sketch(100.0, false), &st);
    assert_eq!(calls, 1);
    let mut job = Job::default();
    job.toolpaths.push(def.clone());
    job.sources.insert(def.name.clone(), made.clone());
    assert_eq!(job.out_of_date("Profile 1", &made), Some(false));
    // Constraints and solver state don't count, nor noise far below a micron.
    assert_eq!(print(sketch(100.0 + 1e-9, true), &st).0, made);
    // Moving a line does, and so does the setup.
    assert_eq!(job.out_of_date("Profile 1", &print(sketch(101.0, false), &st).0), Some(true));
    let thick = Setup { job: Some(JobSetup { thickness: 12.0, ..JobSetup::default() }), ..Setup::default() };
    assert_eq!(job.out_of_date("Profile 1", &print(sketch(100.0, false), &thick).0), Some(true));
    // A new wrap diameter resizes the sheet around the cylinder: Changed, Redraw.
    use carvepath_engine::setup::{Dialect, MachineSetup};
    let wrap = |d: f64| Setup {
        machine: Some(MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(d), ..MachineSetup::default() }),
        ..thick.clone()
    };
    let (on_50, _) = print(sketch(100.0, false), &wrap(50.8));
    job.sources.insert(def.name.clone(), on_50.clone());
    assert_eq!(job.out_of_date("Profile 1", &print(sketch(100.0, false), &wrap(50.8)).0), Some(false));
    assert_eq!(job.out_of_date("Profile 1", &print(sketch(100.0, false), &wrap(40.0)).0), Some(true));
    job.sources.insert(def.name.clone(), made.clone());
    // A sketch that is gone is a change; a read that failed for another reason is not known.
    let gone = sources_fingerprint(&def, &st, &mut HashMap::new(), |_, _| {
        Err(carvepath_engine::Error("invalid parameters for `sketch.inspect`: no sketch `Part`".into()))
    })
    .unwrap();
    assert_eq!(job.out_of_date("Profile 1", &gone), Some(true));
    assert!(sources_fingerprint(&def, &st, &mut HashMap::new(), |_, _| Err(carvepath_engine::Error("host call budget used up".into()))).is_err());
    // Each sketch is read once for all its toolpaths.
    let mut seen = HashMap::new();
    let mut calls = 0;
    for _ in 0..3 {
        sources_fingerprint(&def, &st, &mut seen, |_, _| {
            calls += 1;
            Ok(sketch(100.0, false))
        })
        .unwrap();
    }
    assert_eq!(calls, 1);
    // Made before fingerprints were kept: not known. Deleting a toolpath drops its fingerprint.
    assert_eq!(job.out_of_date("Profile 2", &made), None);
    job.remove("Profile 1");
    assert!(job.sources.is_empty());
}

#[test]
fn a_body_s_source_is_its_shape() {
    use carvepath_engine::job::body_source;
    use serde_json::json;
    let m = |v: f64| json!({"bodies": [{"name": "Body1", "volume_mm3": v, "area_mm2": 1700.0, "bbox": {"min": [0.0, 0.0, 0.0], "max": [30.0, 20.0, 5.0]}, "faces": 6, "mass_g": 3.87, "material": "Default"}]});
    assert_eq!(body_source(&m(3000.0), "Body1"), body_source(&m(3000.0), "Body1"));
    assert_ne!(body_source(&m(3000.0), "Body1"), body_source(&m(2990.0), "Body1"));
    assert_eq!(body_source(&m(3000.0), "Body2"), "missing");
}

#[test]
fn rotary_metadata_requires_a_rotary_reader_and_setup() {
    use carvepath_engine::setup::{self, Dialect, MachineSetup, Setup};
    use serde_json::json;
    let machine = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() };
    let setup = Setup { machine: Some(machine), ..Default::default() };
    let mut job = Job::default();
    assert!(job.metadata_value(&setup)["toolpaths"].is_array());
    job.upsert(ToolpathDef {
        name: "Ring".into(),
        sketch: "Sketch".into(),
        profiles: vec![3],
        follow: None,
        picked_from: None,
        curves: vec![],
        drawn: Some(false),
        form: Some(json!({"entry":"profile"})),
        start_depth: 0.0,
        kind: Kind::Profile(ProfileParams::default()),
    });
    job.seconds.insert("Ring".into(), 12.0);
    let tagged = job.metadata_value(&setup);
    assert!(serde_json::from_value::<Job>(tagged.clone()).is_err());
    let mut meta = json!({METADATA_KEY: tagged, setup::METADATA_KEY: setup});
    let (read, persisted) = Job::from_metadata(&meta).unwrap();
    assert_eq!(persisted, setup);
    assert_eq!(read.metadata_value(&setup), tagged);
    assert_eq!(read.metadata_value(&Setup::default()), job.metadata_value(&Setup::default()));
    for invalid in [json!(null), json!({}), json!({"machine":{"wrap_diameter":"bad"}})] {
        meta[setup::METADATA_KEY] = invalid;
        assert!(Job::from_metadata(&meta).is_err());
    }
}

#[test]
fn planar_metadata_preserves_both_job_keys_and_the_original_wire_format() {
    use serde_json::json;
    let raw = json!({"version":1,"toolpaths":[{"name":"Contour","sketch":"Outline","type":"profile"}]});
    for key in [METADATA_KEY, LEGACY_METADATA_KEY] {
        let (job, _) = Job::from_metadata(&json!({(key):raw})).unwrap();
        let saved = job.metadata_value(&Default::default());
        assert_eq!(saved, json!(job));
        let legacy: Job = serde_json::from_value(saved).unwrap();
        assert_eq!(legacy.toolpaths[0].name, "Contour");
    }
}

#[test]
fn a_cylinder_along_y_has_its_own_tag_that_x_only_and_planar_readers_refuse() {
    use carvepath_engine::setup::{self, Dialect, MachineSetup, Setup, WrapAxis};
    use serde_json::json;
    let x = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() };
    // X saves keep the base wire format: no axis key.
    assert!(serde_json::to_value(x).unwrap().get("wrap_axis").is_none());
    let y = MachineSetup { wrap_axis: WrapAxis::Y, ..x };
    assert_eq!(serde_json::to_value(y).unwrap()["wrap_axis"], "y");
    let mut job = Job::default();
    job.upsert(ToolpathDef {
        name: "Band".into(),
        sketch: "Sketch".into(),
        profiles: vec![0],
        follow: None,
        picked_from: None,
        curves: vec![],
        drawn: Some(false),
        form: None,
        start_depth: 0.0,
        kind: Kind::Profile(ProfileParams::default()),
    });
    let sy = Setup { machine: Some(y), ..Default::default() };
    let sx = Setup { machine: Some(x), ..Default::default() };
    let tagged = job.metadata_value(&sy);
    assert!(tagged["toolpaths"]["rotary_y"].is_array());
    assert!(job.metadata_value(&sx)["toolpaths"]["rotary_x"].is_array());

    // Saved and reopened: the same setup and list.
    let meta = json!({METADATA_KEY: tagged, setup::METADATA_KEY: sy});
    let (read, persisted) = Job::from_metadata(&meta).unwrap();
    assert_eq!(persisted.machine.unwrap().wrap_axis, WrapAxis::Y);
    assert_eq!(read.metadata_value(&persisted), tagged);

    // Pre-rotary readers need an array; the base X-only reader knew one tag.
    assert!(serde_json::from_value::<Job>(tagged.clone()).is_err());
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    enum XOnly {
        RotaryX(serde_json::Value),
    }
    assert!(serde_json::from_value::<XOnly>(tagged["toolpaths"].clone()).is_err());

    // A list saved for one axis is never posted for the other, or as planar.
    for (list, machine) in [(&tagged, x), (&job.metadata_value(&sx), y), (&tagged, MachineSetup { wrap_diameter: None, ..y })] {
        let mixed = json!({METADATA_KEY: list, setup::METADATA_KEY: Setup { machine: Some(machine), ..Default::default() }});
        assert!(Job::from_metadata(&mixed).is_err());
        assert!(setup::stored(&mixed).is_err());
    }
    let mut both = tagged.clone();
    both["toolpaths"]["rotary_x"] = json!([]);
    assert!(Job::from_metadata(&json!({METADATA_KEY: both, setup::METADATA_KEY: sy})).is_err());

    // Before any toolpath: a Y list is still tagged, so X-only and planar readers refuse it.
    let empty = Job::default().metadata_value(&sy);
    assert_eq!(empty["toolpaths"], json!({"rotary_y": []}));
    assert!(serde_json::from_value::<Job>(empty.clone()).is_err());
    assert!(serde_json::from_value::<XOnly>(empty["toolpaths"].clone()).is_err());
    let (read, _) = Job::from_metadata(&json!({METADATA_KEY: empty, setup::METADATA_KEY: sy})).unwrap();
    assert!(read.toolpaths.is_empty());
    // Empty X and planar lists keep the base's plain array.
    assert_eq!(Job::default().metadata_value(&sx)["toolpaths"], json!([]));

    // Planar with a remembered axis stays planar.
    let flat = Setup { machine: Some(MachineSetup { wrap_diameter: None, ..y }), ..Default::default() };
    assert!(job.metadata_value(&flat)["toolpaths"].is_array());
}

#[test]
fn a_y_list_whose_setup_an_older_build_dropped_is_recoverable_only_as_y() {
    use carvepath_engine::setup::{self, Dialect, MachineSetup, Setup, WrapAxis};
    use serde_json::json;
    let x = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() };
    let y = MachineSetup { wrap_axis: WrapAxis::Y, ..x };
    let mut job = Job::default();
    for name in ["Band", "Second"] {
        job.upsert(ToolpathDef {
            name: name.into(),
            sketch: "Sketch".into(),
            profiles: vec![0],
            follow: None,
            picked_from: None,
            curves: vec![],
            drawn: Some(false),
            form: None,
            start_depth: 0.0,
            kind: Kind::Profile(ProfileParams::default()),
        });
    }
    let with = |m: Option<MachineSetup>| Setup { machine: m, ..Default::default() };
    let list = job.metadata_value(&with(Some(y)));
    let empty = Job::default().metadata_value(&with(Some(y)));
    let meta = |list: &serde_json::Value, m: Option<MachineSetup>| json!({METADATA_KEY: list, setup::METADATA_KEY: with(m)});

    // What older builds leave: X-only drops the axis (an X wrap remains), planar drops the wrap.
    // Saving the setup without a Machine Setup at all keeps the tag too.
    let x_only = MachineSetup { wrap_axis: WrapAxis::X, ..y };
    let planar = MachineSetup { wrap_diameter: None, wrap_axis: WrapAxis::X, ..y };
    for l in [&list, &empty] {
        for (m, says) in [
            (Some(x_only), "not saved for a cylinder along X but along Y"),
            (Some(planar), "require a wrap diameter"),
            (None, "require a wrap diameter"),
        ] {
            let stuck = meta(l, m);
            assert_eq!(setup::dropped_wrap(&stuck), Some((WrapAxis::Y, with(m))), "{m:?}");
            // Still refused by every reader, with the way out.
            let e = setup::stored(&stuck).unwrap_err();
            assert!(e.contains(says) && e.contains("Restore the cylinder along Y") && e.contains("Undo"), "{e}");
            assert!(Job::from_metadata(&stuck).is_err());
        }
    }

    // Healthy, conflicting, malformed or unknown lists are not offered a restore.
    let mut both = list.clone();
    both["toolpaths"]["rotary_x"] = json!([]);
    let mut object = list.clone();
    object["toolpaths"] = json!({"rotary_y": {"name": "Band"}});
    let mut unknown = list.clone();
    unknown["toolpaths"] = json!({"rotary_z": []});
    let x_list = job.metadata_value(&with(Some(x)));
    let bad = MachineSetup { wrap_diameter: Some(-1.0), ..x_only };
    for (l, m) in [
        (&list, Some(y)),
        (&empty, Some(y)),
        (&both, Some(x_only)),
        (&object, Some(x_only)),
        (&unknown, Some(planar)),
        (&x_list, Some(y)),
        (&list, Some(bad)),
        (&json!({"version": 1, "toolpaths": []}), Some(planar)),
    ] {
        assert_eq!(setup::dropped_wrap(&meta(l, m)), None, "{l} {m:?}");
    }
    assert_eq!(setup::dropped_wrap(&json!({})), None);

    // Only a complete, valid MASSO wrap along Y may replace the dropped setup.
    assert!(y.restores_wrap(WrapAxis::Y).is_ok());
    for m in [
        x,
        planar,
        MachineSetup { dialect: Dialect::Grbl, ..y },
        MachineSetup { return_home: true, ..y },
        MachineSetup { wrap_diameter: Some(0.0), ..y },
    ] {
        assert!(m.restores_wrap(WrapAxis::Y).is_err(), "{m:?}");
    }
    // Restored, the same stored list reads back unchanged, in order.
    let (read, s) = Job::from_metadata(&meta(&list, Some(y))).unwrap();
    assert_eq!(s.machine, Some(y));
    assert_eq!(read.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Band", "Second"]);
    assert_eq!(read.metadata_value(&s), list);
}

#[test]
fn an_x_list_whose_diameter_an_older_build_dropped_is_recoverable_only_as_x() {
    use carvepath_engine::setup::{self, Dialect, MachineSetup, Setup, WrapAxis};
    use serde_json::json;
    let x = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() };
    let mut job = Job::default();
    for name in ["Band", "Second"] {
        job.upsert(ToolpathDef {
            name: name.into(),
            sketch: "Sketch".into(),
            profiles: vec![0],
            follow: None,
            picked_from: None,
            curves: vec![],
            drawn: Some(false),
            form: None,
            start_depth: 0.0,
            kind: Kind::Profile(ProfileParams::default()),
        });
    }
    let with = |m: Option<MachineSetup>| Setup { machine: m, ..Default::default() };
    let list = job.metadata_value(&with(Some(x)));
    assert!(list["toolpaths"]["rotary_x"].is_array());
    let meta = |list: &serde_json::Value, m: Option<MachineSetup>| json!({METADATA_KEY: list, setup::METADATA_KEY: with(m)});

    // What a planar build's Machine Setup leaves: the X tag, no diameter. Or no Machine Setup.
    let planar = MachineSetup { wrap_diameter: None, ..x };
    let tagged_empty = json!({"version": 1, "toolpaths": {"rotary_x": []}});
    for l in [&list, &tagged_empty] {
        for m in [Some(planar), None] {
            let stuck = meta(l, m);
            assert_eq!(setup::dropped_wrap(&stuck), Some((WrapAxis::X, with(m))), "{m:?}");
            let e = setup::stored(&stuck).unwrap_err();
            assert!(
                e.contains("require a wrap diameter") && e.contains("along X") && e.contains("Restore the cylinder along X") && e.contains("Undo"),
                "{e}"
            );
            assert!(Job::from_metadata(&stuck).is_err());
        }
    }

    // An empty X design is saved untagged, so the planar build leaves an ordinary planar design.
    let empty = Job::default().metadata_value(&with(Some(x)));
    assert!(empty["toolpaths"].is_array());
    assert_eq!(setup::dropped_wrap(&meta(&empty, Some(planar))), None);
    assert!(Job::from_metadata(&meta(&empty, Some(planar))).is_ok());

    // Healthy, conflicting, malformed or unknown: no restore. A Y axis without a diameter on an X
    // list is no older build's doing.
    let mut both = list.clone();
    both["toolpaths"]["rotary_y"] = json!([]);
    let mut object = list.clone();
    object["toolpaths"] = json!({"rotary_x": {"name": "Band"}});
    let y_no_diameter = MachineSetup { wrap_axis: WrapAxis::Y, ..planar };
    let y = MachineSetup { wrap_axis: WrapAxis::Y, ..x };
    let bad = MachineSetup { safe_z: -1.0, ..planar };
    for (l, m) in
        [(&list, Some(x)), (&both, Some(planar)), (&object, Some(planar)), (&list, Some(y_no_diameter)), (&list, Some(y)), (&list, Some(bad))]
    {
        assert_eq!(setup::dropped_wrap(&meta(l, m)), None, "{l} {m:?}");
    }
    // Both conflicting setups stay refused.
    assert!(setup::stored(&meta(&list, Some(y_no_diameter))).is_err());
    assert!(setup::stored(&meta(&list, Some(y))).is_err());

    // Only a complete, valid MASSO wrap along X may replace the dropped setup.
    assert!(x.restores_wrap(WrapAxis::X).is_ok());
    for m in [
        y,
        planar,
        MachineSetup { dialect: Dialect::Grbl, ..x },
        MachineSetup { return_home: true, ..x },
        MachineSetup { wrap_diameter: Some(0.0), ..x },
        MachineSetup { wrap_diameter: Some(f64::NAN), ..x },
    ] {
        let e = m.restores_wrap(WrapAxis::X).unwrap_err();
        assert!(!e.contains("along Y:"), "{m:?}: {e}");
    }
    assert!(x.restores_wrap(WrapAxis::Y).is_err());
    // Restored, the same stored list reads back unchanged, in order.
    let (read, s) = Job::from_metadata(&meta(&list, Some(x))).unwrap();
    assert_eq!(s.machine, Some(x));
    assert_eq!(read.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Band", "Second"]);
    assert_eq!(read.metadata_value(&s), list);
}

/// The fit tests' motif as a sketch: an L, 34 x 26 mm, with an off-centre 5 x 12 counter.
fn l_sketch() -> carvepath_engine::Sketch {
    let pts = [[0.0, 0.0], [34.0, 0.0], [34.0, 10.0], [16.0, 10.0], [16.0, 26.0], [0.0, 26.0]];
    let hole = [[4.0, 4.0], [4.0, 16.0], [9.0, 16.0], [9.0, 4.0]];
    let lines = |p: &[[f64; 2]], tag: &str| -> Vec<serde_json::Value> {
        (0..p.len())
            .map(|i| serde_json::json!({"id": format!("{tag}{i}"), "type": "line", "start_at": p[i], "end_at": p[(i + 1) % p.len()]}))
            .collect()
    };
    let mut curves = lines(&pts, "o");
    curves.extend(lines(&hole, "h"));
    let ids = |n: usize, tag: &str| (0..n).map(|i| format!("{tag}{i}")).collect::<Vec<_>>();
    let sketch = serde_json::json!({"name": "Lettering", "curves": curves,
        "profiles": [{"index": 0, "curves": ids(6, "o"), "holes": [ids(4, "h")]}]});
    parse_sketch(&sketch.to_string()).unwrap()
}

fn inlay_def(name: &str, inlay: InlayParams, params: Params, v_tool: Tool, clear: Option<Tool>, part: InlayPart) -> ToolpathDef {
    ToolpathDef {
        name: name.into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Inlay { inlay, params, v_tool, clear_tool: clear, part },
    }
}

/// A 60 degree, 12.7 mm V-bit (T8) and a 3 mm end mill (T3), as from the Tool Database.
fn shop_tools() -> (Params, Tool, Tool) {
    let p = Params { bit_angle_deg: 60.0, flat_tool_diameter: 3.0, stepdown: 0.75, ..Params::default() };
    let v = Tool { kind: ToolKind::VBit, angle_deg: 60.0, diameter: 12.7, number: Some(8), library_name: Some("60 V".into()), ..Tool::default() };
    let c = Tool { kind: ToolKind::EndMill, diameter: 3.0, number: Some(3), library_name: Some("3 mm end mill".into()), ..Tool::default() };
    (p, v, c)
}

/// The constant depths the clearing laps run at, in cutting order, and where each pass starts.
fn clearing_levels(ops: &[Operation], role: &str) -> (Vec<f64>, Vec<f64>) {
    let mut levels: Vec<f64> = Vec::new();
    let mut starts = Vec::new();
    for o in ops.iter().filter(|o| o.name.contains(role) && o.name.contains("clearing")) {
        for p in &o.passes {
            starts.push(p.moves[0].to[2]);
            let z = p.moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min);
            if !levels.iter().any(|l| (l - z).abs() < 1e-9) {
                levels.push(z);
            }
        }
    }
    (levels, starts)
}

#[test]
fn plug_clearing_starts_at_the_blank_s_top_in_stepdown_layers() {
    // start 2.8 and plug depth 1 with a 0.75 stepdown used to plunge the end mill 2.8 mm
    // into solid wood, then slot 3.3 mm deep in one layer.
    let sketch = l_sketch();
    let (p, v, c) = shop_tools();
    let inlay = InlayParams { pocket_depth: 3.0, start_depth: 2.8, male_depth: 1.0, margin: 3.0 };
    let ops = compute(&inlay_def("Fit", inlay.clone(), p, v.clone(), Some(c.clone()), InlayPart::Male), &sketch).unwrap();
    let (mut levels, starts) = clearing_levels(&ops, "plug");
    levels.sort_by(|a, b| b.total_cmp(a));
    assert!((levels.last().unwrap() + 3.8).abs() < 1e-9, "down to start + plug depth: {levels:?}");
    let mut above = 0.0;
    for l in &levels {
        assert!(above - l <= 0.75 + 1e-9, "a layer more than the stepdown below the last: {levels:?}");
        above = *l;
    }
    assert_eq!(levels.len(), 6, "{levels:?}");
    // Every pass enters at the top or on a layer already cut, then ramps down.
    assert!(starts.iter().any(|z| z.abs() < 1e-9), "the first layer ramps in from Z0: {starts:?}");
    for z in starts.iter().filter(|z| **z < -1e-9) {
        assert!(levels.iter().any(|l| (l - z).abs() < 1e-9), "a pass starts at {z}, not on a layer already cut");
    }

    // Stepdown 0 with a clearing tool that has no pass depth (as main saved one): one layer at full
    // depth, still entered from the top. (With a pass depth, 0 is automatic: see
    // a_saved_vcarve_clears_in_the_pass_depth_of_the_material_it_is_exported_for.)
    let flat = Params { stepdown: 0.0, ..p };
    let no_pass = Tool { pass_depth: 0.0, ..c.clone() };
    let ops = compute(&inlay_def("Fit", inlay.clone(), flat, v.clone(), Some(no_pass), InlayPart::Male), &sketch).unwrap();
    let (levels, starts) = clearing_levels(&ops, "plug");
    assert_eq!(levels.len(), 1);
    assert!((levels[0] + 3.8).abs() < 1e-9);
    assert!(starts.iter().all(|z| z.abs() < 1e-9), "{starts:?}");

    // The pocket's clearing is as it was: layers of the stepdown from the top.
    let ops = compute(&inlay_def("Fit", inlay.clone(), p, v.clone(), Some(c.clone()), InlayPart::Female), &sketch).unwrap();
    let (levels, _) = clearing_levels(&ops, "pocket");
    assert_eq!(levels.len(), 4, "{levels:?}");

    // Part both cuts the same plug, moved along X.
    let both = compute(&inlay_def("Fit", inlay.clone(), p, v.clone(), Some(c.clone()), InlayPart::Both), &sketch).unwrap();
    let male = compute(&inlay_def("Fit", inlay, p, v, Some(c), InlayPart::Male), &sketch).unwrap();
    let plug = |ops: &[Operation]| -> Vec<[f64; 3]> {
        ops.iter().filter(|o| o.name.contains("plug")).flat_map(|o| o.passes.iter()).flat_map(|p| p.moves.iter()).map(|m| m.to).collect()
    };
    let (b, m) = (plug(&both), plug(&male));
    assert_eq!(b.len(), m.len());
    let dx = b[0][0] - m[0][0];
    assert!(dx > 0.0);
    assert!(b.iter().zip(&m).all(|(q, r)| (q[0] - r[0] - dx).abs() < 1e-9 && q[1] == r[1] && q[2] == r[2]));
}

#[test]
fn a_two_blank_pair_keeps_its_parts_apart_and_names_them() {
    let sketch = l_sketch();
    let (p, v, c) = shop_tools();
    let inlay = InlayParams::from_gaps(4.0, 0.3, 1.5, 4.0);
    let def = inlay_def("Fit", inlay.clone(), p, v.clone(), Some(c.clone()), InlayPart::Pair);
    let ops = compute(&def, &sketch).unwrap();
    let names: Vec<&str> = ops.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["Fit - pocket (clearing)", "Fit - pocket", "Fit - plug (clearing)", "Fit - plug"]);
    let blanks: Vec<Option<Blank>> = ops.iter().map(|o| inlay_blank(&def, o)).collect();
    assert_eq!(blanks, [Some(Blank::Pocket), Some(Blank::Pocket), Some(Blank::Plug), Some(Blank::Plug)]);
    // Clearing first, then the V-bit, on each blank; the plug where the pocket is (not beside it).
    assert_eq!(job_tools(&ops), ["3 mm end mill", "60 V", "3 mm end mill", "60 V"]);
    let male = compute(&inlay_def("Fit", inlay.clone(), p, v.clone(), Some(c.clone()), InlayPart::Male), &sketch).unwrap();
    assert_eq!(ops[2].passes[0].moves[0].to, male[0].passes[0].moves[0].to);
    // Depths: the pocket D deep, the plug D - G + S below its blank's top.
    let deepest = |role: &str| ops.iter().filter(|o| o.name.contains(role)).map(|o| o.deepest()).fold(0.0, f64::max);
    assert!((deepest("pocket") - 4.0).abs() < 1e-9);
    assert!((deepest("plug") - (4.0 - 0.3 + 1.5)).abs() < 1e-9);
    // Other toolpaths and other inlay parts belong to no second blank.
    let both = inlay_def("Fit", inlay.clone(), p, v.clone(), Some(c.clone()), InlayPart::Both);
    assert_eq!(inlay_blank(&both, &ops[3]), None);

    // The notes name each blank and carry one pair ID; a change to the fit changes it.
    let notes = inlay_notes(&def, &ops).unwrap();
    assert!(notes.pocket[0].starts_with("POCKET BLANK - Fit"), "{:?}", notes.pocket);
    assert!(notes.plug[0].starts_with("PLUG BLANK - Fit") && notes.plug[0].contains("5.2 mm"), "{:?}", notes.plug);
    assert!(notes.pocket[1].contains(&notes.pair_id) && notes.plug[1].contains(&notes.pair_id));
    assert!(notes.pocket.iter().chain(&notes.plug).all(|n| !n.contains('(') && !n.contains(')')), "no brackets in G-code comments");
    let again = inlay_notes(&def, &compute(&def, &sketch).unwrap()).unwrap();
    assert_eq!(again.pair_id, notes.pair_id, "the same design and settings give the same pair ID");
    let looser = inlay_def("Fit", InlayParams::from_gaps(4.0, 0.4, 1.5, 4.0), p, v.clone(), Some(c.clone()), InlayPart::Pair);
    assert_ne!(inlay_notes(&looser, &compute(&looser, &sketch).unwrap()).unwrap().pair_id, notes.pair_id);
    assert!(inlay_notes(&both, &ops).is_none());
}

#[test]
fn inlay_settings_that_cannot_fit_are_refused_before_any_output() {
    let sketch = l_sketch();
    let (p, v, c) = shop_tools();
    let refused = |inlay: InlayParams, params: Params, v: Tool, c: Option<Tool>| -> String {
        compute(&inlay_def("Fit", inlay, params, v, c, InlayPart::Pair), &sketch).unwrap_err().0
    };
    let ok = InlayParams::from_gaps(4.0, 0.3, 1.5, 4.0);
    // No glue gap, or one as deep as the pocket.
    assert!(refused(InlayParams::from_gaps(4.0, 0.0, 1.5, 4.0), p, v.clone(), Some(c.clone())).contains("glue gap"));
    assert!(refused(InlayParams::from_gaps(4.0, 4.0, 1.5, 4.0), p, v.clone(), Some(c.clone())).contains("glue gap"));
    assert!(refused(InlayParams::from_gaps(4.0, 0.3, 0.0, 4.0), p, v.clone(), Some(c.clone())).contains("surface clearance"));
    // A plug deeper than the V-bit reaches (a 6.35 mm 60 degree bit reaches 5.5 mm).
    let small = Tool { diameter: 6.35, ..v.clone() };
    let e = refused(InlayParams::from_gaps(5.0, 0.3, 1.5, 4.0), p, small.clone(), Some(c.clone()));
    assert!(e.contains("plug is cut 6.2 mm deep") && e.contains("only cuts 5.499 mm"), "{e}");
    // ... unless the bit isn't from the Tool Database (its diameter isn't known).
    let hand = Tool { number: None, library_name: None, ..small };
    assert!(compute(&inlay_def("Fit", InlayParams::from_gaps(5.0, 0.3, 1.5, 4.0), p, hand, Some(c.clone()), InlayPart::Pair), &sketch).is_ok());
    // A flat-tipped V-bit, or floor ridges as high as the glue gap.
    assert!(refused(ok.clone(), p, Tool { tip_diameter: 0.5, ..v.clone() }, Some(c.clone())).contains("pointed V-bit"));
    assert!(refused(ok.clone(), Params { floor_ridge: 0.3, ..p }, v.clone(), Some(c.clone())).contains("floor ridge"));
    // Equal in shop terms even when the stored start depth makes the gap 0.20000000000000018.
    let stored = InlayParams { start_depth: 2.8, ..InlayParams::from_gaps(3.0, 0.2, 1.0, 4.0) };
    assert!(refused(stored, Params { floor_ridge: 0.2, ..p }, v.clone(), Some(c.clone())).contains("floor ridge"));
    // A clearing tool that isn't a flat end mill.
    let ball = Tool { kind: ToolKind::BallNose, ..c.clone() };
    assert!(refused(ok.clone(), p, v.clone(), Some(ball.clone())).contains("flat end mill"));
    let mut kind = Kind::Inlay { inlay: ok.clone(), params: p, v_tool: v.clone(), clear_tool: None, part: InlayPart::Pair };
    assert!(kind.use_library_clear_tool(&ball).is_err());
    // A narrow margin is allowed, with a warning in the plug's files.
    let narrow = InlayParams::from_gaps(4.0, 0.3, 1.5, 1.0);
    let ops = compute(&inlay_def("Fit", narrow, p, v, Some(c), InlayPart::Pair), &sketch).unwrap();
    assert!(ops.iter().filter(|o| o.name.contains("plug")).all(|o| o.warnings.iter().any(|w| w.contains("margin"))));
    assert!(ops.iter().filter(|o| o.name.contains("pocket")).all(|o| o.warnings.is_empty()));
}

#[test]
fn a_library_clearing_tool_keeps_its_number_name_and_feeds() {
    let (p, v, c) = shop_tools();
    let lib = Tool { diameter: 3.175, feed: 1500.0, plunge_feed: 400.0, rpm: 16000.0, pass_depth: 1.2, ..c };
    let unlayered = Params { stepdown: 0.0, ..p };
    let mut kind =
        Kind::Inlay { inlay: InlayParams::from_gaps(4.0, 0.3, 1.5, 4.0), params: unlayered, v_tool: v, clear_tool: None, part: InlayPart::Pair };
    kind.use_library_clear_tool(&lib).unwrap();
    let Kind::Inlay { params, clear_tool: Some(t), .. } = &kind else { panic!() };
    assert_eq!((t.number, t.name().as_str(), t.feed, t.rpm), (Some(3), "3 mm end mill", 1500.0, 16000.0));
    assert_eq!(params.flat_tool_diameter, 3.175, "the clearing is planned for the library tool's diameter");
    assert_eq!((params.stepdown, t.pass_depth), (0.0, 1.2), "stepdown 0 stays automatic: the tool's pass depth");
    assert_eq!(clearing_params(params, Some(t)).stepdown, 1.2);
    // A saved pair reads back as a pair, and a one-blank inlay as before.
    let json = serde_json::to_value(&kind).unwrap();
    assert_eq!(json["part"], "pair");
    let mut both = json;
    both["part"] = serde_json::json!("both");
    assert!(matches!(serde_json::from_value::<Kind>(both).unwrap(), Kind::Inlay { part: InlayPart::Both, .. }));
}

#[test]
fn a_vcarve_takes_a_library_clearing_tool_and_refuses_others() {
    let (p, v, c) = shop_tools();
    let lib = Tool { diameter: 6.35, feed: 3660.0, plunge_feed: 1000.0, rpm: 16000.0, pass_depth: 1.8, number: Some(2), ..c };
    let base = Params { max_depth: 5.0, stepdown: 0.0, ..p };
    let fresh = || Kind::Vcarve { params: base, v_tool: v.clone(), clear_tool: None };
    let mut kind = fresh();
    kind.use_library_clear_tool(&lib).unwrap();
    let Kind::Vcarve { params, clear_tool: Some(t), .. } = &kind else { panic!() };
    assert_eq!((t.number, t.feed, t.plunge_feed, t.rpm), (Some(2), 3660.0, 1000.0, 16000.0));
    assert_eq!((params.flat_tool_diameter, params.stepdown, t.pass_depth), (6.35, 0.0, 1.8), "stepdown 0 stays automatic");
    assert_eq!(clearing_params(params, Some(t)).stepdown, 1.8);
    // The toolpath's own stepdown wins over the tool's pass depth.
    let mut own = Kind::Vcarve { params: Params { stepdown: 1.0, ..base }, v_tool: v.clone(), clear_tool: None };
    own.use_library_clear_tool(&lib).unwrap();
    let Kind::Vcarve { params, clear_tool: Some(t), .. } = &own else { panic!() };
    assert_eq!((params.stepdown, t.pass_depth, clearing_params(params, Some(t)).stepdown), (1.0, 1.0, 1.0));
    // A hand-set clearing tool (no number or name) is cut as before: stepdown 0 is one layer.
    let hand = clear_tool_for(&base, 1000.0, 300.0, 18000.0).unwrap();
    assert_eq!(clearing_params(&base, Some(&hand)).stepdown, 0.0);
    // Not a flat end mill, or the V-bit's number: refused, and nothing changes.
    for kind_of in [ToolKind::VBit, ToolKind::BallNose, ToolKind::Drill] {
        let mut k = fresh();
        let e = k.use_library_clear_tool(&Tool { kind: kind_of, ..lib.clone() }).unwrap_err();
        assert!(e.0.contains("flat end mill"), "{}", e.0);
        assert!(matches!(k, Kind::Vcarve { clear_tool: None, .. }));
    }
    let mut k = fresh();
    let e = k.use_library_clear_tool(&Tool { number: v.number, ..lib.clone() }).unwrap_err();
    assert!(e.0.contains("same T"), "{}", e.0);
    // Its clearing is cut by the library tool in layers no deeper than its pass depth, the first
    // starting at the surface.
    let sketch = panel();
    let def = ToolpathDef {
        follow: None,
        picked_from: None,
        name: "Deep".into(),
        sketch: sketch.name.clone(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind,
    };
    let ops = compute(&def, &sketch).unwrap();
    assert_eq!(ops.iter().map(|o| o.tool.number).collect::<Vec<_>>(), vec![Some(2), v.number], "clearing first, then the V-bit");
    let (mut levels, starts) = clearing_levels(&ops, "Deep");
    levels.sort_by(|a, b| b.total_cmp(a));
    assert_eq!(levels.len(), 3, "5 mm in 1.8 mm passes is 3 layers: {levels:?}");
    let mut above = 0.0;
    for z in &levels {
        assert!(above - z <= 1.8 + 1e-9, "{levels:?}");
        above = *z;
    }
    assert!((above + 5.0).abs() < 1e-9, "{levels:?}");
    assert!(starts.iter().cloned().fold(f64::MIN, f64::max).abs() < 1e-9, "the first layer ramps in from the surface: {starts:?}");
}

/// The fixture's panel: a 100 x 60 mm rectangle at (40, 40).
fn panel() -> carvepath_engine::Sketch {
    let panel = serde_json::json!({"name": "Panel", "curves": [
        {"id": "a", "type": "line", "start_at": [40.0, 40.0], "end_at": [140.0, 40.0]},
        {"id": "b", "type": "line", "start_at": [140.0, 40.0], "end_at": [140.0, 100.0]},
        {"id": "c", "type": "line", "start_at": [140.0, 100.0], "end_at": [40.0, 100.0]},
        {"id": "d", "type": "line", "start_at": [40.0, 100.0], "end_at": [40.0, 40.0]}],
        "profiles": [{"index": 0, "curves": ["a", "b", "c", "d"], "holes": []}]});
    parse_sketch(&panel.to_string()).unwrap()
}

#[test]
fn a_saved_vcarve_clears_in_the_pass_depth_of_the_material_it_is_exported_for() {
    use carvepath_engine::library::{DESIGN_KEY, copy_value, starter};
    use carvepath_engine::setup::Setup;
    // Made for softwood with T2 (1/4 in end mill: 3.2 mm passes there, 0.5 mm in aluminium).
    let lib = starter();
    let machine = lib.machines[0].clone();
    let t2 = lib.find("T2", &machine).unwrap();
    let soft = t2.tool_for("Softwood", &machine);
    let alu = t2.cutting_for("Aluminium", &machine);
    assert_eq!((soft.pass_depth, alu.pass_depth), (3.2, 0.5));
    let v = lib.find("T9", &machine).unwrap().tool_for("Softwood", &machine);
    let meta = serde_json::json!({ DESIGN_KEY: copy_value("shop", &lib) });
    let setup = |m: &str| Setup { material_name: Some(m.into()), library: Some("shop".into()), ..Setup::default() };
    let made = |stepdown: f64| {
        let params = Params { bit_angle_deg: 90.0, max_depth: 5.0, stepdown, ..Params::default() };
        let mut kind = Kind::Vcarve { params, v_tool: v.clone(), clear_tool: None };
        kind.use_library_clear_tool(&soft).unwrap();
        ToolpathDef {
            follow: None,
            picked_from: None,
            name: "Panel".into(),
            sketch: "Panel".into(),
            profiles: Vec::new(),
            curves: Vec::new(),
            drawn: None,
            form: None,
            start_depth: 0.0,
            kind,
        }
    };
    let sketch = panel();
    let layers = |def: &ToolpathDef, material: &str| {
        let ops = compute(&with_job_feeds(def, &meta, &setup(material)).unwrap(), &sketch).unwrap();
        let clearing = ops.iter().find(|o| o.name.contains("clearing")).unwrap();
        let (mut levels, _) = clearing_levels(&ops, "Panel");
        levels.sort_by(|a, b| b.total_cmp(a));
        (levels, clearing.tool.rpm, clearing.tool.feed)
    };
    // Automatic stepdown (saved as 0): softwood's 3.2 mm passes, then aluminium's 0.5 mm ones,
    // with its speed and feed, without editing the toolpath.
    let auto = made(0.0);
    let (levels, ..) = layers(&auto, "Softwood");
    assert_eq!(levels.len(), 2, "{levels:?}");
    let (levels, rpm, feed) = layers(&auto, "Aluminium");
    assert_eq!((levels.len(), rpm, feed), (10, alu.rpm, alu.feed), "{levels:?}");
    assert!(levels.windows(2).all(|w| w[0] - w[1] <= 0.5 + 1e-9) && levels[0] >= -0.5 - 1e-9, "{levels:?}");
    // A set stepdown stays whatever the material.
    let (levels, rpm, _) = layers(&made(1.0), "Aluminium");
    assert_eq!((levels.len(), rpm), (5, alu.rpm), "{levels:?}");
}

/// The fixture V-carve (90 degree T9, 5 mm deep, automatic stepdown unless `stepdown`) with
/// `clear` as its clearing tool.
fn panel_vcarve(v: Tool, clear: &Tool, stepdown: f64) -> ToolpathDef {
    let params = Params { bit_angle_deg: 90.0, max_depth: 5.0, stepdown, ..Params::default() };
    let mut kind = Kind::Vcarve { params, v_tool: v, clear_tool: None };
    kind.use_library_clear_tool(clear).unwrap();
    ToolpathDef {
        follow: None,
        picked_from: None,
        name: "Panel".into(),
        sketch: "Panel".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind,
    }
}

/// The clearing operation's tool and its layers, top down, as exported for `setup`.
fn exported_clearing(def: &ToolpathDef, lib: &carvepath_engine::library::Library, setup: &carvepath_engine::setup::Setup) -> (Tool, Vec<f64>) {
    let meta = serde_json::json!({ carvepath_engine::library::DESIGN_KEY: carvepath_engine::library::copy_value("shop", lib) });
    let ops = compute(&with_job_feeds(def, &meta, setup).unwrap(), &panel()).unwrap();
    let (mut levels, _) = clearing_levels(&ops, "Panel");
    levels.sort_by(|a, b| b.total_cmp(a));
    (ops.iter().find(|o| o.name.contains("clearing")).unwrap().tool.clone(), levels)
}

#[test]
fn a_clearing_tool_is_found_by_its_library_id_not_a_shared_name() {
    use carvepath_engine::setup::Setup;
    // T1 renamed like T2, T1's softwood passes 3.2 mm and T2's 0.5 mm.
    let mut lib = carvepath_engine::library::starter();
    let machine = lib.machines[0].clone();
    let (t1, t2) = (lib.find("T1", &machine).unwrap().id.clone(), lib.find("T2", &machine).unwrap().id.clone());
    let name = lib.find_mut(&t2).unwrap().name.clone();
    for (id, depth) in [(&t1, 3.2), (&t2, 0.5)] {
        let t = lib.find_mut(id).unwrap();
        t.name = name.clone();
        t.cutting.iter_mut().filter(|c| c.material == "Softwood").for_each(|c| c.pass_depth = depth);
    }
    let soft = lib.find_mut(&t2).unwrap().tool_for("Softwood", &machine);
    assert_eq!((soft.number, soft.pass_depth, soft.library_id.as_deref()), (Some(2), 0.5, Some(t2.as_str())));
    let v = lib.find("T9", &machine).unwrap().tool_for("Softwood", &machine);
    let setup = Setup { material_name: Some("Softwood".into()), library: Some("shop".into()), ..Setup::default() };
    let (tool, levels) = exported_clearing(&panel_vcarve(v.clone(), &soft, 0.0), &lib, &setup);
    assert_eq!((tool.number, tool.pass_depth, levels.len()), (Some(2), 0.5, 10), "{levels:?}");
    // Saved before ids were kept: its name and number together still find T2.
    let legacy = Tool { library_id: None, ..soft.clone() };
    let (tool, levels) = exported_clearing(&panel_vcarve(v, &legacy, 0.0), &lib, &setup);
    assert_eq!((tool.number, tool.pass_depth, levels.len()), (Some(2), 0.5, 10), "{levels:?}");
}

#[test]
fn a_clearing_tool_takes_its_number_and_cutting_row_from_the_job_s_machine() {
    use carvepath_engine::library::{Cutting, Number};
    use carvepath_engine::setup::Setup;
    // A second machine where T2 is T22, with its own softwood row.
    let mut lib = carvepath_engine::library::starter();
    let first = lib.machines[0].clone();
    lib.machines.push("Second".into());
    let t2 = lib.find("T2", &first).unwrap().id.clone();
    let entry = lib.find_mut(&t2).unwrap();
    entry.numbers.push(Number { machine: "Second".into(), number: 22 });
    entry.cutting.push(Cutting {
        material: "Softwood".into(),
        machine: "Second".into(),
        pass_depth: 0.5,
        stepover: 0.4,
        rpm: 12000.0,
        feed: 1100.0,
        plunge_feed: 200.0,
        ..Cutting::default()
    });
    let soft = lib.find_mut(&t2).unwrap().tool_for("Softwood", &first);
    let v = lib.find("T9", &first).unwrap().tool_for("Softwood", &first);
    let on = |machine: &str| Setup {
        material_name: Some("Softwood".into()),
        machine_name: Some(machine.into()),
        library: Some("shop".into()),
        ..Setup::default()
    };
    let (tool, levels) = exported_clearing(&panel_vcarve(v.clone(), &soft, 0.0), &lib, &on(&first));
    assert_eq!((tool.number, tool.rpm, tool.feed, tool.plunge_feed, levels.len()), (Some(2), 16000.0, 3660.0, 1000.0, 2));
    // Switched to Second without editing: T22 with Second's speed, feeds and passes, together.
    let (tool, levels) = exported_clearing(&panel_vcarve(v.clone(), &soft, 0.0), &lib, &on("Second"));
    assert_eq!((tool.number, tool.rpm, tool.feed, tool.plunge_feed, levels.len()), (Some(22), 12000.0, 1100.0, 200.0, 10));
    // A set stepdown keeps its layers there.
    let (tool, levels) = exported_clearing(&panel_vcarve(v.clone(), &soft, 1.0), &lib, &on("Second"));
    assert_eq!((tool.number, levels.len()), (Some(22), 5));
    // Not numbered on the job's machine: no stale number from the other one.
    lib.find_mut(&t2).unwrap().numbers.retain(|n| n.machine != "Second");
    let (tool, _) = exported_clearing(&panel_vcarve(v, &soft, 0.0), &lib, &on("Second"));
    assert_eq!(tool.number, None);
}

#[test]
fn a_saved_clearing_tool_edited_in_the_tool_database_is_refused_or_replanned() {
    use carvepath_engine::library::{DESIGN_KEY, Library, copy_value, starter};
    use carvepath_engine::setup::Setup;
    let lib = starter();
    let machine = lib.machines[0].clone();
    let t2 = lib.find("T2", &machine).unwrap().id.clone();
    let soft = lib.find("T2", &machine).unwrap().tool_for("Softwood", &machine);
    let v = lib.find("T9", &machine).unwrap().tool_for("Softwood", &machine);
    let def = panel_vcarve(v, &soft, 0.0);
    let setup = Setup { material_name: Some("Softwood".into()), library: Some("shop".into()), ..Setup::default() };
    let export = |lib: &Library| with_job_feeds(&def, &serde_json::json!({ DESIGN_KEY: copy_value("shop", lib) }), &setup);
    let edited = |edit: &dyn Fn(&mut Library)| {
        let mut l = lib.clone();
        edit(&mut l);
        l
    };
    // T2's entry made a ball nose (same id, renamed, renumbered T22): refused, not sent as T22.
    let ball = edited(&|l| {
        let t = l.find_mut(&t2).unwrap();
        t.geometry.kind = ToolKind::BallNose;
        t.name = "Ball nose".into();
        t.numbers[0].number = 22;
    });
    let e = export(&ball).unwrap_err().0;
    assert!(e.starts_with("Panel: ") && e.contains("BallNose") && e.contains("flat end mill"), "{e}");
    // T2's entry deleted and its number given to the T4 ball nose: refused, no stale T2.
    let gone = edited(&|l| {
        for g in &mut l.groups {
            g.tools.retain(|t| t.id != t2);
        }
        let t4 = l.find("T4", &machine).unwrap().id.clone();
        l.find_mut(&t4).unwrap().numbers[0].number = 2;
    });
    let e = export(&gone).unwrap_err().0;
    assert!(e.contains("no longer in the Tool Database"), "{e}");
    // T2's diameter changed to 10 mm: the clearing is planned for 10 mm.
    let wide = edited(&|l| l.find_mut(&t2).unwrap().geometry.diameter = 10.0);
    let resolved = export(&wide).unwrap();
    let Kind::Vcarve { params, clear_tool: Some(ct), .. } = &resolved.kind else { panic!() };
    assert_eq!((params.flat_tool_diameter, ct.diameter), (10.0, 10.0));
    let ops = compute(&resolved, &panel()).unwrap();
    let clearing = ops.iter().find(|o| o.name.contains("clearing")).unwrap();
    assert_eq!(clearing.tool.diameter, 10.0);
    let x_min = |ops: &[Operation]| {
        ops.iter()
            .filter(|o| o.name.contains("clearing"))
            .flat_map(|o| o.passes.iter())
            .flat_map(|p| p.moves.iter())
            .map(|m| m.to[0])
            .fold(f64::MAX, f64::min)
    };
    let before = compute(&export(&lib).unwrap(), &panel()).unwrap();
    // The outermost lap's centre sits a tool radius inside the floor: 5 mm, not 3.175 mm.
    assert!((x_min(&ops) - x_min(&before) - (5.0 - 3.175)).abs() < 1e-3, "{} {}", x_min(&ops), x_min(&before));
    // Unedited, the saved tool exports as it was made.
    let same = export(&lib).unwrap();
    let Kind::Vcarve { params, clear_tool: Some(ct), .. } = &same.kind else { panic!() };
    assert_eq!((params.flat_tool_diameter, ct.number, ct.diameter), (6.35, Some(2), 6.35));
}

#[test]
fn gap_settings_convert_to_and_from_the_start_and_plug_depths() {
    let ip = InlayParams::from_gaps(5.0, 0.4, 1.2, 6.0);
    assert!((ip.start_depth - 4.6).abs() < 1e-12 && ip.male_depth == 1.2);
    assert!((ip.glue_gap() - 0.4).abs() < 1e-12 && ip.surface_clearance() == 1.2);
    assert!((ip.plug_cut_depth() - 5.8).abs() < 1e-12);
    // The old defaults: start 2.5 in a 5 mm pocket is a 2.5 mm glue gap, plug depth 5 the clearance.
    let old = InlayParams::default();
    assert_eq!((old.glue_gap(), old.surface_clearance()), (2.5, 5.0));
}

#[test]
fn a_separate_pocket_and_plug_must_still_fit_each_other() {
    let (p, v, c) = shop_tools();
    let pocket = |depth: f64, start: f64| {
        inlay_def("Pocket", InlayParams { pocket_depth: depth, start_depth: start, ..InlayParams::default() }, p, v.clone(), None, InlayPart::Female)
    };
    let plug = inlay_def(
        "Plug",
        InlayParams { pocket_depth: 3.0, start_depth: 2.8, ..InlayParams::default() },
        p,
        v.clone(),
        Some(c.clone()),
        InlayPart::Male,
    );
    let board = sign("SHOP");
    let by = |d: &ToolpathDef| d.shapes(&board);
    assert!(inlay_pairs_match(&[pocket(3.0, 2.8), plug.clone()], by).is_ok());
    let e = inlay_pairs_match(&[pocket(4.0, 3.8), plug.clone()], by).unwrap_err().0;
    assert!(e.starts_with("Pocket (pocket) and Plug (plug)") && e.contains("4 mm") && e.contains("3 mm"), "{e}");
    let other_bit = inlay_def(
        "Plug",
        InlayParams { pocket_depth: 3.0, start_depth: 2.8, ..InlayParams::default() },
        Params { bit_angle_deg: 90.0, ..p },
        v.clone(),
        Some(c),
        InlayPart::Male,
    );
    assert!(inlay_pairs_match(&[pocket(3.0, 2.8), other_bit], by).unwrap_err().0.contains("90 deg"));
    // Other shapes of the same sketch are another inlay.
    let elsewhere = ToolpathDef { profiles: vec![1], follow: None, picked_from: None, ..plug.clone() };
    assert!(inlay_pairs_match(&[pocket(4.0, 3.8), elsewhere.clone()], by).is_ok());
    // Where the picks can't be resolved, parts in one sketch are taken to cut the same shapes.
    assert!(inlay_pairs_match(&[pocket(4.0, 3.8), elsewhere], |_| None).is_err());
    // A pocket replaced by this build (following the text) and a plug saved by an earlier one
    // (index 1) cut the same letter: still checked against each other.
    let letter = sign("I");
    let mut followed = ToolpathDef { profiles: vec![1], ..pocket(4.0, 3.8) };
    followed.keep_picks(&letter).unwrap();
    assert_eq!(followed.follow, Some(Follow::Text { link: "j1".into() }));
    let legacy = ToolpathDef { profiles: vec![1], ..plug };
    let e = inlay_pairs_match(&[followed.clone(), legacy.clone()], |d| d.shapes(&letter)).unwrap_err().0;
    assert!(e.contains("no longer fit"), "{e}");
    let matching = ToolpathDef { profiles: vec![1], ..pocket(3.0, 2.8) };
    assert!(inlay_pairs_match(&[matching, legacy], |d| d.shapes(&letter)).is_ok());
}

/// A board outline (drawn) with a text of 25 mm "letters" (squares made by the text link `j1`)
/// spelling `words`, one square per letter.
fn sign(words: &str) -> carvepath_engine::Sketch {
    let line = |id: &str, a: [f64; 2], b: [f64; 2], link: Option<&str>| {
        let link = link.map_or("null".to_string(), |l| format!("\"{l}\""));
        format!(r#"{{"id":"{id}","type":"line","start_at":[{},{}],"end_at":[{},{}],"link":{link}}}"#, a[0], a[1], b[0], b[1])
    };
    let rect = |p: &str, x0: f64, y0: f64, x1: f64, y1: f64, link: Option<&str>| {
        vec![
            line(&format!("{p}1"), [x0, y0], [x1, y0], link),
            line(&format!("{p}2"), [x1, y0], [x1, y1], link),
            line(&format!("{p}3"), [x1, y1], [x0, y1], link),
            line(&format!("{p}4"), [x0, y1], [x0, y0], link),
        ]
    };
    let mut curves = rect("b", 0.0, 0.0, 400.0, 250.0, None);
    let ids = |p: &str| format!(r#"["{p}1","{p}2","{p}3","{p}4"]"#);
    let mut holes = Vec::new();
    let mut profiles = Vec::new();
    for i in 0..words.len() {
        let x = 25.0 + 40.0 * i as f64;
        curves.extend(rect(&format!("t{i}_"), x, 25.0, x + 25.0, 50.0, Some("j1")));
        holes.push(ids(&format!("t{i}_")));
        profiles.push(format!(r#"{{"index":{},"curves":{},"holes":[]}}"#, i + 1, ids(&format!("t{i}_"))));
    }
    let json = format!(
        r#"{{"name":"Sign","curves":[{}],"profiles":[{{"index":0,"curves":{},"holes":[{}]}},{}],
            "links":[{{"id":"j1","kind":"text","source":{{"type":"text","text":"{words}"}}}}]}}"#,
        curves.join(","),
        ids("b"),
        holes.join(","),
        profiles.join(",")
    );
    parse_sketch(&json).unwrap()
}

fn sign_pocket(profiles: Vec<usize>) -> ToolpathDef {
    let em = Tool { diameter: 3.0, pass_depth: 1.0, ..Tool::default() };
    ToolpathDef {
        name: "Letters".into(),
        sketch: "Sign".into(),
        profiles,
        follow: None,
        picked_from: None,
        curves: Vec::new(),
        drawn: None,
        form: None,
        start_depth: 0.0,
        kind: Kind::Pocket(PocketParams { tool: em, depth: 1.0, ..PocketParams::default() }),
    }
}

fn x_extent(ops: &[Operation]) -> (f64, f64) {
    let xs = || ops.iter().flat_map(|o| o.passes.iter()).flat_map(|p| p.moves.iter().map(|m| m.to[0]));
    (xs().fold(f64::MAX, f64::min), xs().fold(f64::MIN, f64::max))
}

#[test]
fn every_letter_of_a_text_follows_its_words() {
    let shop = sign("SHOP");
    let mut def = sign_pocket(vec![1, 2, 3, 4]);
    def.keep_picks(&shop).unwrap();
    assert_eq!(def.follow, Some(Follow::Text { link: "j1".into() }));
    assert!(def.profiles.is_empty() && def.picked_from.is_none());
    // Edited to more and to fewer letters: the whole new word, as a fresh pick of all of it.
    for words in ["WORKSHOP", "SHED", "IT"] {
        let edited = sign(words);
        let all: Vec<usize> = (1..=words.len()).collect();
        assert_eq!(def.profile_indices(&edited).unwrap(), all);
        let mut fresh = sign_pocket(all.clone());
        fresh.keep_picks(&edited).unwrap();
        assert_eq!(fresh.follow, def.follow);
        let (a, b) = (compute(&def, &edited).unwrap(), compute(&sign_pocket(all), &edited).unwrap());
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "{words}");
        let (_, max) = x_extent(&a);
        assert!((max - (25.0 + 40.0 * (words.len() - 1) as f64 + 25.0)).abs() < 2.0, "{words}: {max}");
    }
}

#[test]
fn every_profile_of_a_sketch_follows_the_sketch() {
    let mut def = sign_pocket(vec![0, 1, 2, 3, 4]);
    def.keep_picks(&sign("SHOP")).unwrap();
    assert_eq!(def.follow, Some(Follow::Sketch));
    assert_eq!(def.profile_indices(&sign("WORKSHOP")).unwrap(), (0..=8).collect::<Vec<_>>());
}

#[test]
fn some_letters_are_refused_once_the_text_changes() {
    let shop = sign("SHOP");
    let mut def = sign_pocket(vec![1, 2]);
    def.keep_picks(&shop).unwrap();
    assert!(def.follow.is_none());
    assert_eq!(def.picked_from.as_ref().unwrap().count, 5);
    assert_eq!(def.profile_indices(&shop).unwrap(), vec![1, 2]);
    for words in ["WORKSHOP", "SHED", "IT", "STOP"] {
        let e = compute(&def, &sign(words)).unwrap_err();
        assert!(e.0.starts_with("Letters: ") && e.0.contains("pick again"), "{words}: {}", e.0);
    }
    // A drawn shape picked alone keeps working while the sketch's profiles stay the same.
    let mut board = sign_pocket(vec![0]);
    board.keep_picks(&shop).unwrap();
    assert!(board.picked_from.as_ref().unwrap().texts.is_empty());
    assert_eq!(board.profile_indices(&shop).unwrap(), vec![0]);
}

#[test]
fn a_followed_pick_is_saved_where_older_readers_refuse_it() {
    use serde_json::json;
    let setup = carvepath_engine::setup::Setup::default();
    let mut job = Job::default();
    let mut def = sign_pocket(vec![1, 2, 3, 4]);
    def.keep_picks(&sign("SHOP")).unwrap();
    job.upsert(def);
    let saved = job.metadata_value(&setup);
    assert_eq!(saved["toolpaths"][0]["profiles"], json!({"follow": "text", "link": "j1"}));
    assert!(saved["toolpaths"][0].get("follow").is_none());
    // An older reader expects profile indices there and refuses the whole list.
    assert!(serde_json::from_value::<Job>(saved.clone()).is_err());
    let (read, _) = Job::from_metadata(&json!({ METADATA_KEY: saved })).unwrap();
    assert_eq!(read.toolpaths[0].follow, Some(Follow::Text { link: "j1".into() }));
    assert_eq!(read.metadata_value(&setup), saved);
    // Picks of some profiles keep their indices with what they were, also where older readers
    // refuse them: an older exporter would cut other letters of an edited text.
    let mut job = Job::default();
    let mut def = sign_pocket(vec![1, 2]);
    def.keep_picks(&sign("SHOP")).unwrap();
    job.upsert(def.clone());
    let saved = job.metadata_value(&setup);
    let picks = &saved["toolpaths"][0]["profiles"];
    assert_eq!((&picks["indices"], &picks["count"], &picks["texts"]), (&json!([1, 2]), &json!(5), &json!({"j1": "SHOP"})));
    assert!(saved["toolpaths"][0].get("picked_from").is_none());
    assert!(serde_json::from_value::<Job>(saved.clone()).is_err());
    let (read, _) = Job::from_metadata(&json!({ METADATA_KEY: saved })).unwrap();
    assert_eq!((&read.toolpaths[0].profiles, &read.toolpaths[0].picked_from), (&def.profiles, &def.picked_from));
    assert_eq!(read.metadata_value(&setup), saved);
    // A pick saved before any of this keeps its indices and wire format.
    let legacy = json!({"version":1,"toolpaths":[{"name":"Letters","sketch":"Sign","profiles":[1,2],"type":"profile"}]});
    let (read, _) = Job::from_metadata(&json!({ METADATA_KEY: legacy })).unwrap();
    assert!(read.toolpaths[0].follow.is_none() && read.toolpaths[0].picked_from.is_none());
    assert_eq!(read.toolpaths[0].profile_indices(&sign("WORKSHOP")).unwrap(), vec![1, 2]);
    let saved = serde_json::to_value(&read.toolpaths[0]).unwrap();
    assert!(saved.get("follow").is_none() && saved.get("picked_from").is_none());
    assert_eq!(saved["profiles"], json!([1, 2]));
}

#[test]
fn picks_of_an_earlier_build_are_refused_once_they_cannot_be_trusted() {
    use serde_json::json;
    let setup = carvepath_engine::setup::Setup::default();
    let square = |link: &str| {
        json!({"name": "Sign", "curves": [
            {"id": "a", "type": "line", "start_at": [0, 0], "end_at": [10, 0], "link": link},
            {"id": "b", "type": "line", "start_at": [10, 0], "end_at": [10, 10], "link": link},
            {"id": "c", "type": "line", "start_at": [10, 10], "end_at": [0, 10], "link": link},
            {"id": "d", "type": "line", "start_at": [0, 10], "end_at": [0, 0], "link": link}],
            "profiles": [{"index": 0, "curves": ["a", "b", "c", "d"], "holes": []}],
            "links": if link.is_empty() { json!([]) } else { json!([{"id": link, "kind": "text", "source": {"text": "O"}}]) }})
    };
    let mut job = Job::default();
    job.upsert(sign_pocket(vec![0]));
    let def = job.toolpaths[0].clone();
    assert!(def.legacy_picks());
    let check = |job: &Job, sketch: serde_json::Value| check_legacy_picks(job, &def, &setup, &mut Default::default(), move |_, _| Ok(sketch.clone()));
    // No fingerprint: refused in a sketch holding text, left as it is in one without.
    let e = check(&job, square("j1")).unwrap_err().0;
    assert!(e.starts_with("Letters: ") && e.contains("pick them again"), "{e}");
    assert!(check(&job, square("")).is_ok());
    // A fingerprint: fine while it matches, refused once it doesn't.
    let now = sources_fingerprint(&def, &setup, &mut Default::default(), |_, _| Ok(square("j1"))).unwrap();
    job.sources.insert("Letters".into(), now);
    assert!(check(&job, square("j1")).is_ok());
    job.sources.insert("Letters".into(), "0".repeat(16));
    assert!(check(&job, square("j1")).unwrap_err().0.contains("has changed since"));
    // Picks of this build know their shapes and aren't checked this way.
    let mut picked = sign_pocket(vec![0]);
    picked.keep_picks(&sign("O")).unwrap();
    assert!(!picked.legacy_picks());
}

#[test]
fn a_pair_s_plug_is_not_checked_against_the_job_s_material() {
    use carvepath_engine::setup::{JobSetup, Reach, check_cut_through};
    // A 6 mm job, a 5 mm pocket, 0.2 mm glue gap and 3 mm surface clearance: the
    // plug's floor is 7.8 mm below its own blank's top, past 6 mm + 1 mm, yet export writes it.
    let sketch = l_sketch();
    let (p, v, c) = shop_tools();
    let def = inlay_def("Fit", InlayParams::from_gaps(5.0, 0.2, 3.0, 4.0), p, v, Some(c), InlayPart::Pair);
    let ops = compute(&def, &sketch).unwrap();
    let job = JobSetup { thickness: 6.0, width: 1000.0, height: 1000.0, x: -500.0, y: -500.0, ..JobSetup::default() };
    let all: Vec<Reach> = ops.iter().map(Reach::of).collect();
    assert!(check_cut_through(&all, &job).unwrap_err().contains("Fit - plug"), "the plug alone is past the allowance");
    let own: Vec<Reach> = ops.iter().filter(|o| cuts_job_material(&def, o)).map(Reach::of).collect();
    assert_eq!(own.len(), 2, "the pocket's clearing and V-carve");
    assert!(check_cut_through(&own, &job).is_ok());
    assert!(own.iter().all(|r| r.brief(&job).is_empty()), "the 5 mm pocket is inside the 6 mm material");
    // Any other toolpath's operations all cut the job's material.
    let both = inlay_def("Fit", InlayParams::from_gaps(5.0, 0.2, 3.0, 4.0), p, shop_tools().1, Some(shop_tools().2), InlayPart::Both);
    assert!(ops.iter().all(|o| cuts_job_material(&both, o)));
}
