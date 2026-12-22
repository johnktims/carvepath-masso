//! The Toolpaths panel: the design's toolpaths in cutting order.
//! Edit, Move up, Move down and Delete act on the toolpath picked in the list; double-clicking a
//! toolpath edits it.

use crate::craft::plugin::types::{PluginError, Value as UiValue};
use crate::craft::plugin::{forms, ui};
use crate::panel::{datum as d, next_rev, row_key, store, stored};
use carvepath_engine::setup;
use serde_json::{Value, json};

const PANEL: &str = "toolpaths";
/// Per-user: the toolpath picked in the list, by name.
const SELECTED_KEY: &str = "selected-toolpath";
/// Per-user: a counter that changes every redraw (see `panel::next_rev`).
const REV_KEY: &str = "toolpaths-panel-rev";
/// Per-user: how many rows the last redraw wrote, to clear left-over rows.
const ROWS_KEY: &str = "toolpaths-panel-rows";
/// Per-user: times worked out for toolpaths that have none kept in their design (made before
/// times were kept), by `fingerprint`, newest last. Kept here, not in the design, so opening the
/// panel never changes the design.
const TIMES_KEY: &str = "toolpath-times";
/// How many worked-out times to keep.
const TIMES_KEPT: usize = 500;

/// A toolpath's settings with the setup it is cut with: the same fingerprint, the same time.
fn fingerprint(def: &carvepath_engine::job::ToolpathDef, st: &setup::Setup) -> String {
    // FNV-1a: stable across runs and builds, unlike std's hasher.
    let text = format!("{}|{}", serde_json::to_string(def).unwrap_or_default(), serde_json::to_string(st).unwrap_or_default());
    let h = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}")
}

/// A toolpath's time: kept in the design when it was made, else worked out by the Toolpaths button.
fn time_of(job: &carvepath_engine::job::Job, def: &carvepath_engine::job::ToolpathDef, st: &setup::Setup, times: &[(String, f64)]) -> Option<f64> {
    job.time(&def.name).or_else(|| {
        let key = fingerprint(def, st);
        times.iter().rev().find(|(k, _)| *k == key).map(|(_, s)| *s)
    })
}

/// Work out the times the panel has none for, by rebuilding those toolpaths from the design as the
/// exporter does: sketch toolpaths first, then images and bodies (the slow ones). Each time is
/// kept as soon as it is known; a toolpath that can't be rebuilt is left without one.
fn fill_missing_times() -> Result<(), PluginError> {
    let (job, st) = crate::read_job_setup()?;
    let mut times: Vec<(String, f64)> = stored(TIMES_KEY).unwrap_or_default();
    let mut missing: Vec<&carvepath_engine::job::ToolpathDef> = job.toolpaths.iter().filter(|t| time_of(&job, t, &st, &times).is_none()).collect();
    if missing.is_empty() {
        return Ok(());
    }
    missing.sort_by_key(|t| t.kind.relief().is_some() || t.kind.image().is_some());
    let doc = crate::doc()?;
    let meta = &doc["metadata"];
    let mut models = carvepath_engine::job::Models::new();
    for def in missing {
        let rebuilt = carvepath_engine::job::rebuild(def, meta, &st, &mut models, crate::engine_run);
        let Ok((ops, side)) = rebuilt else { continue };
        let seconds = setup::estimate_ops(&ops, &st, side).seconds;
        times.retain(|(k, _)| *k != fingerprint(def, &st));
        times.push((fingerprint(def, &st), seconds));
        let drop = times.len().saturating_sub(TIMES_KEPT);
        times.drain(..drop);
        store(TIMES_KEY, &times)?;
    }
    Ok(())
}

pub fn selected() -> Option<String> {
    stored(SELECTED_KEY)
}

fn set_selected(name: &str) -> Result<(), PluginError> {
    store(SELECTED_KEY, &name)
}

