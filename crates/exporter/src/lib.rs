//! SolidCraft exporter: "Export G-code", into a folder or a .zip.
//! Writes the design's Carvepath toolpaths, recomputed from their sketches and models as they are
//! now, as GRBL-style G-code in the machine's coordinates (from the Job and Machine Setup): a file
//! per toolpath, per run of a tool, or one for the whole job, each named after its toolpaths.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "carvepath-exporter", path: "../../wit" });

use carvepath_engine::job::{Blank, Job, Kind};
use carvepath_engine::ops::{Operation, ToolKind, Wrapped, wrapped_tool_keys};
use carvepath_engine::setup::{Dialect, JobSetup, Setup, Side};
use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use serde_json::{Value, json};

struct Exporter;

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.into() })
}

/// A host error as a sentence for the user (its Debug form is for logs). The plugin has the same
/// function over its own generated `PluginError`.
fn error_text(e: &PluginError) -> String {
    match e {
        PluginError::CommandFailed(f) => format!("{} failed: {}", f.command, f.reason),
        PluginError::InvalidInput(f) | PluginError::InvalidManifest(f) => format!("{}: {}", f.field, f.reason),
        PluginError::PermissionDenied(s) | PluginError::LimitExceeded(s) | PluginError::Trap(s) | PluginError::Unsupported(s) => s.clone(),
        PluginError::Cancelled => "cancelled".into(),
    }
}

fn run(cmd: &str, params: Value) -> Result<Value, PluginError> {
    let reply = commands::run(cmd, &params.to_string())?;
    serde_json::from_str(&reply)
        .map_err(|e| PluginError::CommandFailed(CommandFailure { command: cmd.into(), reason: format!("reply is not JSON: {e}") }))
}

/// What the design keeps for export: its toolpaths, its metadata (where kept height maps and
/// images live, across several keys) and its setup.
struct Stored {
    job: Job,
    meta: Value,
    setup: Setup,
    /// The design's name, for a whole job's file.
    design: String,
}

/// The design's toolpath list, if it has one with entries.
fn stored_job() -> Result<Option<Stored>, PluginError> {
    // Exporters may only read the design: document.inspect carries its metadata.
    let mut doc = run("document.inspect", json!({ "timeline": false, "bodies": false }))?;
    let (mut job, setup) =
        Job::from_metadata(&doc["metadata"]).map_err(|e| bad("toolpaths", format!("the design's toolpath list can't be read: {e}")))?;
    // A toolpath whose drawing was deleted is deleted.
    job.drop_undrawn(&carvepath_engine::job::sketch_names(&doc));
    let meta = doc["metadata"].take();
    let design = doc["name"].as_str().unwrap_or_default().to_string();
    Ok((!job.toolpaths.is_empty()).then_some(Stored { job, meta, setup, design }))
}

/// Operations, each with the side it cuts and its toolpath's name (for a two-blank inlay's, the
/// toolpath's name and its blank's: "Inlay 1 - plug blank").
type SideOps = Vec<(Operation, Side, String)>;

/// What a two-blank inlay's operations carry into their files: which blank each cuts, by the name
/// it is filed under, and the notes for each blank's files.
#[derive(Default)]
struct Pairs {
    /// Filed name → (blank, the notes for that blank's files).
    blanks: std::collections::HashMap<String, (Blank, Vec<String>)>,
    /// Which operations (by index in the job's operations) a pair cuts from its plug blank, from
    /// the toolpath's definition rather than the name it is filed under, which another toolpath
    /// could share.
    plug_ops: std::collections::HashSet<usize>,
}

impl Pairs {
    fn blank(&self, filed: &str) -> Option<Blank> {
        self.blanks.get(filed).map(|b| b.0)
    }
}

/// The name a two-blank inlay's operation is filed under.
fn filed_name(toolpath: &str, blank: Blank) -> String {
    match blank {
        Blank::Pocket => format!("{toolpath} - pocket blank"),
        Blank::Plug => format!("{toolpath} - plug blank"),
    }
}

/// Check the actual selected spindle tools for the MASSO post. T0 and T101+ are reserved for
/// other devices; an inlay's (or a V-carve's) V-bit and clearing end mill are different physical
/// tools. A V-carve is checked only with a numbered clearing tool, so older ones export as before.
fn inlay_tool_numbers(def: &carvepath_engine::job::ToolpathDef, setup: &Setup) -> Result<(), PluginError> {
    let (v_tool, clear_tool) = match &def.kind {
        Kind::Inlay { v_tool, clear_tool, .. } => (v_tool, clear_tool),
        Kind::Vcarve { v_tool, clear_tool, .. } if clear_tool.as_ref().is_some_and(|t| t.number.is_some()) => (v_tool, clear_tool),
        _ => return Ok(()),
    };
    if setup.machine_or_default().dialect != Dialect::Masso {
        return Ok(());
    }
    for (role, tool) in std::iter::once(("V-bit", v_tool)).chain(clear_tool.iter().map(|t| ("clearing end mill", t))) {
        if let Some(n) = tool.number
            && !(1..=100).contains(&n)
        {
            return Err(bad(
                "toolpaths",
                format!("{}: the selected {role} {} is T{n}; MASSO main-spindle cutters must use T1 through T100", def.name, tool.name()),
            ));
        }
    }
    if let Some(ct) = clear_tool
        && ct.number.is_some()
        && ct.number == v_tool.number
    {
        return Err(bad(
            "toolpaths",
            format!(
                "{}: the clearing end mill {} and V-bit {} are different cutters assigned the same T{}; give them different tool numbers",
                def.name,
                ct.name(),
                v_tool.name(),
                ct.number.unwrap_or_default()
            ),
        ));
    }
    Ok(())
}

/// The cutter's horizontal contact radius at this depth below the blank's surface. A V-bit's
/// cone only contacts the stock as far from its axis as the cut depth allows.
fn inlay_contact_radius(op: &Operation, depth: f64) -> f64 {
    if op.tool.kind == ToolKind::VBit {
        let cone = op.tool.tip_diameter / 2.0 + depth.max(0.0) * op.tool.tan_half();
        if op.tool.diameter > 0.0 { cone.min(op.tool.radius()) } else { cone }
    } else {
        op.tool.radius()
    }
}

/// Refuse an inlay if any cutting move's swept cutter reaches outside its declared blank. Do
/// this in machine XY, after the side flip and datum transform, so an offset datum changes only
/// the coordinates, never the answer. On a V-bit ramp, the cone can reach its full radius
/// between endpoints; check that transition as well as the endpoints.
fn inlay_within_stock(op: &Operation, job: &JobSetup, side: Side) -> Result<(), PluginError> {
    let origin = job.origin();
    let corners = [[job.x, job.y], [job.x + job.width, job.y + job.height]];
    let stock = corners.map(|q| {
        let q = if side == Side::Two { job.flipped(q) } else { q };
        [q[0] - origin[0], q[1] - origin[1]]
    });
    let lo = [stock[0][0].min(stock[1][0]), stock[0][1].min(stock[1][1])];
    let hi = [stock[0][0].max(stock[1][0]), stock[0][1].max(stock[1][1])];
    let check = |point: [f64; 3]| -> Result<(), PluginError> {
        if point[2] > 0.0 {
            return Ok(());
        }
        let q = if side == Side::Two { job.flipped([point[0], point[1]]) } else { [point[0], point[1]] };
        let q = [q[0] - origin[0], q[1] - origin[1]];
        let r = inlay_contact_radius(op, -point[2]);
        if (0..2).any(|i| q[i] - r < lo[i] - 1e-6 || q[i] + r > hi[i] + 1e-6) {
            return Err(bad(
                "toolpaths",
                format!(
                    "{}: the {} cutter sweep at X{:.3} Y{:.3} (radius {:.3} mm) exceeds the declared {:.3} × {:.3} mm blank; reduce the inlay margin, move the design, or use larger stock",
                    op.name,
                    op.tool.name(),
                    q[0],
                    q[1],
                    r,
                    job.width,
                    job.height
                ),
            ));
        }
        Ok(())
    };
    for pass in &op.passes {
        for (i, m) in pass.moves.iter().enumerate().filter(|(_, m)| !m.rapid) {
            check(m.to)?;
            let Some(prev) = i.checked_sub(1).and_then(|i| pass.moves.get(i)) else { continue };
            let dz = m.to[2] - prev.to[2];
            if dz.abs() < 1e-12 {
                continue;
            }
            let at_z = |z: f64| {
                let t = (z - prev.to[2]) / dz;
                if (0.0..1.0).contains(&t) { check(std::array::from_fn(|i| prev.to[i] + t * (m.to[i] - prev.to[i]))) } else { Ok(()) }
            };
            at_z(0.0)?;
            if op.tool.kind == ToolKind::VBit && op.tool.diameter > op.tool.tip_diameter && op.tool.tan_half() > 0.0 {
                at_z(-(op.tool.diameter - op.tool.tip_diameter) / (2.0 * op.tool.tan_half()))?;
            }
        }
    }
    Ok(())
}

