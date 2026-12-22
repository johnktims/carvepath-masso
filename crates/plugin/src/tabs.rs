//! Profile Tabs: holding tabs placed on a saved Profile, all along a line drawn across its parts
//! or one by one.
//!
//! SolidCraft gives a plugin no way to draw or drag in the view (0.68 has no `viewport`
//! capability), so the line is a sketch line picked in the form. The form is one SolidCraft
//! previews on a copy of the design: the tabs show in the view until OK keeps them all or Cancel
//! none.

use crate::craft::plugin::types::PluginError;
use crate::form::{flag, num, text};
use crate::{bad, run};
use carvepath_engine::job::{self, Job, Kind, Plane, ToolpathDef};
use carvepath_engine::ops::{ProfileParams, TabShape, automatic_tabs, tab_spots};
use carvepath_engine::placed_tabs::{self as placed, Spot, Trouble};
use carvepath_engine::setup::{JobUnits, Setup};
use carvepath_engine::{P2, Region, parse_sketch};
use serde_json::{Value, json};

pub const FORM: &str = "profile-tabs";
/// The Profile form's hidden field that keeps the placed tabs, so Edit and Redraw keep them.
pub const FIELD: &str = "placed_tabs";
/// The Profile form's box that drops them, shown when there are any.
pub const KEEP: &str = "keep_placed_tabs";
/// A form's dropdown lists at most this many (the host's limit).
const MAX_CHOICES: usize = 256;
/// The most markers of each kind a preview draws.
const MAX_MARKED: usize = 60;
/// More tabs than this on one toolpath are a slip, not a wish.
const MAX_TABS: usize = 1000;

// ----------------------------------------------------- kept in the form ----

/// The placed tabs a Profile's form keeps, mm in its sketch.
pub fn kept(p: &Value) -> Result<Vec<P2>, PluginError> {
    match text(p, FIELD) {
        Some(t) if flag(p, KEEP, true) => serde_json::from_str(t).map_err(|_| bad(FIELD, "must be a list of points, as Profile Tabs keeps them")),
        _ => Ok(Vec::new()),
    }
}

/// A Profile's form as it is kept: the box that drops its placed tabs has done so.
pub fn settle(p: &mut Value) {
    let keep = flag(p, KEEP, true);
    if let Some(o) = p.as_object_mut() {
        o.remove(KEEP);
        if !keep {
            o.remove(FIELD);
        }
    }
}

/// The Profile form's own fields for them.
pub fn profile_fields(values: &Value, o: &mut Value) {
    let n = serde_json::from_str::<Vec<P2>>(text(values, FIELD).unwrap_or("[]")).map_or(0, |v| v.len());
    o[FIELD] = json!({ "visible": false });
    o[KEEP] = json!({ "visible": n > 0 });
    if n > 0 {
        o[KEEP]["hint"] = json!(format!("{n} placed, besides the tabs above"));
    }
}

// -------------------------------------------------------------- the form ----

fn profile_of(def: &ToolpathDef) -> Option<&ProfileParams> {
    if let Kind::Profile(p) = &def.kind { Some(p) } else { None }
}

/// The Profile the form is about: the one named, else the one picked in the Toolpaths panel, else
/// the first.
fn chosen<'a>(job: &'a Job, p: &Value) -> Option<&'a ToolpathDef> {
    let find = |n: &str| job.toolpaths.iter().find(|t| t.name == n && profile_of(t).is_some());
    match text(p, "toolpath") {
        Some(n) => find(n),
        None => crate::toolpaths_panel::selected().and_then(|n| find(&n)).or_else(|| job.toolpaths.iter().find(|t| profile_of(t).is_some())),
    }
}

