use carvepath_engine::ops::{Move, Operation, Pass, Tool, ToolKind, job_gcode, job_gcode_post};
use carvepath_engine::setup::{self, Datum, Flip, JobSetup, JobType, MachineSetup, Post, Setup, Side, ToolChange, Units, ZZero};

fn op(name: &str, pts: &[[f64; 3]]) -> Operation {
    Operation {
        name: name.into(),
        tool: Tool { kind: ToolKind::EndMill, diameter: 6.0, ..Tool::default() },
        passes: vec![Pass { moves: pts.iter().map(|&to| Move { to, rapid: false }).collect() }],
        warnings: Vec::new(),
        dwell_s: 0.0,
    }
}

#[test]
fn datum_points_and_bed_zero() {
    let j = JobSetup { width: 100.0, height: 50.0, thickness: 12.0, x: 10.0, y: 20.0, ..JobSetup::default() };
    assert_eq!(j.origin(), [10.0, 20.0]);
    assert_eq!(JobSetup { datum: Datum::UpperRight, ..j }.origin(), [110.0, 70.0]);
    assert_eq!(JobSetup { datum: Datum::Center, use_offset: true, offset_x: 1.0, offset_y: -2.0, ..j }.origin(), [61.0, 43.0]);
    // An offset without Use Offset is kept but not applied.
    assert_eq!(JobSetup { datum: Datum::Center, offset_x: 1.0, offset_y: -2.0, ..j }.origin(), [60.0, 45.0]);
    let mut ops = vec![op("Profile 1", &[[10.0, 20.0, -3.0], [60.0, 45.0, -3.0]])];
    setup::place(&mut ops, &JobSetup { datum: Datum::Center, z_zero: ZZero::Bed, ..j });
    assert_eq!(ops[0].passes[0].moves[0].to, [-50.0, -25.0, 9.0]);
    assert_eq!(ops[0].passes[0].moves[1].to, [0.0, 0.0, 9.0]);
}

#[test]
fn warns_about_cutting_into_the_bed_and_off_the_material() {
    let j = JobSetup { width: 100.0, height: 50.0, thickness: 6.0, ..JobSetup::default() };
    let notes = setup::check_against(
        &[op("Through", &[[5.0, 5.0, -6.5]]), op("Wide", &[[-5.0, 5.0, -1.0], [20.0, 5.0, -1.0]]), op("Fine", &[[5.0, 5.0, -1.0]])],
        &j,
    );
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].starts_with("Through cuts 0.50 mm into the bed"));
    assert!(notes[1].starts_with("Wide goes outside the material"));
}

#[test]
fn without_a_setup_the_program_is_unchanged_but_for_the_spindle_pause() {
    let ops = vec![op("A", &[[1.0, 2.0, -1.0], [3.0, 4.0, -1.0]])];
    let post = Post::from_setup(&Setup::default(), 5.0);
    let with_setup = job_gcode_post(&ops, "t", &post, None);
    let pause = "(MSG, Spindle starting at 18000 RPM: press Continue once it is up to speed)\nM0\n";
    assert!(with_setup.contains(pause), "{with_setup}");
    let no_estimate = |g: &str| g.lines().filter(|l| !l.starts_with("( Estimated ")).collect::<Vec<_>>().join("\n");
    assert_eq!(no_estimate(&with_setup.replacen(pause, "", 1)), no_estimate(&job_gcode(&ops, "t", 5.0, None)));
}

#[test]
fn machine_setup_writes_home_units_tool_changes_and_spindle_wait() {
    let job = JobSetup { thickness: 10.0, z_zero: ZZero::Bed, ..JobSetup::default() };
    let machine = MachineSetup {
        safe_z: 6.0,
        home_x: 0.0,
        home_y: 0.0,
        home_z: 25.4,
        units: Units::Inch,
        tool_change: ToolChange::M6,
        spindle_delay_s: 3.0,
        ..MachineSetup::default()
    };
    let post = Post::from_setup(
        &Setup { job: Some(job), machine: Some(machine), model_thickness: None, laser: None, material_name: None, machine_name: None, library: None },
        5.0,
    );
    assert_eq!(post.safe_z, 16.0);
    let mut a = op("A", &[[25.4, 50.8, -2.54]]);
    let b = Operation { tool: Tool { kind: ToolKind::VBit, angle_deg: 60.0, number: Some(2), ..Tool::default() }, ..op("B", &[[0.0, 0.0, -1.0]]) };
    a.tool.feed = 1270.0;
    a.tool.number = Some(1);
    let mut ops = vec![a, b];
    setup::place(&mut ops, &job);
    let g = job_gcode_post(&ops, "t", &post, None);
    assert!(g.contains("inches; Z0 = machine bed"), "{g}");
    assert!(g.contains("G20 G90 G17\nG0 Z0.6299\nG0 X0.0000 Y0.0000"), "{g}");
    assert!(g.contains("T1 M6\nM3 S18000\nG4 P3.0"), "{g}");
    assert!(g.contains("T2 M6"), "{g}");
    assert!(!g.contains("M0\n"), "{g}");
    assert!(g.contains("G1 Z0.2937 F"), "{g}");
    assert!(g.contains("( A - 6 mm end mill, deepest 0.1000 in )"), "the deepest cut in the program's units: {g}");
    assert!(g.trim_end().ends_with("M5\nG0 Z1.3937\nG0 X0.0000 Y0.0000\nM30"), "{g}");
}

