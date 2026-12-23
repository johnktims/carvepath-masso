//! SolidCraft "Carvepath" plugin: CNC router toolpaths kept as a list in the
//! design (its metadata), computed by carvepath-engine. Each toolpath command saves
//! (or replaces, by name) one toolpath and draws a preview of it; the
//! "Export G-code" exporter writes the whole list.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "carvepath", path: "../../wit" });

use carvepath_engine::image::{self as img, Gray, ImagePlace};
use carvepath_engine::job::{self, Job, Kind, METADATA_KEY, Plane, ToolpathDef, compute, compute_relief_in};
use carvepath_engine::ops::Operation;
use carvepath_engine::relief;
use carvepath_engine::{Sketch, parse_sketch, setup};
use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use form::{Source, Toolpath, flag, num, text, word};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

mod form;
mod panel;
mod tabs;
mod tooldb;
mod toolfind;
mod toolpaths_panel;
mod units_table;

struct Plugin;

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.into() })
}

/// A host error as a sentence for the user (its Debug form is for logs).
pub(crate) fn error_text(e: &PluginError) -> String {
    match e {
        PluginError::CommandFailed(f) => format!("{} failed: {}", f.command, f.reason),
        PluginError::InvalidInput(f) | PluginError::InvalidManifest(f) => format!("{}: {}", f.field, f.reason),
        PluginError::PermissionDenied(s) | PluginError::LimitExceeded(s) | PluginError::Trap(s) | PluginError::Unsupported(s) => s.clone(),
        PluginError::Cancelled => "cancelled".into(),
    }
}

// ------------------------------------------------------------ the host ----

/// Commands that only read the design: the rest may change it.
const READS: &[&str] = &["document.inspect", "document.metadata", "sketch.inspect", "plugin.preview"];

thread_local! {
    /// One parsed inspect snapshot, invalidated by any command that may change the design.
    static DOC: RefCell<Option<Rc<Value>>> = const { RefCell::new(None) };
    /// Whether this run is a dialog's live preview (it can't change within a run).
    static PREVIEW: Cell<Option<bool>> = const { Cell::new(None) };
    /// Host commands this run has made (a run may make 256).
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

/// Start a run afresh: the instance may be reused, and the design may have changed since the last.
fn begin_run() {
    forget_doc();
    PREVIEW.set(None);
    CALLS.set(0);
}

fn forget_doc() {
    DOC.set(None);
}

/// Host commands this run has made so far.
pub(crate) fn host_calls() -> usize {
    CALLS.get()
}

fn run(cmd: &str, params: Value) -> Result<Value, PluginError> {
    CALLS.set(CALLS.get() + 1);
    let reply = commands::run(cmd, &params.to_string());
    if !READS.contains(&cmd) {
        forget_doc();
    }
    serde_json::from_str(&reply?)
        .map_err(|e| PluginError::CommandFailed(CommandFailure { command: cmd.into(), reason: format!("reply is not JSON: {e}") }))
}

/// The design (`document.inspect`, without timeline or bodies).
fn doc() -> Result<Rc<Value>, PluginError> {
    if let Some(d) = DOC.with_borrow(Clone::clone) {
        return Ok(d);
    }
    let d = Rc::new(run("document.inspect", json!({ "timeline": false, "bodies": false }))?);
    DOC.set(Some(d.clone()));
    Ok(d)
}

/// Whether this run is a dialog's live preview (which has no folder grants and no panels).
fn in_preview() -> bool {
    if let Some(p) = PREVIEW.get() {
        return p;
    }
    let p = run("plugin.preview", json!({})).ok().and_then(|v| v["preview"].as_bool()).unwrap_or(false);
    PREVIEW.set(Some(p));
    p
}

/// Set design metadata values in one write (one undo step); nothing when there are none.
fn set_metadata(values: Map<String, Value>) -> Result<(), PluginError> {
    if !values.is_empty() {
        run("document.metadata.set", json!({ "values": values }))?;
    }
    Ok(())
}

/// The host's feature IDs survive save/reopen. A name alone is never proof that a drawing belongs
/// to Carvepath: users can create sketches with any of our suggested names.
const PREVIEW_OWNERS_KEY: &str = "org.carvepath.preview_owners";

#[derive(Clone, Debug, Deserialize, Serialize)]
struct PreviewOwner {
    id: u64,
    name: String,
}

#[derive(Default, Deserialize, Serialize)]
struct PreviewOwners {
    #[serde(default)]
    sketches: BTreeMap<String, PreviewOwner>,
}

#[derive(Clone, Debug, Deserialize)]
struct Feature {
    id: u64,
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

fn preview_owners(metadata: &Value) -> PreviewOwners {
    serde_json::from_value(metadata[PREVIEW_OWNERS_KEY].clone()).unwrap_or_default()
}

fn write_preview_owners(owners: &PreviewOwners) -> Result<(), PluginError> {
    let mut values = Map::new();
    values.insert(PREVIEW_OWNERS_KEY.into(), json!(owners));
    set_metadata(values)
}

fn owned_feature<'a>(owners: &PreviewOwners, features: &'a [Feature], slot: &str) -> Option<&'a Feature> {
    let owned = owners.sketches.get(slot)?;
    features.iter().find(|f| f.id == owned.id && f.name == owned.name && f.kind == "Sketch")
}

/// Remove only a feature whose persisted ID and name still match. Missing or ambiguous legacy
/// drawings are left alone; the next drawing gets a free name.
fn delete_owned(owners: &mut PreviewOwners, features: &mut Vec<Feature>, slot: &str) -> Result<bool, PluginError> {
    let id = owned_feature(owners, features, slot).map(|f| f.id);
    if let Some(id) = id {
        run("timeline.delete", json!({ "feature": id }))?;
        features.retain(|f| f.id != id);
    }
    Ok(owners.sketches.remove(slot).is_some())
}

fn delete_owned_slots(owners: &mut PreviewOwners, features: &mut Vec<Feature>, slots: &[String]) -> Result<(), PluginError> {
    let mut changed = false;
    for slot in slots {
        changed |= delete_owned(owners, features, slot)?;
    }
    if changed {
        write_preview_owners(owners)?;
    }
    Ok(())
}

fn free_preview_name(preferred: &str, features: &[Feature]) -> String {
    if !features.iter().any(|f| f.name == preferred) {
        return preferred.into();
    }
    let mut n = 2;
    loop {
        let name = format!("{preferred} (Carvepath {n})");
        if !features.iter().any(|f| f.name == name) {
            return name;
        }
        n += 1;
    }
}

fn start_owned_sketch(slot: &str, preferred: &str, owners: &mut PreviewOwners, features: &mut Vec<Feature>) -> Result<PreviewOwner, PluginError> {
    delete_owned(owners, features, slot)?;
    let name = free_preview_name(preferred, features);
    let made = run("sketch.create", json!({ "plane": "XY", "name": name }))?;
    let id = made["sketch"].as_u64().ok_or_else(|| bad("preview", "sketch.create gave no stable ID"))?;
    Ok(PreviewOwner { id, name })
}

fn finish_owned_sketch(slot: &str, owned: PreviewOwner, owners: &mut PreviewOwners, features: &mut Vec<Feature>) -> String {
    features.push(Feature { id: owned.id, name: owned.name.clone(), kind: "Sketch".into() });
    owners.sketches.insert(slot.into(), owned.clone());
    owned.name
}

// ----------------------------------------------------------- design access ----

/// The design's toolpaths, without those whose drawing was deleted (that deletes the toolpath;
/// the next change to the list writes it without them, and undoing the delete brings them back).
fn read_job_setup() -> Result<(Job, setup::Setup), PluginError> {
    let doc = doc()?;
    let (mut job, setup) =
        Job::from_metadata(&doc["metadata"]).map_err(|e| bad("toolpaths", format!("the design's toolpath list can't be read: {e}")))?;
    let owners = preview_owners(&doc["metadata"]);
    let mut sketches = job::sketch_names(&doc);
    for toolpath in &job.toolpaths {
        let slot = format!("flat:{}", toolpath.name);
        if owners.sketches.contains_key(&slot) {
            let expected = format!("{} toolpath", toolpath.name);
            sketches.retain(|name| name != &expected);
            let live = doc["sketches"].as_array().is_some_and(|items| {
                items.iter().any(|s| {
                    owners.sketches.get(&slot).is_some_and(|o| s["id"].as_u64() == Some(o.id) && s["name"].as_str() == Some(o.name.as_str()))
                })
            });
            if live {
                sketches.push(expected);
            }
        }
    }
    job.drop_undrawn(&sketches);
    Ok((job, setup))
}

fn read_job() -> Result<Job, PluginError> {
    Ok(read_job_setup()?.0)
}

/// The metadata values that keep `job`: under the current key, the pre-rename copy dropped so only
/// one list remains.
fn job_values(job: &Job, setup: &setup::Setup) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(METADATA_KEY.into(), job.metadata_value(setup));
    m.insert(job::LEGACY_METADATA_KEY.into(), Value::Null);
    m
}

fn write_job(job: &Job, setup: &setup::Setup) -> Result<(), PluginError> {
    set_metadata(job_values(job, setup))
}

fn read_setup() -> Result<setup::Setup, PluginError> {
    setup::stored(&doc()?["metadata"]).map_err(|e| bad("setup", e))
}

fn setup_values(s: &setup::Setup) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(setup::METADATA_KEY.into(), json!(s));
    m
}

fn write_setup(s: &setup::Setup) -> Result<(), PluginError> {
    set_metadata(setup_values(s))
}