/// A wrapped engraving is deliberately narrower than planar Quick Engrave. Inspect the selected
/// sketch before rebuilding: the planner also follows closed paths, and silently ignores curve
/// types it cannot flatten. Neither behavior is safe to turn into rotary motion here.
fn wrapped_engrave_sketch(def: &carvepath_engine::job::ToolpathDef) -> Result<(), PluginError> {
    let inspected = run("sketch.inspect", json!({ "sketch": def.sketch }))?;
    let sketch = carvepath_engine::parse_sketch(&inspected.to_string()).map_err(|e| bad("toolpaths", e.0))?;
    wrapped_engrave_geometry(def, &sketch)
}

fn wrapped_engrave_geometry(def: &carvepath_engine::job::ToolpathDef, sketch: &carvepath_engine::Sketch) -> Result<(), PluginError> {
    let selected = def.picked(sketch).map_err(|e| bad("toolpaths", e.0))?;
    if !selected.profiles.is_empty() {
        return Err(bad("toolpaths", format!("{}: wrapped Quick Engrave needs only open curves, without closed profiles", def.name)));
    }
    let curves: Vec<_> = selected.curves.iter().filter(|c| !c.construction).collect();
    if curves.is_empty() || curves.iter().any(|c| !matches!(c.kind.as_str(), "line" | "arc" | "conic")) {
        return Err(bad("toolpaths", format!("{}: wrapped Quick Engrave needs supported open lines or arcs", def.name)));
    }
    let paths = carvepath_engine::sketch_paths(&selected, 0.15).map_err(|e| bad("toolpaths", e.0))?;
    if paths.is_empty() || paths.iter().any(|p| p.closed || p.points.len() < 2) {
        return Err(bad("toolpaths", format!("{}: wrapped Quick Engrave needs only open paths", def.name)));
    }
    Ok(())
}

fn wrapped_engrave_settings(def: &carvepath_engine::job::ToolpathDef) -> Result<(), PluginError> {
    let Kind::QuickEngrave(p) = &def.kind else { return Ok(()) };
    if p.fill != carvepath_engine::ops::Fill::None
        || p.tool.kind != ToolKind::EndMill
        || !p.depth.is_finite()
        || p.depth <= 0.0
        || p.depth > p.tool.pass_depth
    {
        return Err(bad(
            "toolpaths",
            format!("{}: wrapped Quick Engrave needs Fill: none, a flat end mill and a positive depth within one tool pass", def.name),
        ));
    }
    Ok(())
}

/// The chosen toolpaths' operations in cutting order, recomputed from the sketches and models as
/// they are now, each with the side it cuts and its toolpath's name, turned to the machine's
/// axes; and the toolpath names asked for.
fn job_ops(st: &Stored, options: &Value) -> Result<(SideOps, Pairs), PluginError> {
    let Stored { job, meta, setup, .. } = st;
    let wanted: Vec<String> = options
        .get("toolpaths")
        .and_then(Value::as_str)
        .map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
        .unwrap_or_default();
    for w in &wanted {
        if !job.toolpaths.iter().any(|t| &t.name == w) {
            let names: Vec<&str> = job.toolpaths.iter().map(|t| t.name.as_str()).collect();
            return Err(bad("toolpaths", format!("no toolpath called '{w}' (the design has: {})", names.join(", "))));
        }
    }
    // Each inlay part's shapes as they are now, a sketch read once.
    let mut sketches: std::collections::HashMap<String, Option<carvepath_engine::Sketch>> = Default::default();
    let shapes = |def: &carvepath_engine::job::ToolpathDef| {
        if !matches!(def.kind, Kind::Inlay { .. }) {
            return None;
        }
        let sketch = sketches.entry(def.sketch.clone()).or_insert_with(|| {
            run("sketch.inspect", json!({ "sketch": def.sketch })).ok().and_then(|s| carvepath_engine::parse_sketch(&s.to_string()).ok())
        });
        def.shapes(sketch.as_ref()?)
    };
    carvepath_engine::job::inlay_pairs_match(&job.toolpaths, shapes).map_err(|e| bad("toolpaths", e.0))?;
    let mut seen = std::collections::HashMap::new();
    // Operations with the side they cut: from the sketch's facing (up: side 1, down: side 2).
    blank_names_unshared(job.toolpaths.iter().filter(|t| wanted.is_empty() || wanted.contains(&t.name)))?;
    let mut ops: SideOps = Vec::new();
    let mut pairs = Pairs::default();
    let mut models = carvepath_engine::job::Models::new();
    let double = setup.job.is_some_and(|j| j.double_sided());
    for def in job.toolpaths.iter().filter(|t| wanted.is_empty() || wanted.contains(&t.name)) {
        if setup.machine.is_some_and(|m| m.wrap_diameter.is_some()) && matches!(def.kind, Kind::QuickEngrave(_)) {
            wrapped_engrave_settings(def)?;
            wrapped_engrave_sketch(def)?;
        }
        // Checked as the job will cut them: a clearing tool's number is its number on this machine.
        let resolved = carvepath_engine::job::with_job_feeds(def, meta, setup).map_err(|e| bad("toolpaths", e.0))?;
        inlay_tool_numbers(&resolved, setup)?;
        // Picks saved by an earlier build no longer say what to cut once their sketch changed.
        carvepath_engine::job::check_legacy_picks(job, def, setup, &mut seen, |cmd, params| {
            run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {}", error_text(&e))))
        })
        .map_err(|e| bad("toolpaths", e.0))?;
        let (o, side) = carvepath_engine::job::rebuild(def, meta, setup, &mut models, |cmd, params| {
            run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {}", error_text(&e))))
        })
        .map_err(|e| bad("toolpaths", e.0))?;
        if matches!(def.kind, Kind::Inlay { .. })
            && let Some(job) = &setup.job
        {
            for op in &o {
                inlay_within_stock(op, job, side)?;
            }
        }
        if let Some(notes) = carvepath_engine::job::inlay_notes(def, &o) {
            pair_setup_ok(&def.name, setup, double)?;
            pairs.blanks.insert(filed_name(&def.name, Blank::Pocket), (Blank::Pocket, notes.pocket));
            pairs.blanks.insert(filed_name(&def.name, Blank::Plug), (Blank::Plug, notes.plug));
        }
        if let (carvepath_engine::job::Kind::Inlay { .. }, Some(j)) = (&def.kind, &setup.job) {
            // An inlay through the job's material can't seat: refuse it, not only warn. (A pair's
            // plug blank is its own, as thick as its files say.)
            let through = o.iter().filter(|op| carvepath_engine::job::inlay_blank(def, op) != Some(Blank::Plug));
            if let Some(op) = through.into_iter().find(|op| op.deepest() > j.thickness + 1e-6) {
                return Err(bad(
                    "toolpaths",
                    format!(
                        "{} cuts {:.2} mm deep, through the {:.2} mm material: use thicker material or less depth",
                        op.name,
                        op.deepest(),
                        j.thickness
                    ),
                ));
            }
        }
        for op in o {
            let blank = carvepath_engine::job::inlay_blank(def, &op);
            let filed = match blank {
                Some(blank) => filed_name(&def.name, blank),
                None => def.name.clone(),
            };
            if blank == Some(Blank::Plug) {
                pairs.plug_ops.insert(ops.len());
            }
            ops.push((op, side, filed));
        }
    }
    if setup.job.is_some()
        && !double
        && let Some((_, _, name)) = ops.iter().find(|(_, s, _)| *s == Side::Two)
    {
        return Err(bad(
            "toolpaths",
            format!("{name} is on the underside of the material (its sketch faces down); set the Job Setup's job type to double sided to cut it"),
        ));
    }
    Ok((ops, pairs))
}