#[test]
fn a_tool_without_a_number_is_never_given_another_tool_s_number() {
    // A tool that isn't in the tool database (no number) after one that is: no T.. M6 is made up
    // for it, which could be another tool's in the machine's table; it is loaded by hand.
    let machine = MachineSetup { tool_change: ToolChange::M6, ..MachineSetup::default() };
    let post = Post::from_setup(
        &Setup { job: None, machine: Some(machine), model_thickness: None, laser: None, material_name: None, machine_name: None, library: None },
        5.0,
    );
    let mut a = op("A", &[[0.0, 0.0, -1.0]]);
    a.tool.number = Some(2);
    let b = Operation { tool: Tool { kind: ToolKind::ThreadMill, diameter: 4.0, ..Tool::default() }, ..op("B", &[[1.0, 0.0, -1.0]]) };
    let g = job_gcode_post(&[a, b], "t", &post, None);
    assert!(g.contains("T2 M6"), "{g}");
    assert!(!g.contains("T1 M6") && !g.contains("tool 1:"), "{g}");
    assert!(g.contains("( ==== tool 2 of this program: 4 mm thread mill, not in the tool database ==== )"), "{g}");
    assert!(g.contains("(MSG, Load the 4 mm thread mill by hand: it has no tool number)\nM0"), "{g}");
}

#[test]
fn setup_uses_only_the_exact_metadata_key() {
    let s = Setup {
        job: Some(JobSetup { width: 123.0, ..JobSetup::default() }),
        machine: None,
        model_thickness: None,
        laser: None,
        material_name: None,
        machine_name: None,
        library: None,
    };
    let metadata = serde_json::json!({
        "org.carvepath.images-1-0": { "z": "x".repeat(100_000) },
        "org.carvepath.job": {"toolpaths":[{"name":setup::METADATA_KEY}], "seconds":{setup::METADATA_KEY:1}},
        setup::METADATA_KEY: s
    });
    assert_eq!(setup::stored(&metadata).unwrap(), s);
    assert_eq!(setup::stored(&serde_json::json!({})).unwrap(), Setup::default());
}

#[test]
fn invalid_stored_setup_cannot_be_rewritten_as_defaults() {
    use serde_json::json;
    for broken in
        [json!(null), json!([]), json!({"job":{"width":0}}), json!({"machine":{"wrap_diameter":"bad"}}), json!({"machine":{"wrap_diameter":0}})]
    {
        let metadata = json!({setup::METADATA_KEY:broken});
        assert!(setup::stored(&metadata).is_err());
        assert!(carvepath_engine::job::Job::from_metadata(&metadata).is_err());
    }
}