/// The form's dropdowns and defaults from the design's Profiles and their tabs.
pub fn fields(job: &Job, st: &Setup, values: &Value) -> Value {
    let u = st.job.map_or(JobUnits::Mm, |j| j.units);
    let shown = |mm: f64| (mm / u.mm() * 1e4).round() / 1e4;
    let mut o = json!({ "units": { "default": crate::word(u), "value": crate::word(u), "visible": false } });
    let names: Vec<&str> = job.toolpaths.iter().filter(|t| profile_of(t).is_some()).map(|t| t.name.as_str()).take(MAX_CHOICES).collect();
    if names.is_empty() {
        o["toolpath"] = json!({ "hint": "No Profile toolpath yet: make one first, under Cut" });
        return o;
    }
    o["toolpath"] = json!({ "choices": names });
    let Some(def) = chosen(job, values) else { return o };
    let Some(p) = profile_of(def) else { return o };
    let len = |mm: f64| crate::form::length_text(mm, u);
    let shape = if p.tab_shape == TabShape::Ramped { "ramped" } else { "flat" };
    o["toolpath"]["default"] = json!(def.name);
    o["toolpath"]["hint"] = json!(format!(
        "{} placed. Tabs are {} long, {} thick and {shape}: change that in the Profile's form",
        p.placed_tabs.len(),
        len(p.tab_length),
        len(p.tab_thickness)
    ));
    if p.placed_tabs.is_empty() {
        o["tab"] = json!({ "hint": "No tab is placed on it yet" });
        return o;
    }
    let choices: Vec<Value> = p
        .placed_tabs
        .iter()
        .enumerate()
        .take(MAX_CHOICES)
        .map(|(i, q)| json!({ "const": (i + 1).to_string(), "title": format!("{}: X {}, Y {}", i + 1, len(q[0]), len(q[1])) }))
        .collect();
    o["tab"] = json!({ "choices": choices, "default": "1" });
    if text(values, "action") == Some("move") {
        let at = text(values, "tab").unwrap_or("1").parse::<usize>().ok().and_then(|n| p.placed_tabs.get(n.checked_sub(1)?));
        if let Some(q) = at {
            o["x"] = json!({ "default": shown(q[0]) });
            o["y"] = json!({ "default": shown(q[1]) });
        }
    }
    o
}

// -------------------------------------------------------------- the picks ----

/// A sketch picked from: its name and id, its plane and its whole `sketch.inspect` reply.
struct Picked {
    inspected: Value,
    plane: Plane,
    ids: Vec<String>,
}

/// The picks of a selection field by the sketch they are in.
fn picks(p: &Value, field: &str) -> Result<Vec<Picked>, PluginError> {
    let mut by_sketch: Vec<(Value, Vec<String>)> = Vec::new();
    for pick in p.get(field).and_then(Value::as_array).into_iter().flatten() {
        let (Some(sketch), Some(id)) = (pick.get("sketch").filter(|v| !v.is_null()), pick["id"].as_str()) else {
            return Err(bad(field, "pick it in a finished sketch"));
        };
        match by_sketch.iter_mut().find(|(s, _)| s == sketch) {
            Some((_, ids)) => ids.push(id.to_string()),
            None => by_sketch.push((sketch.clone(), vec![id.to_string()])),
        }
    }
    by_sketch
        .into_iter()
        .map(|(sketch, ids)| {
            let inspected = run("sketch.inspect", json!({ "sketch": sketch }))?;
            let plane = Plane::of_sketch(&inspected).ok_or_else(|| bad(field, "its sketch has no plane"))?;
            Ok(Picked { inspected, plane, ids })
        })
        .collect()
}

fn point(v: &Value) -> Option<P2> {
    Some([v.get(0)?.as_f64()?, v.get(1)?.as_f64()?])
}

/// `q` on the plane `from` in `to`'s coordinates, seen square on: the planes must be parallel.
fn across(field: &str, from: &Plane, to: &Plane, q: P2) -> Result<P2, PluginError> {
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    if dot(from.normal(), to.normal()).abs() < 1.0 - 1e-9 {
        return Err(bad(field, "its sketch must be parallel to the Profile's sketch"));
    }
    let w = from.to_world([q[0], q[1], 0.0]);
    let d = std::array::from_fn(|i| w[i] - to.origin[i]);
    Ok([dot(d, to.x_dir), dot(d, to.y_dir)])
}

/// The Profile being changed, with its sketch as it is now.
struct Target {
    def: ToolpathDef,
    params: ProfileParams,
    inspected: Value,
    plane: Plane,
    shapes: Vec<Region>,
}