/// Redraw the panel from the design's toolpaths (depths in the Job Setup's units). The picked
/// toolpath is marked » (see `panel::next_rev`).
pub fn refresh() -> Result<(), PluginError> {
    let (job, st) = crate::read_job_setup()?;
    let u = st.job.map_or(setup::JobUnits::Mm, |j| j.units);
    let sel = selected().filter(|s| job.toolpaths.iter().any(|t| &t.name == s));
    let times: Vec<(String, f64)> = stored(TIMES_KEY).unwrap_or_default();
    let mut seen = std::collections::HashMap::new();
    let rev = next_rev(REV_KEY);
    let mut data = Vec::new();
    let mut total = (0.0, 0_usize);
    for (i, t) in job.toolpaths.iter().enumerate() {
        let row = |k: &str| format!("/toolpaths/{i}/{k}");
        let mark = if sel.as_deref() == Some(t.name.as_str()) { "» " } else { "" };
        let tool = t.kind.tool();
        let tool_text = match tool.number {
            Some(n) => format!("T{n} - {}", tool.name()),
            None => tool.name(),
        };
        let depth = t.deepest().map(|mm| crate::form::length_text(mm, u)).unwrap_or_default();
        data.push(d(row("id"), UiValue::Text(format!("{}#{rev}", t.name))));
        data.push(d(row("name"), UiValue::Text(format!("{mark}{}. {}", i + 1, t.name))));
        data.push(d(row("type"), UiValue::Text(t.kind.label().into())));
        data.push(d(row("tool"), UiValue::Text(tool_text)));
        data.push(d(row("depth"), UiValue::Text(depth)));
        let secs = time_of(&job, t, &st, &times);
        match secs {
            Some(s) => total.0 += s,
            None => total.1 += 1,
        }
        data.push(d(row("time"), UiValue::Text(secs.map(carvepath_engine::estimate::duration_text).unwrap_or_default())));
        data.push(d(row("status"), UiValue::Text(status_text(&job, t, &st, &mut seen))));
    }
    // The whole job's time, as a last row (not a toolpath: picking it picks nothing).
    if !job.toolpaths.is_empty() {
        let i = job.toolpaths.len();
        data.push(d(format!("/toolpaths/{i}/id"), UiValue::Text(format!("{TOTAL_ROW}#{rev}"))));
        data.push(d(format!("/toolpaths/{i}/name"), UiValue::Text("Total".into())));
        data.push(d(format!("/toolpaths/{i}/time"), UiValue::Text(total_text(total.0, total.1))));
        for k in ["type", "tool", "depth", "status"] {
            data.push(d(format!("/toolpaths/{i}/{k}"), UiValue::Text(String::new())));
        }
    }
    if job.toolpaths.is_empty() {
        data.push(d("/toolpaths/0/id".into(), UiValue::Text(format!("none#{rev}"))));
        data.push(d("/toolpaths/0/name".into(), UiValue::Text("No toolpaths yet: add one from Cut, Carve or Relief".into())));
        for k in ["type", "tool", "depth", "time", "status"] {
            data.push(d(format!("/toolpaths/0/{k}"), UiValue::Text(String::new())));
        }
    }
    // Clearing first blanks the panel for a moment, so only clear when the list changed length.
    let rows = if job.toolpaths.is_empty() { 1 } else { job.toolpaths.len() + 1 };
    if stored::<usize>(ROWS_KEY) != Some(rows) {
        ui::clear_data(PANEL)?;
    }
    store(ROWS_KEY, &rows)?;
    ui::set_data(PANEL, &data)?;
    Ok(())
}

/// The Status column's text for a toolpath whose design changed.
const CHANGED: &str = "Changed: Redraw";

/// The Total row's id (before its `#rev`): printable, as the app requires, and not a toolpath's
/// name, since a form's Name doesn't start with "#".
const TOTAL_ROW: &str = "#total";

/// The whole job's time: the sum of the toolpaths' times, "at least" while some aren't known.
fn total_text(seconds: f64, unknown: usize) -> String {
    let t = carvepath_engine::estimate::duration_text(seconds);
    match unknown {
        0 => t,
        n => format!("at least {t} ({n} not known)"),
    }
}