#[test]
fn side_two_is_mirrored_for_the_flip_and_zeroed_on_the_right_face() {
    let j = JobSetup { job_type: JobType::DoubleSided, width: 100.0, height: 50.0, thickness: 10.0, x: 0.0, y: 0.0, ..JobSetup::default() };
    let cut = |job: &JobSetup, side| {
        let mut ops = vec![op("A", &[[20.0, 10.0, -2.0]])];
        setup::place_side(&mut ops, job, side);
        ops[0].passes[0].moves[0].to
    };
    // End over end: Y mirrors about the middle; side over side: X does.
    assert_eq!(cut(&j, Side::Two), [20.0, 40.0, -2.0]);
    assert_eq!(cut(&JobSetup { flip: Flip::SideOverSide, ..j }, Side::Two), [80.0, 10.0, -2.0]);
    assert_eq!(cut(&j, Side::One), [20.0, 10.0, -2.0]);
    // A through hole drilled from each side meets: the centre datum maps to itself.
    let c = JobSetup { datum: Datum::Center, ..j };
    let a = cut(&c, Side::One);
    let mut ops = vec![op("B", &[[20.0, 10.0, -2.0]])];
    setup::place_side(&mut ops, &c, Side::Two);
    let b = ops[0].passes[0].moves[0].to;
    assert_eq!((a[0], -a[1]), (b[0], b[1]));
    // Zero off the same side: Z0 on side 1's top is under side 2 (+thickness); on the bed it is on top.
    let same = JobSetup { zero_same_side: true, ..j };
    assert_eq!(cut(&same, Side::Two)[2], 8.0);
    assert_eq!(cut(&JobSetup { z_zero: ZZero::Bed, ..same }, Side::Two)[2], -2.0);
    assert_eq!(cut(&JobSetup { z_zero: ZZero::Bed, ..j }, Side::Two)[2], 8.0);
    // Single-sided jobs ignore zero_same_side.
    assert_eq!(JobSetup { job_type: JobType::SingleSided, ..same }.z_shift_for(Side::Two), 0.0);
    let post = Post::for_side(
        &Setup { job: Some(same), machine: None, model_thickness: None, laser: None, material_name: None, machine_name: None, library: None },
        5.0,
        Side::Two,
    );
    assert_eq!((post.safe_z, post.surface_z), (15.0, 10.0));
}

#[test]
fn older_setups_read_with_the_new_fields_defaulted() {
    let old = serde_json::json!({ "job": { "width": 120.0, "height": 80.0, "thickness": 9.0, "x": 0.0, "y": 0.0, "datum": "center", "offset_x": 0.0, "offset_y": 0.0, "z_zero": "bed" } });
    let s: Setup = serde_json::from_value(old).unwrap();
    let j = s.job.unwrap();
    assert_eq!((j.job_type, j.width, j.datum, j.z_zero), (JobType::SingleSided, 120.0, Datum::Center, ZZero::Bed));
}

#[test]
fn plunge_gap_rapids_down_before_feeding_in() {
    use carvepath_engine::setup::ModelPosition;
    let m = MachineSetup { safe_z: 10.0, plunge_gap: Some(2.0), ..MachineSetup::default() };
    let post = Post::from_setup(
        &Setup {
            job: Some(JobSetup { thickness: 12.0, z_zero: ZZero::Bed, ..JobSetup::default() }),
            machine: Some(m),
            model_thickness: None,
            laser: None,
            material_name: None,
            machine_name: None,
            library: None,
        },
        5.0,
    );
    assert_eq!((post.safe_z, post.plunge_z), (22.0, Some(14.0)));
    let mut ops = vec![op("A", &[[1.0, 1.0, -3.0], [2.0, 1.0, -3.0]])];
    setup::place(&mut ops, &JobSetup { thickness: 12.0, z_zero: ZZero::Bed, ..JobSetup::default() });
    let g = job_gcode_post(&ops, "t", &post, None);
    assert!(g.contains("G0 X1.0000 Y1.0000\n( pass 1 )\nG0 Z14.0000\nG1 Z9.0000 F300"), "{g}");
    // Without one, it feeds from the clearance height, as before.
    let plain = job_gcode(&ops, "t", 22.0, None);
    assert!(plain.contains("( pass 1 )\nG1 Z9.0000"), "{plain}");
    // A gap above Z1 is refused; model gaps place the model's top.
    assert!(MachineSetup { plunge_gap: Some(20.0), ..m }.check().is_err());
    assert_eq!(MachineSetup { model_gap: 1.5, ..m }.model_gap_above(20.0, 4.0), 1.5);
    assert_eq!(MachineSetup { model_position: ModelPosition::GapBelow, model_gap: 3.0, ..m }.model_gap_above(20.0, 4.0), 13.0);
    assert_eq!(MachineSetup { model_position: ModelPosition::GapBelow, model_gap: 30.0, ..m }.model_gap_above(20.0, 4.0), 0.0);
}