/// The sketch to work on: the one named, else the one being edited, else the
/// only suitable sketch (closed profiles, or any curves).
fn pick_sketch(p: &Value, any_curves: bool) -> Result<Value, PluginError> {
    if let Some(n) = text(p, "sketch") {
        return Ok(json!(n));
    }
    let doc = doc()?;
    if let Some(active) = doc.get("active_sketch").filter(|v| !v.is_null()) {
        return Ok(active.clone());
    }
    // Circles don't make profiles reliably known from the summary: for them, any sketch with curves.
    let count = if any_curves { "curves" } else { "profiles" };
    let names: Vec<String> = doc["sketches"]
        .as_array()
        .map(|a| a.iter().filter(|s| s[count].as_u64().unwrap_or(0) > 0).filter_map(|s| s["name"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    let owners = preview_owners(&doc["metadata"]);
    let names: Vec<String> = names
        .into_iter()
        .filter(|n| !n.ends_with(" toolpath"))
        .filter(|n| {
            !owners.sketches.values().any(|o| {
                &o.name == n
                    && doc["sketches"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|s| s["id"].as_u64() == Some(o.id) && s["name"].as_str() == Some(n.as_str())))
            })
        })
        .collect();
    match names.as_slice() {
        [] => Err(bad("sketch", "no suitable sketch in this design; name one")),
        [one] => Ok(json!(one)),
        _ => Err(bad("sketch", format!("several sketches could be meant; name one: {}", names.join(", ")))),
    }
}

// ---------------------------------------------------------------- preview ----

/// Draw operations (in `plane`'s coordinates) as 3D lines in a sketch "<name> toolpath",
/// replacing an earlier one of that name.
fn draw_preview(name: &str, ops: &[Operation], plane: &Plane) -> Result<Value, PluginError> {
    // The whole toolpath as the tool goes, with direction ticks: passes joined by the moves between
    // them, up to the clearance height (Z1) and across, so the order and the travel show. A sketch
    // holds at most 20,000 3D curves, one per segment, so a dense toolpath's drawing is simplified
    // to fit (see `ops::drawing`).
    let safe_z = read_setup()?.machine.unwrap_or_default().safe_z;
    let drawing = carvepath_engine::ops::drawing(ops, safe_z, carvepath_engine::ops::DRAWING_MAX_POINTS);
    let pts: Vec<[f64; 3]> = drawing.points.iter().map(|q| plane.to_world(*q)).collect();
    let mut owners = preview_owners(&doc()?["metadata"]);
    let mut have = features()?;
    let (sketch_name, lines) = draw_sketch(&format!("flat:{name}"), &format!("{name} toolpath"), &[pts], None, &mut owners, &mut have)?;
    write_preview_owners(&owners)?;
    let mut reply = json!({ "sketch": sketch_name, "lines": lines });
    if !drawing.complete {
        reply["note"] = json!("the toolpath is too long to draw whole: the drawing shows its start only (the G-code has all of it)");
    } else if drawing.tolerance > 0.0 {
        reply["simplified_mm"] = json!(drawing.tolerance);
    }
    if !drawing.ticks && drawing.points.len() >= 2 {
        reply["ticks"] = json!(false);
    }
    Ok(reply)
}

/// `pts` in runs of at most `max` points (at least 2), each starting where the last ended.
fn chunks_sharing_ends<T>(pts: &[T], max: usize) -> Vec<&[T]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < pts.len() {
        let end = (i + max.max(2) - 1).min(pts.len() - 1);
        out.push(&pts[i..=end]);
        i = end;
    }
    out
}

/// Delete a toolpath's preview sketches ("<name> toolpath" and its wrapped drawings), if any.
fn delete_preview(name: &str) -> Result<(), PluginError> {
    let mut owners = preview_owners(&doc()?["metadata"]);
    let mut have = features()?;
    let mut slots = vec![format!("flat:{name}")];
    slots.extend(wrapped_slots(name));
    delete_owned_slots(&mut owners, &mut have, &slots)
}

// -------------------------------------------------------- wrapped preview ----

/// The rotary cylinder's drawing: its outline and axis, and its seam, each a sketch of its own
/// colour (a sketch has one colour).
const CYLINDER_SKETCH: &str = "Rotary cylinder";
const SEAM_SKETCH: &str = "Rotary seam";
const CUT_COLOR: &str = "#1971c2";
const RAPID_COLOR: &str = "#e8590c";
const CYLINDER_COLOR: &str = "#868e96";
const SEAM_COLOR: &str = "#c2255c";
/// The most points in each of a wrapped toolpath's two drawings: a run may make 256 host calls
/// (500 points a call), and the flat drawing and Redraw changed need theirs.
const WRAPPED_MAX_POINTS: usize = 4_000;
/// Leave room for the rest of a save or Redraw changed run, including panel refresh.
const WRAPPED_MAX_CALLS: usize = 80;
const HOST_MAX_CALLS: usize = 256;
const WRAPPED_CALL_RESERVE: usize = 30;
/// A larger deviation can hide a pocket's stepover; omit that drawing altogether.
const WRAPPED_MAX_TOLERANCE_MM: f64 = 0.05;

/// A toolpath's wrapped drawings: its cuts and its rapids. Neither can be another toolpath's flat
/// drawing, whose name always ends " toolpath".
fn wrapped_names(name: &str) -> [String; 2] {
    [format!("{name} wrapped preview"), format!("{name} wrapped rapids")]
}

fn wrapped_slots(name: &str) -> [String; 2] {
    [format!("cut:{name}"), format!("rapid:{name}")]
}

fn wrapped_job_slots(job: &Job) -> Vec<String> {
    job.toolpaths.iter().flat_map(|t| wrapped_slots(&t.name)).collect()
}

/// The names of the timeline's features, read once.
fn features() -> Result<Vec<Feature>, PluginError> {
    let doc = run("document.inspect", json!({ "timeline": "summary", "bodies": false }))?;
    Ok(doc["timeline"].as_array().map(|t| t.iter().filter_map(|f| serde_json::from_value(f.clone()).ok()).collect()).unwrap_or_default())
}

/// Exact host call count for a `draw_sketch` call, including replacement and all line chunks.
fn sketch_calls(slot: &str, lines: &[Vec<[f64; 3]>], owners: &PreviewOwners, have: &[Feature]) -> usize {
    4 + usize::from(owned_feature(owners, have, slot).is_some())
        + lines.iter().filter(|l| l.len() >= 2).map(|l| 1 + (l.len() - 2) / 499).sum::<usize>()
}

/// Draw world-mm lines into a sketch owned by this plugin. Existing names without a matching
/// persisted ID are left untouched and a distinct name is chosen.
fn draw_sketch(
    slot: &str,
    preferred: &str,
    lines: &[Vec<[f64; 3]>],
    color: Option<&str>,
    owners: &mut PreviewOwners,
    have: &mut Vec<Feature>,
) -> Result<(String, usize), PluginError> {
    let owned = start_owned_sketch(slot, preferred, owners, have)?;
    run("sketch.options", json!({ "sketch_3d": true }))?;
    let mut segments = 0;
    for line in lines.iter().filter(|l| l.len() >= 2) {
        for chunk in chunks_sharing_ends(line, 500) {
            run("sketch.line3d", json!({ "points": chunk }))?;
            segments += chunk.len() - 1;
        }
    }
    run("sketch.finish", json!({}))?;
    if let Some(color) = color {
        run("sketch.set_color", json!({ "sketch": owned.id, "color": color }))?;
    }
    Ok((finish_owned_sketch(slot, owned, owners, have), segments))
}

/// Where a wrapped job's cylinder is drawn: under the developed drawing's X0 Y0 edge (see
/// `Cylinder`). None for a planar job.
fn wrap_cylinder(st: &setup::Setup) -> Option<carvepath_engine::wrap_preview::Cylinder> {
    let diameter = st.machine.and_then(|m| m.wrap_diameter)?;
    let j = st.job?;
    let axis = st.machine?.wrap_axis;
    let length = if axis == setup::WrapAxis::X { j.width } else { j.height };
    Some(carvepath_engine::wrap_preview::Cylinder { axis, origin: j.origin(), diameter, length })
}

/// Draw the rotary cylinder (outline, axis and direction arrow) and its seam for a wrapped job,
/// or delete them, and every toolpath's wrapped drawings, for a planar one.
fn draw_cylinder(job: &Job, st: &setup::Setup) -> Result<Value, PluginError> {
    let mut have = features()?;
    let mut owners = preview_owners(&doc()?["metadata"]);
    let Some(cyl) = wrap_cylinder(st) else {
        let mut gone = vec!["cylinder".to_string(), "seam".to_string()];
        gone.extend(wrapped_job_slots(job));
        delete_owned_slots(&mut owners, &mut have, &gone)?;
        return Ok(Value::Null);
    };
    if job::wrapped_kind(&job.toolpaths).is_none() {
        delete_owned_slots(&mut owners, &mut have, &wrapped_job_slots(job))?;
    }
    let (cylinder, _) = draw_sketch(
        "cylinder",
        CYLINDER_SKETCH,
        &carvepath_engine::wrap_preview::cylinder_outline(&cyl),
        Some(CYLINDER_COLOR),
        &mut owners,
        &mut have,
    )?;
    let (seam, _) = draw_sketch("seam", SEAM_SKETCH, &carvepath_engine::wrap_preview::seam_line(&cyl), Some(SEAM_COLOR), &mut owners, &mut have)?;
    write_preview_owners(&owners)?;
    Ok(json!({ "cylinder": cylinder, "seam": seam }))
}

fn omit_wrapped(job: &Job, why: String) -> Result<Value, PluginError> {
    let mut owners = preview_owners(&doc()?["metadata"]);
    let mut have = features()?;
    delete_owned_slots(&mut owners, &mut have, &wrapped_job_slots(job))?;
    Ok(json!({ "note": format!("no wrapped preview: {why}") }))
}

/// For a wrapped job, draw toolpath `name` on the cylinder as the MASSO post moves it: rebuilt
/// and placed as Export G-code does, then posted and the program read back. Cuts and rapids are
/// separate sketches of their own colours, beside the cylinder and seam. Nothing for a planar
/// job, with no host call (Machine Setup deletes wrapped drawings when the wrap goes); a note,
/// and no wrapped drawing for unsupported preview kinds or post refusals.
fn draw_wrapped(job: &Job, st: &setup::Setup, name: &str) -> Result<Value, PluginError> {
    let Some(cyl) = wrap_cylinder(st) else { return Ok(Value::Null) };
    let mut have = features()?;
    let mut owners = preview_owners(&doc()?["metadata"]);
    let names = wrapped_names(name);
    let slots = wrapped_slots(name);
    let Some(def) = job.toolpaths.iter().find(|t| t.name == name) else { return omit_wrapped(job, "the toolpath isn't in the list".into()) };
    // Export also admits one restricted open Quick Engrave. It keeps its flat drawing and
    // program; the cylinder-path preview remains deliberately scoped to Profile and Pocket.
    if job.toolpaths.len() == 1 && matches!(def.kind, Kind::QuickEngrave(_)) {
        return omit_wrapped(
            job,
            "a supported open Quick Engrave can export, but its cylinder path preview is not available; use the flat drawing and check Export G-code"
                .into(),
        );
    }
    let Some(kind) = job::wrapped_kind(&job.toolpaths) else {
        return omit_wrapped(
            job,
            format!(
                "The cylinder-path preview requires one Profile or Pocket; multi-operation export can still be posted, and a lone open Quick Engrave keeps its flat drawing (currently {} toolpaths, including {})",
                job.toolpaths.len(),
                def.kind.label()
            ),
        );
    };
    let meta = doc()?["metadata"].clone();
    let (mut ops, side) = match job::rebuild(def, &meta, st, &mut job::Models::new(), engine_run) {
        Ok(built) => built,
        Err(e) => return omit_wrapped(job, e.0),
    };
    let Some(j) = st.job.filter(|_| side == setup::Side::One) else { return omit_wrapped(job, "wrap needs one top-side operation".into()) };
    setup::place_side(&mut ops, &j, setup::Side::One);
    // The program Export G-code writes for it, read back: the preview is the posted motion.
    let kinds = vec![kind; ops.len()];
    let program = match carvepath_engine::ops::wrapped_program(&ops, "", st, &kinds) {
        Ok(program) => program,
        Err(e) => return omit_wrapped(job, format!("Export G-code would refuse it: {e}")),
    };
    let zero = st.job.map_or(setup::ZZero::Surface, |j| j.z_zero);
    let motion = match carvepath_engine::wrap_preview::posted_motion_with_datum(&program, cyl.axis, cyl.diameter, zero) {
        Ok(motion) => motion,
        Err(e) => return omit_wrapped(job, e),
    };
    let tool_diameter = ops.first().map_or(0.0, |o| o.tool.diameter);
    let d = carvepath_engine::wrap_preview::wrapped_drawing(&motion, &cyl, tool_diameter, true, WRAPPED_MAX_POINTS);
    if !d.complete {
        return omit_wrapped(
            job,
            "the whole path exceeds the preview point limit; its partial drawing was removed, and the flat drawing and G-code remain complete".into(),
        );
    }
    if d.tolerance > WRAPPED_MAX_TOLERANCE_MM {
        return omit_wrapped(
            job,
            format!(
                "drawing it within {WRAPPED_MAX_TOLERANCE_MM} mm would exceed the preview point limit (needed {} mm); the flat drawing and G-code remain complete",
                d.tolerance
            ),
        );
    }
    let cylinder = carvepath_engine::wrap_preview::cylinder_outline(&cyl);
    let seam = carvepath_engine::wrap_preview::seam_line(&cyl);
    let calls = sketch_calls(&slots[0], &d.cuts, &owners, &have)
        + sketch_calls(&slots[1], &d.rapids, &owners, &have)
        + sketch_calls("cylinder", &cylinder, &owners, &have)
        + sketch_calls("seam", &seam, &owners, &have)
        + 1; // persist all four stable IDs together
    let available = WRAPPED_MAX_CALLS.min(HOST_MAX_CALLS.saturating_sub(host_calls() + WRAPPED_CALL_RESERVE));
    if calls > available {
        return omit_wrapped(
            job,
            format!("the whole path needs {calls} drawing calls, above the {available} available; the flat drawing and G-code remain complete"),
        );
    }
    let (cuts, cut_lines) = draw_sketch(&slots[0], &names[0], &d.cuts, Some(CUT_COLOR), &mut owners, &mut have)?;
    let (rapids, rapid_lines) = draw_sketch(&slots[1], &names[1], &d.rapids, Some(RAPID_COLOR), &mut owners, &mut have)?;
    // Use the preflighted geometry so the call estimate matches what gets drawn.
    let (cylinder, _) = draw_sketch("cylinder", CYLINDER_SKETCH, &cylinder, Some(CYLINDER_COLOR), &mut owners, &mut have)?;
    let (seam, _) = draw_sketch("seam", SEAM_SKETCH, &seam, Some(SEAM_COLOR), &mut owners, &mut have)?;
    write_preview_owners(&owners)?;
    let k = j.units.mm();
    let diameter = (cyl.diameter / k * 10000.0).round() / 10000.0;
    let mut reply = json!({
        "cuts": cuts,
        "rapids": rapids,
        "cylinder": cylinder,
        "seam": seam,
        "lines": cut_lines + rapid_lines,
        "note": format!(
            "Toolpath preview only, not a material removal simulation: the tool tip's path on the Ø{diameter} {} cylinder as the MASSO post moves it, cuts in blue and rapids in orange, with the seam (A0) in red. Rapids are drawn straight in X and A.",
            word(j.units)
        ),
    });
    if d.tolerance > 0.0 {
        reply["simplified_mm"] = json!(d.tolerance);
    }
    Ok(reply)
}

/// Each operation's summary, its warnings with those against the material (`reach`: where
/// the operations that cut the job's material reach, by name, in the design's coordinates).
fn summary(ops: &[Operation], reach: &[setup::Reach], st: &setup::Setup) -> Value {
    let job = planar_job(st);
    json!(
        ops.iter()
            .map(|o| {
                let mut w = setup::check_tools(std::slice::from_ref(o));
                if let (Some(j), Some(at)) = (&job, reach.iter().find(|r| r.name == o.name)) {
                    w.extend(at.notes(j));
                }
                json!({
                    "operation": o.name,
                    "tool": o.tool.name(),
                    "chip_load_mm": o.tool.chip_load().map(|c| (c * 10000.0).round() / 10000.0),
                    "warning": Some(w.join("; ")).filter(|w| !w.is_empty()),
                    "passes": o.passes.len(),
                    "deepest_mm": (o.deepest() * 1000.0).round() / 1000.0,
                    "cut_length_mm": (o.cut_length() * 10.0).round() / 10.0,
                })
            })
            .collect::<Vec<_>>()
    )
}

/// The Job Setup a toolpath's depth and extent are checked against: a planar job's (a wrapped
/// job has the cylinder's own limits).
pub(crate) fn planar_job(st: &setup::Setup) -> Option<setup::JobSetup> {
    st.job.filter(|_| st.machine.is_none_or(|m| m.wrap_diameter.is_none()))
}

/// A saved toolpath's warnings against the material, for its reply's `warning`: cuts into the
/// bed and off the material, and whether Export G-code will refuse it.
fn material_warning(reach: &[setup::Reach], st: &setup::Setup) -> Option<String> {
    let j = planar_job(st)?;
    let mut w: Vec<String> = reach.iter().flat_map(|r| r.notes(&j)).collect();
    if let Err(e) = setup::check_cut_through(reach, &j) {
        w.push(format!("Export G-code will refuse it: {e}"));
    }
    Some(w.join("; ")).filter(|w| !w.is_empty())
}

/// The design's toolpaths for a reply, each with what it is made from under `source`.
fn toolpath_list(job: &Job, source: &str) -> Value {
    json!(job.toolpaths.iter().map(|t| json!({ "name": t.name, "type": t.kind.label(), source: t.sketch })).collect::<Vec<_>>())
}

/// A lighter copy of a 3D toolpath for its drawing: finishing with about 60 raster lines across
/// `span` mm, so the drawing stays readable and quick to make.
fn for_drawing(def: &ToolpathDef, span: f64) -> ToolpathDef {
    let mut light = def.clone();
    if let Kind::Finishing3d(f) = &mut light.kind {
        let lines_step = (span / 60.0).max(f.tool.stepover_width());
        f.tool.stepover = (lines_step / f.tool.stepover_base()).min(1.0);
    }
    light
}

// ------------------------------------------------------------ definitions ----

/// The toolpath's settings, with a library tool's exact shape, flutes and number when the form
/// names one ("tool").
fn kind_for(t: &Toolpath, p: &Value) -> Result<Kind, PluginError> {
    let detail = read_setup()?.job.map_or(1.0, |j| j.resolution.detail());
    let mut kind = form::toolpath_kind_from_form(t, p, detail)?;
    if let Some(tool) = tooldb::lookup(p)? {
        kind.use_library_tool(&tool).map_err(|e| bad("tool", e.0))?;
    }
    // A V-carve's or an inlay's clearing end mill from the Tool Database: its number, name, size
    // and feeds.
    if matches!(t.kind, "inlay" | "carve")
        && let Some(tool) = tooldb::lookup_field(p, "clear_tool")?
    {
        kind.use_library_clear_tool(&tool).map_err(|e| bad("clear_tool", e.0))?;
    }
    Ok(kind)
}

/// A new toolpath's definition: named as the form says, else afresh.
fn new_def(job: &Job, kind: Kind, p: &Value, sketch: String, profiles: Vec<usize>, curves: Vec<String>, form: &Value) -> ToolpathDef {
    // A leading "#" is left off: the Toolpaths panel's Total row is "#total".
    let name = text(p, "name")
        .map(|n| n.trim_start_matches('#').trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| job.fresh_name(kind.label()));
    // The form, named as saved, so reopening it replaces this toolpath.
    let mut form = form.clone();
    form["params"]["name"] = json!(name);
    ToolpathDef {
        name,
        sketch,
        profiles,
        follow: None,
        picked_from: None,
        curves,
        drawn: Some(flag(p, "preview", true)),
        form: Some(form),
        start_depth: 0.0,
        kind,
    }
}

/// Save `def` in the design's list together with `values` (images or models it keeps, the setup)
/// in one write, then draw it (`shown`, in `plane`'s coordinates) or delete an earlier drawing.
/// Save a toolpath, with how long its `ops` take as a file of their own and where they reach
/// (`reach`, cut on `side`: in the design's coordinates), and draw it
/// (`shown`) or remove its drawing.
fn store(
    job: &mut Job,
    st: &setup::Setup,
    def: ToolpathDef,
    ops: &[Operation],
    mut values: Map<String, Value>,
    shown: Option<(Cow<[Operation]>, Plane)>,
    (side, reach): (setup::Side, &[setup::Reach]),
) -> Result<Value, PluginError> {
    let name = def.name.clone();
    job.upsert(def);
    job.seconds.insert(name.clone(), setup::estimate_ops(ops, st, side).seconds);
    // Where it reaches, for the Toolpaths panel to check against the Job Setup as it changes.
    job.reach.insert(name.clone(), reach.to_vec());
    // What it couldn't do (shapes the tool does not fit in), for the Toolpaths panel's Status.
    job.set_warnings(&name, ops);
    // What it was made from, to tell later when the design has moved on (see the Toolpaths panel).
    if let Some(def) = job.toolpaths.iter().find(|t| t.name == name)
        && let Ok(f) = carvepath_engine::job::sources_fingerprint(def, st, &mut Default::default(), engine_run)
    {
        job.sources.insert(name.clone(), f);
    }
    values.extend(job_values(job, st));
    set_metadata(values)?;
    match shown {
        Some((ops, plane)) => {
            let mut reply = draw_preview(&name, &ops, &plane)?;
            let wrapped = match draw_wrapped(job, st, &name) {
                Ok(wrapped) => wrapped,
                Err(e) => {
                    // Best-effort cleanup for a drawing error returned to the plugin. SolidCraft
                    // may abort the whole step on a host-command error before this can return.
                    let _ = run("sketch.finish", json!({}));
                    if let Ok(mut have) = features() {
                        let mut owners = preview_owners(&doc()?["metadata"]);
                        let _ = delete_owned_slots(&mut owners, &mut have, &wrapped_job_slots(job));
                    }
                    json!({ "note": format!("no wrapped preview: drawing failed ({}); the flat drawing and toolpath were saved", error_text(&e)) })
                }
            };
            if !wrapped.is_null() {
                reply["wrapped"] = wrapped;
            }
            Ok(reply)
        }
        None => delete_preview(&name).map(|()| Value::Null),
    }
}

/// The design's metadata as it will be once anything kept under the V-Carve plugin's keys
/// has moved to Carvepath's, and the values that move it. Writes merge these values in, so
/// the old and new copies never both count against the design's 256 KiB of properties.
fn migrated_metadata() -> Result<(Value, Map<String, Value>), PluginError> {
    let meta = run("document.metadata", json!({}))?["metadata"].clone();
    let (mut meta, mut values) = carvepath_engine::store::migrate(&meta, img::LEGACY_IMAGES_KEY, img::IMAGES_KEY);
    let caches = carvepath_engine::store::drop_all(&meta, relief::LEGACY_CACHE_KEY);
    carvepath_engine::store::apply(&mut meta, &caches);
    values.extend(caches);
    // The app checks its size limit after each key it sets, in key order, and the new keys sort
    // before the old ones: removing the old copies first keeps a full design under the limit.
    let removals: Map<String, Value> = values.iter().filter(|(_, v)| v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect();
    if !removals.is_empty() {
        set_metadata(removals)?;
        values.retain(|_, v| !v.is_null());
    }
    Ok((meta, values))
}

/// Read an image from the granted "images" folder and shrink it to fit beside the other images the
/// job uses. Returns it with the metadata values that keep it in the design, where the exporter
/// finds it.
fn read_image(place: &ImagePlace, job: &Job, replacing: &str) -> Result<(Gray, Map<String, Value>), PluginError> {
    // A dialog's live preview runs without folder grants (and a refused read ends the run): use the
    // copy of the picture kept in the design.
    if in_preview() {
        let meta = run("document.metadata", json!({}))?["metadata"].clone();
        let g = img::kept_image(&meta, &img::image_key(&place.image)).ok_or_else(|| {
            bad("image", format!("the preview can't open {} from the images folder; press OK to make the toolpath, and later previews use the copy kept in the design", place.image))
        })?;
        return Ok((g, Map::new()));
    }
    let bytes = craft::plugin::files::read_file("images", place.image.trim()).map_err(|e| match e {
        PluginError::LimitExceeded(m) => {
            bad("image", format!("{}: too big to read ({m}); a plugin reads files up to about 1 MiB: save it smaller (or as JPEG)", place.image))
        }
        other => other,
    })?;
    let g = Gray::decode(&bytes).map_err(|e| bad("image", format!("{}: {}", place.image, e.0)))?;
    let key = img::image_key(&place.image);
    let others: Vec<String> = job
        .toolpaths
        .iter()
        .filter(|t| t.name != replacing)
        .filter_map(|t| t.kind.image())
        .map(|p| img::image_key(&p.image))
        .filter(|k| *k != key)
        .collect();
    let (meta, mut values) = migrated_metadata()?;
    let kept = img::for_keeping(&g, img::budget_for(&meta, &others));
    values.extend(img::keep_image(&meta, &key, &kept, &others));
    Ok((kept, values))
}

/// Create or replace a toolpath made from an image.
fn save_image_toolpath(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    let kind = with_boundary_picks(kind_for(t, p)?, p)?;
    let place = kind.image().cloned().ok_or_else(|| bad("image", "this toolpath is not made from an image"))?;
    let (mut job, mut st) = read_job_setup()?;
    let def = new_def(&job, kind, p, place.image.clone(), Vec::new(), Vec::new(), form);
    // An image has no underside: side 2 is for bodies.
    carvepath_engine::sides::side_job(&def.name, def.kind.cut_side(), true, &st).map_err(|e| bad("side", e.0))?;
    let (g, mut values) = read_image(&place, &job, &def.name)?;
    if let Some(img) = match &def.kind {
        Kind::Roughing3d(r) => r.image.as_ref(),
        Kind::Finishing3d(f) => f.image.as_ref(),
        _ => None,
    } && record_model_thickness(&mut st, img.depth)
    {
        values.extend(setup_values(&st));
    }
    let placed = job::with_model_gap(&def, &st);
    let area = boundary_area(&placed, &st)?;
    let ops = job::compute_image_in(&placed, &g, &area).map_err(|e| bad("settings", e.to_string()))?;
    let shown = if flag(p, "preview", true) {
        let light = for_drawing(&placed, place.width.max(place.height(&g)));
        let shown = job::compute_image_in(&light, &g, &area).map_err(|e| bad("settings", e.to_string()))?;
        Some((relief::thin_for_preview(&shown, 12_000).into(), Plane::xy(0.0)))
    } else {
        None
    };
    let name = def.name.clone();
    let reach: Vec<setup::Reach> = ops.iter().map(setup::Reach::of).collect();
    let preview = store(&mut job, &st, def, &ops, values, shown, (setup::Side::One, &reach))?;
    Ok(json!({
        "saved": name,
        "image": { "file": place.image, "kept_pixels": [g.w, g.h], "size_mm": [place.width, (place.height(&g) * 1000.0).round() / 1000.0], "at": [place.x, place.y] },
        "operations": summary(&ops, &reach, &st),
        "warning": material_warning(&reach, &st),
        "preview": preview,
        "toolpaths": toolpath_list(&job, "source"),
    }))
}

/// The body to machine: the one named, else the only visible body.
fn pick_body(p: &Value) -> Result<String, PluginError> {
    // A body picked in the view: [{type: body, name}].
    if let Some(n) = p.get("body").and_then(Value::as_array).and_then(|a| a.first()).and_then(|b| b["name"].as_str()).filter(|n| !n.is_empty()) {
        return Ok(n.to_string());
    }
    if let Some(n) = text(p, "body") {
        return Ok(n.to_string());
    }
    let doc = run("document.inspect", json!({ "timeline": false }))?;
    let names: Vec<String> = doc["bodies"]
        .as_array()
        .map(|a| a.iter().filter(|b| b["visible"].as_bool() != Some(false)).filter_map(|b| b["name"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    match names.as_slice() {
        [] => Err(bad("body", "the design has no visible body to machine; insert a model (mesh or solid) first")),
        [one] => Ok(one.clone()),
        _ => Err(bad("body", format!("several bodies could be meant; name one: {}", names.join(", ")))),
    }
}

/// `run` for the engine: a host command, its failure as the engine's error.
pub(crate) fn engine_run(cmd: &str, params: Value) -> Result<Value, carvepath_engine::Error> {
    run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {}", error_text(&e))))
}

/// Read a body into a height map for a 3D toolpath. A map read by rays (slow) is kept in the
/// design so exports needn't read it again: returned with the metadata values that keep it.
fn read_model(body: &str, src: &relief::ReliefSource, tool_diameter: f64) -> Result<(relief::ReadModel, Map<String, Value>), PluginError> {
    let (cached, mut values) = migrated_metadata()?;
    let r = carvepath_engine::sides::read_body(src, body, tool_diameter, &cached, |cmd, params| {
        run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {}", error_text(&e))))
    })
    .map_err(|e| bad("body", format!("{body}: {}", e.0)))?;
    if r.by == relief::ReadBy::Rays {
        values.extend(relief::cache_with(&cached, &r.key, &r.map));
    }
    Ok((r, values))
}

/// Create or replace a 3D toolpath, machining a body.
fn save_relief(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    let kind = with_boundary_picks(kind_for(t, p)?, p)?;
    let body = pick_body(p)?;
    let (src, tool_d) = kind.relief().map(|(s, d)| (s.clone(), d)).ok_or_else(|| bad("body", "this toolpath is not made from a body"))?;
    let (mut job, mut st) = read_job_setup()?;
    // Side 2 needs a double-sided Job Setup: its flip turns the model over. Checked before the
    // (possibly slow) read.
    let label = text(p, "name").unwrap_or(kind.label()).to_string();
    let turn = carvepath_engine::sides::side_job(&label, src.side, false, &st).map_err(|e| bad("side", e.0))?;
    let (rm, mut values) = read_model(&body, &src, tool_d)?;
    let mut hm = rm.map;
    // The Job Setup's model position lowers the model in the material.
    if record_model_thickness(&mut st, setup::model_depth(&hm) - src.top_offset) {
        values.extend(setup_values(&st));
    }
    let gap = setup::gap_for_map(&hm, src.top_offset, &st);
    setup::lower_model(&mut hm, gap);
    let def = new_def(&job, kind, p, body.clone(), Vec::new(), Vec::new(), form);
    let area = boundary_area(&def, &st)?;
    let (ops, side) = carvepath_engine::sides::relief_ops_in(&def, &hm, turn.as_ref(), &area).map_err(|e| bad("settings", e.to_string()))?;
    let shown = if flag(p, "preview", true) {
        let light = for_drawing(&def, ((hm.nx.max(hm.ny) - 1) as f64) * hm.d);
        // Drawn as cut, on the face it cuts: side 1's Z0 is the top of the material, the design's
        // XY plane, as for every other toolpath and the Job material drawing (the G-code's Z0);
        // side 2's is the material's underside, the path as it runs on the turned-over material.
        let face = match &turn {
            Some(j) => carvepath_engine::sides::turned_map(&hm, j),
            None => hm.clone(),
        };
        let face_area = turn.as_ref().map_or_else(|| area.clone(), |j| carvepath_engine::sides::turned_area(&area, j));
        let shown = compute_relief_in(&light, &face, &face_area).map_err(|e| bad("settings", e.to_string()))?;
        Some((relief::thin_for_preview(&shown, 12_000).into(), carvepath_engine::sides::face_plane(turn.as_ref())))
    } else {
        None
    };
    let name = def.name.clone();
    let reach: Vec<setup::Reach> = ops.iter().map(setup::Reach::of).collect();
    let preview = store(&mut job, &st, def, &ops, values, shown, (side, &reach))?;
    let read_by = match rm.by {
        relief::ReadBy::Mesh => "mesh",
        relief::ReadBy::Rays => "rays (kept in the design for export)",
        relief::ReadBy::Cache => "kept from an earlier read",
    };
    Ok(json!({
        "saved": name,
        "body": body,
        "side": src.side.number(),
        "model_samples": { "grid": [hm.nx, hm.ny], "spacing_mm": (hm.d * 10000.0).round() / 10000.0, "read_by": read_by },
        "note": rm.note,
        "operations": summary(&ops, &reach, &st),
        "warning": material_warning(&reach, &st),
        "preview": preview,
        "toolpaths": toolpath_list(&job, "source"),
    }))
}

/// Shapes picked in the view: their sketch (None when nothing was picked), the closed profiles'
/// indices in it and the curves' ids.
#[derive(Default)]
struct Picks {
    sketch: Option<Value>,
    profiles: Vec<usize>,
    curves: Vec<String>,
}

/// The profiles picked in the view (`profiles`, from a selection field). All must be in one sketch.
fn picked_profiles(p: &Value) -> Result<Picks, PluginError> {
    picked_in(p, "profiles")
}

/// The shapes picked in the view in the selection field `field`. All must be in one sketch.
fn picked_in(p: &Value, field: &str) -> Result<Picks, PluginError> {
    let bad = |reason: &str| bad(field, reason);
    let Some(picks) = p.get(field).and_then(Value::as_array).filter(|a| !a.is_empty()) else { return Ok(Picks::default()) };
    let mut sketch: Option<Value> = None;
    let mut indices = Vec::new();
    let mut curves = Vec::new();
    for pick in picks {
        let Some(sk) = pick.get("sketch").filter(|v| !v.is_null()) else {
            return Err(bad("pick shapes in a sketch"));
        };
        match &sketch {
            Some(s) if s != sk => return Err(bad("the picks are in different sketches: pick them in one sketch")),
            _ => sketch = Some(sk.clone()),
        }
        // A closed profile ({type: profile, index}) or a sketch curve ({type: external_sketch_curve, id}).
        if let Some(i) = pick.get("index").and_then(Value::as_u64) {
            if !indices.contains(&(i as usize)) {
                indices.push(i as usize);
            }
        } else if let Some(id) = pick.get("id").and_then(Value::as_str) {
            if !curves.iter().any(|c| c == id) {
                curves.push(id.to_string());
            }
        } else {
            return Err(bad("pick closed profiles or lines of a sketch"));
        }
    }
    Ok(Picks { sketch, profiles: indices, curves })
}

/// A 3D toolpath's Sketch boundary with the shapes picked for it (`boundary_profiles`): their
/// sketch's name and profile indices. Other boundaries are left as they are.
fn with_boundary_picks(mut kind: Kind, p: &Value) -> Result<Kind, PluginError> {
    let b = match &mut kind {
        Kind::Roughing3d(r) => &mut r.boundary,
        Kind::Finishing3d(f) => &mut f.boundary,
        _ => return Ok(kind),
    };
    if b.kind != relief::BoundaryKind::Sketch {
        return Ok(kind);
    }
    let Picks { sketch, profiles, curves } = picked_in(p, "boundary_profiles")?;
    let Some(sketch_ref) = sketch else {
        return Err(bad("boundary_profiles", "pick the closed shapes to machine inside (a sketch's profiles) in the view"));
    };
    if !curves.is_empty() || profiles.is_empty() {
        return Err(bad("boundary_profiles", "pick closed shapes (profiles), not lines"));
    }
    let inspected = run("sketch.inspect", json!({ "sketch": sketch_ref }))?;
    let sketch = parse_sketch(&inspected.to_string()).map_err(|e| bad("boundary_profiles", e.to_string()))?;
    b.profile_curves = profiles
        .iter()
        .map(|index| {
            sketch
                .profiles
                .iter()
                .find(|profile| profile.index == *index)
                .map(|profile| profile.curves.clone())
                .ok_or_else(|| bad("boundary_profiles", "a picked profile changed: pick its closed shape again"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    b.sketch_id = inspected["id"].as_u64();
    b.sketch_profile_count = sketch.profiles.len();
    b.sketch = sketch.name;
    b.profiles = profiles;
    Ok(kind)
}

/// What a 3D toolpath's machining boundary is resolved against: the Job Setup's material and
/// its boundary sketch's shapes.
fn boundary_area(def: &ToolpathDef, st: &setup::Setup) -> Result<relief::Area, PluginError> {
    job::relief_area(def, st, engine_run).map_err(|e| bad("boundary_profiles", e.to_string()))
}

/// Create or replace a toolpath cut from a sketch.
fn save_toolpath(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    let kind = kind_for(t, p)?;
    let Picks { sketch: picked_sketch, profiles, curves } = picked_profiles(p)?;
    let sketch_ref = match picked_sketch {
        Some(s) => s,
        None => pick_sketch(p, t.source == Source::Curves)?,
    };
    let inspected = run("sketch.inspect", json!({ "sketch": sketch_ref }))?;
    let plane = Plane::of_sketch(&inspected).ok_or_else(|| bad("sketch", "sketch.inspect gave no world_plane"))?;
    let sketch = parse_sketch(&inspected.to_string()).map_err(|e| bad("sketch", e.to_string()))?;
    let (job, st) = read_job_setup()?;
    let mut def = new_def(&job, kind, p, sketch.name.clone(), profiles, curves, form);
    // Every profile of a text or of the sketch: the toolpath follows its edits from now on.
    def.keep_picks(&sketch).map_err(|e| bad("profiles", e.to_string()))?;
    // Where the cut begins, below the top (the floor of a recess), for the kinds that can.
    if def.kind.takes_start_depth() {
        def.start_depth = num(p, "start_depth", 0.0)?;
        if def.start_depth != 0.0 && st.machine.is_some_and(|m| m.wrap_diameter.is_some()) {
            return Err(bad("start_depth", "a wrapped (rotary) job cuts from the cylinder's surface: set the start depth to 0"));
        }
    }
    save_sketch_toolpath(def, &sketch, plane, job, &st, flag(p, "preview", true))
}

/// Save a toolpath cut from `sketch`, on `plane`, in `job`'s list, and draw it (`draw`) or remove
/// its drawing.
fn save_sketch_toolpath(def: ToolpathDef, sketch: &Sketch, plane: Plane, mut job: Job, st: &setup::Setup, draw: bool) -> Result<Value, PluginError> {
    // Compute now: it checks the settings against the geometry before saving.
    let ops = compute(&def, sketch).map_err(|e| bad("settings", e.to_string()))?;
    let name = def.name.clone();
    // In the design's coordinates, as Export G-code reads them, for the warnings against the
    // material (a sketch off the XY plane is refused there).
    // A two-blank inlay's plug is cut from its own blank, as Export G-code checks it.
    let mut placed: Vec<Operation> = ops.iter().filter(|o| job::cuts_job_material(&def, o)).cloned().collect();
    let reach: Vec<setup::Reach> = match job::to_machine(&mut placed, plane.origin, plane.x_dir, plane.y_dir) {
        Ok(()) => placed.iter().map(setup::Reach::of).collect(),
        Err(_) => Vec::new(),
    };
    // A large job's passes take much of the plugin's memory: no copy is kept longer than needed.
    drop(placed);
    let shown = draw.then_some((Cow::Borrowed(&ops[..]), plane));
    let preview = store(&mut job, st, def, &ops, Map::new(), shown, (setup::Side::One, &reach))?;
    Ok(json!({
        "saved": name,
        "sketch": sketch.name,
        "operations": summary(&ops, &reach, st),
        "warning": material_warning(&reach, st),
        "preview": preview,
        "toolpaths": toolpath_list(&job, "sketch"),
    }))
}

/// Stock preparation has no sketch selection: its measured blank and target are rebuilt from
/// the saved settings and the current setup on every export and redraw.
fn save_rounding(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    let (mut job, st) = read_job_setup()?;
    if !job.toolpaths.is_empty() && (job.toolpaths.len() != 1 || !matches!(job.toolpaths[0].kind, Kind::Rounding(_))) {
        return Err(bad("toolpaths", "rounding must be the only operation on this square blank"));
    }
    let kind = kind_for(t, p)?;
    let Kind::Rounding(params) = &kind else {
        return Err(bad("settings", "the selected form is not square-stock rounding"));
    };
    let plan = carvepath_engine::ops::rounding_plan(params, &st).map_err(|e| bad("settings", e))?;
    // Check the actual posted precision before storing a job that cannot export safely.
    carvepath_engine::ops::rounding_program(params, "", &st).map_err(|e| bad("settings", e))?;
    let mut def = new_def(&job, kind, p, String::new(), Vec::new(), Vec::new(), form);
    let name = def.name.clone();
    if job.toolpaths.first().is_some_and(|old| old.name != name) {
        return Err(bad("name", "edit the existing rounding operation under its saved name before replacing it"));
    }
    let preview = flag(p, "preview", true);
    def.drawn = Some(preview);
    job.upsert(def);
    let tool = job.toolpaths[0].kind.tool();
    let pass_count = plan.levels.len() * plan.angles.len();
    let seconds = pass_count as f64 * (60.0 * (plan.clearance - plan.radius) / tool.plunge_feed + 60.0 * plan.length / tool.feed);
    job.seconds.insert(name.clone(), seconds);
    if let Ok(fp) = job::sources_fingerprint(&job.toolpaths[0], &st, &mut Default::default(), engine_run) {
        job.sources.insert(name.clone(), fp);
    }
    write_job(&job, &st)?;
    let drawing = if preview {
        draw_rounding_preview(&name, &st, &plan)?
    } else {
        delete_preview(&name)?;
        Value::Null
    };
    Ok(
        json!({ "saved": name, "operations": [{"passes": pass_count, "tool": tool.name()}], "preview": drawing, "toolpaths": toolpath_list(&job, "stock") }),
    )
}

/// Read an explicitly selected JSON grid, validate it, and keep its complete source in the
/// saved operation. Redraw Changed reads the file again after it is replaced.
fn save_rotary_relief(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    if in_preview() {
        return Ok(json!({"note": "Press OK to read and validate the selected radius grid."}));
    }
    let (mut job, st) = read_job_setup()?;
    if !job.toolpaths.is_empty() && (job.toolpaths.len() != 1 || !matches!(job.toolpaths[0].kind, Kind::RotaryRelief(_))) {
        return Err(bad("toolpaths", "rotary relief must be the only operation"));
    }
    let Kind::RotaryRelief(mut params) = kind_for(t, p)? else {
        return Err(bad("settings", "expected rotary relief"));
    };
    let file = params.grid_file.trim();
    if file.is_empty() || file.contains(['/', '\\']) || !file.ends_with(".json") {
        return Err(bad("grid_file", "select a .json radius grid in the images folder"));
    }
    let bytes = craft::plugin::files::read_file("images", file)?;
    params.grid = serde_json::from_slice(&bytes).map_err(|e| bad("grid_file", format!("invalid radius grid: {e}")))?;
    params.grid.validate().map_err(|e| bad("grid_file", e))?;
    let code = carvepath_engine::ops::rotary_relief_program(&params, "", &st).map_err(|e| bad("settings", e))?;
    let mut def = new_def(&job, Kind::RotaryRelief(params.clone()), p, String::new(), Vec::new(), Vec::new(), form);
    let name = def.name.clone();
    if job.toolpaths.first().is_some_and(|old| old.name != name) {
        return Err(bad("name", "edit the existing rotary relief under its saved name before replacing it"));
    }
    let preview = flag(p, "preview", true);
    def.drawn = Some(preview);
    job.upsert(def);
    if job.metadata_value(&st).to_string().len() > 64 * 1024 {
        return Err(bad("grid_file", "this grid snapshot exceeds SolidCraft's 64 KiB design-metadata limit"));
    }
    let seconds: f64 =
        code.lines().filter(|line| line.starts_with("G1 ")).filter_map(|line| line.rsplit_once('F')?.1.parse::<f64>().ok()).map(|f| 60.0 / f).sum();
    job.seconds.insert(name.clone(), seconds);
    if let Ok(fp) = job::sources_fingerprint(&job.toolpaths[0], &st, &mut Default::default(), engine_run) {
        job.sources.insert(name.clone(), fp);
    }
    // Draw into a new sketch while the saved source and its owned drawing still agree. Commit
    // the new source and owner together only after drawing succeeds. An orphan from a failed
    // sketch call cannot become the toolpath's owned preview or change its export.
    let mut owners = preview_owners(&doc()?["metadata"]);
    let mut have = features()?;
    let slot = format!("flat:{name}");
    let old = owned_feature(&owners, &have, &slot).map(|feature| feature.id);
    let drawing = if preview {
        let lines = rotary_relief_preview_lines(&st, &params)?;
        let pending = format!("pending:{name}");
        let (sketch, _) = draw_sketch(&pending, &format!("{name} toolpath"), &lines, Some(CUT_COLOR), &mut owners, &mut have)?;
        let replacement = owners.sketches.remove(&pending).ok_or_else(|| bad("preview", "the new sketch has no owner"))?;
        owners.sketches.insert(slot.clone(), replacement);
        json!({"sketch": sketch, "note": "Sampled ball-centre paths from the saved radius grid; Export G-code contains every 0.5 mm by 1 degree pass. This is a path preview, not a stock-removal simulation."})
    } else {
        owners.sketches.remove(&slot);
        Value::Null
    };
    let mut values = job_values(&job, &st);
    values.insert(PREVIEW_OWNERS_KEY.into(), json!(owners));
    set_metadata(values)?;
    if let Some(id) = old {
        // The old sketch is no longer owned. Cleanup is best effort after the atomic metadata
        // switch: a deletion failure may leave an orphan, but cannot revert the new owner.
        let _ = run("timeline.delete", json!({ "feature": id }));
    }
    Ok(json!({"saved": name, "grid_file": file, "preview": drawing, "toolpaths": toolpath_list(&job, "stock")}))
}

fn rotary_relief_preview_lines(st: &setup::Setup, p: &carvepath_engine::ops::RotaryReliefParams) -> Result<Vec<Vec<[f64; 3]>>, PluginError> {
    let cyl = wrap_cylinder(st).ok_or_else(|| bad("wrap_diameter", "rotary relief needs a cylinder"))?;
    let mut lines = Vec::new();
    for ix in (0..=80).step_by(8) {
        let x = 20.0 + ix as f64 * 0.5;
        let mut line = Vec::new();
        for a in (5..=365).step_by(6) {
            let r = p.grid.center(x, a as f64);
            line.push(cyl.at(x, a as f64, r));
        }
        lines.push(line);
    }
    Ok(lines)
}

/// A sparse placement drawing. It is labelled as a sample because thousands of full raster
/// segments would exceed SolidCraft's host-call budget; export always builds the full program.
fn draw_rounding_preview(name: &str, st: &setup::Setup, plan: &carvepath_engine::ops::RoundingPlan) -> Result<Value, PluginError> {
    let cyl = wrap_cylinder(st).ok_or_else(|| bad("wrap_diameter", "rounding needs a cylinder"))?;
    let every = (plan.angles.len() / 12).max(1);
    let lines: Vec<Vec<[f64; 3]>> = plan
        .angles
        .iter()
        .step_by(every)
        .take(13)
        .map(|a| vec![cyl.at(0.0, a.to_degrees(), plan.radius), cyl.at(plan.length, a.to_degrees(), plan.radius)])
        .collect();
    let mut owners = preview_owners(&doc()?["metadata"]);
    let mut have = features()?;
    let (sketch, _) = draw_sketch(&format!("flat:{name}"), &format!("{name} toolpath"), &lines, Some(CUT_COLOR), &mut owners, &mut have)?;
    write_preview_owners(&owners)?;
    Ok(
        json!({"sketch": sketch, "note": "Sampled final axial passes on the target cylinder; Export G-code contains every pass. This is a path placement preview, not a stock-removal simulation."}),
    )
}

/// List, remove, reorder or clear the design's toolpaths (scripts: the toolpaths-manage entry).
fn manage(p: &Value) -> Result<Value, PluginError> {
    let (mut job, st) = read_job_setup()?;
    let old_wrapped_slots = wrapped_job_slots(&job);
    let action = text(p, "action").unwrap_or("list").to_ascii_lowercase();
    let name = text(p, "name");
    let mut note = String::new();
    match action.as_str() {
        "list" => {}
        "remove" => {
            let n = name.ok_or_else(|| bad("name", "which toolpath to remove"))?;
            if !job.remove(n) {
                return Err(bad("name", format!("no toolpath called '{n}'")));
            }
            // Its preview goes too, if there is one.
            delete_preview(n)?;
            write_job(&job, &st)?;
            note = format!("removed {n}");
        }
        "move" => {
            let n = name.ok_or_else(|| bad("name", "which toolpath to move"))?;
            let pos = form::num(p, "position", 1.0)?.max(1.0) as usize - 1;
            if !job.move_to(n, pos) {
                return Err(bad("name", format!("no toolpath called '{n}'")));
            }
            write_job(&job, &st)?;
            note = format!("moved {n} to position {}", pos + 1);
        }
        "clear" => {
            job.toolpaths.clear();
            write_job(&job, &st)?;
            note = "cleared the list (preview sketches are left in place)".into();
        }
        _ => return Err(bad("action", "must be list, remove, move or clear")),
    }
    // Old builds could leave a wrapped sketch for a job that Export now refuses. Keep flat
    // drawings and the list action's existing semantics, but clear every misleading wrap.
    if action != "list" && wrap_cylinder(&st).is_some() && job::wrapped_kind(&job.toolpaths).is_none() {
        let mut owners = preview_owners(&doc()?["metadata"]);
        delete_owned_slots(&mut owners, &mut features()?, &old_wrapped_slots)?;
    }
    // "Show the material and setup above the list".
    let summary = if flag(p, "summary", false) { setup_summary(&st) } else { Value::Null };
    Ok(json!({
        "setup": summary,
        "note": note,
        "toolpaths": job.toolpaths.iter().enumerate().map(|(i, t)| json!({ "position": i + 1, "name": t.name, "type": t.kind.label(), "sketch": t.sketch })).collect::<Vec<_>>(),
    }))
}

// ------------------------------------------------------------------ setup ----

/// Draw the material as a box in a 3D sketch "Job material" (its top on the design's XY plane),
/// with X and Y arrows at X0 Y0 and a Z mark at Z0, replacing an earlier one. A wrapped job's box
/// is the one-turn sheet, and its seams (where the developed sheet's two edges meet on the
/// cylinder) are drawn on its top, running on past both ends.
fn draw_material(j: &setup::JobSetup, m: Option<setup::MachineSetup>) -> Result<Value, PluginError> {
    const NAME: &str = "Job material";
    let (x0, y0, x1, y1, t) = (j.x, j.y, j.x + j.width, j.y + j.height, j.thickness);
    let rect = |z: f64| vec![[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z], [x0, y0, z]];
    let mut lines: Vec<Vec<[f64; 3]>> = vec![rect(0.0), rect(-t)];
    for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
        lines.push(vec![[x, y, 0.0], [x, y, -t]]);
    }
    let [ox, oy] = j.origin();
    let oz = -j.z_shift();
    let a = (j.width.min(j.height) * 0.2).max(1.0);
    let h = a * 0.25;
    lines.push(vec![[ox, oy, oz], [ox + a, oy, oz]]);
    lines.push(vec![[ox + a - h, oy + h * 0.5, oz], [ox + a, oy, oz], [ox + a - h, oy - h * 0.5, oz]]);
    lines.push(vec![[ox, oy, oz], [ox, oy + a, oz]]);
    lines.push(vec![[ox - h * 0.5, oy + a - h, oz], [ox, oy + a, oz], [ox + h * 0.5, oy + a - h, oz]]);
    lines.push(vec![[ox, oy, oz], [ox, oy, oz + a]]);
    if let Some(m) = m.filter(|m| m.wrap_diameter.is_some()) {
        for seam in seam_lines(j, &m) {
            lines.push(seam.to_vec());
        }
    }
    let mut owners = preview_owners(&doc()?["metadata"]);
    let mut have = features()?;
    let (name, _) = draw_sketch("material", NAME, &lines, None, &mut owners, &mut have)?;
    write_preview_owners(&owners)?;
    Ok(json!(name))
}

/// What Draw the material shows for a setup: the sheet, and the cylinder axis its seams follow
/// when wrapped. None without a Job Setup.
fn material_drawing(s: &setup::Setup) -> Option<(setup::JobSetup, Option<setup::WrapAxis>)> {
    let seams = s.machine.filter(|m| m.wrap_diameter.is_some()).map(|m| m.wrap_axis);
    s.sheet().map(|j| (j, seams))
}

/// A material sketch was drawn before. A legacy sketch can prompt a fresh, separately named
/// drawing, but it is never enough evidence to delete or update that old feature.
fn has_material_drawing() -> Result<bool, PluginError> {
    let metadata = doc()?;
    let owners = preview_owners(&metadata["metadata"]);
    let have = features()?;
    Ok(owned_feature(&owners, &have, "material").is_some() || have.iter().any(|f| f.kind == "Sketch" && f.name == "Job material"))
}

/// A wrapped sheet's seams: its two edges around the cylinder, on its top, drawn past both ends
/// along the cylinder so they stand out from the box.
fn seam_lines(j: &setup::JobSetup, m: &setup::MachineSetup) -> [[[f64; 3]; 2]; 2] {
    let over = (j.width.min(j.height) * 0.1).max(1.0);
    match m.wrap_axis {
        setup::WrapAxis::X => [j.y, j.y + j.height].map(|y| [[j.x - over, y, 0.0], [j.x + j.width + over, y, 0.0]]),
        setup::WrapAxis::Y => [j.x, j.x + j.width].map(|x| [[x, j.y - over, 0.0], [x, j.y + j.height + over, 0.0]]),
    }
}

fn job_setup(p: &Value) -> Result<Value, PluginError> {
    let mut s = read_setup()?;
    let (position, gap) = s.model_placement();
    let base = setup::JobSetup { model_position: Some(position), model_gap: Some(gap), ..s.job.unwrap_or_default() };
    let mut j = form::job_setup_from_form(p, &base)?;
    // A wrapped job's sheet around the cylinder is one turn, whatever the form holds for it: the
    // size typed there before is kept (`JobSetup::typed`), so it comes back if the wrap is turned
    // off or the cylinder axis changes. The setup is saved with one turn there
    // (`JobSetup::saved_for`), which older exporters read as the sheet's bound.
    if let (Some(m), Some(saved)) = (s.machine.filter(|m| m.wrap_diameter.is_some()), s.job) {
        let [width, height] = saved.typed();
        match m.wrap_axis {
            setup::WrapAxis::X => j.height = height,
            setup::WrapAxis::Y => j.width = width,
        }
    }
    let j = j.saved_for(s.machine.as_ref());
    s.job = Some(j);
    s.check_axis_zero().map_err(|e| bad("z_zero", e))?;
    if let Some(m) = text(p, "material") {
        s.material_name = Some(job_material(&s, m)?);
    }
    write_setup(&s)?;
    let j = s.sheet().unwrap_or(j);
    let preview = if flag(p, "preview", true) { draw_material(&j, s.machine)? } else { Value::Null };
    let cylinder = if flag(p, "preview", true) && wrap_cylinder(&s).is_some() { draw_cylinder(&read_job()?, &s)? } else { Value::Null };
    let [ox, oy] = j.origin();
    let k = j.units.mm();
    let r = |v: f64| (v / k * 10000.0).round() / 10000.0;
    let double = j.double_sided();
    Ok(json!({
        "job_type": word(j.job_type),
        "units": word(j.units),
        "material": [r(j.width), r(j.height), r(j.thickness)],
        "material_corner": [r(j.x), r(j.y)],
        "x0_y0_at": [r(ox), r(oy)],
        "z0": match j.z_zero { setup::ZZero::Surface => "top of the material", setup::ZZero::Bed => "machine bed (underside of the material)", setup::ZZero::Axis => "cylinder axis" },
        "side_2": if double { json!({ "flip": word(j.flip), "z0_same_side": j.zero_same_side, "how": "toolpaths whose sketch faces down (on the underside), and 3D toolpaths set to side 2, cut side 2; export each side to its own file" }) } else { Value::Null },
        "modeling_resolution": word(j.resolution),
        "preview": preview,
        "rotary_preview": cylinder,
        "note": "G-code from File › Export now uses this setup; existing toolpaths need no change.",
    }))
}

/// Keep the 3D model's thickness for the Job Setup to show. Whether it changed (and so needs
/// writing).
fn record_model_thickness(s: &mut setup::Setup, mm: f64) -> bool {
    let mm = (mm * 1000.0).round() / 1000.0;
    let changed = mm > 0.0 && s.model_thickness != Some(mm);
    if changed {
        s.model_thickness = Some(mm);
    }
    changed
}

fn material_setup(p: &Value) -> Result<Value, PluginError> {
    let initial_doc = doc()?;
    if let Some((axis, stuck)) = setup::dropped_wrap(&initial_doc["metadata"]) {
        return restore_wrap(p, &initial_doc["metadata"], axis, stuck);
    }
    // Keep even paths with temporarily absent drawings and update both keys in one undo step.
    let (job, mut s) = Job::from_metadata(&initial_doc["metadata"]).map_err(|e| bad("toolpaths", e))?;
    let m = form::machine_setup_from_form(p, &s.job.unwrap_or_default(), &s.machine_or_default())?;
    let old = s.machine;
    // The diameter and axis size the sheet around the cylinder (`Setup::sheet`). Toolpaths are
    // fingerprinted with the Machine Setup, so a change marks them Changed: Redraw.
    let before = material_drawing(&s);
    s.machine = Some(m);
    // Keep a saved underside list's tag and setup compatible. Retagging it as rotary would make
    // an older exporter treat its side-2 paths as top-side paths.
    for def in &job.toolpaths {
        carvepath_engine::sides::side_job(&def.name, def.kind.cut_side(), false, &s).map_err(|e| bad("side", e.0))?;
    }
    // Saved with one turn around the cylinder (or the typed size again once planar), in the
    // same write as the Machine Setup.
    s.job = s.job.map(|j| j.saved_for(s.machine.as_ref()));
    s.check_axis_zero().map_err(|e| bad("z_zero", e))?;
    // Compared once the job is saved as it will be: turning the wrap off restores the typed size
    // and drops the seams, which the old one-turn job alone would not show.
    let resized = material_drawing(&s) != before;
    keep_laser_setup(p, &job, &mut s)?;
    let mut values = setup_values(&s);
    values.extend(job_values_for_setup(&job, old, &s).unwrap_or_default());
    set_metadata(values)?;
    // The cylinder follows the wrap diameter and axis. Toolpaths redraw after their setup
    // fingerprint changes; clearing the wrap removes their old wrapped sketches at once.
    let mut reply = json!({ "summary": setup_summary(&s) });
    let was_wrapped = old.is_some_and(|o| o.wrap_diameter.is_some());
    if flag(p, "preview", true) && (was_wrapped || m.wrap_diameter.is_some()) {
        reply["rotary_preview"] = draw_cylinder(&job, &s)?;
    }
    // Update an owned material sketch, or add a separate drawing beside an unowned one.
    // A user or legacy sketch with the preferred name is never replaced.
    let mut preview = Value::Null;
    if let Some((j, _)) = material_drawing(&s).filter(|_| resized && !in_preview())
        && has_material_drawing()?
    {
        preview = draw_material(&j, s.machine)?;
    }
    reply["preview"] = preview;
    Ok(reply)
}

/// The Laser section: kept once a laser toolpath exists or a value differs from the defaults,
/// so a router-only design's setup stays as it was.
fn keep_laser_setup(p: &Value, job: &Job, s: &mut setup::Setup) -> Result<(), PluginError> {
    let l = form::laser_setup_from_form(p, &s.laser_or_default())?;
    let lasers = job.toolpaths.iter().any(|t| t.kind.tool().is_laser());
    if s.laser.is_some() || lasers || l != carvepath_engine::laser::LaserSetup::default() {
        s.laser = Some(l);
    }
    Ok(())
}

/// The Machine Setup tick that restores a cylinder along `axis` an older build dropped.
fn restore_key(axis: setup::WrapAxis) -> &'static str {
    if axis.is_x() { "restore_x_wrap" } else { "restore_y_wrap" }
}

/// Machine Setup on a design whose cylinder an older build dropped (`setup::dropped_wrap`):
/// only an explicit complete wrap along the tagged axis is accepted. The toolpath list and
/// order stay as saved. Material, cylinder and seam drawings follow the restored setup,
/// replacing a prior feature only when its stable ownership matches.
fn restore_wrap(p: &Value, metadata: &Value, axis: setup::WrapAxis, stuck: setup::Setup) -> Result<Value, PluginError> {
    let before = material_drawing(&stuck);
    let (s, job) = restored_wrap(p, metadata, axis, stuck)?;
    set_metadata(setup_values(&s))?;
    let resized = material_drawing(&s) != before;
    let mut preview = Value::Null;
    if let Some((j, _)) = material_drawing(&s).filter(|_| resized && !in_preview())
        && has_material_drawing()?
    {
        preview = draw_material(&j, s.machine)?;
    }
    // A restored diameter changes the cylinder's radius even when the saved toolpath still
    // needs a manual Redraw. The cylinder and A0 seam belong to the setup, so update them now.
    let rotary_preview = draw_cylinder(&job, &s)?;
    let names: Vec<&str> = job.toolpaths.iter().map(|t| t.name.as_str()).collect();
    Ok(json!({
        "summary": setup_summary(&s),
        "preview": preview,
        "rotary_preview": rotary_preview,
        "restored": format!(
            "MASSO cylinder along {} restored. Toolpaths kept as they were: {}",
            word(axis).to_uppercase(),
            if names.is_empty() { "none yet".to_string() } else { names.join(", ") }
        ),
    }))
}

/// The setup `restore_wrap` writes, and the toolpaths the design then reads with it.
fn restored_wrap(p: &Value, metadata: &Value, axis: setup::WrapAxis, stuck: setup::Setup) -> Result<(setup::Setup, Job), PluginError> {
    let a = word(axis).to_uppercase();
    let key = restore_key(axis);
    if !flag(p, key, false) {
        return Err(bad(key, setup::stored(metadata).err().unwrap_or_default()));
    }
    // Ticking the other cylinder's restore too is a contradiction, not a choice to resolve here.
    let other = restore_key(if axis.is_x() { setup::WrapAxis::Y } else { setup::WrapAxis::X });
    if flag(p, other, false) {
        return Err(bad(
            other,
            format!("this design's toolpaths were saved for a MASSO cylinder along {a}: tick only Restore the cylinder along {a}"),
        ));
    }
    // A complete replacement: the axis and diameter are named, not left to the stored setup (the
    // dialog sends every field it shows; a script must name both).
    for k in ["wrap_axis", "wrap_diameter"] {
        if p.get(k).is_none_or(Value::is_null) {
            return Err(bad(k, format!("restoring the cylinder along {a} needs its axis (Along {a}) and diameter entered")));
        }
    }
    let m = form::machine_setup_from_form(p, &stuck.job.unwrap_or_default(), &stuck.machine_or_default())?;
    m.restores_wrap(axis).map_err(|e| bad("wrap_axis", e))?;
    let mut s = setup::Setup { machine: Some(m), ..stuck };
    // The design as it would be saved must read as that wrap, its list as stored.
    let restored = |s: &setup::Setup| {
        let mut meta = metadata.clone();
        meta[setup::METADATA_KEY] = json!(s);
        Job::from_metadata(&meta).map(|(job, _)| job).map_err(|e| bad("toolpaths", e))
    };
    let job = restored(&s)?;
    keep_laser_setup(p, &job, &mut s)?;
    // A restored wrap must carry the same one-turn sheet as an ordinary new save. Older exporters
    // then refuse overlong paths instead of using a stale typed size as their bound.
    s.job = s.job.map(|j| j.saved_for(s.machine.as_ref()));
    let job = restored(&s)?;
    Ok((s, job))
}

/// The job values a Machine Setup change writes in the same metadata write, if any. A wrapped
/// job's list follows its tag; a Y wrap carries its tag even before any toolpath (and leaving
/// one rewrites it), so a build that knows only X cylinders refuses the design. Planar and
/// empty X designs keep their job metadata untouched.
fn job_values_for_setup(job: &Job, old: Option<setup::MachineSetup>, new: &setup::Setup) -> Option<Map<String, Value>> {
    let wrapped = |m: Option<setup::MachineSetup>| m.is_some_and(|m| m.wrap_diameter.is_some());
    let along_y = |m: Option<setup::MachineSetup>| wrapped(m) && m.is_some_and(|m| m.wrap_axis == setup::WrapAxis::Y);
    let rewrite = (wrapped(old) || wrapped(new.machine)) && !job.toolpaths.is_empty() || along_y(old) || along_y(new.machine);
    rewrite.then(|| job_values(job, new))
}

/// The setup in words, in the job's units: for the Machine Setup's reply and the Toolpaths list.
fn setup_summary(s: &setup::Setup) -> Value {
    let j = s.sheet().unwrap_or_default();
    let m = s.machine_or_default();
    let k = j.units.mm();
    let u = word(j.units);
    let f = |v: f64| format!("{} {u}", (v / k * 1000.0).round() / 1000.0);
    let [ox, oy] = j.origin();
    let mut out = json!({
        "material": format!("{} x {} x {}", f(j.width), f(j.height), f(j.thickness)),
        "job_type": word(j.job_type),
        "xy_datum": format!("{}{} (at {}, {} in the design)", word(j.datum), if j.use_offset { format!(", offset {} {}", f(j.offset_x), f(j.offset_y)) } else { String::new() }, f(ox), f(oy)),
        "z_zero": word(j.z_zero),
        "cut_through": f(j.cut_through_allowance()),
        "clearance_z1": f(m.safe_z),
        "plunge_z2": m.plunge_gap.map_or("from Z1".to_string(), f),
        "home": format!("X {} Y {}, Z {} above the material{}", f(m.home_x), f(m.home_y), f(m.home_z), if m.return_home { ", returns there" } else { "" }),
    });
    if let (Some(d), Some(c)) = (m.wrap_diameter, m.circumference()) {
        let (along, around) = m.wrap_axis.letters();
        out["wrap"] =
            json!(format!("MASSO cylinder {} diameter along {along}, one turn is {} of {around} (the seam), +{around} turns -A", f(d), f(c)));
    }
    if let Some(mt) = s.model_thickness {
        let above = s.model_gap_above(mt).unwrap_or(0.0);
        out["model"] = json!(format!("{} thick, {} below the top (modeling plane Z {})", f(mt), f(above), f(-(above + mt))));
    }
    out
}

// ---------------------------------------------------------------- exports ----

impl exports::craft::plugin::ui_provider::Guest for Plugin {
    fn describe() -> craft::plugin::ui::Declarations {
        tooldb::declarations()
    }
    /// Panel actions run as their entries (with the event as params); nothing more to do here.
    fn on_event(_event: craft::plugin::ui::UiEvent) -> Result<(), PluginError> {
        Ok(())
    }
    fn on_enter(_workspace: String) -> Result<(), PluginError> {
        Ok(())
    }
    fn on_exit(_workspace: String) -> Result<(), PluginError> {
        Ok(())
    }
}

/// The setup forms' values: what the design has, so reopening one shows the current setup.
/// Job Setup's Material: one of the design's Tool Database's materials, spelled as it spells it;
/// any name when no database is loaded (its feeds apply once one with that material is).
fn job_material(s: &setup::Setup, typed: &str) -> Result<String, PluginError> {
    let Some((name, materials)) = tooldb::design_materials(s) else { return Ok(typed.to_string()) };
    materials.iter().find(|m| m.eq_ignore_ascii_case(typed)).cloned().ok_or_else(|| {
        bad(
            "material",
            format!(
                "{typed} isn't a material of the Tool Database {name} ({}): pick one of those, or add it in the Tool Database panel's Material",
                materials.join(", ")
            ),
        )
    })
}

/// Job Setup's Material field: the job's material, and the database's to pick from.
fn material_field(s: &setup::Setup) -> Value {
    match tooldb::design_materials(s) {
        Some((name, materials)) => {
            let current = s.material_name.clone().or_else(|| materials.first().cloned()).unwrap_or_default();
            json!({ "default": current, "hint": format!("From the Tool Database {name}: {}", materials.join(", ")) })
        }
        None => json!({
            "default": s.material_name.clone().unwrap_or_default(),
            "hint": "Load a Tool Database (Setup › Tool Database) to pick one of its materials",
        }),
    }
}

fn job_setup_fields(s: &setup::Setup, values: &Value) -> Value {
    let d = |v: Value| json!({ "default": v });
    // A wrapped job shows its sheet as cut: one turn around the cylinder.
    let j = s.sheet().unwrap_or_default();
    // Lengths in the units picked in the form, so switching Units converts every length still
    // showing the setup's value (fields typed in are left as typed).
    let shown: setup::JobUnits = form::choice(values, "units", &word(j.units), "mm, in").unwrap_or(j.units);
    let l = |v: f64| d(json!(form::length_text(v, shown)));
    let mut o = json!({
        "job_type": d(json!(word(j.job_type))), "units": d(json!(word(j.units))),
        "width": l(j.width), "height": l(j.height), "thickness": l(j.thickness),
        "cut_through": l(j.cut_through.unwrap_or_else(|| setup::default_cut_through(shown))),
        "material_x": l(j.x), "material_y": l(j.y),
        "xy_datum": d(json!(word(j.datum))), "use_offset": d(json!(j.use_offset)),
        "datum_offset_x": l(j.offset_x), "datum_offset_y": l(j.offset_y),
        "z_zero": d(json!(word(j.z_zero))), "zero_same_side": d(json!(j.zero_same_side)),
        "flip": d(json!(word(j.flip))), "resolution": d(json!(word(j.resolution))),
    });
    o["z_zero"]["hint"] = json!(if s.machine.is_some_and(|m| m.wrap_diameter.is_some()) {
        "Cylinder axis sets Z0 at the rotation center. Clearance stays above the surface; enter the round stock diameter in Machine Setup."
    } else {
        "Cylinder axis requires a supported MASSO rotary setup in Machine Setup."
    });
    if s.job.is_none() {
        o["width"]["hint"] = json!("No setup yet: enter your material's size");
    }
    if let Some(m) = s.machine.filter(|m| m.wrap_diameter.is_some()) {
        let (along, around) = match m.wrap_axis {
            setup::WrapAxis::X => ("width", "height"),
            setup::WrapAxis::Y => ("height", "width"),
        };
        let diameter = form::length_text(m.wrap_diameter.unwrap_or_default(), shown);
        o[along]["hint"] = json!("The cylinder's length");
        o[around]["hint"] = json!(format!(
            "One turn of the {diameter} cylinder (π × the Machine Setup's wrap diameter); its edges are the seam. Set by the diameter: a value typed here isn't used"
        ));
    }
    o["material"] = material_field(s);
    let (position, gap) = s.model_placement();
    o["model_position"] = d(json!(word(position)));
    o["model_gap"] = d(json!(form::length_text(gap, shown)));
    // As Vectric shows them: the model's thickness and its modeling plane.
    let r = |v: f64| (v / shown.mm() * 10000.0).round() / 10000.0;
    let u = word(shown);
    o["model_gap"]["hint"] = json!(match s.model_thickness {
        Some(mt) => {
            let above = s.model_gap_above(mt).unwrap_or(0.0);
            format!("Model thickness {} {u} · modeling plane Z {} {u}", r(mt), r(-(above + mt)))
        }
        None => "No 3D model yet: a 3D toolpath records its model's thickness".to_string(),
    });
    o
}

/// What to know about each controller's G-code, shown under the Controller field.
fn dialect_hint(d: setup::Dialect) -> &'static str {
    match d {
        setup::Dialect::Grbl => "What Carvepath has always written; tested on a Buildbotics controller",
        setup::Dialect::Mach => {
            "T.. M6 is followed by G43 H... Waits are written as G4 P in seconds, so set Mach's or UCCNC's General Config to read dwells in seconds"
        }
        setup::Dialect::Masso => {
            "With T.. M6, Masso measures each tool. Waits are written as G4 P in milliseconds, converted from the seconds you type"
        }
        setup::Dialect::LinuxCnc => "T.. M6 is followed by G43 H.., the tool table's length",
        setup::Dialect::Marlin => "No tool changer (M6): tool changes pause. Arcs need ARC_SUPPORT, and M3 the spindle feature",
    }
}

/// `restoring`: the design's toolpaths were saved for a cylinder along this axis that an older
/// build dropped from its setup; the form then offers that explicit restore (and only then shows it).
fn machine_setup_fields(s: &setup::Setup, values: &Value, restoring: Option<setup::WrapAxis>) -> Value {
    let d = |v: Value| json!({ "default": v });
    let j = s.job.unwrap_or_default();
    let m = s.machine_or_default();
    let k = j.units.mm();
    let l = |v: f64| d(json!((v / k * 10000.0).round() / 10000.0));
    // The job's units, for the lengths; set in the Job Setup, so not shown here.
    let mut o = json!({
        "units": { "default": word(j.units), "value": word(j.units), "visible": false },
        "wrap_diameter": d(json!(m.wrap_diameter.unwrap_or_default() / k)),
        "wrap_axis": d(json!(word(m.wrap_axis))),
        "safe_z": l(m.safe_z), "plunge_gap": l(m.plunge_gap.unwrap_or(m.safe_z.min(2.0))),
        "home_x": l(m.home_x), "home_y": l(m.home_y), "home_z": l(m.home_z), "return_home": d(json!(m.return_home)),
        "output_units": d(json!(word(m.units))), "tool_change": d(json!(word(m.tool_change))), "spindle_delay_s": d(json!(m.spindle_delay_s)), "spindle_start": d(json!(word(m.spindle_start()))),
    });
    // The controller chosen in the form, else the saved one.
    let dialect = values.get("post").and_then(|v| serde_json::from_value::<setup::Dialect>(v.clone()).ok()).unwrap_or(m.dialect);
    o["post"] = json!({ "default": word(m.dialect), "hint": dialect_hint(dialect) });
    // The wait is typed in seconds whatever the controller: show how it will be written.
    let wait = values
        .get("spindle_delay_s")
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok())))
        .unwrap_or(m.spindle_delay_s);
    let unit = if dialect.syntax().dwell == setup::Dwell::PMillis { "milliseconds" } else { "seconds" };
    o["spindle_delay_s"]["hint"] = json!(format!("Written as {} ({unit}, for {})", dialect.syntax().dwell_code(wait, 1), dialect.name()));
    if !dialect.syntax().m6 {
        o["tool_change"] = json!({ "default": "pause", "choices": ["pause"] });
    }
    for axis in [setup::WrapAxis::X, setup::WrapAxis::Y] {
        o[restore_key(axis)] = json!({ "default": false, "visible": restoring == Some(axis) });
    }
    // The axis and diameter stay as the older build left them: entering them and ticking are the user's.
    match restoring {
        Some(setup::WrapAxis::Y) => {
            o["restore_y_wrap"]["hint"] = json!(
                "This design's toolpaths were made for a MASSO cylinder along Y, which an older Carvepath build removed from this setup. To restore it, choose Along Y above, check the diameter and tick this; the toolpaths are kept unchanged."
            )
        }
        Some(setup::WrapAxis::X) => {
            o["restore_x_wrap"]["hint"] = json!(
                "This design's toolpaths were made for a MASSO cylinder along X, whose diameter an older Carvepath build removed from this setup. To restore it, keep Along X above, enter the cylinder's diameter and tick this; the toolpaths are kept unchanged."
            )
        }
        None => {}
    }
    let l = s.laser_or_default();
    o["laser_s_max"] = d(json!(l.s_max));
    o["laser_power_mode"] = d(json!(if l.dynamic_power { "m4" } else { "m3" }));
    o["laser_enable_steppers"] = d(json!(l.enable_steppers));
    o["laser_air_assist"] = d(json!(l.air_assist_codes));
    o["laser_return_home"] = d(json!(l.return_home));
    o
}

/// A toolpath form's values: in the Job Setup's units (not a choice of its own), with its lengths'
/// and feeds' defaults in those units, and the named library tool's sizes, speeds and feeds.
fn toolpath_fields(t: &Toolpath, s: &setup::Setup, values: &Value) -> Value {
    let u = s.job.map_or(setup::JobUnits::Mm, |j| j.units);
    let mut o = json!({ "units": { "default": word(u), "value": word(u), "visible": false } });
    if u == setup::JobUnits::In {
        for (_, field, mm, feed) in units_table::FIELDS.iter().filter(|f| f.0 == t.entry && f.2 != 0.0) {
            let k = if *feed { 10.0 } else { 10_000.0 };
            o[*field] = json!({ "default": (mm / 25.4 * k).round() / k });
        }
    }
    tooldb::form_defaults(t.entry, values, u, &mut o);
    tooldb::clear_tool_defaults(t.entry, values, u, &mut o);
    // A 3D toolpath's boundary shapes are picked only for a Sketch boundary.
    if matches!(t.entry, "3d-roughing" | "3d-finishing") {
        o["boundary_profiles"] = json!({ "visible": text(values, "boundary") == Some("sketch") });
    }
    if t.entry == "3d-finishing" {
        let rotary = text(values, "grid_file").is_some();
        o["stock_allowance"]["visible"] = json!(rotary);
        if rotary {
            for key in [
                "body",
                "side",
                "image",
                "image_width",
                "image_depth",
                "image_x",
                "image_y",
                "image_invert",
                "boundary",
                "boundary_profiles",
                "boundary_offset",
                "direction",
                "raster_angle_deg",
                "allowance",
                "tolerance",
                "scale",
                "z_scale",
                "top_offset",
                "resolution",
                "stepover",
            ] {
                o[key]["visible"] = json!(false);
            }
            o["tool_type"] = json!({ "default": "ball_nose", "choices": ["ball_nose"] });
            o["tool_diameter"]["default"] = json!(3.0 / u.mm());
            o["feed"]["default"] = json!(600.0 / u.mm());
            o["plunge_feed"]["default"] = json!(200.0 / u.mm());
            o["grid_file"]["hint"] = json!(
                "Periodic radius grid only; finish a declared pre-roughed Ø40 × 80 mm round blank with cylinder-axis Z0 and a Ø3 mm ball nose."
            );
        }
    }
    if t.kind == "profile" {
        tabs::profile_fields(values, &mut o);
    }
    if t.kind == "inlay" {
        inlay_readouts(values, u, &mut o);
        // Older scripts' names for the gaps: read, never shown (a form is upgraded to the gaps).
        o["start_depth"]["visible"] = json!(false);
        o["male_depth"]["visible"] = json!(false);
    }
    // Dialog hooks have a small host fuel allowance. Read names from the saved list without
    // inflating the full radius grid merely to suggest a name on reapply.
    if t.entry == "3d-finishing" && text(values, "grid_file").is_some() {
        if let Ok(doc) = doc() {
            let raw = job::stored(&doc["metadata"]);
            let paths = raw.and_then(|j| {
                j["toolpaths"]
                    .as_array()
                    .or_else(|| j["toolpaths"]["rotary_relief_x"].as_array())
                    .or_else(|| j["toolpaths"]["rotary_relief_y"].as_array())
            });
            let existing: Vec<&str> = paths.into_iter().flatten().filter_map(|path| path["name"].as_str()).collect();
            if let Some(n) = form::shown_name(t.entry, values, &existing) {
                o["name"] = json!({ "default": n });
            }
        }
        return o;
    }
    // The Name field always shows the name the toolpath (and its G-code file) will have.
    if let Ok(job) = read_job() {
        let existing: Vec<&str> = job.toolpaths.iter().map(|t| t.name.as_str()).collect();
        if let Some(n) = form::shown_name(t.entry, values, &existing) {
            o["name"] = json!({ "default": n });
        }
    }
    o
}

/// What an inlay form's depths and gaps make of the plug, under its fields: where its face seats,
/// how deep it is cut and how thick its blank must be.
fn inlay_readouts(values: &Value, u: setup::JobUnits, o: &mut Value) {
    let k = u.mm();
    let read = |key: &str, mm: f64| values.get(key).and_then(Value::as_f64).unwrap_or(mm / k);
    let d = read("pocket_depth", carvepath_engine::ops::InlayParams::default().pocket_depth);
    let g = read("glue_gap", form::INLAY_GLUE_GAP);
    let s = read("surface_clearance", form::INLAY_SURFACE_CLEARANCE);
    let unit = if u == setup::JobUnits::In { "in" } else { "mm" };
    let n = |v: f64| {
        let t = format!("{:.4}", v);
        t.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    if !(g > 0.0 && g < d) {
        o["glue_gap"]["hint"] = json!(format!("Must be more than 0 and less than the pocket depth ({} {unit})", n(d)));
        return;
    }
    o["glue_gap"]["hint"] = json!(format!("The plug's face seats {} {unit} deep in the pocket", n(d - g)));
    o["surface_clearance"]["hint"] =
        json!(format!("The plug is cut {} {unit} deep: its blank must be thicker, and stands {} {unit} proud once seated", n(d - g + s), n(s)));
}

impl exports::craft::plugin::dialog_provider::Guest for Plugin {
    fn update_fields(entry: String, values: String) -> Result<String, PluginError> {
        begin_run();
        let values: Value = serde_json::from_str(&values).unwrap_or(Value::Null);
        // Machine Setup also opens on a design whose cylinder an older build dropped, to restore it.
        let stuck = if entry == "material-setup" { setup::dropped_wrap(&doc()?["metadata"]) } else { None };
        let restoring = stuck.as_ref().map(|(axis, _)| *axis);
        let s = match stuck {
            Some((_, s)) => s,
            None => read_setup()?,
        };
        let out = match (entry.as_str(), form::toolpath(&entry)) {
            ("job-setup", _) => job_setup_fields(&s, &values),
            ("material-setup", _) => machine_setup_fields(&s, &values, restoring),
            (tabs::FORM, _) => tabs::fields(&read_job()?, &s, &values),
            (tooldb::EDIT_FORM, _) => tooldb::editor_hook(&values),
            (tooldb::LOAD_FORM, _) => tooldb::load_hook(&s, &values),
            (_, Some(t)) => toolpath_fields(t, &s, &values),
            _ => json!({}),
        };
        Ok(out.to_string())
    }
}

/// A toolpath form applied, as its dialog's OK does (and the Toolpaths panel's Redraw, with the
/// form a toolpath was made with): read in the job's units, kept with the toolpath, saved.
fn apply_toolpath_form(t: &Toolpath, mut p: Value) -> Result<Value, PluginError> {
    // An older inlay form is kept, and read, with the glue gap and surface clearance.
    form::upgrade_inlay(t.entry, &mut p);
    if t.kind == "profile" {
        tabs::settle(&mut p);
    }
    // Toolpath forms are always in the job's units.
    if let Some(j) = read_setup()?.job {
        p["units"] = json!(word(j.units));
    } else if text(&p, "units").is_none() {
        p["units"] = json!("mm");
    }
    // The form as filled in, with the units it was read in, kept with the toolpath so
    // Edit can reopen it (in the job's units then).
    let filled = json!({ "entry": t.entry, "params": p.clone() });
    // Lengths and feeds in inches become mm; the rest of the plugin works in mm.
    form::to_mm(t.entry, &mut p);
    save(t, &p, &filled)
}

/// Make or replace a toolpath from its form. `form`: the form as filled in, kept with the
/// toolpath for Edit.
fn save(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    match t.source {
        Source::Stock => save_rounding(t, p, form),
        Source::Image => save_image_toolpath(t, p, form),
        Source::Model if t.entry == "3d-finishing" && text(p, "grid_file").is_some() => save_rotary_relief(t, p, form),
        Source::Model if text(p, "image").is_some() => save_image_toolpath(t, p, form),
        Source::Model => save_relief(t, p, form),
        Source::Profiles | Source::Curves => save_toolpath(t, p, form),
    }
}

/// Whether this run may be another plugin's (`plugin.run` from an add-on), which reaches no folder:
/// the host refuses any read of the tool library, and a refused read ends the whole run, even
/// when the plugin carries on without it. So such a run must not touch the library, and the Tool
/// Database panel isn't brought up to date after it. A plugin can't tell it is nested, so this
/// goes by what add-ons send: `toolpaths-manage` (a script entry, with no button), and toolpath
/// forms with Tool › None (`tooldb::NO_TOOL`; carvepath-addon sends it on every request).
fn may_be_nested(entry: &str, p: &Value) -> bool {
    entry == "toolpaths-manage" || (form::toolpath(entry).is_some() && text(p, "tool") == Some(tooldb::NO_TOOL))
}

impl exports::craft::plugin::entry::Guest for Plugin {
    fn execute(entry: String, params: String) -> Result<String, PluginError> {
        begin_run();
        let p: Value =
            if params.trim().is_empty() { json!({}) } else { serde_json::from_str(&params).map_err(|e| bad("params", format!("not JSON: {e}")))? };
        if !p.is_object() {
            return Err(bad("params", "must be a JSON object"));
        }
        let sync_tools = !may_be_nested(&entry, &p);
        if let Some(t) = form::toolpath(&entry) {
            let out = apply_toolpath_form(t, p)?;
            // Whatever changed the toolpaths or the setup shows in the Toolpaths panel.
            toolpaths_panel::refresh_quietly();
            if sync_tools && !in_preview() {
                tooldb::sync_panel_quietly();
            }
            return Ok(out.to_string());
        }
        let out = match entry.as_str() {
            "toolpaths-manage" => manage(&p)?,
            tabs::FORM => tabs::apply(&p)?,
            // The ribbon button opens the panel; the panel's own events come back here too.
            "toolpaths" if p.get("panel").is_some() => toolpaths_panel::on_change(&p)?,
            "toolpaths" => toolpaths_panel::open()?,
            "toolpath-up" | "toolpath-down" | "toolpath-delete" => toolpaths_panel::action(&entry)?,
            "toolpath-edit" => toolpaths_panel::edit(&p)?,
            "toolpath-redraw" => toolpaths_panel::redraw()?,
            "toolpath-redraw-changed" => toolpaths_panel::redraw_changed()?,
            "job-setup" => job_setup(&p)?,
            // Setup › Tool Database loads a tool database for the design and shows the panel.
            // The panel's own events come here too: a plugin has at most 32 entries.
            tooldb::LOAD_FORM if p.get("panel").is_some() => tooldb::on_change(&p)?,
            tooldb::LOAD_FORM => tooldb::load(&p)?,
            "tool-new" | "tool-copy" | "tool-delete" => tooldb::action(&entry, &p)?,
            "tool-edit" => tooldb::edit(&p)?,
            tooldb::EDIT_FORM => tooldb::apply_edit(&p)?,
            "material-setup" | "machine-setup" => material_setup(&p)?,
            other => return Err(PluginError::Unsupported(format!("unknown entry {other}"))),
        };
        if matches!(entry.as_str(), "toolpaths-manage" | tabs::FORM | "job-setup" | "material-setup" | "machine-setup") {
            toolpaths_panel::refresh_quietly();
        }
        // The Tool Database panel shows the design's own database, and only once one is loaded
        // for it: other commands bring it up to date, or hide it. (It starts hidden, declared
        // `initially_visible: false`, but stays open when the user moves to a design without one.)
        let tool_db = matches!(entry.as_str(), tooldb::LOAD_FORM | tooldb::EDIT_FORM | "tool-new" | "tool-copy" | "tool-delete" | "tool-edit");
        if !tool_db && sync_tools && !in_preview() {
            tooldb::sync_panel_quietly();
        }
        Ok(out.to_string())
    }
}
export!(Plugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_material_drawing_follows_the_wrap_on_and_off() {
        use setup::{Dialect, JobSetup, MachineSetup, Setup, WrapAxis};
        let c = std::f64::consts::PI * 50.8;
        let x = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() };
        let flat = MachineSetup { wrap_diameter: None, ..x };
        let typed = JobSetup { width: 152.4, height: 190.0, ..Default::default() };
        // As material_setup saves it: the machine, then the job saved for it.
        let save = |s: &Setup, m: MachineSetup| Setup { machine: Some(m), job: s.job.map(|j| j.saved_for(Some(&m))), ..s.clone() };
        let wrapped = save(&Setup { job: Some(typed), ..Default::default() }, x);
        let (sheet, seams) = material_drawing(&wrapped).unwrap();
        assert_eq!((sheet.width, sheet.height, seams), (152.4, c, Some(WrapAxis::X)));
        // Wrap off: the typed planar stock, no seams, and so a redraw.
        let planar = save(&wrapped, flat);
        let (sheet, seams) = material_drawing(&planar).unwrap();
        assert_eq!((sheet.width, sheet.height, seams), (152.4, 190.0, None));
        assert_ne!(material_drawing(&planar), material_drawing(&wrapped));
        // Axis switch and a new diameter redraw; saving the same setup again does not.
        let y = save(&wrapped, MachineSetup { wrap_axis: WrapAxis::Y, ..x });
        assert_eq!(material_drawing(&y).map(|(j, a)| (j.width, j.height, a)), Some((c, 190.0, Some(WrapAxis::Y))));
        assert_ne!(material_drawing(&save(&wrapped, MachineSetup { wrap_diameter: Some(40.0), ..x })), material_drawing(&wrapped));
        assert_eq!(material_drawing(&save(&wrapped, x)), material_drawing(&wrapped));
        assert_eq!(material_drawing(&Setup::default()), None);
    }

    #[test]
    fn a_machine_setup_change_tags_an_empty_y_job_in_the_same_write() {
        use setup::{Dialect, MachineSetup, Setup, WrapAxis};
        let x = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() };
        let y = MachineSetup { wrap_axis: WrapAxis::Y, ..x };
        let flat = MachineSetup { wrap_diameter: None, ..y };
        let with = |m: MachineSetup| Setup { machine: Some(m), ..Default::default() };
        let empty = Job::default();
        let list = |v: &Map<String, Value>| v[METADATA_KEY]["toolpaths"].clone();
        // Choosing Y, or keeping it, writes the tag before any toolpath exists.
        for old in [None, Some(flat), Some(x), Some(y)] {
            let v = job_values_for_setup(&empty, old, &with(y)).unwrap();
            assert_eq!(list(&v), json!({"rotary_y": []}));
            assert_eq!(v[job::LEGACY_METADATA_KEY], Value::Null);
        }
        // Leaving Y rewrites the empty list as the plain array X and planar readers expect.
        for new in [x, flat] {
            assert_eq!(list(&job_values_for_setup(&empty, Some(y), &with(new)).unwrap()), json!([]));
        }
        // Empty planar and X designs keep their job metadata as the base build left it.
        for (old, new) in [(None, flat), (None, x), (Some(x), x), (Some(x), flat), (Some(flat), x)] {
            assert!(job_values_for_setup(&empty, old, &with(new)).is_none(), "{old:?} -> {new:?}");
        }
    }

    #[test]
    fn only_an_explicit_x_wrap_with_a_diameter_restores_a_dropped_one() {
        use setup::{Dialect, MachineSetup, Setup, WrapAxis};
        let x = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), ..Default::default() };
        let job_setup = setup::JobSetup { units: setup::JobUnits::In, ..Default::default() };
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
                kind: Kind::Profile(Default::default()),
            });
        }
        let saved = Setup {
            job: Some(job_setup),
            machine: Some(x),
            laser: Some(Default::default()),
            material_name: Some("Maple".into()),
            ..Default::default()
        };
        let list = job.metadata_value(&saved);
        // A planar build's Machine Setup dropped the diameter; the rotary_x tag survived.
        let stuck = Setup { machine: Some(MachineSetup { wrap_diameter: None, ..x }), ..saved.clone() };
        let meta = json!({METADATA_KEY: list, setup::METADATA_KEY: stuck});
        let (axis, found) = setup::dropped_wrap(&meta).unwrap();
        assert_eq!(axis, WrapAxis::X);
        let refused = |p: Value, says: &str| {
            let e = error_text(&restored_wrap(&p, &meta, axis, found.clone()).unwrap_err());
            assert!(e.contains(says), "{p}: {e}");
        };
        // Not ticked (a cancelled or ordinary save, or the Y tick): still refused, with the way out.
        refused(json!({"wrap_axis": "x", "wrap_diameter": 2}), "Restore the cylinder along X");
        refused(json!({"safe_z": 0.25}), "Restore the cylinder along X");
        refused(json!({"restore_y_wrap": true, "wrap_axis": "x", "wrap_diameter": 2}), "Restore the cylinder along X");
        refused(json!({"restore_y_wrap": true, "wrap_axis": "y", "wrap_diameter": 2}), "Restore the cylinder along X");
        // Both ticks contradict each other.
        refused(
            json!({"restore_x_wrap": true, "restore_y_wrap": true, "wrap_axis": "x", "wrap_diameter": 2}),
            "tick only Restore the cylinder along X",
        );
        // Incomplete or conflicting replacements. The diameter is never inferred: there is none left.
        refused(json!({"restore_x_wrap": true}), "axis (Along X) and diameter");
        refused(json!({"restore_x_wrap": true, "wrap_axis": "x"}), "axis (Along X) and diameter");
        refused(json!({"restore_x_wrap": true, "wrap_diameter": 2}), "axis (Along X) and diameter");
        refused(json!({"restore_x_wrap": true, "wrap_axis": "x", "wrap_diameter": null}), "axis (Along X) and diameter");
        refused(json!({"restore_x_wrap": true, "wrap_axis": "y", "wrap_diameter": 2}), "saved for a MASSO cylinder along X");
        refused(json!({"restore_x_wrap": true, "wrap_axis": "x", "wrap_diameter": 0}), "saved for a MASSO cylinder along X");
        refused(json!({"restore_x_wrap": true, "wrap_axis": "x", "wrap_diameter": 2, "post": "grbl"}), "requires MASSO");
        refused(json!({"restore_x_wrap": true, "wrap_axis": "x", "wrap_diameter": 2, "return_home": true}), "Return Home off");
        refused(json!({"restore_x_wrap": true, "wrap_axis": "x", "wrap_diameter": -2}), "positive");
        // Restored: the wrap as entered (in the job's inches), the list unchanged and in order.
        let restore = json!({"restore_x_wrap": true, "wrap_axis": "x", "wrap_diameter": 2});
        let (s, read) = restored_wrap(&restore, &meta, axis, found.clone()).unwrap();
        assert_eq!(s.machine, Some(form::machine_setup_from_form(&json!({}), &job_setup, &x).unwrap()));
        assert_eq!(s.job, Some(job_setup.saved_for(s.machine.as_ref())));
        assert_eq!(s.laser, saved.laser);
        assert_eq!(s.material_name, saved.material_name);
        let (sheet, seams) = material_drawing(&s).unwrap();
        assert_eq!(seams, Some(WrapAxis::X));
        assert!((sheet.height - std::f64::consts::PI * 50.8).abs() < 1e-9);
        assert_eq!(sheet.typed(), [job_setup.width, job_setup.height]);
        assert_ne!(material_drawing(&s), material_drawing(&stuck));
        assert_eq!(read.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Band", "Second"]);
        let mut after = meta.clone();
        after[setup::METADATA_KEY] = json!(s);
        assert_eq!(after[METADATA_KEY], list, "only the setup is written");
        assert!(setup::stored(&after).is_ok() && setup::dropped_wrap(&after).is_none());
        // The form offers only the X restore, with no diameter filled in for the user.
        let f = machine_setup_fields(&stuck, &json!({}), Some(WrapAxis::X));
        assert_eq!((f["restore_x_wrap"]["visible"].clone(), f["restore_y_wrap"]["visible"].clone()), (json!(true), json!(false)));
        assert_eq!((f["restore_x_wrap"]["default"].clone(), f["wrap_diameter"]["default"].clone()), (json!(false), json!(0.0)));
    }

    #[test]
    fn only_an_explicit_complete_y_wrap_restores_a_dropped_one() {
        use setup::{Dialect, MachineSetup, Setup, WrapAxis};
        let y = MachineSetup { dialect: Dialect::Masso, return_home: false, wrap_diameter: Some(50.8), wrap_axis: WrapAxis::Y, ..Default::default() };
        let job_setup = setup::JobSetup { units: setup::JobUnits::In, ..Default::default() };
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
                kind: Kind::Profile(Default::default()),
            });
        }
        let saved = Setup { job: Some(job_setup), machine: Some(y), ..Default::default() };
        let list = job.metadata_value(&saved);
        // An X-only build's Job Setup kept the diameter but dropped the axis; a planar build's
        // dropped the wrap too.
        let x_only = Setup { machine: Some(MachineSetup { wrap_axis: WrapAxis::X, ..y }), ..saved.clone() };
        let planar = Setup { machine: Some(MachineSetup { wrap_diameter: None, wrap_axis: WrapAxis::X, ..y }), ..saved.clone() };
        let restore = json!({"restore_y_wrap": true, "wrap_axis": "y", "wrap_diameter": 2});
        for stuck in [x_only, planar] {
            let meta = json!({METADATA_KEY: list, setup::METADATA_KEY: stuck});
            let (axis, found) = setup::dropped_wrap(&meta).unwrap();
            assert_eq!(axis, WrapAxis::Y);
            let refused = |p: Value, says: &str| {
                let e = error_text(&restored_wrap(&p, &meta, axis, found.clone()).unwrap_err());
                assert!(e.contains(says), "{p}: {e}");
            };
            // Not ticked (a cancelled or ordinary save): still refused, with the way out.
            refused(json!({"wrap_axis": "y", "wrap_diameter": 2}), "Restore the cylinder along Y");
            refused(json!({"safe_z": 0.25}), "Restore the cylinder along Y");
            // Incomplete or conflicting replacements.
            refused(json!({"restore_y_wrap": true}), "axis (Along Y) and diameter");
            refused(json!({"restore_y_wrap": true, "wrap_axis": "y"}), "axis (Along Y) and diameter");
            refused(json!({"restore_y_wrap": true, "wrap_diameter": 2}), "axis (Along Y) and diameter");
            refused(json!({"restore_y_wrap": true, "wrap_axis": "x", "wrap_diameter": 2}), "saved for a MASSO cylinder along Y");
            refused(json!({"restore_y_wrap": true, "wrap_axis": "y", "wrap_diameter": 0}), "saved for a MASSO cylinder along Y");
            refused(json!({"restore_y_wrap": true, "wrap_axis": "y", "wrap_diameter": 2, "post": "grbl"}), "requires MASSO");
            refused(json!({"restore_y_wrap": true, "wrap_axis": "y", "wrap_diameter": 2, "return_home": true}), "Return Home off");
            refused(json!({"restore_y_wrap": true, "wrap_axis": "y", "wrap_diameter": -2}), "positive");
            // Restored: the wrap as entered (in the job's inches), the list unchanged and in order.
            let (s, read) = restored_wrap(&restore, &meta, axis, found.clone()).unwrap();
            // (The form fills in Z2 and the spindle start, as any Machine Setup save does.)
            assert_eq!(s.machine, Some(form::machine_setup_from_form(&json!({}), &job_setup, &y).unwrap()));
            assert_eq!(s.job, Some(job_setup.saved_for(s.machine.as_ref())));
            assert!((s.job.unwrap().width - std::f64::consts::PI * 50.8).abs() < 1e-9);
            assert_eq!(read.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Band", "Second"]);
            let mut after = meta.clone();
            after[setup::METADATA_KEY] = json!(s);
            assert_eq!(after[METADATA_KEY], list, "only the setup is written");
            assert!(setup::stored(&after).is_ok() && setup::dropped_wrap(&after).is_none());
        }
        // The form offers the restore only on such a design, and leaves choosing Y to the user.
        let stuck = Setup { machine: Some(MachineSetup { wrap_axis: WrapAxis::X, ..y }), ..saved.clone() };
        let f = machine_setup_fields(&stuck, &json!({}), Some(WrapAxis::Y));
        assert_eq!((f["restore_y_wrap"]["visible"].clone(), f["wrap_axis"]["default"].clone()), (json!(true), json!("x")), "Y is the user's choice");
        assert_eq!(f["restore_y_wrap"]["default"], json!(false), "never ticked for the user");
        let f = machine_setup_fields(&saved, &json!({}), None);
        assert_eq!((f["restore_y_wrap"]["visible"].clone(), f["restore_x_wrap"]["visible"].clone()), (json!(false), json!(false)));
    }

    #[test]
    fn long_drawings_go_in_chunks_that_join() {
        let pts: Vec<u32> = (0..1200).collect();
        let chunks = chunks_sharing_ends(&pts, 500);
        assert_eq!(chunks.iter().map(|c| c.len()).collect::<Vec<_>>(), vec![500, 500, 202]);
        for w in chunks.windows(2) {
            assert_eq!(w[0].last(), w[1].first(), "each chunk starts where the last ended");
        }
        assert!(chunks_sharing_ends(&pts[..1], 500).is_empty(), "one point draws nothing");
        assert_eq!(chunks_sharing_ends(&pts[..2], 500), vec![&pts[..2]]);
    }
}