/// The picked lines' ends, in the Profile's sketch.
fn lines(from: &[Picked], t: &Target) -> Result<Vec<(P2, P2)>, PluginError> {
    let mut out = Vec::new();
    for s in from {
        let own = s.inspected["id"] == t.inspected["id"];
        for id in &s.ids {
            let curve = s.inspected["curves"].as_array().and_then(|c| c.iter().find(|c| c["id"].as_str() == Some(id)));
            let Some(curve) = curve.filter(|c| c["type"] == "line") else { return Err(bad("line", "pick a straight sketch line")) };
            if own && curve["construction"] != true {
                return Err(bad(
                    "line",
                    "this line is part of the sketch the Profile cuts: draw the line in a sketch of its own, or make it a construction line",
                ));
            }
            let (Some(a), Some(b)) = (point(&curve["start_at"]), point(&curve["end_at"])) else {
                return Err(bad("line", "the line has no ends"));
            };
            out.push((across("line", &s.plane, &t.plane, a)?, across("line", &s.plane, &t.plane, b)?));
        }
    }
    Ok(out)
}

/// The outline point nearest the picked sketch point, or the X and Y given; None with neither.
fn place(p: &Value, t: &Target, u: JobUnits) -> Result<Option<P2>, PluginError> {
    let asked = match picks(p, "point")?.first() {
        Some(s) => {
            let id = s.ids.first().map(String::as_str);
            let at = s.inspected["points"].as_array().and_then(|v| v.iter().find(|q| q["id"].as_str() == id)).and_then(|q| point(&q["at"]));
            across("point", &s.plane, &t.plane, at.ok_or_else(|| bad("point", "the picked point is no longer in its sketch"))?)?
        }
        None => {
            if ["x", "y"].iter().all(|k| p.get(*k).is_none_or(Value::is_null)) {
                return Ok(None);
            }
            // In the job's units, as every toolpath form is.
            let k = u.mm();
            let read = |key: &str| -> Result<f64, PluginError> {
                let v = num(p, key, f64::NAN)?;
                if v.is_nan() { Err(bad(key, "give both X and Y, or pick a sketch point")) } else { Ok(v * k) }
            };
            [read("x")?, read("y")?]
        }
    };
    let field = if p.get("point").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) { "point" } else { "x" };
    let reach = (2.0 * t.params.tool.diameter).max(10.0);
    match placed::nearest_outline(&t.shapes, asked) {
        Some((q, d)) if d <= reach => Ok(Some(round(q))),
        _ => Err(bad(field, format!("no shape this Profile cuts is within {reach:.0} mm of it"))),
    }
}

/// To 0.1 µm, which keeps the design's saved list short.
fn round(q: P2) -> P2 {
    q.map(|v| {
        let r = (v * 1e4).round() / 1e4;
        if r == 0.0 { 0.0 } else { r }
    })
}

// ------------------------------------------------------------- the change ----

/// Tabs after a line: where it added them, and what it left out and why.
#[derive(Debug, Default, PartialEq)]
struct Stroke {
    added: usize,
    notes: Vec<String>,
}

/// Add a tab wherever `lines` cross `shapes`. One within a tab's length of a tab placed before,
/// by an earlier line of these too, is that tab again and is left out.
fn add_along(tabs: &mut Vec<P2>, shapes: &[Region], lines: &[(P2, P2)], tab_length: f64) -> Stroke {
    let mut out = Stroke::default();
    let (mut again, mut along) = (0, 0);
    for &(a, b) in lines {
        let found = placed::crossings(shapes, a, b);
        along += found.along;
        let before = tabs.len();
        for q in found.points {
            if tabs[..before].iter().any(|&t| placed::along_outline(shapes, t, q).is_some_and(|d| d < tab_length)) {
                again += 1;
            } else {
                tabs.push(round(q));
                out.added += 1;
            }
        }
    }
    if again > 0 {
        out.notes.push(format!("{again} crossing(s) already had a tab"));
    }
    if along > 0 {
        out.notes.push(format!("no tab where the line runs along an edge ({along} place(s))"));
    }
    out
}