#[test]
fn the_spindle_start_pauses_waits_or_goes_on() {
    use carvepath_engine::setup::SpindleStart;
    let two_tools = {
        let a = op("a", &[[0.0, 0.0, -1.0], [10.0, 0.0, -1.0]]);
        let mut b = op("b", &[[0.0, 0.0, -1.0], [10.0, 0.0, -1.0]]);
        b.tool.diameter = 3.0;
        vec![a, b]
    };
    let program = |m: MachineSetup| {
        let s = Setup { machine: Some(m), ..Setup::default() };
        job_gcode_post(&two_tools, "t", &Post::from_setup(&s, 5.0), None)
    };
    let after_m3 = |g: &str| -> Vec<String> {
        let lines: Vec<&str> = g.lines().collect();
        lines.iter().enumerate().filter(|(_, l)| l.starts_with("M3 ")).map(|(i, _)| lines[i + 1..i + 3].join(" | ")).collect()
    };
    // New setups pause after each spindle start, with a message, before any move.
    let paused = program(MachineSetup::default());
    let after = after_m3(&paused);
    assert_eq!(after.len(), 2, "{paused}");
    for a in &after {
        assert!(a.starts_with("(MSG, Spindle starting at ") && a.ends_with("| M0"), "{a}");
    }
    // A design with no Machine Setup pauses too.
    let bare = job_gcode_post(&two_tools, "t", &Post::from_setup(&Setup::default(), 5.0), None);
    assert_eq!(after_m3(&bare).iter().filter(|a| a.ends_with("| M0")).count(), 2, "{bare}");
    // A set wait.
    let waited = program(MachineSetup { spindle_start: Some(SpindleStart::Wait), spindle_delay_s: 6.0, ..MachineSetup::default() });
    assert!(after_m3(&waited).iter().all(|a| a.starts_with("G4 P6.0")), "{waited}");
    // Straight on.
    let on = program(MachineSetup { spindle_start: Some(SpindleStart::None), spindle_delay_s: 6.0, ..MachineSetup::default() });
    assert!(after_m3(&on).iter().all(|a| !a.contains("M0") && !a.contains("G4")), "{on}");
}

#[test]
fn a_setup_saved_before_the_spindle_start_choice_keeps_its_wait() {
    use carvepath_engine::setup::SpindleStart;
    let old: MachineSetup = serde_json::from_value(serde_json::json!({
        "safe_z": 5.0, "model_position": "gap_above", "model_gap": 0.0, "summary": false,
        "home_x": 0.0, "home_y": 0.0, "home_z": 20.0, "return_home": true, "units": "mm",
        "tool_change": "pause", "spindle_delay_s": 4.0
    }))
    .unwrap();
    assert_eq!(old.spindle_start(), SpindleStart::Wait, "a wait was set: keep waiting");
    assert_eq!(MachineSetup { spindle_delay_s: 0.0, ..old }.spindle_start(), SpindleStart::Pause, "no wait was set: pause");
}

#[test]
fn the_model_placement_is_the_job_setups_with_older_designs_read_from_the_machine_setup() {
    use carvepath_engine::setup::ModelPosition;
    let job = JobSetup { thickness: 20.0, ..JobSetup::default() };
    // A design from before: the gap lived in the Machine Setup.
    let older = Setup {
        job: Some(job),
        machine: Some(MachineSetup { model_position: ModelPosition::GapBelow, model_gap: 2.0, ..MachineSetup::default() }),
        ..Setup::default()
    };
    assert_eq!(older.model_placement(), (ModelPosition::GapBelow, 2.0));
    assert_eq!(older.model_gap_above(10.0), Some(8.0), "20 thick, 10 mm model, 2 mm below it");
    // Saved from the Job Setup now: the job's own placement wins.
    let newer = Setup { job: Some(JobSetup { model_position: Some(ModelPosition::GapAbove), model_gap: Some(1.5), ..job }), ..older.clone() };
    assert_eq!(newer.model_gap_above(10.0), Some(1.5));
    // And it applies with no Machine Setup at all.
    let job_only = Setup { machine: None, ..newer.clone() };
    assert_eq!(job_only.model_gap_above(10.0), Some(1.5));
    // No Job Setup: no material to place a model in.
    assert_eq!(Setup::default().model_gap_above(10.0), None);
}