/// Whether a toolpath still matches the design: its sketch or body and the setup as they were
/// when it was made. Blank when that isn't known (made before 0.2.4, or the design couldn't be
/// read). A toolpath that matches but couldn't do all it was asked (shapes the tool does not
/// fit in) says what instead of "Up to date"; a changed one says to redraw, which makes its
/// warning anew.
fn status(
    job: &carvepath_engine::job::Job,
    def: &carvepath_engine::job::ToolpathDef,
    st: &setup::Setup,
    seen: &mut std::collections::HashMap<String, String>,
) -> String {
    let warning = job.warning(&def.name).map(String::from);
    if !job.sources.contains_key(&def.name) {
        return warning.unwrap_or_default();
    }
    match carvepath_engine::job::sources_fingerprint(def, st, seen, crate::engine_run).map(|now| job.out_of_date(&def.name, &now)) {
        Ok(Some(true)) => CHANGED.into(),
        Ok(Some(false)) => warning.unwrap_or_else(|| "Up to date".into()),
        _ => warning.unwrap_or_default(),
    }
}

/// Where a toolpath, as it was last made, cuts into the bed or off the material of the Job Setup
/// as it is now, in a few words: "Cut: cuts 9.50 mm into the bed, past the 1.00 mm allowance:
/// export refuses it". Empty for a toolpath made before Carvepath kept where it reaches.
fn material_notes(job: &carvepath_engine::job::Job, def: &carvepath_engine::job::ToolpathDef, st: &setup::Setup) -> Vec<String> {
    let (Some(j), Some(reach)) = (crate::planar_job(st), job.reach.get(&def.name)) else { return Vec::new() };
    reach
        .iter()
        .flat_map(|r| {
            let named = r.name != def.name;
            r.brief(&j).into_iter().map(move |b| if named { format!("{}: {b}", r.name) } else { b })
        })
        .collect()
}

/// The Status column: whether the toolpath matches the design, then its warnings against the
/// material.
fn status_text(
    job: &carvepath_engine::job::Job,
    def: &carvepath_engine::job::ToolpathDef,
    st: &setup::Setup,
    seen: &mut std::collections::HashMap<String, String>,
) -> String {
    let mut parts: Vec<String> = vec![status(job, def, st, seen)];
    if parts[0] == CHANGED {
        parts.extend(crate::tabs::stale_note(def));
    }
    parts.retain(|p| !p.is_empty());
    parts.extend(material_notes(job, def, st));
    parts.join(" · ")
}

/// Redraw the panel after the toolpaths or the setup changed, if it can be: a dialog's live
/// preview has no panel to draw in, and a missing panel is no reason to fail the change.
pub fn refresh_quietly() {
    if !crate::in_preview() {
        let _ = refresh();
    }
}

/// The ribbon's Toolpaths button: show the panel.
pub fn open() -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "opens the Toolpaths panel" }));
    }
    refresh()?;
    ui::show_panel(PANEL, true)?;
    // Toolpaths made before times were kept: worked out now, then shown.
    fill_missing_times()?;
    refresh()?;
    let (job, st) = crate::read_job_setup()?;
    let times: Vec<(String, f64)> = stored(TIMES_KEY).unwrap_or_default();
    // As the panel shows them, for scripts.
    let mut seen = std::collections::HashMap::new();
    let list: Vec<Value> = job
        .toolpaths
        .iter()
        .map(|t| {
            let warning = Some(material_notes(&job, t, &st).join("; ")).filter(|w| !w.is_empty());
            json!({
                "name": t.name,
                "time": time_of(&job, t, &st, &times).map(carvepath_engine::estimate::duration_text),
                "status": status_text(&job, t, &st, &mut seen),
                "warning": warning,
            })
        })
        .collect();
    let known: Vec<f64> = job.toolpaths.iter().filter_map(|t| time_of(&job, t, &st, &times)).collect();
    let total = total_text(known.iter().sum(), job.toolpaths.len() - known.len());
    Ok(json!({ "toolpaths": list, "total": total }))
}

/// A click in the list picks that toolpath.
pub fn on_change(p: &Value) -> Result<Value, PluginError> {
    if p["event"].as_str() == Some("select")
        && let Some(row) = p["row"].as_str()
    {
        let name = row_key(row);
        if crate::read_job()?.toolpaths.iter().any(|t| t.name == name) {
            set_selected(name)?;
        }
    }
    refresh()?;
    Ok(json!({ "selected": selected() }))
}