/// Remove or change the tab the form names, counted from 1.
fn tab_index(p: &Value, tabs: &[P2]) -> Result<usize, PluginError> {
    let n = text(p, "tab").ok_or_else(|| bad("tab", "choose a tab"))?;
    n.parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .filter(|i| *i < tabs.len())
        .ok_or_else(|| bad("tab", format!("there is no placed tab {n}: there are {}", tabs.len())))
}

/// Profile Tabs' OK, and its preview.
pub fn apply(p: &Value) -> Result<Value, PluginError> {
    let (job, st) = crate::read_job_setup()?;
    let Some(def) = chosen(&job, p) else {
        return Err(match text(p, "toolpath") {
            Some(n) => bad("toolpath", format!("no Profile toolpath called '{n}'")),
            None => bad("toolpath", "this design has no Profile toolpath: make one first"),
        });
    };
    let Some(params) = profile_of(def).cloned() else { return Err(bad("toolpath", "tabs are placed on a Profile")) };
    crate::toolpaths_panel::check_legacy_picks(&job, def)?;
    let inspected = run("sketch.inspect", json!({ "sketch": def.sketch }))?;
    let plane = Plane::of_sketch(&inspected).ok_or_else(|| bad("toolpath", "its sketch has no plane"))?;
    let sketch = parse_sketch(&inspected.to_string()).map_err(|e| bad("toolpath", e.0))?;
    let shapes = job::cut_shapes(def, &sketch).map_err(|e| bad("toolpath", e.0))?;
    let mut t = Target { def: def.clone(), params, inspected, plane, shapes };

    let before = (t.params.placed_tabs.clone(), t.params.tabs, t.params.tab_spacing);
    let mut tabs = before.0.clone();
    let units = st.job.map_or(JobUnits::Mm, |j| j.units);
    let preview = crate::in_preview();
    // Nothing picked yet: the preview shows the tabs as they are; OK asks for what is missing.
    let missing = |field: &str, what: &str| if preview { Ok(()) } else { Err(bad(field, what)) };
    let (mut notes, mut shown, mut drawn_with) = (Vec::new(), None, Vec::new());
    match text(p, "action").unwrap_or("line") {
        "line" => {
            drawn_with = picks(p, "line")?;
            if drawn_with.is_empty() {
                missing("line", "pick a sketch line drawn across the parts")?;
            } else {
                if flag(p, "replace", false) {
                    tabs.clear();
                }
                let stroke = add_along(&mut tabs, &t.shapes, &lines(&drawn_with, &t)?, t.params.tab_length);
                if stroke.added == 0 {
                    let why = if stroke.notes.is_empty() { "it crosses no shape this Profile cuts".to_string() } else { stroke.notes.join("; ") };
                    return Err(bad("line", format!("no tab to add: {why}")));
                }
                notes = stroke.notes;
            }
        }
        "add" => match place(p, &t, units)? {
            Some(q) if tabs.iter().any(|&o| placed::along_outline(&t.shapes, o, q).is_some_and(|d| d < 0.01)) => {
                return Err(bad("point", "there is a tab there already"));
            }
            Some(q) => tabs.push(q),
            None => missing("point", "pick a sketch point, or give X and Y")?,
        },
        "move" if !tabs.is_empty() => {
            let i = tab_index(p, &tabs)?;
            shown = Some(i);
            match place(p, &t, units)? {
                Some(q) => tabs[i] = q,
                None => missing("point", "pick a sketch point, or give X and Y")?,
            }
        }
        "delete" if !tabs.is_empty() => {
            let i = tab_index(p, &tabs)?;
            tabs.remove(i);
        }
        "move" | "delete" => return Err(bad("tab", "no tab is placed on this Profile yet")),
        "delete_stale" => tabs.retain(|&q| placed::on_outline(&t.shapes, q)),
        "delete_all" => tabs.clear(),
        "convert" => {
            let auto = automatic_tabs(&t.shapes, &t.params);
            if auto.is_empty() {
                return Err(bad("action", "this Profile has no automatic tabs"));
            }
            tabs.extend(auto.into_iter().map(round));
            (t.params.tabs, t.params.tab_spacing) = (0, 0.0);
        }
        _ => return Err(bad("action", "must be line, add, move, delete, delete_stale, delete_all or convert")),
    }
    if tabs.len() > MAX_TABS {
        return Err(bad("action", format!("that would place {} tabs: at most {MAX_TABS} fit in one toolpath", tabs.len())));
    }
    t.params.placed_tabs = tabs;
    let changed = before != (t.params.placed_tabs.clone(), t.params.tabs, t.params.tab_spacing);
    if !changed && !preview {
        return Ok(json!({ "toolpath": t.def.name, "note": "no tab to change", "tabs": listed(&t.params, &tab_spots(&t.shapes, &t.params)) }));
    }
    let spots = tab_spots(&t.shapes, &t.params);
    let mut reply = json!({ "toolpath": t.def.name, "tabs": listed(&t.params, &spots) });
    let stale: Vec<usize> = spots.iter().zip(1..).filter(|(s, _)| s.trouble == Some(Trouble::Stale)).map(|(_, n)| n).collect();
    if preview {
        // As OK would check it. The drawing itself is left out: a preview shows none.
        if stale.is_empty() {
            job::compute(&changed_def(&t), &sketch).map_err(|e| bad("toolpath", e.to_string()))?;
        }
        draw_markers(&t, &spots, shown)?;
    } else if !stale.is_empty() {
        // Several tabs left behind by their shapes are put right one at a time: kept, with nothing
        // cut or drawn from them. The toolpath stays Changed, and Export refuses it until then.
        let mut job = job;
        job.upsert(changed_def(&t));
        crate::write_job(&job, &st)?;
        notes.push(format!("{} still off the shapes: move or delete before Redraw", placed::numbered(&stale)));
    } else {
        let saved = save(&t, &sketch, job, &st)?;
        for key in ["operations", "warning", "preview"] {
            reply[key] = saved[key].clone();
        }
    }
    if !preview && flag(p, "delete_line", true) {
        notes.extend(delete_lines(&drawn_with, &t)?);
    }
    if !notes.is_empty() {
        reply["note"] = json!(notes.join("; "));
    }
    Ok(reply)
}