/// A two-blank inlay's operations are filed under "<name> - pocket blank" and "<name> - plug
/// blank", which pick their files and their exemption from the job's material. Refuse an export
/// with another toolpath of either name: its moves would join that blank's files.
fn blank_names_unshared<'a>(defs: impl Iterator<Item = &'a carvepath_engine::job::ToolpathDef> + Clone) -> Result<(), PluginError> {
    let pairs = defs.clone().filter(|d| matches!(d.kind, Kind::Inlay { part: carvepath_engine::job::InlayPart::Pair, .. }));
    for pair in pairs {
        for blank in [Blank::Pocket, Blank::Plug] {
            let filed = filed_name(&pair.name, blank);
            if defs.clone().any(|d| d.name == filed) {
                return Err(bad(
                    "toolpaths",
                    format!(
                        "{filed} is the name of {}'s files for its {} blank: rename that toolpath, then export",
                        pair.name,
                        if blank == Blank::Plug { "plug" } else { "pocket" }
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// A two-blank inlay's files are set up on each blank's own top, in a single-sided job: refuse
/// what would make either file ambiguous.
fn pair_setup_ok(name: &str, setup: &Setup, double: bool) -> Result<(), PluginError> {
    if double {
        return Err(bad("toolpaths", format!("{name} cuts a pocket and a plug on two blanks: export it from a single-sided job")));
    }
    if setup.job.is_some_and(|j| j.z_zero != carvepath_engine::setup::ZZero::Surface) {
        return Err(bad(
            "toolpaths",
            format!(
                "{name} cuts its plug from a second blank whose thickness the Job Setup doesn't give: set the Job Setup's Z zero to the \
                 material surface, and zero Z on the top of each blank"
            ),
        ));
    }
    Ok(())
}

/// One side's operations in the machine's coordinates (from the Job Setup), each with its
/// toolpath's name, and the warnings against the tools and the material. A single-sided job's
/// side is all of them.
fn side_ops(all: &[(Operation, Side, String)], side: Side, setup: &Setup) -> (Vec<Operation>, Vec<String>, Vec<String>) {
    let double = setup.job.is_some_and(|j| j.double_sided());
    let mine: Vec<&(Operation, Side, String)> = all.iter().filter(|(_, s, _)| !double || *s == side).collect();
    let names: Vec<String> = mine.iter().map(|(_, _, n)| n.clone()).collect();
    let mut ops: Vec<Operation> = mine.into_iter().map(|(o, _, _)| o.clone()).collect();
    let mut warnings = carvepath_engine::setup::check_tools(&ops);
    if let Some(j) = &setup.job {
        warnings.extend(carvepath_engine::setup::check_against(&ops, j));
        carvepath_engine::setup::place_side(&mut ops, j, side);
    }
    (ops, names, warnings)
}

/// A cut deeper into the bed than the Job Setup's Cut-through allowance stops the export: a
/// comment in the file is easy to miss. Each side's operations are measured from their own face;
/// a two-blank inlay's plug is cut from a blank of its own, not the job's material.
fn cut_through_ok(all: &[(Operation, Side, String)], pairs: &Pairs, job: &JobSetup) -> Result<(), PluginError> {
    let reaches: Vec<_> =
        all.iter().enumerate().filter(|(i, _)| !pairs.plug_ops.contains(i)).map(|(_, (o, _, _))| carvepath_engine::setup::Reach::of(o)).collect();
    carvepath_engine::setup::check_cut_through(&reaches, job).map_err(|e| bad("job", e))
}

/// A G-code program: the notes (warnings already marked as such) as comments, then the operations.
fn program(ops: &[Operation], notes: &[String], title: &str, setup: &Setup, side: Side, only: Option<&str>) -> String {
    // Without a Machine Setup: 5 mm clearance, as a new Machine Setup starts with.
    let safe_z = carvepath_engine::setup::MachineSetup::default().safe_z;
    let post = carvepath_engine::setup::Post::for_side(setup, safe_z, side);
    let mut notes: Vec<String> = notes.to_vec();
    // A file holds one machine's operations (`file_plan` keeps them apart): a laser's go to the
    // laser writer.
    if !ops.is_empty() && ops.iter().all(Operation::is_laser) {
        if let Some(job) = &setup.job {
            notes.push(material_note(job));
        }
        return carvepath_engine::laser::laser_gcode(ops, title, &setup.laser_or_default(), &notes);
    }
    carvepath_engine::ops::job_gcode_notes(ops, title, &post, only, &notes)
}

/// Where the material lies in the program's coordinates, for a sender to show the job on it
/// (Carvepath Laser reads it). Turning the material over mirrors it across its own middle, so
/// side 2's is the same.
fn material_note(job: &carvepath_engine::setup::JobSetup) -> String {
    let [x0, y0] = job.origin();
    let (x, y) = (job.x - x0, job.y - y0);
    format!("Material: X {:.3} to {:.3}, Y {:.3} to {:.3} mm", x, x + job.width, y, y + job.height)
}

/// A Job Setup, set and sound: without one there is no X0 Y0 on the material, and the program
/// would run in the design's own coordinates (a part drawn round the origin goes off the bed).
fn require_job(setup: &Setup) -> Result<(), PluginError> {
    let Some(job) = &setup.job else {
        return Err(bad("job", "this design has no Job Setup: set the material's size and where X0 Y0 is (Setup › Job Setup), then export"));
    };
    job.check().map_err(|e| bad("job", format!("the Job Setup isn't valid ({e}): fix it in Setup › Job Setup, then export")))
}

/// Laser toolpaths must stay on the material: refuse any whose cut runs past the Job Setup's
/// edges (in the design's coordinates). The beam's centre may sit half a kerf outside, as an
/// outside cut along the very edge does.
fn lasers_within<'a>(ops: impl IntoIterator<Item = (&'a Operation, &'a str)>, job: &carvepath_engine::setup::JobSetup) -> Result<(), PluginError> {
    let mut out = Vec::new();
    for (o, name) in ops {
        if !o.is_laser() {
            continue;
        }
        let tol = o.tool.diameter / 2.0 + 1e-3;
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for m in o.passes.iter().flat_map(|p| &p.moves).filter(|m| !m.rapid) {
            for i in 0..2 {
                lo[i] = lo[i].min(m.to[i]);
                hi[i] = hi[i].max(m.to[i]);
            }
        }
        if lo[0] > hi[0] {
            continue;
        }
        if lo[0] < job.x - tol || lo[1] < job.y - tol || hi[0] > job.x + job.width + tol || hi[1] > job.y + job.height + tol {
            out.push(format!(
                "{name} runs X {:.1} to {:.1}, Y {:.1} to {:.1}; the material is X {:.1} to {:.1}, Y {:.1} to {:.1}",
                lo[0],
                hi[0],
                lo[1],
                hi[1],
                job.x,
                job.x + job.width,
                job.y,
                job.y + job.height
            ));
        }
    }
    if out.is_empty() {
        return Ok(());
    }
    Err(bad(
        "job",
        format!("a laser toolpath runs off the material ({}). Move the material or make it bigger in Setup › Job Setup, then export", out.join("; ")),
    ))
}

/// A laser program's file extension.
const LASER_EXTENSION: &str = "gcode";

/// How an export splits the toolpaths into files.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Split {
    /// A file for each toolpath, named after it.
    Toolpath,
    /// A file for each run of one tool in cutting order, named after the toolpaths in it.
    Tool,
    /// One file for the whole job (pausing at each tool change), named as the export says.
    Job,
}

fn split_of(options: &Value) -> Result<Split, PluginError> {
    match options.get("files").and_then(Value::as_str).map(str::trim).unwrap_or("toolpath") {
        "toolpath" | "" => Ok(Split::Toolpath),
        "tool" => Ok(Split::Tool),
        "job" => Ok(Split::Job),
        other => Err(bad("files", format!("unknown choice {other}: toolpath, tool or job"))),
    }
}

/// One side's files: each file's name, what it holds (its toolpaths' names, or the job's) and the
/// operations in it, by index. `ops` holds each
/// operation's toolpath and tool, in cutting order. Names sort in running order when `numbered`
/// (and a side has more than one file), start "side 2 - " on a double-sided job's second side,
/// and repeat only with " (2)" after them (a toolpath can use two tools). They end in `.extension`,
/// the controller's, or [`LASER_EXTENSION`] for a laser's. Laser operations (the third of each
/// op) never share a file with router ones, whatever the split: the whole job becomes a file for
/// each run of one machine, the laser's named "<job> laser".
#[cfg(test)]
fn file_plan(
    ops: &[(&str, String, bool)],
    split: Split,
    job_name: &str,
    numbered: bool,
    side: Option<Side>,
    extension: &str,
) -> Vec<(String, String, Vec<usize>)> {
    file_plan_blanks(ops, &[], split, job_name, numbered, side, extension)
}

/// [`file_plan`], with the plug blank's operations (`plug[i]`, a two-blank inlay's) never in a
/// file with any other blank's, whatever the split: the whole job becomes a file for each run of
/// one blank, "<job> - plug blank" and "<job> - pocket blank".
fn file_plan_blanks(
    ops: &[(&str, String, bool)],
    plug: &[bool],
    split: Split,
    job_name: &str,
    numbered: bool,
    side: Option<Side>,
    extension: &str,
) -> Vec<(String, String, Vec<usize>)> {
    let on_plug = |i: usize| plug.get(i).copied().unwrap_or(false);
    let two_blanks = plug.iter().any(|p| *p);
    // Runs of operations that share a file, in cutting order.
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for (i, (toolpath, tool, laser)) in ops.iter().enumerate() {
        let same = |j: usize| {
            ops.get(j).is_some_and(|o| o.2 == *laser)
                && on_plug(j) == on_plug(i)
                && match split {
                    Split::Toolpath => ops.get(j).is_some_and(|o| o.0 == *toolpath),
                    Split::Tool => ops.get(j).is_some_and(|o| o.1 == *tool),
                    Split::Job => true,
                }
        };
        match runs.last_mut() {
            Some(r) if r.last().is_some_and(|&j| same(j)) => r.push(i),
            _ => runs.push(vec![i]),
        }
    }
    let width = runs.len().to_string().len();
    let numbered = numbered && runs.len() > 1;
    let prefix = match side {
        Some(Side::Two) => "side 2 - ",
        Some(Side::One) => "side 1 - ",
        None => "",
    };
    let mut taken: Vec<String> = Vec::new();
    let mut files = Vec::new();
    for (k, run) in runs.into_iter().enumerate() {
        let laser = run.first().and_then(|&i| ops.get(i)).is_some_and(|o| o.2);
        let plug_run = run.first().is_some_and(|&i| on_plug(i));
        let base = match split {
            Split::Job if laser => format!("{job_name} laser"),
            Split::Job if plug_run => format!("{job_name} - plug blank"),
            Split::Job if two_blanks => format!("{job_name} - pocket blank"),
            Split::Job => job_name.to_string(),
            _ => {
                let mut names: Vec<&str> = Vec::new();
                for &i in &run {
                    if let Some((n, _, _)) = ops.get(i)
                        && !names.contains(n)
                    {
                        names.push(n);
                    }
                }
                names.join(" + ")
            }
        };
        let number = if numbered { format!("{:0width$} ", k + 1) } else { String::new() };
        let stem = format!("{prefix}{number}{}", file_safe(&base));
        let extension = if laser { LASER_EXTENSION } else { extension };
        let mut name = format!("{stem}.{extension}");
        let mut again = 2;
        while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            name = format!("{stem} ({again}).{extension}");
            again += 1;
        }
        taken.push(name.clone());
        files.push((name, base, run));
    }
    files
}

/// What a toolpath is as a wrapped toolpath, if it can be one.
fn wrapped_kind(kind: &Kind) -> Option<Wrapped> {
    match kind {
        Kind::Profile(_) => Some(Wrapped::Profile),
        Kind::Pocket(_) => Some(Wrapped::Pocket),
        Kind::QuickEngrave(_) => Some(Wrapped::QuickEngrave),
        _ => None,
    }
}

/// The design's toolpaths as G-code files, a set for each side of a double-sided job. Returned as
/// (name, text) pairs.
fn export_files(st: &Stored, options: &Value) -> Result<Vec<(String, String)>, PluginError> {
    let setup = &st.setup;
    require_job(setup)?;
    // Rounding owns the whole stock and has a clearance measured from its original corners.
    // It cannot be sent through the cylinder-surface writer or combined with another cut.
    if st.job.toolpaths.iter().any(|t| matches!(t.kind, Kind::Rounding(_))) {
        let [def] = st.job.toolpaths.as_slice() else {
            return Err(bad("toolpaths", "rounding must be the only operation on its square blank"));
        };
        if setup.machine.is_none_or(|m| m.wrap_diameter.is_none()) {
            return Err(bad("wrap_diameter", "rounding requires a supported rotary setup"));
        }
        if let Some(wanted) = options.get("toolpaths").and_then(Value::as_str)
            && !wanted.trim().is_empty()
            && wanted.trim() != def.name
        {
            return Err(bad("toolpaths", "rounding export must select the saved rounding operation"));
        }
        let _ = split_of(options)?;
        let title = format!("Carvepath: {}", def.name);
        let adjusted = carvepath_engine::job::with_job_feeds(def, &st.meta, setup).map_err(|e| bad("toolpaths", e.0))?;
        let Kind::Rounding(params) = adjusted.kind else {
            return Err(bad("toolpaths", "the saved operation is not square-stock rounding"));
        };
        let code = carvepath_engine::ops::rounding_program(&params, &title, setup).map_err(|e| bad("toolpaths", e))?;
        return Ok(vec![(format!("{}.nc", file_safe(&def.name)), code)]);
    }
    if st.job.toolpaths.iter().any(|t| matches!(t.kind, Kind::RotaryRelief(_))) {
        let [def] = st.job.toolpaths.as_slice() else {
            return Err(bad("toolpaths", "rotary relief must be the only operation on its pre-roughed blank"));
        };
        if let Some(wanted) = options.get("toolpaths").and_then(Value::as_str)
            && !wanted.trim().is_empty()
            && wanted.trim() != def.name
        {
            return Err(bad("toolpaths", "rotary relief export must select the saved finishing operation"));
        }
        let _ = split_of(options)?;
        let adjusted = carvepath_engine::job::with_job_feeds(def, &st.meta, setup).map_err(|e| bad("toolpaths", e.0))?;
        let Kind::RotaryRelief(params) = adjusted.kind else {
            return Err(bad("toolpaths", "saved operation is not rotary relief"));
        };
        let code =
            carvepath_engine::ops::rotary_relief_program(&params, &format!("Carvepath: {}", def.name), setup).map_err(|e| bad("toolpaths", e))?;
        return Ok(vec![(format!("{}.nc", file_safe(&def.name)), code)]);
    }
    let split = split_of(options)?;
    let numbered = options.get("numbered").and_then(Value::as_bool).unwrap_or(true);
    let job_name = options
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| if st.design.trim().is_empty() { "Carvepath job".into() } else { st.design.trim().to_string() });
    let wrapped = setup.machine.is_some_and(|m| m.wrap_diameter.is_some());
    // Check the entire wrapped design before rebuilding, including toolpaths excluded by the
    // filter. Profiles and Pockets may coexist; Quick Engrave is allowed only by itself.
    if wrapped {
        if let Some(t) = st.job.toolpaths.iter().find(|t| t.start_depth != 0.0) {
            return Err(bad(
                "toolpaths",
                format!("{}: a wrapped (rotary) job can't start a toolpath below the surface; set its start depth to 0", t.name),
            ));
        }
        if let Some(t) = st.job.toolpaths.iter().find(|t| matches!(t.kind, Kind::QuickEngrave(_))) {
            if st.job.toolpaths.len() != 1 {
                return Err(bad(
                    "toolpaths",
                    format!("a wrapped job may contain only Profiles and Pockets, or one open Quick Engrave alone; {} cannot be mixed", t.name),
                ));
            }
            wrapped_engrave_settings(t)?;
        } else if let Some(t) = st.job.toolpaths.iter().find(|t| wrapped_kind(&t.kind).is_none()) {
            return Err(bad("toolpaths", format!("a wrapped job may contain only Profiles and Pockets; {} is neither", t.name)));
        }
        // Every saved toolpath participates, including those hidden by Toolpaths filtering:
        // a reused T number with another shape or a label shared by different cutters is unsafe.
        let tools: Vec<_> = st.job.toolpaths.iter().map(|t| t.kind.tool()).collect();
        wrapped_tool_keys(&tools).map_err(|e| bad("toolpaths", e))?;
    }
    let (all, pairs) = job_ops(st, options)?;
    if wrapped && all.iter().any(|(_, side, _)| *side != Side::One) {
        return Err(bad("toolpaths", "wrap needs top-side operations"));
    }
    if let Some(job) = &setup.job {
        lasers_within(all.iter().map(|(o, _, n)| (o, n.as_str())), job)?;
        // A wrapped job has the cylinder's own limits.
        if !wrapped {
            cut_through_ok(&all, &pairs, job)?;
        }
    }
    let double = setup.job.is_some_and(|j| j.double_sided());
    let sides: &[Side] = if double { &[Side::One, Side::Two] } else { &[Side::One] };
    let extension = setup.machine.unwrap_or_default().dialect.syntax().extension;
    let mut files = Vec::new();
    // Which of them are laser programs.
    let mut laser_files: Vec<usize> = Vec::new();
    for &side in sides {
        let (ops, names, warnings) = side_ops(&all, side, setup);
        let tool_keys = if wrapped {
            let tools: Vec<_> = ops.iter().map(|o| &o.tool).collect();
            Some(wrapped_tool_keys(&tools).map_err(|e| bad("toolpaths", e))?)
        } else {
            None
        };
        let keyed: Vec<(&str, String, bool)> = ops
            .iter()
            .zip(&names)
            .enumerate()
            .map(|(i, (o, n))| {
                let group = tool_keys.as_ref().map_or_else(|| o.tool.name(), |keys| keys[i].group_key());
                (n.as_str(), group, o.is_laser())
            })
            .collect();
        let plug: Vec<bool> = names.iter().map(|n| pairs.blank(n) == Some(Blank::Plug)).collect();
        let plan = file_plan_blanks(&keyed, &plug, split, &job_name, numbered && split != Split::Job, double.then_some(side), extension);
        // A warning about one of an inlay blank's operations goes in every file of that blank;
        // the rest in the side's first file.
        let blank_of = |warning: &str| {
            ops.iter()
                .zip(&names)
                .filter(|(o, n)| pairs.blanks.contains_key(n.as_str()) && warning.starts_with(o.name.as_str()))
                .map(|(_, n)| n.as_str())
                .next()
        };
        let count = plan.len();
        for (k, (name, holds, run)) in plan.into_iter().enumerate() {
            let part: Vec<Operation> = run.iter().filter_map(|&i| ops.get(i).cloned()).collect();
            let mut title = format!("Carvepath: {holds}");
            if double {
                title.push_str(if side == Side::Two { ", side 2 (turned over)" } else { ", side 1" });
            }
            if count > 1 {
                title.push_str(&format!(", file {} of {count}", k + 1));
            }
            // The side's warnings go in its first file, after what each inlay blank in it needs.
            let mut w: Vec<String> = Vec::new();
            let mut seen: Vec<&str> = Vec::new();
            for &i in &run {
                let filed = names[i].as_str();
                if let Some((_, notes)) = pairs.blanks.get(filed).filter(|_| !seen.contains(&filed)) {
                    seen.push(filed);
                    w.extend(notes.iter().cloned());
                }
            }
            let here = |x: &&String| match blank_of(x) {
                Some(filed) => run.iter().any(|&i| names[i] == filed),
                None => k == 0,
            };
            w.extend(warnings.iter().filter(here).map(|x| format!("WARNING: {x}")));
            if part.first().is_some_and(Operation::is_laser) {
                laser_files.push(files.len());
            }
            let code = if wrapped {
                // What each operation's toolpath is: every toolpath passed the gate above.
                let kinds: Vec<Wrapped> = run
                    .iter()
                    .filter_map(|&i| names.get(i))
                    .filter_map(|n| st.job.toolpaths.iter().find(|t| &t.name == n).and_then(|t| wrapped_kind(&t.kind)))
                    .collect();
                carvepath_engine::ops::wrapped_program(&part, &title, setup, &kinds).map_err(|e| bad("wrap_diameter", e))?
            } else {
                program(&part, &w, &title, setup, side, None)
            };
            files.push((name, code));
        }
    }
    if files.is_empty() {
        return Err(bad("toolpaths", "nothing to write: no toolpaths cut any side"));
    }
    // The D1 Pro runs a file offline (from its card, or sent over Wi-Fi) only when it is called
    // tmp.gcode.
    if options.get("laser_tmp").and_then(Value::as_bool).unwrap_or(false) {
        match laser_files.as_slice() {
            [i] => files[*i].0 = "tmp.gcode".into(),
            [] => return Err(bad("laser_tmp", "no laser toolpath to name tmp.gcode")),
            _ => {
                return Err(bad(
                    "laser_tmp",
                    format!(
                        "{} laser files: tmp.gcode can name only one. Export one laser toolpath at a time (Toolpaths), or choose one file for the whole job",
                        laser_files.len()
                    ),
                ));
            }
        }
    }
    Ok(files)
}

/// A file name part: letters, digits, spaces and a few marks; anything else (such as the / in
/// "1/4 in") becomes a dash.
fn file_safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || " .,_-+()".contains(c) { c } else { '-' }).collect();
    let t = t.trim().trim_matches('.').trim().to_string();
    if t.is_empty() { "toolpath".into() } else { t.chars().take(120).collect() }
}

/// A zip archive of the files, stored without compression (G-code is small, and SolidCraft
/// accepts stored entries): each file's local header and bytes, then the central directory.
fn zip(files: &[(String, String)]) -> Result<Vec<u8>, PluginError> {
    let too_big = || bad("output", "the G-code files are too large for a zip archive");
    fn le16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    fn le32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    // 1 January 1980, 00:00: the earliest date a zip holds. Flag bit 11: names are UTF-8.
    let (time, date, utf8) = (0u16, (1u16 << 5) | 1, 1u16 << 11);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, text) in files {
        let data = text.as_bytes();
        let crc = crc32fast::hash(data);
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| too_big())?;
        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        le32(&mut out, 0x0403_4b50);
        for x in [20, utf8, 0, time, date] {
            le16(&mut out, x);
        }
        for x in [crc, size, size] {
            le32(&mut out, x);
        }
        le16(&mut out, name_len);
        le16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        le32(&mut central, 0x0201_4b50);
        for x in [20, 20, utf8, 0, time, date] {
            le16(&mut central, x);
        }
        for x in [crc, size, size] {
            le32(&mut central, x);
        }
        for x in [name_len, 0, 0, 0, 0] {
            le16(&mut central, x);
        }
        le32(&mut central, 0);
        le32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let count = u16::try_from(files.len()).map_err(|_| too_big())?;
    let cd_offset = u32::try_from(out.len()).map_err(|_| too_big())?;
    let cd_size = u32::try_from(central.len()).map_err(|_| too_big())?;
    out.extend_from_slice(&central);
    le32(&mut out, 0x0605_4b50);
    for x in [0, 0, count, count] {
        le16(&mut out, x);
    }
    le32(&mut out, cd_size);
    le32(&mut out, cd_offset);
    le16(&mut out, 0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_jobs_admit_profiles_pockets_or_one_open_engraving_and_reject_the_rest() {
        use carvepath_engine::job::ToolpathDef;
        use carvepath_engine::setup::{Dialect, JobSetup, MachineSetup};
        let machine = MachineSetup { dialect: Dialect::Masso, wrap_diameter: Some(50.8), return_home: false, ..Default::default() };
        let setup = Setup { job: Some(JobSetup::default()), machine: Some(machine), ..Default::default() };
        let def = |name: &str, kind: Kind| ToolpathDef {
            name: name.into(),
            sketch: "Test".into(),
            drawn: None,
            form: None,
            profiles: vec![],
            follow: None,
            picked_from: None,
            curves: vec![],
            start_depth: 0.0,
            kind,
        };
        let export = |defs: Vec<ToolpathDef>, options: Value| {
            let st = Stored { setup: setup.clone(), job: Job { toolpaths: defs, ..Job::default() }, meta: json!({}), design: String::new() };
            error_text(&export_files(&st, &options).unwrap_err())
        };
        const GATE: &str = "only Profiles and Pockets";
        // An unknown toolpath name fails only once the gate has passed, without any host calls.
        for kind in [Kind::Profile(Default::default()), Kind::Pocket(Default::default())] {
            assert!(export(vec![def("Only", kind)], json!({"toolpaths":"Missing"})).contains("no toolpath called 'Missing'"));
        }
        let several = vec![def("Pocket", Kind::Pocket(Default::default())), def("Profile", Kind::Profile(Default::default()))];
        assert!(export(several, json!({"toolpaths":"Missing"})).contains("no toolpath called 'Missing'"), "several wrapped toolpaths pass");
        for kind in [Kind::Drill(Default::default()), Kind::Fluting(Default::default())] {
            assert!(export(vec![def("Other", kind)], json!({})).contains(GATE));
        }
        // One unsupported toolpath refuses the whole design, even when only the others are chosen.
        let mixed = vec![def("Profile", Kind::Profile(Default::default())), def("Drill", Kind::Drill(Default::default()))];
        assert!(export(mixed.clone(), json!({})).contains("Drill is neither"));
        assert!(export(mixed, json!({"toolpaths":"Profile"})).contains(GATE), "a selection never hides an unsupported wrapped toolpath");
        assert!(export(vec![def("Other", Kind::QuickEngrave(Default::default()))], json!({})).contains("flat end mill"));
        let mut p = carvepath_engine::ops::EngraveParams::default();
        p.tool.kind = ToolKind::EndMill;
        assert!(export(vec![def("Only", Kind::QuickEngrave(p))], json!({"toolpaths":"Missing"})).contains("no toolpath called 'Missing'"));
        for selected in ["", "Profile", "Engrave"] {
            let mixed = vec![def("Profile", Kind::Profile(Default::default())), def("Engrave", Kind::QuickEngrave(Default::default()))];
            assert!(export(mixed, json!({"toolpaths": selected})).contains("Engrave cannot be mixed"));
        }
        // A start depth below the surface is refused around a cylinder, even when not chosen.
        for selected in ["", "Profile"] {
            let low = ToolpathDef { start_depth: 5.0, ..def("Low", Kind::Pocket(Default::default())) };
            let both = vec![def("Profile", Kind::Profile(Default::default())), low];
            assert!(export(both, json!({"toolpaths": selected})).contains("Low: a wrapped (rotary) job can't start a toolpath below the surface"));
        }
    }

    #[test]
    fn wrapped_engraving_requires_selected_open_supported_curves() {
        use carvepath_engine::job::ToolpathDef;
        let def = ToolpathDef {
            name: "Seam".into(),
            sketch: "Marks".into(),
            profiles: vec![],
            follow: None,
            picked_from: None,
            curves: vec![],
            drawn: None,
            form: None,
            start_depth: 0.0,
            kind: Kind::QuickEngrave(Default::default()),
        };
        let sketch = carvepath_engine::parse_sketch(
            &json!({
                "name":"Marks", "profiles":[], "curves":[
                    {"id":"line", "type":"line", "start_at":[40.0,122.0], "end_at":[40.0,128.0]},
                    {"id":"circle", "type":"circle", "center_at":[20.0,20.0], "radius":2.0}
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert!(error_text(&wrapped_engrave_geometry(&def, &sketch).unwrap_err()).contains("supported open"));
        let open = ToolpathDef { curves: vec!["line".into()], ..def.clone() };
        assert!(wrapped_engrave_geometry(&open, &sketch).is_ok());
        let missing = ToolpathDef { curves: vec!["removed".into()], ..def.clone() };
        assert!(wrapped_engrave_geometry(&missing, &sketch).is_err());
        let closed = carvepath_engine::parse_sketch(
            &json!({
                "name":"Marks", "profiles":[], "curves":[
                    {"id":"a", "type":"line", "start_at":[0,0], "end_at":[2,0]},
                    {"id":"b", "type":"line", "start_at":[2,0], "end_at":[2,2]},
                    {"id":"c", "type":"line", "start_at":[2,2], "end_at":[0,0]}
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert!(error_text(&wrapped_engrave_geometry(&def, &closed).unwrap_err()).contains("only open"));
    }

    #[test]
    fn a_cut_past_the_allowance_stops_the_export() {
        use carvepath_engine::ops::{Move, Pass, Tool};
        let op = |name: &str, z: f64| Operation {
            name: name.into(),
            tool: Tool { kind: ToolKind::EndMill, diameter: 6.0, ..Tool::default() },
            passes: vec![Pass { moves: vec![Move { to: [60.0, 60.0, z], rapid: false }] }],
            warnings: Vec::new(),
            dwell_s: 0.0,
        };
        let job = JobSetup { width: 120.0, height: 120.0, thickness: 9.0, ..JobSetup::default() };
        let all = vec![(op("Cut", -18.5), Side::One, "Cut".to_string()), (op("Pocket", -3.0), Side::One, "Pocket".to_string())];
        let e = error_text(&cut_through_ok(&all, &Pairs::default(), &job).unwrap_err());
        assert!(e.contains("Cut cuts 9.50 mm into the bed") && !e.contains("Pocket"), "{e}");
        // Within the allowance: exported, with the program's comment.
        assert!(cut_through_ok(&all, &Pairs::default(), &JobSetup { cut_through: Some(10.0), ..job }).is_ok());
        let through = vec![(op("Cut", -9.5), Side::One, "Cut".to_string())];
        assert!(cut_through_ok(&through, &Pairs::default(), &job).is_ok());
        // A side-2 cut against its own face, the same as side 1's.
        let under = vec![(op("Under", -10.5), Side::Two, "Under".to_string())];
        assert!(error_text(&cut_through_ok(&under, &Pairs::default(), &job).unwrap_err()).contains("Under cuts 1.50 mm"));
        // An inch job: its default is 0.04 in, and the message is in inches.
        let inch = JobSetup { units: carvepath_engine::setup::JobUnits::In, thickness: 12.7, ..job };
        let shallow = vec![(op("Cut", -13.7), Side::One, "Cut".to_string())];
        assert!(cut_through_ok(&shallow, &Pairs::default(), &inch).is_ok(), "1.0 mm is inside 0.04 in");
        let deep = vec![(op("Cut", -13.8), Side::One, "Cut".to_string())];
        assert!(error_text(&cut_through_ok(&deep, &Pairs::default(), &inch).unwrap_err()).contains("Cut cuts 0.043 in into the bed"));
        // A two-blank inlay's plug is cut from its own blank: known from its definition, not from
        // the name it is filed under, which a profile can share.
        let mut pairs = Pairs::default();
        pairs.blanks.insert("Inlay - plug blank".into(), (Blank::Plug, Vec::new()));
        pairs.plug_ops.insert(0);
        let plug = vec![
            (op("Inlay - plug", -12.0), Side::One, "Inlay - plug blank".to_string()),
            (op("Inlay - plug blank", -12.0), Side::One, "Inlay - plug blank".to_string()),
        ];
        assert!(cut_through_ok(&plug[..1], &pairs, &job).is_ok());
        let e = error_text(&cut_through_ok(&plug, &pairs, &job).unwrap_err());
        assert!(e.contains("Inlay - plug blank cuts 3.00 mm") && !e.contains("Inlay - plug cuts"), "{e}");
    }

    #[test]
    fn export_needs_a_valid_job_setup() {
        assert!(require_job(&Setup::default()).is_err(), "no Job Setup");
        let job = carvepath_engine::setup::JobSetup::default();
        assert!(require_job(&Setup { job: Some(job), ..Setup::default() }).is_ok());
        let flat = carvepath_engine::setup::JobSetup { thickness: 0.0, ..job };
        assert!(require_job(&Setup { job: Some(flat), ..Setup::default() }).is_err(), "no thickness");
    }

    #[test]
    fn a_laser_file_says_where_the_material_is() {
        use carvepath_engine::ops::{Move, Pass, Tool, ToolKind};
        use carvepath_engine::setup::{Datum, JobSetup};
        // Drawn round the design's origin, X0 Y0 at the material's lower left: 0 to 100.
        let job = JobSetup { x: -50.0, y: -50.0, width: 100.0, height: 80.0, thickness: 3.0, ..JobSetup::default() };
        assert_eq!(material_note(&job), "Material: X 0.000 to 100.000, Y 0.000 to 80.000 mm");
        // X0 Y0 in the middle: the material is round it.
        let centred = JobSetup { datum: Datum::Center, ..job };
        assert_eq!(material_note(&centred), "Material: X -50.000 to 50.000, Y -40.000 to 40.000 mm");

        let laser = Operation {
            name: "t".into(),
            tool: Tool { kind: ToolKind::Laser, diameter: 0.1, ..Tool::default() },
            passes: vec![Pass { moves: vec![Move { to: [0.0, 0.0, 0.0], rapid: false }, Move { to: [10.0, 0.0, 0.0], rapid: false }] }],
            warnings: Vec::new(),
            dwell_s: 0.0,
        };
        let setup = Setup { job: Some(job), ..Setup::default() };
        let text = program(&[laser], &[], "t", &setup, Side::One, None);
        assert!(text.contains("( Material: X 0.000 to 100.000, Y 0.000 to 80.000 mm )"), "{text}");
    }

    #[test]
    fn laser_cuts_must_stay_on_the_material() {
        use carvepath_engine::ops::{Move, Pass, Tool, ToolKind};
        use carvepath_engine::setup::JobSetup;
        let job = JobSetup { x: -50.0, y: -50.0, width: 100.0, height: 100.0, thickness: 3.0, ..JobSetup::default() };
        let op = |kind: ToolKind, edge: f64| Operation {
            name: "t".into(),
            tool: Tool { kind, diameter: 0.1, ..Tool::default() },
            passes: vec![Pass {
                moves: vec![
                    Move { to: [-edge, 0.0, 0.0], rapid: false },
                    Move { to: [edge, 0.0, 0.0], rapid: false },
                    Move { to: [80.0, 80.0, 1.0], rapid: true },
                ],
            }],
            warnings: Vec::new(),
            dwell_s: 0.0,
        };
        // An outside cut along the edge: half a kerf over.
        assert!(lasers_within([(&op(ToolKind::Laser, 50.05), "a")], &job).is_ok(), "rapids don't count");
        let e = lasers_within([(&op(ToolKind::Laser, 51.0), "Laser Profile 1")], &job).unwrap_err();
        assert!(format!("{e:?}").contains("Laser Profile 1"), "{e:?}");
        // A router's cut past the edge is still only a warning.
        assert!(lasers_within([(&op(ToolKind::EndMill, 60.0), "b")], &job).is_ok());
    }

    #[test]
    fn names_are_safe_for_files() {
        assert_eq!(file_safe("T2 1/4 in end mill"), "T2 1-4 in end mill");
        assert_eq!(file_safe("../.."), "-");
        assert_eq!(file_safe("  "), "toolpath");
    }

    fn plan(ops: &[(&str, &str)], split: Split, numbered: bool, side: Option<Side>) -> Vec<(String, String, Vec<usize>)> {
        let keyed: Vec<(&str, String, bool)> = ops.iter().map(|(n, t)| (*n, t.to_string(), t.starts_with('L'))).collect();
        file_plan(&keyed, split, "Sign", numbered, side, "nc")
    }
    fn names(p: &[(String, String, Vec<usize>)]) -> Vec<&str> {
        p.iter().map(|(n, _, _)| n.as_str()).collect()
    }
    // Profile 1 and Pocket 1 with the end mill, then V-carve 1 with a clearance end mill and a V-bit.
    const JOB: &[(&str, &str)] = &[("Profile 1", "T2"), ("Pocket 1", "T2"), ("V-carve 1", "T2"), ("V-carve 1", "T5")];

    #[test]
    fn a_file_for_each_toolpath_is_named_after_it() {
        let p = plan(JOB, Split::Toolpath, true, None);
        assert_eq!(names(&p), ["1 Profile 1.nc", "2 Pocket 1.nc", "3 V-carve 1.nc"]);
        assert_eq!(p[2].2, [2, 3], "a toolpath's two tools stay in its file");
        assert_eq!(names(&plan(JOB, Split::Toolpath, false, None)), ["Profile 1.nc", "Pocket 1.nc", "V-carve 1.nc"]);
        assert_eq!(names(&plan(&JOB[..1], Split::Toolpath, true, None)), ["Profile 1.nc"], "one file: no number");
    }

    #[test]
    fn a_file_for_each_tool_is_named_after_its_toolpaths() {
        let p = plan(JOB, Split::Tool, true, None);
        assert_eq!(names(&p), ["1 Profile 1 + Pocket 1 + V-carve 1.nc", "2 V-carve 1.nc"]);
        assert_eq!(p[0].1, "Profile 1 + Pocket 1 + V-carve 1", "the file's title names its toolpaths, unnumbered");
        assert_eq!(p[0].2, [0, 1, 2]);
        // Unnumbered, the repeated name gets a mark.
        assert_eq!(names(&plan(&JOB[2..], Split::Tool, false, None)), ["V-carve 1.nc", "V-carve 1 (2).nc"]);
    }

    #[test]
    fn wrapped_per_tool_files_use_identity_and_resolve_name_collisions() {
        use carvepath_engine::ops::Tool;
        let a = Tool { number: Some(1), library_name: Some("Shared cutter label".into()), diameter: 3.175, ..Tool::default() };
        let mut b = Tool { number: Some(2), library_name: Some("Shared cutter label".into()), diameter: 6.0, ..Tool::default() };
        assert!(wrapped_tool_keys(&[&a, &b]).unwrap_err().contains("ambiguous"));
        b.library_name = Some("Second cutter label".into());
        let keys = wrapped_tool_keys(&[&a, &b]).unwrap();
        let ops = [("Same file", keys[0].group_key(), false), ("Same file", keys[1].group_key(), false)];
        let plan = file_plan(&ops, Split::Tool, "Job", false, None, "nc");
        assert_eq!(names(&plan), ["Same file.nc", "Same file (2).nc"]);
        assert_eq!(plan[0].2, [0]);
        assert_eq!(plan[1].2, [1]);
        let numbered = file_plan(&ops, Split::Tool, "Job", true, None, "nc");
        assert_eq!(names(&numbered), ["1 Same file.nc", "2 Same file.nc"]);
        assert_eq!(file_plan(&ops, Split::Job, "Job", false, None, "nc")[0].2, [0, 1]);
    }

    #[test]
    fn one_file_for_the_job_and_a_set_per_side() {
        let p = plan(JOB, Split::Job, true, None);
        assert_eq!(names(&p), ["Sign.nc"]);
        assert_eq!(p[0].2, [0, 1, 2, 3]);
        assert_eq!(names(&plan(JOB, Split::Toolpath, true, Some(Side::Two)))[0], "side 2 - 1 Profile 1.nc");
        assert!(plan(&[], Split::Toolpath, true, None).is_empty());
    }

    #[test]
    fn files_take_the_controller_s_extension() {
        let keyed: Vec<(&str, String, bool)> = JOB.iter().map(|(n, t)| (*n, t.to_string(), false)).collect();
        let p = file_plan(&keyed[..2], Split::Toolpath, "Sign", true, None, "tap");
        assert_eq!(names(&p), ["1 Profile 1.tap", "2 Pocket 1.tap"]);
        let again = file_plan(&keyed[2..], Split::Tool, "Sign", false, None, "gcode");
        assert_eq!(names(&again), ["V-carve 1.gcode", "V-carve 1 (2).gcode"]);
    }

    // A routed pocket, a laser outline, then a routed profile. "L.." tools are lasers here.
    const MIXED: &[(&str, &str)] = &[("Pocket 1", "T2"), ("Laser Profile 1", "L90"), ("Profile 1", "T2")];

    #[test]
    fn laser_and_router_never_share_a_file() {
        let p = plan(MIXED, Split::Job, false, None);
        assert_eq!(names(&p), ["Sign.nc", "Sign laser.gcode", "Sign (2).nc"]);
        assert_eq!(p[1].2, [1]);
        // One tool run each, though the router's tool is the same either side of the laser.
        assert_eq!(names(&plan(MIXED, Split::Tool, true, None)), ["1 Pocket 1.nc", "2 Laser Profile 1.gcode", "3 Profile 1.nc"]);
        assert_eq!(names(&plan(MIXED, Split::Toolpath, false, None))[1], "Laser Profile 1.gcode");
    }

    // A profile, then an inlay pair (pocket: T3 clearing and T8 V-bit; plug: the same two tools).
    const PAIR: &[(&str, &str)] =
        &[("Outline", "T3"), ("Fit - pocket blank", "T3"), ("Fit - pocket blank", "T8"), ("Fit - plug blank", "T3"), ("Fit - plug blank", "T8")];
    const ON_PLUG: &[bool] = &[false, false, false, true, true];

    fn pair_plan(split: Split) -> Vec<(String, String, Vec<usize>)> {
        let keyed: Vec<(&str, String, bool)> = PAIR.iter().map(|(n, t)| (*n, t.to_string(), false)).collect();
        file_plan_blanks(&keyed, ON_PLUG, split, "Sign", split != Split::Job, None, "nc")
    }

    #[test]
    fn a_plug_blank_never_shares_a_file_with_another_blank() {
        let p = pair_plan(Split::Toolpath);
        assert_eq!(names(&p), ["1 Outline.nc", "2 Fit - pocket blank.nc", "3 Fit - plug blank.nc"]);
        assert_eq!(p[2].2, [3, 4], "the plug's clearing then its V-bit");
        // By tool, the pocket's end mill runs on with the profile's, but the plug's starts a file.
        let p = pair_plan(Split::Tool);
        assert_eq!(names(&p), ["1 Outline + Fit - pocket blank.nc", "2 Fit - pocket blank.nc", "3 Fit - plug blank.nc", "4 Fit - plug blank.nc"]);
        assert_eq!(p[2].2, [3]);
        // The whole job: a file for each blank.
        let p = pair_plan(Split::Job);
        assert_eq!(names(&p), ["Sign - pocket blank.nc", "Sign - plug blank.nc"]);
        assert_eq!((p[0].2.clone(), p[1].2.clone()), (vec![0, 1, 2], vec![3, 4]));
        // Without a pair, the plan is as it was.
        let keyed: Vec<(&str, String, bool)> = JOB.iter().map(|(n, t)| (*n, t.to_string(), false)).collect();
        assert_eq!(file_plan_blanks(&keyed, &[], Split::Job, "Sign", false, None, "nc"), file_plan(&keyed, Split::Job, "Sign", false, None, "nc"));
    }

    #[test]
    fn a_pair_needs_surface_zero_on_a_single_sided_job() {
        use carvepath_engine::setup::{JobSetup, ZZero};
        let surface = Setup { job: Some(JobSetup::default()), ..Setup::default() };
        assert!(pair_setup_ok("Fit", &surface, false).is_ok());
        assert!(error_text(&pair_setup_ok("Fit", &surface, true).unwrap_err()).contains("single-sided"));
        let bed = Setup { job: Some(JobSetup { z_zero: ZZero::Bed, ..JobSetup::default() }), ..Setup::default() };
        assert!(error_text(&pair_setup_ok("Fit", &bed, false).unwrap_err()).contains("Z zero"));
    }

    #[test]
    fn inlay_stock_bound_includes_cutter_radius_and_datum() {
        use carvepath_engine::ops::{Move, Pass, Tool};
        use carvepath_engine::setup::{Datum, Flip};
        let mut job = JobSetup { width: 120.0, height: 80.0, x: 7.0, y: 11.0, ..JobSetup::default() };
        let mut op = Operation {
            name: "Fit - plug (clearing)".into(),
            tool: Tool { diameter: 3.0, ..Tool::default() },
            passes: vec![Pass { moves: vec![Move { to: [8.5, 20.0, -3.8], rapid: false }] }],
            dwell_s: 0.0,
            warnings: vec![],
        };
        // At the exact left edge the 1.5 mm end-mill radius fits; one micron over does not.
        for datum in [Datum::LowerLeft, Datum::Center, Datum::UpperRight] {
            job.datum = datum;
            job.use_offset = true;
            job.offset_x = 4.0;
            job.offset_y = -2.0;
            assert!(inlay_within_stock(&op, &job, Side::One).is_ok());
            op.passes[0].moves[0].to[0] = 8.5 - 0.00001;
            assert!(error_text(&inlay_within_stock(&op, &job, Side::One).unwrap_err()).contains("cutter sweep"));
            op.passes[0].moves[0].to[0] = 8.5;
            job.flip = Flip::SideOverSide;
            assert!(inlay_within_stock(&op, &job, Side::Two).is_ok());
        }
        op.tool.kind = ToolKind::VBit;
        op.tool.diameter = 12.7;
        op.tool.angle_deg = 90.0;
        op.passes[0].moves[0].to = [10.8, 20.0, -3.8];
        assert!(inlay_within_stock(&op, &job, Side::One).is_ok());
        op.passes[0].moves[0].to[0] = 10.79;
        assert!(inlay_within_stock(&op, &job, Side::One).is_err());
        // The review's 20 mm margin on X15 puts the plug background at X-5 on X0 stock.
        job.x = 0.0;
        op.tool = Tool { diameter: 3.0, ..Tool::default() };
        op.passes[0].moves[0].to = [-5.0, 20.0, -3.8];
        assert!(inlay_within_stock(&op, &job, Side::One).is_err());
    }

    #[test]
    fn masso_inlay_tool_numbers_use_only_spindle_slots() {
        use carvepath_engine::job::{InlayPart, ToolpathDef};
        use carvepath_engine::ops::{InlayParams, Tool};
        let mut setup = Setup::default();
        setup.machine = Some(carvepath_engine::setup::MachineSetup { dialect: Dialect::Masso, ..Default::default() });
        let def = |bit, clear| ToolpathDef {
            name: "Fit".into(),
            sketch: "Motif".into(),
            drawn: None,
            form: None,
            profiles: vec![0],
            follow: None,
            picked_from: None,
            curves: vec![],
            start_depth: 0.0,
            kind: Kind::Inlay {
                inlay: InlayParams::default(),
                params: Default::default(),
                v_tool: Tool { kind: ToolKind::VBit, number: Some(bit), ..Tool::default() },
                clear_tool: Some(Tool { number: Some(clear), ..Tool::default() }),
                part: InlayPart::Pair,
            },
        };
        for (bit, clear) in [(1, 100), (100, 1)] {
            assert!(inlay_tool_numbers(&def(bit, clear), &setup).is_ok());
        }
        for n in [0, 101, 111] {
            assert!(error_text(&inlay_tool_numbers(&def(n, 1), &setup).unwrap_err()).contains("T1 through T100"));
            assert!(error_text(&inlay_tool_numbers(&def(9, n), &setup).unwrap_err()).contains("T1 through T100"));
        }
        assert!(error_text(&inlay_tool_numbers(&def(1, 1), &setup).unwrap_err()).contains("different cutters"));
        setup.machine.as_mut().unwrap().dialect = Dialect::Grbl;
        assert!(inlay_tool_numbers(&def(111, 1), &setup).is_ok());
    }

    #[test]
    fn masso_vcarve_clearing_tool_numbers_are_checked_only_when_numbered() {
        use carvepath_engine::job::ToolpathDef;
        use carvepath_engine::ops::Tool;
        let setup =
            Setup { machine: Some(carvepath_engine::setup::MachineSetup { dialect: Dialect::Masso, ..Default::default() }), ..Default::default() };
        let def = |bit: Option<u32>, clear: Option<Option<u32>>| ToolpathDef {
            follow: None,
            picked_from: None,
            name: "Panel".into(),
            sketch: "Panel".into(),
            drawn: None,
            form: None,
            profiles: vec![0],
            curves: vec![],
            start_depth: 0.0,
            kind: Kind::Vcarve {
                params: Default::default(),
                v_tool: Tool { kind: ToolKind::VBit, number: bit, ..Tool::default() },
                clear_tool: clear.map(|number| Tool { number, ..Tool::default() }),
            },
        };
        assert!(inlay_tool_numbers(&def(Some(9), Some(Some(2))), &setup).is_ok());
        assert!(error_text(&inlay_tool_numbers(&def(Some(9), Some(Some(9))), &setup).unwrap_err()).contains("different cutters"));
        assert!(error_text(&inlay_tool_numbers(&def(Some(9), Some(Some(101))), &setup).unwrap_err()).contains("T1 through T100"));
        // Without a numbered clearing tool a V-carve exports as it always did.
        assert!(inlay_tool_numbers(&def(Some(0), None), &setup).is_ok());
        assert!(inlay_tool_numbers(&def(Some(0), Some(None)), &setup).is_ok());
    }

    #[test]
    fn a_vcarve_clearing_number_is_checked_on_the_job_s_machine() {
        use carvepath_engine::job::{ToolpathDef, with_job_feeds};
        use carvepath_engine::library::{DESIGN_KEY, Number, copy_value, starter};
        // On machine Second the clearing end mill (T2 on the first) is numbered 9, like the V-bit.
        let mut lib = starter();
        let first = lib.machines[0].clone();
        lib.machines.push("Second".into());
        let t2 = lib.find("T2", &first).unwrap().id.clone();
        lib.find_mut(&t2).unwrap().numbers.push(Number { machine: "Second".into(), number: 9 });
        let clear = lib.find_mut(&t2).unwrap().tool_for("Softwood", &first);
        let v = lib.find("T9", &first).unwrap().tool_for("Softwood", &first);
        let meta = json!({ DESIGN_KEY: copy_value("shop", &lib) });
        let mut kind = Kind::Vcarve { params: Default::default(), v_tool: v, clear_tool: None };
        kind.use_library_clear_tool(&clear).unwrap();
        let def = ToolpathDef {
            follow: None,
            picked_from: None,
            name: "Panel".into(),
            sketch: "Panel".into(),
            drawn: None,
            form: None,
            profiles: vec![0],
            curves: vec![],
            start_depth: 0.0,
            kind,
        };
        let setup = |machine: &str| Setup {
            machine: Some(carvepath_engine::setup::MachineSetup { dialect: Dialect::Masso, ..Default::default() }),
            material_name: Some("Softwood".into()),
            machine_name: Some(machine.into()),
            library: Some("shop".into()),
            ..Default::default()
        };
        assert!(inlay_tool_numbers(&with_job_feeds(&def, &meta, &setup(&first)).unwrap(), &setup(&first)).is_ok());
        let second = setup("Second");
        assert!(inlay_tool_numbers(&def, &second).is_ok(), "as saved, T2 and T9 differ");
        let e = inlay_tool_numbers(&with_job_feeds(&def, &meta, &second).unwrap(), &second).unwrap_err();
        assert!(error_text(&e).contains("same T9"), "{}", error_text(&e));
    }

    #[test]
    fn a_pocket_edited_away_from_its_plug_is_refused_before_rebuilding() {
        use carvepath_engine::job::{InlayPart, Kind, ToolpathDef};
        use carvepath_engine::ops::InlayParams;
        let setup = Setup { job: Some(carvepath_engine::setup::JobSetup::default()), ..Default::default() };
        let mut st = Stored { setup, job: Job::default(), meta: json!({}), design: String::new() };
        let inlay = |name: &str, pocket_depth: f64, start_depth: f64, part| ToolpathDef {
            name: name.into(),
            sketch: "Motif".into(),
            drawn: None,
            form: None,
            profiles: vec![0],
            follow: None,
            picked_from: None,
            curves: vec![],
            start_depth: 0.0,
            kind: Kind::Inlay {
                inlay: InlayParams { pocket_depth, start_depth, male_depth: 1.0, margin: 8.0 },
                params: Default::default(),
                v_tool: Default::default(),
                clear_tool: None,
                part,
            },
        };
        st.job.toolpaths = vec![inlay("Pocket", 4.0, 3.8, InlayPart::Female), inlay("Plug", 3.0, 2.8, InlayPart::Male)];
        for only in ["Pocket", "Plug", ""] {
            let e = error_text(&export_files(&st, &json!({"toolpaths": only})).unwrap_err());
            assert!(e.contains("no longer fit") && e.contains("4 mm") && e.contains("Part pair"), "{e}");
        }
    }

    #[test]
    fn a_toolpath_named_like_a_pair_s_blank_files_is_refused() {
        use carvepath_engine::job::{InlayPart, Kind, ToolpathDef};
        use carvepath_engine::ops::InlayParams;
        let def = |name: &str, kind: Kind| ToolpathDef {
            follow: None,
            picked_from: None,
            name: name.into(),
            sketch: "Motif".into(),
            drawn: None,
            form: None,
            profiles: vec![0],
            curves: vec![],
            start_depth: 0.0,
            kind,
        };
        let pair = |part| Kind::Inlay {
            inlay: InlayParams { pocket_depth: 3.0, start_depth: 2.8, male_depth: 2.0, margin: 8.0 },
            params: Default::default(),
            v_tool: Default::default(),
            clear_tool: None,
            part,
        };
        let profile = || Kind::Profile(Default::default());
        let setup = Setup { job: Some(carvepath_engine::setup::JobSetup::default()), ..Default::default() };
        let mut st = Stored { setup, job: Job::default(), meta: json!({}), design: String::new() };
        for blank in ["plug", "pocket"] {
            st.job.toolpaths = vec![def("Fit", pair(InlayPart::Pair)), def(&format!("Fit - {blank} blank"), profile())];
            // The whole job, or the two by name: refused before anything is rebuilt or written.
            for only in ["", &format!("Fit,Fit - {blank} blank")] {
                let e = error_text(&export_files(&st, &json!({"toolpaths": only})).unwrap_err());
                assert!(e.contains(&format!("Fit - {blank} blank is the name of Fit's files for its {blank} blank")), "{e}");
            }
            // Either alone shares no file, so it isn't refused for its name.
            assert!(blank_names_unshared(st.job.toolpaths[..1].iter()).is_ok());
            assert!(blank_names_unshared(st.job.toolpaths[1..].iter()).is_ok());
        }
        // A one-blank inlay's operations are filed under its own name.
        st.job.toolpaths = vec![def("Fit", pair(InlayPart::Both)), def("Fit - plug blank", profile())];
        assert!(blank_names_unshared(st.job.toolpaths.iter()).is_ok());
    }

    #[test]
    fn zip_holds_the_files_as_stored() {
        let files = vec![("1 T2 a.nc".to_string(), "G21\n".to_string()), ("2 T1 b.nc".to_string(), "G20\nM2\n".to_string())];
        let z = zip(&files).unwrap();
        // Local headers, then the central directory and its end record naming two entries.
        assert_eq!(&z[0..4], &[0x50, 0x4b, 0x03, 0x04]);
        let end = z.len() - 22;
        assert_eq!(&z[end..end + 4], &[0x50, 0x4b, 0x05, 0x06]);
        assert_eq!(u16::from_le_bytes([z[end + 10], z[end + 11]]), 2);
        // The first entry's name and bytes follow its 30-byte header.
        assert_eq!(&z[30..30 + 9], b"1 T2 a.nc");
        assert_eq!(&z[39..43], b"G21\n");
        assert_eq!(u32::from_le_bytes([z[14], z[15], z[16], z[17]]), crc32fast::hash(b"G21\n"));
    }
}

impl exports::craft::plugin::formats_provider::Guest for Exporter {
    fn export_file(entry: String, options: String) -> Result<Vec<u8>, PluginError> {
        let o: Value = if options.trim().is_empty() || options.trim() == "null" {
            json!({})
        } else {
            serde_json::from_str(&options).map_err(|e| bad("options", format!("not JSON: {e}")))?
        };
        let Some(st) = stored_job()? else {
            return Err(bad("toolpaths", "this design has no toolpaths yet: add one from Cut, Carve or Relief, then export"));
        };
        if entry != "gcode" {
            return Err(PluginError::Unsupported(format!("unknown format {entry}")));
        }
        // The slot's output is "files": a zip, which the app writes into a folder or keeps as is.
        zip(&export_files(&st, &o)?)
    }
}
export!(Exporter);