/// Move up, Move down or Delete, on the picked toolpath.
pub fn action(entry: &str) -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "acts on the toolpath picked in the Toolpaths panel" }));
    }
    let (mut job, st) = crate::read_job_setup()?;
    let Some(name) = selected().filter(|s| job.toolpaths.iter().any(|t| &t.name == s)) else {
        return Err(crate::bad("toolpath", "pick a toolpath in the Toolpaths list first"));
    };
    let at = job.toolpaths.iter().position(|t| t.name == name).unwrap_or(0);
    let note = match entry {
        "toolpath-up" => {
            if at > 0 {
                job.move_to(&name, at - 1);
            }
            format!("{name} is now {}", job.toolpaths.iter().position(|t| t.name == name).unwrap_or(0) + 1)
        }
        "toolpath-down" => {
            job.move_to(&name, at + 1);
            format!("{name} is now {}", job.toolpaths.iter().position(|t| t.name == name).unwrap_or(0) + 1)
        }
        "toolpath-delete" => {
            job.remove(&name);
            crate::delete_preview(&name)?;
            // The next toolpath (else the one before) becomes the picked one.
            if let Some(t) = job.toolpaths.get(at).or_else(|| job.toolpaths.last()) {
                set_selected(&t.name)?;
            }
            format!("removed {name}")
        }
        other => return Err(PluginError::Unsupported(format!("unknown entry {other}"))),
    };
    crate::write_job(&job, &st)?;
    refresh()?;
    ui::show_panel(PANEL, true)?;
    Ok(json!({ "note": note }))
}

/// Redraw: make the picked toolpath again from the form it was made with, as Edit then OK would
/// (OK runs nothing when no value changed), so its drawing, time and cut follow the design as it
/// is now. Its drawing is turned on.
pub fn redraw() -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "redraws the toolpath picked in the Toolpaths panel" }));
    }
    let job = crate::read_job()?;
    let Some(name) = selected().filter(|s| job.toolpaths.iter().any(|t| &t.name == s)) else {
        return Err(crate::bad("toolpath", "pick a toolpath in the Toolpaths list first"));
    };
    let out = redraw_named(&job, &name)?;
    refresh()?;
    ui::show_panel(PANEL, true)?;
    Ok(json!({ "redrawn": name, "preview": out["preview"] }))
}

/// Make a toolpath again from the form it was made with, as Edit then Apply would.
fn redraw_named(job: &carvepath_engine::job::Job, name: &str) -> Result<Value, PluginError> {
    let Some(t) = job.toolpaths.iter().find(|t| t.name == name) else {
        return Err(crate::bad("toolpath", format!("no toolpath called '{name}'")));
    };
    let form = t.form.as_ref();
    let (Some(entry), Some(params)) = (form.and_then(|f| f["entry"].as_str()), form.map(|f| &f["params"])) else {
        return Err(crate::bad(
            "toolpath",
            format!(
                "{name} was made before Carvepath kept toolpath settings, so it can't be redrawn: make it again with the same name to replace it"
            ),
        ));
    };
    let Some(tp) = crate::form::toolpath(entry) else {
        return Err(crate::bad("toolpath", format!("{name}: unknown toolpath type {entry}")));
    };
    // In the job's units now, as Edit reopens it.
    let mut params = params.clone();
    check_legacy_picks(job, t)?;
    refresh_profile_selection(t, &mut params)?;
    refresh_boundary_selection(t, &mut params)?;
    let units = crate::read_setup()?.job.map_or(setup::JobUnits::Mm, |j| j.units);
    crate::form::in_units(entry, &mut params, units);
    params["preview"] = json!(true);
    params["name"] = json!(name);
    crate::apply_toolpath_form(tp, params)
}

/// A run may make 256 host calls. Redraw changed starts no new toolpath past this many, so the
/// one under way and the panel's refresh still fit; the rest wait for the next press.
const REDRAW_CALLS: usize = 150;