/// The placed tabs for a reply: where each is, on the outline and on the cut, and its trouble.
fn listed(p: &ProfileParams, spots: &[Spot]) -> Value {
    let r = |q: P2| round(q);
    json!(
        spots
            .iter()
            .zip(1..)
            .map(|(s, n)| {
                let warning = placed::warnings(std::slice::from_ref(s)).into_iter().next().map(|w| w.replacen("placed tab 1", &format!("placed tab {n}"), 1));
                json!({ "tab": n, "at": r(s.at), "cut_at": s.centres.iter().map(|c| r(c.at)).collect::<Vec<_>>(), "length_mm": p.tab_length, "warning": warning })
            })
            .collect::<Vec<_>>()
    )
}

/// The Profile with its new tabs, in its settings and its form, nothing else changed.
fn changed_def(t: &Target) -> ToolpathDef {
    let mut def = t.def.clone();
    if let Some(params) = def.form.as_mut().map(|f| &mut f["params"]) {
        if t.params.placed_tabs.is_empty() {
            if let Some(o) = params.as_object_mut() {
                o.remove(FIELD);
            }
        } else {
            params[FIELD] = json!(json!(t.params.placed_tabs).to_string());
        }
        if t.params.tabs == 0 && t.params.tab_spacing == 0.0 {
            params["tab_placement"] = json!("count");
            params["tabs"] = json!(0);
        }
    }
    def.kind = Kind::Profile(t.params.clone());
    def
}

/// Save it, and draw it if it was drawn.
fn save(t: &Target, sketch: &carvepath_engine::Sketch, job: Job, st: &Setup) -> Result<Value, PluginError> {
    let def = changed_def(t);
    let draw = def.drawn != Some(false);
    crate::save_sketch_toolpath(def, sketch, t.plane, job, st, draw)
}

// ------------------------------------------------------------ in the view ----