#[test]
fn the_post_s_dialect_defaults_to_grbl_and_marlin_has_no_m6() {
    use carvepath_engine::setup::Dialect;
    // A Machine Setup saved before the dialect existed loads as GRBL, as it was written then.
    let mut old = serde_json::to_value(MachineSetup::default()).unwrap();
    old.as_object_mut().unwrap().remove("dialect");
    let m: MachineSetup = serde_json::from_value(old).unwrap();
    assert_eq!(m.dialect, Dialect::Grbl);
    // Marlin has no M6: refused in the setup, and a pause if one gets through.
    let marlin = MachineSetup { dialect: Dialect::Marlin, tool_change: ToolChange::M6, ..MachineSetup::default() };
    assert!(marlin.check().unwrap_err().contains("Marlin has no tool change"), "{:?}", marlin.check());
    let post = Post::from_setup(&Setup { machine: Some(marlin), ..Setup::default() }, 5.0);
    assert_eq!(post.tool_change, ToolChange::Pause);
    for d in Dialect::ALL.into_iter().filter(|d| *d != Dialect::Marlin) {
        assert!(MachineSetup { dialect: d, tool_change: ToolChange::M6, ..MachineSetup::default() }.check().is_ok(), "{d:?}");
    }
}

#[test]
fn g_code_units_follow_the_job_s_until_a_machine_setup_is_saved() {
    use carvepath_engine::setup::{JobSetup, JobUnits, MachineSetup, Post, Setup, Units};
    let inch_job = Some(JobSetup { units: JobUnits::In, ..JobSetup::default() });
    let unsaved = Setup { job: inch_job, ..Setup::default() };
    assert_eq!(unsaved.machine_or_default().units, Units::Inch);
    assert_eq!(Post::from_setup(&unsaved, 5.0).units, Units::Inch);
    // A saved Machine Setup keeps its own choice.
    let saved = Setup { job: inch_job, machine: Some(MachineSetup { units: Units::Mm, ..MachineSetup::default() }), ..Setup::default() };
    assert_eq!(Post::from_setup(&saved, 5.0).units, Units::Mm);
    // No setup at all: mm, as always.
    assert_eq!(Post::from_setup(&Setup::default(), 5.0).units, Units::Mm);
}

#[test]
fn the_cut_through_allowance_refuses_only_deeper_cuts() {
    let j = JobSetup { width: 120.0, height: 120.0, thickness: 9.0, ..JobSetup::default() };
    assert_eq!(j.cut_through_allowance(), 1.0);
    let cut = setup::Reach::of(&op("Cut", &[[46.8, 46.8, -18.5], [153.2, 153.2, -18.5]]));
    let e = setup::check_cut_through([&cut], &j).unwrap_err();
    assert!(e.starts_with("Cut cuts 9.50 mm into the bed"), "{e}");
    assert!(e.contains("Nothing was written"), "{e}");
    assert!(setup::check_cut_through([&cut], &JobSetup { cut_through: Some(10.0), ..j }).is_ok());
    let through = setup::Reach::of(&op("Through", &[[50.0, 50.0, -9.5]]));
    assert!(setup::check_cut_through([&through], &j).is_ok());
    // The panel's words, and the program's comments unchanged.
    assert_eq!(cut.brief(&j), vec!["cuts 9.50 mm into the bed, past the 1.00 mm allowance: export refuses it", "goes outside the material"]);
    assert_eq!(through.brief(&j), vec!["cuts 0.50 mm into the bed"]);
    assert_eq!(
        cut.notes(&j),
        vec![
            "Cut cuts 9.50 mm into the bed (the material is 9.00 mm thick)",
            "Cut goes outside the material (it spans X 46.8 to 153.2, Y 46.8 to 153.2 in the design)"
        ]
    );
    // A laser marks the surface.
    let mut beam = op("Beam", &[[1.0, 1.0, -20.0]]);
    beam.tool.kind = carvepath_engine::ops::ToolKind::Laser;
    assert!(setup::check_cut_through([&setup::Reach::of(&beam)], &j).is_ok());
    // Inches: 0.04 in by default.
    let inch = JobSetup { units: setup::JobUnits::In, ..j };
    assert!((inch.cut_through_allowance() - 1.016).abs() < 1e-12);
    // A negative allowance is refused.
    assert!(JobSetup { cut_through: Some(-1.0), ..j }.check().is_err());
}

#[test]
fn designs_from_before_the_allowance_read_as_the_default_and_save_unchanged() {
    let old = serde_json::json!({ "width": 300.0, "height": 200.0, "thickness": 18.0 });
    let j: JobSetup = serde_json::from_value(old).unwrap();
    assert_eq!(j.cut_through, None);
    assert_eq!(j.cut_through_allowance(), 1.0);
    assert!(serde_json::to_value(j).unwrap().get("cut_through").is_none());
    let set = JobSetup { cut_through: Some(2.5), ..j };
    let back: JobSetup = serde_json::from_value(serde_json::to_value(set).unwrap()).unwrap();
    assert_eq!(back.cut_through, Some(2.5));
}