/// The Redraw changed button: redraw every toolpath the Status column says has changed, in
/// cutting order, as many as one run allows.
pub fn redraw_changed() -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "redraws the toolpaths whose design changed" }));
    }
    let (job, st) = crate::read_job_setup()?;
    let mut seen = std::collections::HashMap::new();
    // A radius grid lives in an external folder. Its saved snapshot cannot tell whether that
    // file changed, so this explicit button re-reads it even when the setup is unchanged.
    let changed: Vec<String> = job
        .toolpaths
        .iter()
        .filter(|t| {
            matches!(t.kind, carvepath_engine::job::Kind::RotaryRelief(_))
                || status(&job, t, &st, &mut seen) == CHANGED
                // No fingerprint to say it changed, but its picks can't be trusted: list it as failed.
                || (!job.sources.contains_key(&t.name) && check_legacy_picks(&job, t).is_err())
        })
        .map(|t| t.name.clone())
        .collect();
    let (mut redrawn, mut failed, mut left) = (Vec::new(), Vec::new(), Vec::new());
    for name in changed {
        if crate::host_calls() > REDRAW_CALLS {
            left.push(name);
            continue;
        }
        // Each redraw saves the job, so read it afresh.
        match redraw_named(&crate::read_job()?, &name) {
            Ok(_) => redrawn.push(name),
            Err(e) => failed.push(json!({ "toolpath": name, "error": crate::error_text(&e) })),
        }
    }
    refresh()?;
    ui::show_panel(PANEL, true)?;
    let note = match (redrawn.len(), left.len()) {
        (0, 0) if failed.is_empty() => "Every toolpath is up to date.".to_string(),
        (_, 0) => format!("Redrew {} toolpath(s).", redrawn.len()),
        (_, n) => format!("Redrew {} toolpath(s); press Redraw changed again for the other {n}.", redrawn.len()),
    };
    Ok(json!({ "redrawn": redrawn, "left": left, "failed": failed, "note": note }))
}

/// Reopen a toolpath's form filled in as it was made; Apply replaces the toolpath. The toolpath is
/// the double-clicked row, else the one picked in the list.
pub fn edit(p: &Value) -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "opens the picked toolpath's form" }));
    }
    let job = crate::read_job()?;
    let clicked = p["row"].as_str().map(|r| row_key(r).to_string());
    // A double-click on the Total row: nothing to edit.
    if clicked.as_deref() == Some(TOTAL_ROW) {
        refresh()?;
        return Ok(json!({ "note": "the Total row is the whole job's time, not a toolpath" }));
    }
    let Some(name) = clicked.or_else(selected).filter(|s| job.toolpaths.iter().any(|t| &t.name == s)) else {
        return Err(crate::bad("toolpath", "pick a toolpath in the Toolpaths list first"));
    };
    set_selected(&name)?;
    let Some(t) = job.toolpaths.iter().find(|t| t.name == name) else {
        return Err(crate::bad("toolpath", format!("no toolpath called '{name}'")));
    };
    let (Some(entry), Some(params)) = (t.form.as_ref().and_then(|f| f["entry"].as_str()), t.form.as_ref().map(|f| &f["params"])) else {
        return Err(crate::bad(
            "toolpath",
            format!("{name} was made before Carvepath kept toolpath settings, so it can't be edited: make it again with the same name to replace it"),
        ));
    };
    // Reopened in the job's units now: a form filled in inches reopens in mm after the Job Setup
    // changed to mm, the same cut in either.
    let mut params = params.clone();
    // Picks that no longer say which shapes to cut are cleared, so the form opens to pick them
    // again; Redraw and export keep refusing the toolpath until then.
    let stale = check_legacy_picks(&job, t).and_then(|()| refresh_profile_selection(t, &mut params)).err().map(|e| {
        clear_profile_picks(&mut params);
        crate::error_text(&e)
    });
    refresh_boundary_selection(t, &mut params)?;
    let units = crate::read_setup()?.job.map_or(setup::JobUnits::Mm, |j| j.units);
    crate::form::in_units(entry, &mut params, units);
    forms::open(entry, &params.to_string())?;
    refresh()?;
    let mut reply = json!({ "editing": name, "entry": entry });
    if let Some(why) = stale {
        reply["note"] = json!(format!("its picked shapes were cleared, pick them again: {why}"));
    }
    Ok(reply)
}