/// Draw the tabs on the preview's copy of the design, where they are left in the cut. SolidCraft
/// paints only bodies of a plugin's preview, all in its own preview colour, so what a tab is
/// shows in its shape: a block as long and as thick as the tab and as wide as the cut, a taller
/// one for the tab being moved, and a cross for one that can't be cut as asked.
fn draw_markers(t: &Target, spots: &[Spot], picked: Option<usize>) -> Result<(), PluginError> {
    let (mut good, mut chosen): (Vec<[P2; 4]>, Vec<[P2; 4]>) = (Vec::new(), Vec::new());
    let mut wrong: Vec<[P2; 12]> = Vec::new();
    let (half, r) = (t.params.tab_length / 2.0, t.params.tool.radius());
    let mut crossed: Vec<P2> = Vec::new();
    for (i, s) in spots.iter().enumerate() {
        if s.trouble.is_none() {
            let to = if picked == Some(i) { &mut chosen } else { &mut good };
            to.extend(s.centres.iter().map(|c| [(-half, -r), (half, -r), (half, r), (-half, r)].map(|q| turned(c.at, c.along, q))));
            continue;
        }
        let at: Vec<P2> = if s.centres.is_empty() { vec![s.at] } else { s.centres.iter().map(|c| c.at).collect() };
        for c in at {
            // Two crosses in one place are one: the outline must not run over itself.
            if crossed.iter().all(|o| (o[0] - c[0]).hypot(o[1] - c[1]) > 4.0 * r) {
                crossed.push(c);
                wrong.push(cross(c, r));
            }
        }
    }
    let bottom = -(t.def.start_depth + t.params.depth);
    let thick = t.params.tab_thickness;
    marked(t, "Tabs", &good, bottom, thick)?;
    marked(t, "Tab to move", &chosen, bottom, 4.0 * thick)?;
    marked(t, "Tabs to check", &wrong, bottom, 4.0 * thick)
}

/// `q` along and across a cut running in the direction `along` through `c`.
fn turned(c: P2, along: P2, q: (f64, f64)) -> P2 {
    [c[0] + along[0] * q.0 - along[1] * q.1, c[1] + along[1] * q.0 + along[0] * q.1]
}

/// The outline of a diagonal cross round `c`, its arms twice the cutter's radius long.
fn cross(c: P2, r: f64) -> [P2; 12] {
    let (w, l) = (0.3 * r, 2.0 * r);
    let d = std::f64::consts::FRAC_1_SQRT_2;
    [(l, -w), (l, w), (w, w), (w, l), (-w, l), (-w, w), (-l, w), (-l, -w), (-w, -w), (-w, -l), (w, -l), (w, -w)].map(|q| turned(c, [d, d], q))
}

/// Bodies `height` tall on these outlines in the Profile's sketch, standing on `bottom`.
fn marked<const N: usize>(t: &Target, name: &str, outlines: &[[P2; N]], bottom: f64, height: f64) -> Result<(), PluginError> {
    if outlines.is_empty() {
        return Ok(());
    }
    let plane = json!({ "origin": t.plane.origin, "x_dir": t.plane.x_dir, "y_dir": t.plane.y_dir });
    let sketch = run("sketch.create", json!({ "plane": plane, "name": name }))?["sketch"].clone();
    // A run may make 256 host calls, and each outline is one.
    for o in outlines.iter().take(MAX_MARKED) {
        run("sketch.line", json!({ "points": o.as_slice(), "closed": true }))?;
    }
    run("sketch.finish", json!({}))?;
    run("solid.extrude", json!({ "sketch": sketch, "start_offset": bottom, "distance": height, "operation": "new", "name": name }))?;
    Ok(())
}

/// Delete the sketches the picked lines were drawn in, when they hold nothing else and no
/// toolpath uses them. Says which were kept.
fn delete_lines(from: &[Picked], t: &Target) -> Result<Vec<String>, PluginError> {
    let mut notes = Vec::new();
    if from.is_empty() {
        return Ok(notes);
    }
    let job = crate::read_job()?;
    let have = crate::features()?;
    for s in from {
        let name = s.inspected["name"].as_str().unwrap_or_default();
        let feature = have.iter().find(|f| Some(f.id) == s.inspected["id"].as_u64() && f.kind == "Sketch");
        let only_lines = s.inspected["curves"].as_array().is_some_and(|c| c.iter().all(|c| s.ids.iter().any(|id| c["id"].as_str() == Some(id))));
        let used = job.toolpaths.iter().any(|d| d.sketch == name || d.kind.boundary().is_some_and(|b| b.sketch == name));
        match feature.filter(|_| only_lines && !used && s.inspected["id"] != t.inspected["id"]) {
            Some(f) => {
                run("timeline.delete", json!({ "feature": f.id }))?;
            }
            None => notes.push(format!("kept sketch '{name}': it is used for more than the line")),
        }
    }
    Ok(notes)
}