/// Refuses a toolpath picked by an earlier build whose sketch or setup changed since (see
/// `carvepath_engine::job::check_legacy_picks`), naming it.
pub fn check_legacy_picks(job: &carvepath_engine::job::Job, t: &carvepath_engine::job::ToolpathDef) -> Result<(), PluginError> {
    if !t.legacy_picks() {
        return Ok(());
    }
    let st = crate::read_setup()?;
    carvepath_engine::job::check_legacy_picks(job, t, &st, &mut Default::default(), crate::engine_run).map_err(|e| crate::bad("profiles", e.0))
}

/// Leave the form's closed-profile picks out (picked curves stay).
fn clear_profile_picks(params: &mut Value) {
    if let Some(picks) = params["profiles"].as_array_mut() {
        picks.retain(|p| p.get("index").is_none());
    }
}

/// Update the form's picks to the profiles the toolpath cuts now before Edit or Redraw: every
/// profile of a followed text or sketch, or some picked profiles where they are now. A pick that
/// can no longer be told apart is refused, naming the toolpath, rather than cut as other shapes.
fn refresh_profile_selection(t: &carvepath_engine::job::ToolpathDef, params: &mut Value) -> Result<(), PluginError> {
    if t.follow.is_none() && t.picked_from.is_none() {
        return Ok(());
    }
    let Some(first) = params["profiles"].as_array().and_then(|a| a.iter().find(|p| p.get("index").is_some())).cloned() else {
        return Err(crate::bad("profiles", format!("{}: the saved selection is incomplete: edit the toolpath and pick again", t.name)));
    };
    let inspected = crate::run("sketch.inspect", json!({ "sketch": t.sketch }))?;
    let sketch = carvepath_engine::parse_sketch(&inspected.to_string()).map_err(|e| crate::bad("profiles", e.0))?;
    let indices = t.profile_indices(&sketch).map_err(|e| crate::bad("profiles", e.0))?;
    let curves =
        params["profiles"].as_array().map(|a| a.iter().filter(|p| p.get("index").is_none()).cloned().collect::<Vec<_>>()).unwrap_or_default();
    let mut picks: Vec<Value> = indices
        .into_iter()
        .map(|index| {
            let mut pick = first.clone();
            pick["index"] = json!(index);
            pick
        })
        .collect();
    picks.extend(curves);
    params["profiles"] = Value::Array(picks);
    Ok(())
}

/// Update stored form picks to the selected shapes' current profile indices before Edit or
/// Redraw. A reorder changes indices, while the sketch's curve IDs still identify the shapes.
fn refresh_boundary_selection(t: &carvepath_engine::job::ToolpathDef, params: &mut Value) -> Result<(), PluginError> {
    let Some(boundary) = t.kind.boundary().filter(|b| b.kind == carvepath_engine::relief::BoundaryKind::Sketch && !b.profile_curves.is_empty())
    else {
        return Ok(());
    };
    let inspected = crate::run("sketch.inspect", json!({ "sketch": boundary.sketch }))?;
    carvepath_engine::job::check_boundary_sketch(boundary, &inspected).map_err(|e| crate::bad("boundary_profiles", e.0))?;
    let sketch = carvepath_engine::parse_sketch(&inspected.to_string()).map_err(|e| crate::bad("boundary_profiles", e.0))?;
    let indices = carvepath_engine::job::resolve_boundary_profiles(&sketch, &boundary.profiles, &boundary.profile_curves)
        .map_err(|e| crate::bad("boundary_profiles", e.0))?;
    let Some(picks) = params["boundary_profiles"].as_array_mut().filter(|p| p.len() == indices.len()) else {
        return Err(crate::bad("boundary_profiles", "the saved selection is incomplete: pick its closed shapes again"));
    };
    for (pick, index) in picks.iter_mut().zip(indices) {
        pick["index"] = json!(index);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn clearing_stale_picks_keeps_picked_curves() {
        let mut params = json!({"profiles": [
            {"type": "profile", "sketch": "Text", "index": 0},
            {"type": "sketch_curve", "sketch": "Text", "id": "l1"},
            {"type": "profile", "sketch": "Text", "index": 1}
        ], "name": "Letters"});
        super::clear_profile_picks(&mut params);
        assert_eq!(params["profiles"], json!([{"type": "sketch_curve", "sketch": "Text", "id": "l1"}]));
        assert_eq!(params["name"], "Letters");
    }
}