/// The Toolpaths panel's note for a changed toolpath whose placed tabs are off its shapes now.
pub fn stale_note(def: &ToolpathDef) -> Option<String> {
    let p = profile_of(def).filter(|p| !p.placed_tabs.is_empty())?;
    let inspected = run("sketch.inspect", json!({ "sketch": def.sketch })).ok()?;
    let shapes = job::cut_shapes(def, &parse_sketch(&inspected.to_string()).ok()?).ok()?;
    let stale: Vec<usize> = p.placed_tabs.iter().zip(1..).filter(|(q, _)| !placed::on_outline(&shapes, **q)).map(|(_, n)| n).collect();
    (!stale.is_empty()).then(|| format!("{} off the shapes: fix with Profile Tabs", placed::numbered(&stale)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes() -> Vec<Region> {
        let r = |x: f64| Region { outer: vec![[x, 0.0], [x + 40.0, 0.0], [x + 40.0, 30.0], [x, 30.0]], holes: vec![] };
        vec![r(0.0), r(60.0)]
    }

    #[test]
    fn a_repeated_stroke_adds_no_second_tab() {
        let mut tabs = Vec::new();
        let line = ([-10.0, 15.0], [110.0, 15.0]);
        assert_eq!(add_along(&mut tabs, &shapes(), &[line], 6.0), Stroke { added: 4, notes: vec![] });
        // Again, the other way round, and by hand a little off.
        for l in [line, (line.1, line.0), ([-10.0, 16.0], [110.0, 15.5])] {
            let s = add_along(&mut tabs, &shapes(), &[l], 6.0);
            assert_eq!((s.added, tabs.len()), (0, 4), "{s:?}");
            assert_eq!(s.notes, ["4 crossing(s) already had a tab"]);
        }
        // The same line picked twice in one go, and a second line further up.
        let mut both = Vec::new();
        assert_eq!(add_along(&mut both, &shapes(), &[line, line], 6.0).added, 4);
        assert_eq!(add_along(&mut both, &shapes(), &[([-10.0, 25.0], [50.0, 25.0])], 6.0).added, 2);
    }

    #[test]
    fn a_profile_form_keeps_its_placed_tabs_until_told_not_to() {
        let mut p = json!({ "tabs": 0, FIELD: "[[0.0,15.0],[40.0,15.0]]" });
        assert_eq!(kept(&p).unwrap(), [[0.0, 15.0], [40.0, 15.0]]);
        let mut o = json!({});
        profile_fields(&p, &mut o);
        assert_eq!((&o[FIELD]["visible"], &o[KEEP]["visible"]), (&json!(false), &json!(true)));
        p[KEEP] = json!(true);
        settle(&mut p);
        assert_eq!(p, json!({ "tabs": 0, FIELD: "[[0.0,15.0],[40.0,15.0]]" }));
        p[KEEP] = json!(false);
        assert!(kept(&p).unwrap().is_empty());
        settle(&mut p);
        assert_eq!(p, json!({ "tabs": 0 }));
        profile_fields(&p, &mut o);
        assert_eq!(o[KEEP]["visible"], json!(false));
        assert!(kept(&json!({ FIELD: "four" })).is_err());
    }

    #[test]
    fn a_line_on_a_raised_or_turned_parallel_plane_lands_where_it_is_seen() {
        let to = Plane { origin: [10.0, 5.0, 0.0], x_dir: [0.0, 1.0, 0.0], y_dir: [-1.0, 0.0, 0.0] };
        assert_eq!(across("line", &Plane::xy(20.0), &to, [7.0, 9.0]).unwrap(), [4.0, 3.0]);
        let upright = Plane { origin: [0.0; 3], x_dir: [1.0, 0.0, 0.0], y_dir: [0.0, 0.0, 1.0] };
        assert!(across("line", &upright, &to, [0.0, 0.0]).is_err());
    }
}
