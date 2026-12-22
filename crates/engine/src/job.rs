//! The toolpath list a design carries: each entry names a toolpath, the
//! sketch it works on and its settings. Toolpaths are computed from the
//! sketch's current geometry whenever they are needed, so they follow edits.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::ops::{self, Operation, Tool, ToolKind};
use crate::{Error, Params, Sketch, err};

/// Where the list lives in the design's metadata.
pub const METADATA_KEY: &str = "org.carvepath.job";
/// Where the V-Carve plugin (before the Carvepath rename) kept the toolpath list.
pub const LEGACY_METADATA_KEY: &str = "org.vcarve-plugin.job";

/// The names of the design's sketches, from `document.inspect`.
pub fn sketch_names(doc: &serde_json::Value) -> Vec<String> {
    let sketches = doc["sketches"].as_array();
    let mut names: Vec<String> = sketches.map(|a| a.iter().filter_map(|s| s["name"].as_str().map(String::from)).collect()).unwrap_or_default();
    // A staged replacement must use a free host name while the previous drawing still exists.
    // The saved owner ID and name, rather than the host name suffix, identify the live toolpath.
    if let (Some(sketches), Some(owners)) = (sketches, doc["metadata"]["org.carvepath.preview_owners"]["sketches"].as_object()) {
        for (slot, owner) in owners {
            if let Some(name) = slot.strip_prefix("flat:") {
                let canonical = format!("{name} toolpath");
                names.retain(|saved| saved != &canonical);
                if sketches.iter().any(|sketch| sketch["id"] == owner["id"] && sketch["name"] == owner["name"]) {
                    names.push(canonical);
                }
            }
        }
    }
    names
}

#[cfg(test)]
#[test]
fn saved_preview_owner_resolves_a_staged_host_name() {
    let doc = serde_json::json!({
        "sketches": [
            {"id": 3, "name": "Relief toolpath"},
            {"id": 4, "name": "Relief toolpath (Carvepath 2)"}
        ],
        "metadata": {"org.carvepath.preview_owners": {"sketches": {
            "flat:Relief": {"id": 4, "name": "Relief toolpath (Carvepath 2)"}
        }}}
    });
    assert_eq!(sketch_names(&doc).iter().filter(|name| *name == "Relief toolpath").count(), 1);
    let mut absent = doc;
    absent["sketches"].as_array_mut().unwrap().pop();
    assert!(!sketch_names(&absent).iter().any(|name| name == "Relief toolpath"));
}

/// The design's toolpath list from its metadata object: the current key, else the legacy one.
pub fn stored(metadata: &serde_json::Value) -> Option<&serde_json::Value> {
    metadata.get(METADATA_KEY).or_else(|| metadata.get(LEGACY_METADATA_KEY))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InlayPart {
    /// Both parts in the job's material, the plug beside the pocket (one blank).
    #[default]
    Both,
    Female,
    Male,
    /// The pocket in the job's material and the plug, where the pocket is, in a second blank:
    /// exported as a file for each blank, never mixed.
    Pair,
}

/// Which piece of material an inlay pair's operation cuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blank {
    /// The job's material (Job Setup), where the pocket is cut.
    Pocket,
    /// The second blank the plug is cut from.
    Plug,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Vcarve { params: Params, v_tool: Tool, clear_tool: Option<Tool> },
    Profile(ops::ProfileParams),
    Pocket(ops::PocketParams),
    Drill(ops::DrillParams),
    Chamfer(ops::ChamferParams),
    Inlay { inlay: ops::InlayParams, params: Params, v_tool: Tool, clear_tool: Option<Tool>, part: InlayPart },
    QuickEngrave(ops::EngraveParams),
    Fluting(ops::FluteParams),
    Prism(ops::PrismParams),
    ThreadMill(ops::ThreadParams),
    Roughing3d(crate::relief::RoughParams),
    Finishing3d(crate::relief::FinishParams),
    PhotoVcarve(crate::image::PhotoParams),
    LaserProfile(crate::laser::LaserParams),
    Rounding(ops::RoundingParams),
    RotaryRelief(ops::RotaryReliefParams),
}

impl Kind {
    /// The toolpath's main tool (V-carve and inlay: the V-bit).
    pub fn tool_mut(&mut self) -> &mut Tool {
        match self {
            Kind::Vcarve { v_tool, .. } | Kind::Inlay { v_tool, .. } => v_tool,
            Kind::Profile(p) => &mut p.tool,
            Kind::Pocket(p) => &mut p.tool,
            Kind::Drill(p) => &mut p.tool,
            Kind::Chamfer(p) => &mut p.tool,
            Kind::QuickEngrave(p) => &mut p.tool,
            Kind::Fluting(p) => &mut p.tool,
            Kind::Prism(p) => &mut p.tool,
            Kind::ThreadMill(p) => &mut p.tool,
            Kind::Roughing3d(p) => &mut p.tool,
            Kind::Finishing3d(p) => &mut p.tool,
            Kind::PhotoVcarve(p) => &mut p.tool,
            Kind::LaserProfile(p) => &mut p.tool,
            Kind::Rounding(p) => &mut p.tool,
            Kind::RotaryRelief(p) => &mut p.tool,
        }
    }
    /// The toolpath's main tool (V-carve and inlay: the V-bit).
    pub fn tool(&self) -> &Tool {
        match self {
            Kind::Vcarve { v_tool, .. } | Kind::Inlay { v_tool, .. } => v_tool,
            Kind::Profile(p) => &p.tool,
            Kind::Pocket(p) => &p.tool,
            Kind::Drill(p) => &p.tool,
            Kind::Chamfer(p) => &p.tool,
            Kind::QuickEngrave(p) => &p.tool,
            Kind::Fluting(p) => &p.tool,
            Kind::Prism(p) => &p.tool,
            Kind::ThreadMill(p) => &p.tool,
            Kind::Roughing3d(p) => &p.tool,
            Kind::Finishing3d(p) => &p.tool,
            Kind::PhotoVcarve(p) => &p.tool,
            Kind::LaserProfile(p) => &p.tool,
            Kind::Rounding(p) => &p.tool,
            Kind::RotaryRelief(p) => &p.tool,
        }
    }
    /// The depth the toolpath is set to cut, mm, for the kinds that have one setting for it
    /// (V-carve: its deepest). `None` for those whose depth follows the geometry or a model.
    pub fn depth(&self) -> Option<f64> {
        match self {
            Kind::Vcarve { params, .. } => Some(params.max_depth),
            Kind::Profile(p) => Some(p.depth),
            Kind::Pocket(p) => Some(p.depth),
            Kind::Drill(p) => Some(p.depth),
            Kind::QuickEngrave(p) => Some(p.depth),
            Kind::Fluting(p) => Some(p.depth),
            Kind::PhotoVcarve(p) => Some(p.max_depth),
            _ => None,
        }
    }
    /// Whether this kind of toolpath can begin below the material's top (`ToolpathDef::start_depth`).
    pub fn takes_start_depth(&self) -> bool {
        matches!(self, Kind::Vcarve { .. } | Kind::Profile(_) | Kind::Pocket(_) | Kind::Drill(_) | Kind::QuickEngrave(_))
    }
    /// The tool types this kind of toolpath can cut with.
    pub fn accepts(&self) -> &'static [ToolKind] {
        use ToolKind::*;
        match self {
            Kind::Vcarve { .. } | Kind::Inlay { .. } | Kind::Chamfer(_) | Kind::Prism(_) | Kind::PhotoVcarve(_) => &[VBit],
            Kind::Profile(_) | Kind::Pocket(_) => &[EndMill, BullNose],
            Kind::Drill(_) => &[Drill, EndMill],
            Kind::QuickEngrave(_) => &[VBit, EndMill],
            Kind::Fluting(_) => &[BallNose, VBit, EndMill],
            Kind::ThreadMill(_) => &[ThreadMill],
            Kind::Roughing3d(_) | Kind::Finishing3d(_) => &[EndMill, BallNose, BullNose, TaperedBallNose],
            Kind::LaserProfile(_) => &[Laser],
            Kind::Rounding(_) => &[EndMill],
            Kind::RotaryRelief(_) => &[BallNose],
        }
    }
    /// Use a library tool for this toolpath: its exact shape, flutes, cutting length, tool number
    /// and name. Sizes, angles, speeds and feeds stay as the toolpath has them (the form starts
    /// from the library's, and an edit there is this toolpath's own).
    pub fn use_library_tool(&mut self, lib: &Tool) -> Result<(), Error> {
        if !self.accepts().contains(&lib.kind) {
            let names: Vec<String> = self.accepts().iter().map(|k| format!("{k:?}")).collect();
            return err(format!("{} is a {:?}; {} needs {}", lib.name(), lib.kind, self.label(), names.join(" or ")));
        }
        // V-bit toolpaths whose forms have no diameter field: the bit's diameter can only come
        // from the library (it sets how deep the bit reaches at full width).
        let no_diameter_field = matches!(self, Kind::Vcarve { .. } | Kind::Inlay { .. } | Kind::Chamfer(_) | Kind::Prism(_) | Kind::PhotoVcarve(_));
        let t = self.tool_mut();
        if no_diameter_field {
            t.diameter = lib.diameter;
        }
        if !matches!(t.kind, ToolKind::Drill | ToolKind::ThreadMill) || t.kind != lib.kind {
            t.kind = lib.kind;
        }
        t.flutes = lib.flutes;
        t.flute_length = lib.flute_length;
        t.corner_radius = lib.corner_radius;
        t.tip_radius = lib.tip_radius;
        if lib.kind == ToolKind::TaperedBallNose {
            t.angle_deg = lib.angle_deg;
        }
        t.number = lib.number;
        t.library_name = lib.library_name.clone();
        t.material = lib.material.clone();
        Ok(())
    }
}

impl Kind {
    /// A V-carve's or an inlay's clearing tool from the Tool Database: its number, name, diameter,
    /// speeds and feeds, cutting in layers of its pass depth unless the toolpath sets a stepdown of
    /// its own. The toolpath's stepdown is kept as set: 0 stays automatic, so the layers follow the
    /// tool's pass depth for the job's material and machine when it is cut (see [`clearing_params`]).
    /// A V-carve's clearing tool must not share the V-bit's number (the V-bit is set first).
    pub fn use_library_clear_tool(&mut self, lib: &Tool) -> Result<(), Error> {
        let (whose, params, clear_tool, v_number) = match self {
            Kind::Inlay { params, clear_tool, .. } => ("an inlay's", params, clear_tool, None),
            Kind::Vcarve { params, clear_tool, v_tool } => ("a V-carve's", params, clear_tool, v_tool.number),
            _ => return err("only a V-carve or an inlay takes a clearing tool here"),
        };
        if lib.kind != ToolKind::EndMill {
            return err(format!("{} is a {:?}; {whose} clearing tool must be a flat end mill", lib.name(), lib.kind));
        }
        if let Some(n) = lib.number
            && v_number == Some(n)
        {
            return err(format!(
                "{} and the V-bit are different cutters with the same T{n}; pick a clearing end mill with another number",
                lib.name()
            ));
        }
        if !(lib.diameter > 0.0) {
            return err(format!("{} has no diameter", lib.name()));
        }
        params.flat_tool_diameter = lib.diameter;
        let mut t = lib.clone();
        t.stepover = params.stepover;
        if params.stepdown > 0.0 {
            t.pass_depth = params.stepdown;
        }
        *clear_tool = Some(t);
        Ok(())
    }
}

impl Kind {
    pub fn label(&self) -> &'static str {
        match self {
            Kind::Vcarve { .. } => "V-carve",
            Kind::Profile(_) => "Profile",
            Kind::Pocket(_) => "Pocket",
            Kind::Drill(_) => "Drilling",
            Kind::Chamfer(_) => "Chamfer",
            Kind::Inlay { .. } => "V-carve inlay",
            Kind::QuickEngrave(_) => "Quick Engrave",
            Kind::Fluting(_) => "Fluting",
            Kind::Prism(_) => "Prism",
            Kind::ThreadMill(_) => "Thread Milling",
            Kind::Roughing3d(_) => "3D Roughing",
            Kind::Finishing3d(_) => "3D Finishing",
            Kind::PhotoVcarve(_) => "Photo V-carve",
            Kind::LaserProfile(_) => "Laser Profile",
            Kind::Rounding(_) => "Round square stock",
            Kind::RotaryRelief(_) => "Rotary relief finish",
        }
    }
}

impl Kind {
    /// For 3D toolpaths: how the model is placed, and the finest tool
    /// diameter the model must be sampled for.
    pub fn relief(&self) -> Option<(&crate::relief::ReliefSource, f64)> {
        match self {
            Kind::Roughing3d(p) if p.image.is_none() => Some((&p.source, p.tool.diameter)),
            Kind::Finishing3d(p) if p.image.is_none() => Some((&p.source, p.tool.diameter)),
            _ => None,
        }
    }
    /// For 3D toolpaths: the area the tool's centre stays in.
    pub fn boundary(&self) -> Option<&crate::relief::Boundary> {
        match self {
            Kind::Roughing3d(p) => Some(&p.boundary),
            Kind::Finishing3d(p) => Some(&p.boundary),
            _ => None,
        }
    }
    /// For toolpaths made from an image: where it is placed.
    pub fn image(&self) -> Option<&crate::image::ImagePlace> {
        match self {
            Kind::Roughing3d(p) => p.image.as_ref().map(|i| &i.place),
            Kind::Finishing3d(p) => p.image.as_ref().map(|i| &i.place),
            Kind::PhotoVcarve(p) => Some(&p.place),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolpathDef {
    pub name: String,
    /// The sketch whose geometry it cuts (for 3D toolpaths: the body).
    pub sketch: String,
    /// The sketch's profiles picked to cut (`sketch.inspect` profile indices). Empty: every
    /// closed profile of the sketch, counters of letters left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<usize>,
    /// Picks of every profile of the sketch, or of one text in it: the toolpath cuts every
    /// profile it has now, so editing the words keeps the whole text (`profiles` is then empty).
    /// Saved in place of `profiles`, which older readers then refuse instead of cutting a part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<Follow>,
    /// For a pick of some of the sketch's profiles: what they were when picked, so a sketch that
    /// since gained or lost profiles, or whose picked shapes changed, is refused. Saved with
    /// `profiles` as `{indices, count, curves, texts}`, which older readers refuse too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked_from: Option<PickedFrom>,
    /// Sketch curves picked to cut, by id (open lines for Fluting and Quick Engrave).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<String>,
    /// Whether a drawing ("<name> toolpath") was made for it: true, false (Draw the toolpath was
    /// off), or absent in designs saved before this was kept, which drew it by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn: Option<bool>,
    /// The form it was made with ({entry, params}), to reopen it filled in for editing.
    /// Absent for toolpaths made before this was kept, and for ones made by scripts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<serde_json::Value>,
    /// How far below the material's top the cut begins, mm: the floor of a recess an earlier
    /// toolpath cut. The kind's depth counts from here. 0 (and absent in a saved design): the
    /// top. Profile, Pocket, Drilling, V-carve and Quick Engrave only (see [`Kind::takes_start_depth`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start_depth: f64,
    #[serde(flatten)]
    pub kind: Kind,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// What a pick of every profile of a sketch, or of one text, follows as the sketch changes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "follow", rename_all = "snake_case")]
pub enum Follow {
    /// Every closed profile of the sketch.
    Sketch,
    /// Every closed profile of one text in the sketch, by its `sketch.inspect` link (`j1`).
    Text { link: String },
}

/// What some picked profiles of a sketch were when picked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct PickedFrom {
    /// How many closed profiles the sketch had.
    pub count: usize,
    /// Each picked profile's outline, by curve id, in the order of `profiles`.
    pub curves: Vec<Vec<String>>,
    /// The words of each text a picked profile belongs to, by link id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub texts: std::collections::BTreeMap<String, String>,
}

impl ToolpathDef {
    /// Keep how `profiles`, just picked in `sketch`, follow later edits of it: every profile of
    /// one text or of the whole sketch becomes a [`Follow`]; some of them, a [`PickedFrom`].
    pub fn keep_picks(&mut self, sketch: &Sketch) -> Result<(), Error> {
        self.follow = None;
        self.picked_from = None;
        if self.profiles.is_empty() {
            return Ok(());
        }
        let mut picked = Vec::new();
        for i in &self.profiles {
            picked.push(sketch.profiles.iter().find(|p| p.index == *i).ok_or_else(|| self.gone(sketch))?);
        }
        let all = |of: &dyn Fn(&crate::Profile) -> bool| {
            let want: std::collections::BTreeSet<usize> = sketch.profiles.iter().filter(|p| of(p)).map(|p| p.index).collect();
            !want.is_empty() && want == self.profiles.iter().copied().collect()
        };
        let link = sketch.profile_link(picked[0]).filter(|l| sketch.text_of(l).is_some()).map(String::from);
        if let Some(link) = link.filter(|l| all(&|p| sketch.profile_link(p) == Some(l.as_str()))) {
            self.follow = Some(Follow::Text { link });
        } else if all(&|_| true) {
            self.follow = Some(Follow::Sketch);
        } else {
            let texts = picked
                .iter()
                .filter_map(|p| sketch.profile_link(p))
                .filter_map(|l| sketch.text_of(l).map(|t| (l.to_string(), t.to_string())))
                .collect();
            let curves = picked.iter().map(|p| p.curves.clone()).collect();
            self.picked_from = Some(PickedFrom { count: sketch.profiles.len(), curves, texts });
            return Ok(());
        }
        self.profiles.clear();
        Ok(())
    }

    fn gone(&self, sketch: &Sketch) -> Error {
        Error(format!("{}: a picked shape is no longer in sketch '{}' (it was edited): edit the toolpath and pick again", self.name, sketch.name))
    }

    /// The profiles of `sketch` this toolpath cuts now (indices), empty for the whole sketch.
    /// Refused when a pick of some profiles can no longer be told apart in the edited sketch.
    pub fn profile_indices(&self, sketch: &Sketch) -> Result<Vec<usize>, Error> {
        let ascending = |of: &dyn Fn(&crate::Profile) -> bool| {
            let mut v: Vec<usize> = sketch.profiles.iter().filter(|p| of(p)).map(|p| p.index).collect();
            v.sort_unstable();
            v
        };
        match &self.follow {
            Some(Follow::Sketch) => {
                let v = ascending(&|_| true);
                if v.is_empty() {
                    return err(format!("{}: sketch '{}' has no closed profiles", self.name, sketch.name));
                }
                return Ok(v);
            }
            Some(Follow::Text { link }) => {
                let v = ascending(&|p| sketch.profile_link(p) == Some(link.as_str()));
                if v.is_empty() {
                    return err(format!(
                        "{}: the text it was made from is no longer in sketch '{}': edit the toolpath and pick again",
                        self.name, sketch.name
                    ));
                }
                return Ok(v);
            }
            None => {}
        }
        let Some(from) = &self.picked_from else { return Ok(self.profiles.clone()) };
        let changed = |why: &str| {
            Error(format!(
                "{}: {why} in sketch '{}' since its shapes were picked, so which to cut is unclear: edit the toolpath and pick again",
                self.name, sketch.name
            ))
        };
        if sketch.profiles.len() != from.count {
            return Err(changed(&format!("the closed profiles went from {} to {}", from.count, sketch.profiles.len())));
        }
        for (link, words) in &from.texts {
            if sketch.text_of(link) != Some(words.as_str()) {
                return Err(changed(&format!("the text '{words}' was changed")));
            }
        }
        if from.curves.len() != self.profiles.len() {
            return Err(changed("the picks were saved incompletely"));
        }
        from.curves
            .iter()
            .map(|ids| {
                let same = |p: &&crate::Profile| p.curves.len() == ids.len() && p.curves.iter().all(|id| ids.contains(id));
                sketch.profiles.iter().find(same).map(|p| p.index).ok_or_else(|| changed("a picked shape was changed"))
            })
            .collect()
    }

    /// The profiles of `sketch` this toolpath cuts now, sorted (every one when it takes the
    /// whole sketch), or None when its picks can't be resolved there.
    pub fn shapes(&self, sketch: &Sketch) -> Option<Vec<usize>> {
        let mut v = self.profile_indices(sketch).ok()?;
        if v.is_empty() {
            v = sketch.profiles.iter().map(|p| p.index).collect();
        }
        v.sort_unstable();
        v.dedup();
        Some(v)
    }

    /// Profile picks saved by an earlier build as bare indices, with no record of the shapes
    /// they meant.
    pub fn legacy_picks(&self) -> bool {
        !self.profiles.is_empty() && self.follow.is_none() && self.picked_from.is_none()
    }

    /// The deepest the toolpath is set to cut below the material's top, mm: its start depth and
    /// its depth (see [`Kind::depth`]).
    pub fn deepest(&self) -> Option<f64> {
        self.kind.depth().map(|d| self.start_depth + d)
    }
    /// Refuse a start depth this toolpath can't have: negative, not a number, or on a kind
    /// that always begins at the top.
    pub fn check_start_depth(&self) -> Result<(), Error> {
        let s = self.start_depth;
        if s == 0.0 {
            return Ok(());
        }
        if !(s.is_finite() && s > 0.0) {
            return err(format!("{}: the start depth must be 0 or more", self.name));
        }
        if !self.kind.takes_start_depth() {
            return err(format!(
                "{}: a {} can't have a start depth; only Profile, Pocket, Drilling, V-carve and Quick Engrave can",
                self.name,
                self.kind.label()
            ));
        }
        Ok(())
    }
    /// The sketch as this toolpath sees it: only the picked profiles and curves (with each
    /// profile's holes), or the whole sketch when nothing was picked.
    pub fn picked(&self, sketch: &Sketch) -> Result<Sketch, Error> {
        let indices = self.profile_indices(sketch)?;
        if indices.is_empty() && self.curves.is_empty() {
            return Ok(sketch.clone());
        }
        let mut keep: std::collections::BTreeSet<String> = self.curves.iter().cloned().collect();
        let mut profiles = Vec::new();
        for i in &indices {
            let p = sketch.profiles.iter().find(|p| p.index == *i).ok_or_else(|| self.gone(sketch))?;
            keep.extend(p.curves.iter().cloned());
            keep.extend(p.holes.iter().flatten().cloned());
            profiles.push(p.clone());
        }
        if self.curves.iter().any(|c| !sketch.curves.iter().any(|x| &x.id == c)) {
            return Err(self.gone(sketch));
        }
        let curves = sketch.curves.iter().filter(|c| keep.contains(&c.id)).cloned().collect();
        Ok(Sketch { name: sketch.name.clone(), curves, profiles, links: sketch.links.clone() })
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Job {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub toolpaths: Vec<ToolpathDef>,
    /// How long each toolpath takes, seconds, as a G-code file of its own: worked out when it was
    /// made, with the Machine Setup of then. By toolpath name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub seconds: std::collections::BTreeMap<String, f64>,
    /// What each toolpath was made from, as `sources_fingerprint` gave it then: its sketch or
    /// body, and the Job and Machine Setup. By toolpath name. A toolpath whose fingerprint now
    /// differs is out of date: its drawing and time no longer match the design.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sources: std::collections::BTreeMap<String, String>,
    /// Where each toolpath's operations reach, in design coordinates, as when it was made: for
    /// the Toolpaths panel to check against the Job Setup as it is now. By toolpath name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub reach: std::collections::BTreeMap<String, Vec<crate::setup::Reach>>,
    /// What each toolpath couldn't do as asked when it was made (shapes the tool does not fit
    /// in, say), for the Toolpaths panel. By toolpath name; none kept for a toolpath without.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub warnings: std::collections::BTreeMap<String, String>,
}

/// The single Profile or Pocket eligible for a wrapped path preview. The exporter separately
/// admits a restricted open Quick Engrave; its wrapped preview is deliberately omitted.
pub fn wrapped_kind(paths: &[ToolpathDef]) -> Option<ops::Wrapped> {
    match paths {
        [t] if matches!(t.kind, Kind::Profile(_)) => Some(ops::Wrapped::Profile),
        [t] if matches!(t.kind, Kind::Pocket(_)) => Some(ops::Wrapped::Pocket),
        _ => None,
    }
}

// Legacy readers require an array at "toolpaths". Tag the entire list so even
// unsupported or mixed rotary jobs cannot be exported as planar by an older build.
// Each cylinder axis has its own tag, so an exporter that knows only X refuses a Y list.
// A list with a 3D toolpath on side 2 is tagged too: a build without sides would
// read it as side 1 and cut the underside's model into the top.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TaggedPaths {
    RotaryX(serde_json::Value),
    RotaryY(serde_json::Value),
    RotaryReliefX(serde_json::Value),
    RotaryReliefY(serde_json::Value),
    #[serde(rename = "underside_3d")]
    Underside3d(serde_json::Value),
}

/// The key a planar toolpath list with a side 2 3D toolpath is saved under.
pub const UNDERSIDE_TAG: &str = "underside_3d";

pub fn rotary_relief_tag(axis: crate::setup::WrapAxis) -> &'static str {
    match axis {
        crate::setup::WrapAxis::X => "rotary_relief_x",
        crate::setup::WrapAxis::Y => "rotary_relief_y",
    }
}

/// The key a rotary toolpath list is saved under for a cylinder along `axis`.
pub fn rotary_tag(axis: crate::setup::WrapAxis) -> &'static str {
    match axis {
        crate::setup::WrapAxis::X => "rotary_x",
        crate::setup::WrapAxis::Y => "rotary_y",
    }
}

/// The key a toolpath list with a start depth below the top is saved under, around any other
/// tag. A build without start depths would otherwise cut those toolpaths from the top: it reads
/// the key as an unknown rotary tag and refuses the design.
pub const START_DEPTH_TAG: &str = "start_depth";

/// The key a toolpath list with a Profile's placed tabs is saved under, around any other tag. A
/// build that doesn't know them would cut the parts free: it reads the key as an unknown rotary
/// tag and refuses the design.
pub const PLACED_TABS_TAG: &str = "placed_tabs";

/// The list inside a saved `toolpaths` value, or its rotary or underside tag, without the tags
/// that only keep older builds out.
pub fn without_guards(mut toolpaths: &serde_json::Value) -> &serde_json::Value {
    for tag in [PLACED_TABS_TAG, START_DEPTH_TAG] {
        toolpaths = toolpaths.as_object().filter(|o| o.len() == 1).and_then(|o| o.get(tag)).unwrap_or(toolpaths);
    }
    toolpaths
}

impl Job {
    pub fn metadata_value(&self, setup: &crate::setup::Setup) -> serde_json::Value {
        let mut value = self.tagged_value(setup);
        if self.toolpaths.iter().any(|t| t.start_depth != 0.0) {
            let paths = value["toolpaths"].take();
            value["toolpaths"] = serde_json::json!({ START_DEPTH_TAG: paths });
        }
        if self.toolpaths.iter().any(|t| matches!(&t.kind, Kind::Profile(p) if !p.placed_tabs.is_empty())) {
            let paths = value["toolpaths"].take();
            value["toolpaths"] = serde_json::json!({ PLACED_TABS_TAG: paths });
        }
        value
    }

    fn tagged_value(&self, setup: &crate::setup::Setup) -> serde_json::Value {
        let mut value = serde_json::json!(self);
        value["version"] = 1.into();
        if let Some(paths) = value["toolpaths"].as_array_mut() {
            for (saved, def) in paths.iter_mut().zip(&self.toolpaths) {
                // Picks that know their shapes are saved where older readers expect bare profile
                // indices, so they refuse the list rather than cut the indices of before (part of
                // a longer text, or other letters of an edited one).
                if let Some(follow) = saved.as_object_mut().and_then(|o| o.remove("follow")) {
                    saved["profiles"] = follow;
                } else if let Some(mut from) = saved.as_object_mut().and_then(|o| o.remove("picked_from")) {
                    from["indices"] = saved["profiles"].take();
                    saved["profiles"] = from;
                }
                if let Kind::RotaryRelief(p) = &def.kind {
                    saved["grid"] = p.grid.packed();
                }
            }
        }
        // An underside list must keep its refusal tag even if a malformed setup says rotary:
        // an older exporter understands a rotary tag but would cut side 2 as side 1. A valid
        // reader refuses the mixed setup before reaching export.
        if self.toolpaths.iter().any(|t| t.kind.cut_side() == crate::relief::CutSide::Two) {
            let paths = value["toolpaths"].take();
            value["toolpaths"] = serde_json::json!(TaggedPaths::Underside3d(paths));
            return value;
        }
        if self.toolpaths.iter().any(|t| matches!(t.kind, Kind::RotaryRelief(_))) {
            let paths = value["toolpaths"].take();
            let axis = setup.machine.map_or(crate::setup::WrapAxis::X, |m| m.wrap_axis);
            value["toolpaths"] = serde_json::json!(match axis {
                crate::setup::WrapAxis::X => TaggedPaths::RotaryReliefX(paths),
                crate::setup::WrapAxis::Y => TaggedPaths::RotaryReliefY(paths),
            });
            return value;
        }
        // A Y list is tagged even while empty: an X-only build reading a plain [] would take the
        // design for a cylinder along X. Empty X lists keep the base's plain array.
        let tag = |m: &crate::setup::MachineSetup| m.wrap_axis == crate::setup::WrapAxis::Y || !self.toolpaths.is_empty();
        if let Some(m) = setup.machine.filter(|m| m.wrap_diameter.is_some() && tag(m)) {
            let paths = value["toolpaths"].take();
            value["toolpaths"] = serde_json::json!(match m.wrap_axis {
                crate::setup::WrapAxis::X => TaggedPaths::RotaryX(paths),
                crate::setup::WrapAxis::Y => TaggedPaths::RotaryY(paths),
            });
        }
        value
    }

    /// Read both metadata keys. A rotary list must never fall back to planar
    /// motion if Machine Setup was removed or could not be decoded.
    pub fn from_metadata(metadata: &serde_json::Value) -> Result<(Self, crate::setup::Setup), String> {
        let setup = crate::setup::stored(metadata)?;
        let Some(raw) = stored(metadata).filter(|v| !v.is_null()) else { return Ok((Self::default(), setup)) };
        let mut value = raw.clone();
        value["toolpaths"] = without_guards(&value["toolpaths"]).clone();
        if value["toolpaths"].is_object() {
            // `setup::stored` has already matched the tag to Machine Setup's cylinder axis,
            // or an underside tag to a planar job.
            let (TaggedPaths::RotaryX(paths)
            | TaggedPaths::RotaryY(paths)
            | TaggedPaths::RotaryReliefX(paths)
            | TaggedPaths::RotaryReliefY(paths)
            | TaggedPaths::Underside3d(paths)) = serde_json::from_value(value["toolpaths"].take()).map_err(|e| e.to_string())?;
            value["toolpaths"] = paths;
        }
        if let Some(paths) = value["toolpaths"].as_array_mut() {
            for saved in paths {
                if let Some(picks) = saved.get_mut("profiles").and_then(|p| p.as_object_mut()) {
                    let indices = picks.remove("indices");
                    let picks = serde_json::Value::Object(std::mem::take(picks));
                    match indices {
                        Some(indices) => {
                            saved["picked_from"] = picks;
                            saved["profiles"] = indices;
                        }
                        None => {
                            saved["follow"] = picks;
                            saved["profiles"] = serde_json::json!([]);
                        }
                    }
                }
                if saved["type"] == "rotary_relief" {
                    let grid = crate::ops::RadiusGrid::unpacked(&saved["grid"])?;
                    saved["grid"] = serde_json::to_value(grid).map_err(|e| e.to_string())?;
                }
            }
        }
        let job = serde_json::from_value(value).map_err(|e| e.to_string())?;
        Ok((job, setup))
    }

    /// Add or replace (by name, keeping its place in the list).
    pub fn upsert(&mut self, def: ToolpathDef) {
        match self.toolpaths.iter_mut().find(|t| t.name == def.name) {
            Some(t) => *t = def,
            None => self.toolpaths.push(def),
        }
    }
    /// Drop the toolpaths whose drawing was deleted from the design (deleting the drawing deletes
    /// the toolpath). `sketches`: the names of the design's sketches. Returns the names dropped.
    pub fn drop_undrawn(&mut self, sketches: &[String]) -> Vec<String> {
        let mut gone = Vec::new();
        self.toolpaths.retain(|t| {
            let keep = t.drawn == Some(false) || sketches.iter().any(|s| *s == format!("{} toolpath", t.name));
            if !keep {
                gone.push(t.name.clone());
            }
            keep
        });
        for n in &gone {
            self.seconds.remove(n);
            self.sources.remove(n);
            self.reach.remove(n);
            self.warnings.remove(n);
        }
        gone
    }
    pub fn remove(&mut self, name: &str) -> bool {
        let n = self.toolpaths.len();
        self.toolpaths.retain(|t| t.name != name);
        self.seconds.remove(name);
        self.sources.remove(name);
        self.reach.remove(name);
        self.warnings.remove(name);
        n != self.toolpaths.len()
    }
    /// How long a toolpath takes as a file of its own, seconds, if that was worked out.
    pub fn time(&self, name: &str) -> Option<f64> {
        self.toolpaths.iter().any(|t| t.name == name).then(|| self.seconds.get(name).copied()).flatten()
    }
    /// What a toolpath couldn't do as asked when it was made, if anything.
    pub fn warning(&self, name: &str) -> Option<&str> {
        self.toolpaths.iter().any(|t| t.name == name).then(|| self.warnings.get(name).map(String::as_str)).flatten()
    }
    /// Keep what `ops`, a toolpath's operations, couldn't do as asked (their `warnings`), or
    /// forget an earlier toolpath's when they did it all.
    pub fn set_warnings(&mut self, name: &str, ops: &[Operation]) {
        let several = ops.len() > 1;
        let text = ops
            .iter()
            .flat_map(|o| o.warnings.iter().map(move |w| if several { format!("{}: {w}", o.name) } else { w.clone() }))
            .collect::<Vec<_>>()
            .join("; ");
        if text.is_empty() {
            self.warnings.remove(name);
        } else {
            self.warnings.insert(name.to_string(), text);
        }
    }
    /// Whether a toolpath is out of date, given what its sources' fingerprint is now: None when
    /// it was made before fingerprints were kept.
    pub fn out_of_date(&self, name: &str, now: &str) -> Option<bool> {
        self.sources.get(name).map(|then| then != now)
    }
    /// Move a toolpath to a 0-based position in the list.
    pub fn move_to(&mut self, name: &str, position: usize) -> bool {
        match self.toolpaths.iter().position(|t| t.name == name) {
            Some(i) => {
                let t = self.toolpaths.remove(i);
                let pos = position.min(self.toolpaths.len());
                self.toolpaths.insert(pos, t);
                true
            }
            None => false,
        }
    }
    /// A name not yet used: "Profile 1", "Profile 2", ...
    pub fn fresh_name(&self, base: &str) -> String {
        let mut i = 1usize;
        loop {
            let n = format!("{base} {i}");
            if !self.toolpaths.iter().any(|t| t.name == n) {
                return n;
            }
            i += 1;
        }
    }
}

/// Compute one toolpath's operations from its sketch (sketch-plane mm).
pub fn compute(def: &ToolpathDef, sketch: &Sketch) -> Result<Vec<Operation>, Error> {
    def.check_start_depth()?;
    let mut ops = compute_from_top(def, sketch)?;
    ops::lower(&mut ops, def.start_depth);
    Ok(ops)
}

/// How closely curves are followed, mm.
const OUTLINE_STEP: f64 = 0.15;

fn shapes_of(def: &ToolpathDef, picked: &Sketch, indices: &[usize]) -> Result<Vec<crate::Region>, Error> {
    let r = if indices.is_empty() { crate::sketch_regions(picked, OUTLINE_STEP)?.0 } else { crate::picked_regions(picked, indices, OUTLINE_STEP)? };
    if r.is_empty() {
        return err(format!("{}: sketch '{}' has no closed profiles", def.name, picked.name));
    }
    Ok(r)
}

/// The closed shapes a toolpath cuts in `sketch` now, as [`compute`] takes them.
pub fn cut_shapes(def: &ToolpathDef, sketch: &Sketch) -> Result<Vec<crate::Region>, Error> {
    shapes_of(def, &def.picked(sketch)?, &def.profile_indices(sketch)?)
}

/// [`compute`] as if the toolpath began at the material's top.
fn compute_from_top(def: &ToolpathDef, sketch: &Sketch) -> Result<Vec<Operation>, Error> {
    // Only what was picked, for every kind of toolpath.
    let indices = def.profile_indices(sketch)?;
    let picked = def.picked(sketch)?;
    let sketch = &picked;
    let step = OUTLINE_STEP;
    let named = |mut ops: Vec<Operation>| {
        for o in &mut ops {
            o.name = if o.name.starts_with(def.kind.label()) || o.name == def.kind.label() {
                def.name.clone()
            } else {
                format!("{} - {}", def.name, o.name)
            };
        }
        ops
    };
    let regions = || shapes_of(def, sketch, &indices);
    match &def.kind {
        Kind::Vcarve { params, v_tool, clear_tool } => {
            let params = &clearing_params(params, clear_tool.as_ref());
            let tp = crate::vcarve(sketch, params)?;
            let mut ops = ops::vcarve_operations(&tp, params, v_tool, clear_tool.as_ref(), &def.name);
            for o in &mut ops {
                o.name = o.name.replace(" - clearing", " (clearing)");
            }
            Ok(ops)
        }
        Kind::Profile(p) => Ok(named(vec![ops::profile(&regions()?, p)?])),
        Kind::LaserProfile(p) => Ok(named(vec![crate::laser::profile(&regions()?, p)?])),
        Kind::Pocket(p) => Ok(named(vec![ops::pocket(&regions()?, p)?])),
        Kind::Chamfer(p) => Ok(named(vec![ops::chamfer(&regions()?, p)?])),
        Kind::Drill(p) => {
            let circles = crate::sketch_circles(sketch);
            if circles.is_empty() {
                return err(format!("{}: sketch '{}' has no circles to drill", def.name, sketch.name));
            }
            Ok(named(vec![ops::drill(&circles, p)?]))
        }
        Kind::QuickEngrave(p) => {
            let paths = crate::sketch_paths(sketch, step)?;
            let regions = if p.fill != ops::Fill::None { crate::sketch_regions(sketch, step)?.0 } else { Vec::new() };
            Ok(named(vec![ops::quick_engrave(&paths, &regions, p)?]))
        }
        Kind::Fluting(p) => Ok(named(vec![ops::flute(&crate::sketch_paths(sketch, step)?, p)?])),
        Kind::Prism(p) => Ok(named(vec![ops::prism(&regions()?, p)?])),
        Kind::ThreadMill(p) => {
            let circles = crate::sketch_circles(sketch);
            if circles.is_empty() {
                return err(format!("{}: sketch '{}' has no circles to thread", def.name, sketch.name));
            }
            Ok(named(vec![ops::thread_mill(&circles, p)?]))
        }
        Kind::Rounding(_) => err(format!("{}: square stock is computed by its dedicated rotary planner", def.name)),
        Kind::RotaryRelief(_) => err(format!("{}: rotary relief is computed by its dedicated radial planner", def.name)),
        Kind::Roughing3d(_) | Kind::Finishing3d(_) | Kind::PhotoVcarve(_) => {
            err(format!("{}: a 3D toolpath is computed from its model, not a sketch", def.name))
        }
        Kind::Inlay { inlay, params, v_tool, clear_tool, part } => {
            let params = &clearing_params(params, clear_tool.as_ref());
            // The plug's background must be cleared flat around it: uncut
            // background would stop the plug from seating in the pocket.
            if *part != InlayPart::Female && clear_tool.is_none() {
                return err(format!(
                    "{}: the plug (male) needs a flat end mill to clear its background (set flat_tool_diameter); \
                     without it the uncut background keeps the plug from seating",
                    def.name
                ));
            }
            // Settings that can't make a fitting pair are refused before any file is written. A
            // V-bit's reach is known only from the Tool Database (a hand-set one has no diameter).
            let known_bit = v_tool.number.is_some() || v_tool.library_name.is_some();
            let warnings = inlay.check(params, v_tool, clear_tool.as_ref(), known_bit, *part).map_err(|e| Error(format!("{}: {}", def.name, e.0)))?;
            let shapes = regions()?;
            let (female, mut male) = ops::inlay_with_female_floor(&shapes, inlay, params, v_tool, clear_tool.as_ref(), *part == InlayPart::Pair)?;
            for o in &mut male {
                o.warnings.extend(warnings.iter().cloned());
            }
            if *part == InlayPart::Both {
                // Cut in one place, the plug would cut away its own pocket: put it beside it.
                ops::shift_x(&mut male, ops::inlay_plug_shift(&shapes, inlay.margin));
            }
            let tag = |mut v: Vec<Operation>, what: &str| {
                for o in &mut v {
                    let clearing = o.name.contains("clearing");
                    o.name = format!("{} - {what}{}", def.name, if clearing { " (clearing)" } else { "" });
                }
                v
            };
            Ok(match part {
                InlayPart::Female => tag(female, "pocket"),
                InlayPart::Male => tag(male, "plug"),
                InlayPart::Both | InlayPart::Pair => {
                    let mut v = tag(female, "pocket");
                    v.extend(tag(male, "plug"));
                    v
                }
            })
        }
    }
}

/// The blank an operation of a two-blank inlay (`InlayPart::Pair`) cuts; `None` for any other
/// toolpath's (they cut the job's material).
pub fn inlay_blank(def: &ToolpathDef, op: &Operation) -> Option<Blank> {
    if !matches!(def.kind, Kind::Inlay { part: InlayPart::Pair, .. }) {
        return None;
    }
    let what = op.name.strip_prefix(def.name.as_str())?.strip_prefix(" - ")?;
    if what.starts_with("plug") {
        Some(Blank::Plug)
    } else if what.starts_with("pocket") {
        Some(Blank::Pocket)
    } else {
        None
    }
}

/// Whether an operation cuts the Job Setup's material, so is checked against its thickness and
/// edges: all but a two-blank inlay's plug, which is cut from a blank of its own.
pub fn cuts_job_material(def: &ToolpathDef, op: &Operation) -> bool {
    inlay_blank(def, op) != Some(Blank::Plug)
}

/// What the files of a two-blank inlay say about their blanks, at the top.
#[derive(Debug, Clone, PartialEq)]
pub struct InlayNotes {
    /// Same in the pocket's and the plug's files when they were made together (see
    /// [`ops::inlay_pair_id`]).
    pub pair_id: String,
    pub pocket: Vec<String>,
    pub plug: Vec<String>,
}

fn mm_in(mm: f64) -> String {
    let t = |v: f64, places: usize| {
        let s = format!("{v:.places$}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0".to_string() } else { s.to_string() }
    };
    format!("{} mm = {} in", t(mm, 3), t(mm / 25.4, 4))
}

/// The notes for a two-blank inlay's files, from its operations as rebuilt (any coordinates, the
/// same each time). `None` for any other toolpath.
pub fn inlay_notes(def: &ToolpathDef, ops: &[Operation]) -> Option<InlayNotes> {
    let Kind::Inlay { inlay, params, v_tool, part: InlayPart::Pair, .. } = &def.kind else { return None };
    let (plug, pocket): (Vec<Operation>, Vec<Operation>) = ops.iter().cloned().partition(|o| inlay_blank(def, o) == Some(Blank::Plug));
    let pair_id = ops::inlay_pair_id(&pocket, &plug, inlay, params.bit_angle_deg);
    let tools = |v: &[Operation]| ops::job_tools(v).join(", then the ");
    let fit = format!(
        "Pocket depth {}, glue gap {}, surface clearance {}, both parts with the {}",
        mm_in(inlay.pocket_depth),
        mm_in(inlay.glue_gap()),
        mm_in(inlay.surface_clearance()),
        v_tool.name()
    );
    let id = format!("Inlay {}, pair ID {pair_id}: cut the plug from a file with the same pair ID as the pocket", def.name);
    let pocket_notes = vec![
        format!("POCKET BLANK - {}: the job's material. X0 Y0 as the Job Setup says, Z0 on its top", def.name),
        id.clone(),
        fit.clone(),
        format!("Tools in order: the {}", tools(&pocket)),
    ];
    let plug_notes = vec![
        format!(
            "PLUG BLANK - {}: a second blank, thicker than the plug's {} cut depth. Place it where the job's material goes, \
             X0 Y0 as the Job Setup says, Z0 on the plug blank's top",
            def.name,
            mm_in(inlay.plug_cut_depth())
        ),
        id,
        fit,
        format!(
            "The plug is cut mirrored. Trim the blank inside the area cleared round it, {} margin: uncut stock outside it stops \
             the plug seating. Face down in the pocket, its face stops {} above the pocket floor",
            mm_in(inlay.margin),
            mm_in(inlay.glue_gap())
        ),
        format!("Tools in order: the {}", tools(&plug)),
    ];
    Some(InlayNotes { pair_id, pocket: pocket_notes, plug: plug_notes })
}

/// Refuses a pocket (female) and a plug (male) toolpath that cut the same shapes but no longer fit
/// each other: a plug is cut for one pocket depth and V-bit angle, so a pocket edited on its own
/// leaves the plug stale (it seats higher or lower than its glue gap). A two-blank pair is one
/// toolpath and can't go stale. Checked over the whole job, so either part's export is refused.
///
/// `shapes` gives the profiles each part cuts now (see [`ToolpathDef::shapes`]), so picks kept in
/// different forms (a followed text, and the indices of an earlier build) that cut the same shapes
/// are compared as the same; where that can't be told (None), parts in one sketch are assumed to.
pub fn inlay_pairs_match(toolpaths: &[ToolpathDef], mut shapes: impl FnMut(&ToolpathDef) -> Option<Vec<usize>>) -> Result<(), Error> {
    let part = |d: &ToolpathDef, want: InlayPart| match &d.kind {
        Kind::Inlay { inlay, params, part, .. } if *part == want => Some((inlay.pocket_depth, params.bit_angle_deg)),
        _ => None,
    };
    let mut cut: HashMap<String, Option<Vec<usize>>> = HashMap::new();
    let mut cut_by = |d: &ToolpathDef| cut.entry(d.name.clone()).or_insert_with(|| shapes(d)).clone();
    for f in toolpaths {
        let Some((fd, fa)) = part(f, InlayPart::Female) else { continue };
        for m in toolpaths.iter().filter(|m| m.sketch == f.sketch && m.curves == f.curves) {
            let Some((md, ma)) = part(m, InlayPart::Male) else { continue };
            // Picks kept alike cut alike; only picks kept differently need the sketch.
            let alike = m.profiles == f.profiles && m.follow == f.follow && m.picked_from == f.picked_from;
            let same = alike
                || match (cut_by(f), cut_by(m)) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                };
            if same && ((fd - md).abs() > 1e-6 || (fa - ma).abs() > 1e-6) {
                return err(format!(
                    "{} (pocket) and {} (plug) cut the same shapes but no longer fit: the pocket is {} deep with a {} deg V-bit, \
                     the plug was made for {} with a {} deg V-bit. Give them the same pocket depth and V-bit, or make one \
                     V-carve inlay with Part pair",
                    f.name,
                    m.name,
                    mm_in(fd),
                    fa,
                    mm_in(md),
                    ma
                ));
            }
        }
    }
    Ok(())
}

/// Compute a 3D toolpath from its model's height map (design coordinates), with no Job Setup
/// or boundary sketch to limit it: see [`compute_relief_in`].
pub fn compute_relief(def: &ToolpathDef, hm: &crate::relief::Heightmap) -> Result<Vec<Operation>, Error> {
    compute_relief_in(def, hm, &crate::relief::Area::default())
}

/// Compute a 3D toolpath from its model's height map (design coordinates), its tool's centre
/// kept inside its machining boundary as `area` resolves it (see [`relief_area`]).
pub fn compute_relief_in(def: &ToolpathDef, hm: &crate::relief::Heightmap, area: &crate::relief::Area) -> Result<Vec<Operation>, Error> {
    // The tool runs past the body's box, so its edge comes down beside the body and cuts the
    // body's sides to the floor. Its reach (radius and allowance) only touches the body's edge;
    // another radius gives roughing a band of floor wide enough to clear round it.
    let border = |tool: &crate::ops::Tool, allowance: f64| hm.with_border(tool.diameter + allowance.max(0.0) + 2.0 * hm.d);
    let named = |e: Error| Error(format!("{}: {}", def.name, e.0));
    let mut op = match &def.kind {
        Kind::Roughing3d(p) => {
            let (map, limit) = bounded(border(&p.tool, p.allowance), &p.boundary, area).map_err(named)?;
            crate::relief::roughing_in(&map, p, limit.as_ref())
        }
        Kind::Finishing3d(p) => {
            let (map, limit) = bounded(border(&p.tool, p.allowance), &p.boundary, area).map_err(named)?;
            crate::relief::finishing_in(&map, p, limit.as_ref())
        }
        _ => return err(format!("{} is not a 3D toolpath", def.name)),
    }
    .map_err(named)?;
    op.name = def.name.clone();
    Ok(vec![op])
}

/// A 3D toolpath's height map (whose box is the model's area) and its machining boundary: the
/// map grown at the floor height to cover the boundary, and the boundary (None: the whole map).
fn bounded(
    map: crate::relief::Heightmap,
    boundary: &crate::relief::Boundary,
    area: &crate::relief::Area,
) -> Result<(crate::relief::Heightmap, Option<crate::relief::Limit>), Error> {
    match boundary.limit(area, map.rect())? {
        None => Ok((map, None)),
        Some(limit) => Ok((map.covering(limit.bbox()), Some(limit))),
    }
}

/// What a 3D toolpath's machining boundary is resolved against: the Job Setup's material, and
/// for a Sketch boundary its sketch's shapes (read through `run`, `sketch.inspect`).
pub fn relief_area(
    def: &ToolpathDef,
    setup: &crate::setup::Setup,
    mut run: impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, Error>,
) -> Result<crate::relief::Area, Error> {
    use crate::relief::BoundaryKind;
    let material = setup.job.map(|j| [j.x, j.y, j.x + j.width, j.y + j.height]);
    let sketch = match def.kind.boundary() {
        Some(b) if b.kind == BoundaryKind::Sketch => {
            if b.sketch.is_empty() {
                return err(format!("{}: pick the machining boundary's closed shapes in a sketch", def.name));
            }
            let inspected = run("sketch.inspect", serde_json::json!({ "sketch": b.sketch }))
                .map_err(|e| Error(format!("{}: the boundary sketch '{}': {}", def.name, b.sketch, e.0)))?;
            check_boundary_sketch(b, &inspected).map_err(|e| Error(format!("{}: the boundary sketch '{}': {}", def.name, b.sketch, e.0)))?;
            Some(
                boundary_regions(&inspected, &b.profiles, &b.profile_curves)
                    .map_err(|e| Error(format!("{}: the boundary sketch '{}': {}", def.name, b.sketch, e.0)))?,
            )
        }
        _ => None,
    };
    Ok(crate::relief::Area { material, sketch })
}

/// A replacement sketch can reuse local curve IDs (`l1`, `l2`, ...). Those IDs alone cannot
/// establish the same selection when the old or new sketch has multiple profiles.
pub fn check_boundary_sketch(boundary: &crate::relief::Boundary, inspected: &serde_json::Value) -> Result<(), Error> {
    let current_count = inspected["profiles"].as_array().map_or(0, Vec::len);
    if !boundary.profiles.is_empty()
        && ((boundary.sketch_id.is_some()
            && boundary.sketch_id != inspected["id"].as_u64()
            && (boundary.sketch_profile_count != 1 || current_count != 1))
            || (boundary.sketch_id.is_none() && current_count > 1))
    {
        return err("the boundary sketch's selected shapes may have changed: edit the toolpath and pick its profiles again");
    }
    Ok(())
}

/// A boundary sketch's closed shapes (`profiles`, or all of them) in the design's XY, from its
/// `sketch.inspect` reply.
pub fn boundary_regions(inspected: &serde_json::Value, profiles: &[usize], profile_curves: &[Vec<String>]) -> Result<Vec<crate::Region>, Error> {
    let sketch = crate::parse_sketch(&inspected.to_string())?;
    let Some(plane) = Plane::of_sketch(inspected) else {
        return err("no world plane");
    };
    let resolved = resolve_boundary_profiles(&sketch, profiles, profile_curves)?;
    let regions = if profiles.is_empty() { crate::sketch_regions(&sketch, 0.05)?.0 } else { crate::picked_regions(&sketch, &resolved, 0.05)? };
    if regions.is_empty() {
        return err("it has no closed profiles");
    }
    crate::boundary::regions_to_design(regions, plane.origin, plane.x_dir, plane.y_dir)
}

/// Resolve saved profile picks by curve IDs when available. Indices alone can silently select
/// another profile after a sketch is reordered. A one-profile sketch may be replaced wholesale
/// (the existing edit workflow); otherwise an ambiguous edit asks the user to pick again.
pub fn resolve_boundary_profiles(sketch: &Sketch, profiles: &[usize], profile_curves: &[Vec<String>]) -> Result<Vec<usize>, Error> {
    if profile_curves.is_empty() {
        return Ok(profiles.to_vec()); // designs saved before profile identities were recorded
    }
    if profile_curves.len() != profiles.len() {
        return err("the saved boundary selection is incomplete: edit the toolpath and pick its profiles again");
    }
    let mut resolved = Vec::with_capacity(profiles.len());
    for ids in profile_curves {
        let same = |p: &crate::Profile| p.curves.len() == ids.len() && p.curves.iter().all(|id| ids.contains(id));
        if let Some(p) = sketch.profiles.iter().find(|p| same(p)) {
            resolved.push(p.index);
        } else if profiles.len() == 1 && sketch.profiles.len() == 1 && ids.iter().all(|id| sketch.curves.iter().all(|c| c.id != *id)) {
            resolved.push(sketch.profiles[0].index);
        } else {
            return err("a picked boundary profile changed or was reordered ambiguously: edit the toolpath and pick its profiles again");
        }
    }
    Ok(resolved)
}

impl Job {
    /// The kept-image keys of the images the toolpaths use.
    pub fn image_keys(&self) -> Vec<String> {
        let mut v: Vec<String> = self.toolpaths.iter().filter_map(|t| t.kind.image()).map(|p| crate::image::image_key(&p.image)).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// Compute a toolpath made from an image (design coordinates), with no Job Setup or boundary
/// sketch to limit it: see [`compute_image_in`].
pub fn compute_image(def: &ToolpathDef, g: &crate::image::Gray) -> Result<Vec<Operation>, Error> {
    compute_image_in(def, g, &crate::relief::Area::default())
}

/// Compute a toolpath made from an image (design coordinates), a 3D one's tool centre kept
/// inside its machining boundary as `area` resolves it.
pub fn compute_image_in(def: &ToolpathDef, g: &crate::image::Gray, area: &crate::relief::Area) -> Result<Vec<Operation>, Error> {
    let named = |r: Result<Operation, Error>| -> Result<Vec<Operation>, Error> {
        let mut op = r.map_err(|e| Error(format!("{}: {}", def.name, e.0)))?;
        op.name = def.name.clone();
        Ok(vec![op])
    };
    let map = |img: &crate::image::ImageRelief, src: &crate::relief::ReliefSource, d: f64| {
        img.heightmap_detail(g, src.resolution, src.detail, src.top_offset, d).map_err(|e| Error(format!("{}: {}", def.name, e.0)))
    };
    match &def.kind {
        Kind::Roughing3d(p) => match &p.image {
            Some(img) => {
                let (hm, limit) =
                    bounded(map(img, &p.source, p.tool.diameter)?, &p.boundary, area).map_err(|e| Error(format!("{}: {}", def.name, e.0)))?;
                named(crate::relief::roughing_in(&hm, p, limit.as_ref()))
            }
            None => err(format!("{} is not made from an image", def.name)),
        },
        Kind::Finishing3d(p) => match &p.image {
            Some(img) => {
                let (hm, limit) =
                    bounded(map(img, &p.source, p.tool.diameter)?, &p.boundary, area).map_err(|e| Error(format!("{}: {}", def.name, e.0)))?;
                named(crate::relief::finishing_in(&hm, p, limit.as_ref()))
            }
            None => err(format!("{} is not made from an image", def.name)),
        },
        Kind::PhotoVcarve(p) => named(crate::image::photo_vcarve(g, p)),
        _ => err(format!("{} is not made from an image", def.name)),
    }
}

/// The toolpath with the job's modeling resolution applied to its model sampling (3D only;
/// a toolpath with its own spacing keeps it).
pub fn with_detail(def: &ToolpathDef, detail: f64) -> ToolpathDef {
    let mut d = def.clone();
    match &mut d.kind {
        Kind::Roughing3d(p) => p.source.detail = detail,
        Kind::Finishing3d(p) => p.source.detail = detail,
        _ => {}
    }
    d
}

/// An image-made 3D toolpath placed by the Job Setup's model position (its image depth is
/// the model's thickness). Body toolpaths are placed by lowering their height map instead
/// (`setup::gap_for_map`), so a kept map needn't be read again.
pub fn with_model_gap(def: &ToolpathDef, setup: &crate::setup::Setup) -> ToolpathDef {
    let mut d = def.clone();
    match &mut d.kind {
        Kind::Roughing3d(p) if p.image.is_some() => {
            let depth = p.image.as_ref().map_or(0.0, |i| i.depth);
            p.source.top_offset += setup.model_gap_above(depth + p.source.top_offset).unwrap_or(0.0);
        }
        Kind::Finishing3d(p) if p.image.is_some() => {
            let depth = p.image.as_ref().map_or(0.0, |i| i.depth);
            p.source.top_offset += setup.model_gap_above(depth + p.source.top_offset).unwrap_or(0.0);
        }
        _ => {}
    }
    d
}

/// A sketch's plane in the world, as `sketch.inspect` gives it (`world_plane`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    pub origin: [f64; 3],
    pub x_dir: [f64; 3],
    pub y_dir: [f64; 3],
}

impl Plane {
    /// The world XY plane, Z0 at `z`.
    pub fn xy(z: f64) -> Plane {
        Plane { origin: [0.0, 0.0, z], x_dir: [1.0, 0.0, 0.0], y_dir: [0.0, 1.0, 0.0] }
    }
    /// From a `sketch.inspect` reply; None without a complete `world_plane`.
    pub fn of_sketch(inspected: &serde_json::Value) -> Option<Plane> {
        let v3 = |v: &serde_json::Value| -> Option<[f64; 3]> {
            let a = v.as_array()?;
            Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
        };
        let p = &inspected["world_plane"];
        Some(Plane { origin: v3(&p["origin"])?, x_dir: v3(&p["x_dir"])?, y_dir: v3(&p["y_dir"])? })
    }
    pub fn normal(&self) -> [f64; 3] {
        let (x, y) = (self.x_dir, self.y_dir);
        [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]]
    }
    /// A point in the plane's coordinates (Z along its normal) in the world's.
    pub fn to_world(&self, q: [f64; 3]) -> [f64; 3] {
        let n = self.normal();
        std::array::from_fn(|i| self.origin[i] + q[0] * self.x_dir[i] + q[1] * self.y_dir[i] + q[2] * n[i])
    }
    /// Whether the plane faces down (a sketch on the material's underside, cut from side 2).
    pub fn faces_down(&self) -> bool {
        self.normal()[2] < 0.0
    }
}

/// Map an operation from its sketch plane to machine XY. The sketch must lie
/// parallel to world XY; Z stays relative to the sketch plane (the stock top).
pub fn to_machine(ops: &mut [Operation], origin: [f64; 3], x_dir: [f64; 3], y_dir: [f64; 3]) -> Result<(), Error> {
    if x_dir[2].abs() > 1e-6 || y_dir[2].abs() > 1e-6 {
        return err("the sketch is not parallel to the XY plane");
    }
    for o in ops {
        for p in &mut o.passes {
            for m in &mut p.moves {
                let (x, y) = (m.to[0], m.to[1]);
                m.to[0] = origin[0] + x * x_dir[0] + y * y_dir[0];
                m.to[1] = origin[1] + x * x_dir[1] + y * y_dir[1];
            }
        }
    }
    Ok(())
}

/// A tool type as the forms spell it ("end_mill").
pub fn kind_word(k: ToolKind) -> &'static str {
    match k {
        ToolKind::EndMill => "end_mill",
        ToolKind::BallNose => "ball_nose",
        ToolKind::BullNose => "bull_nose",
        ToolKind::TaperedBallNose => "tapered_ball_nose",
        ToolKind::VBit => "v_bit",
        ToolKind::Drill => "drill",
        ToolKind::ThreadMill => "thread_mill",
        ToolKind::Laser => "laser",
    }
}

/// A V-bit tool from V-carve params (its angle).
pub fn v_tool_for(params: &Params, feed: f64, plunge: f64, rpm: f64) -> Tool {
    Tool { kind: ToolKind::VBit, angle_deg: params.bit_angle_deg, feed, plunge_feed: plunge, rpm, ..Tool::default() }
}

/// The flat clearing tool from V-carve params, if any.
pub fn clear_tool_for(params: &Params, feed: f64, plunge: f64, rpm: f64) -> Option<Tool> {
    (params.flat_tool_diameter > 0.0).then(|| Tool {
        kind: ToolKind::EndMill,
        diameter: params.flat_tool_diameter,
        feed,
        plunge_feed: plunge,
        rpm,
        stepover: params.stepover,
        pass_depth: if params.stepdown > 0.0 { params.stepdown } else { params.max_depth },
        ..Tool::default()
    })
}

/// Height maps already read, by body, placement and tool: toolpaths cutting the same body read
/// it once.
pub type Models = std::collections::HashMap<String, crate::relief::Heightmap>;

/// `def` with its Tool Database tool's feeds and speed for the job's material (see
/// [`crate::library::feeds_for_job`]), from the design's copy of its database.
pub fn with_job_feeds(def: &ToolpathDef, meta: &serde_json::Value, setup: &crate::setup::Setup) -> Result<ToolpathDef, Error> {
    let mut def = def.clone();
    if let Some(lib) = crate::library::design_library(meta, setup) {
        crate::library::feeds_for_job(def.kind.tool_mut(), &lib, setup);
        if let Kind::Inlay { params, clear_tool: Some(ct), .. } | Kind::Vcarve { params, clear_tool: Some(ct), .. } = &mut def.kind {
            // The clearing tool's shape, number, speed, feeds and (automatic stepdown: 0) pass
            // depth for this job's material and machine, not the ones it had when the toolpath was
            // made; the clearing is planned for its diameter now.
            crate::library::clear_tool_for_job(ct, &lib, setup, params.stepdown <= 0.0).map_err(|e| Error(format!("{}: {}", def.name, e.0)))?;
            if from_library(ct) {
                params.flat_tool_diameter = ct.diameter;
            }
        }
    }
    Ok(def)
}

/// Whether `tool` came from the Tool Database (a hand-set clearing tool has neither).
fn from_library(tool: &Tool) -> bool {
    tool.number.is_some() || tool.library_name.is_some()
}

/// The settings a V-carve's or an inlay's clearing is cut with: an automatic stepdown (0) with a
/// Tool Database clearing tool takes that tool's pass depth. A set stepdown, and a hand-set
/// clearing tool, are used as they are.
pub fn clearing_params(params: &Params, clear_tool: Option<&Tool>) -> Params {
    match clear_tool {
        Some(ct) if params.stepdown <= 0.0 && from_library(ct) && ct.pass_depth > 0.0 => Params { stepdown: ct.pass_depth, ..*params },
        _ => *params,
    }
}

/// One toolpath's operations, rebuilt from the design as it is now, as the exporter writes them:
/// from its sketch (`sketch.inspect` through `run`), its body (read through `run`, or the map kept
/// in `meta`) or its image kept in `meta`. Sketch toolpaths are turned to the machine's axes.
/// Returns them with the side they cut (a sketch facing down cuts side 2). A Tool Database tool
/// cuts at the job material's feeds and speed (see [`with_job_feeds`]).
pub fn rebuild(
    def: &ToolpathDef,
    meta: &serde_json::Value,
    setup: &crate::setup::Setup,
    models: &mut Models,
    mut run: impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, Error>,
) -> Result<(Vec<Operation>, crate::setup::Side), Error> {
    use crate::setup::Side;
    let detail = setup.job.map_or(1.0, |j| j.resolution.detail());
    let def = &with_model_gap(&with_detail(&with_job_feeds(def, meta, setup)?, detail), setup);
    if matches!(def.kind, Kind::Rounding(_) | Kind::RotaryRelief(_)) {
        return err("this stock-aware rotary path is rebuilt by its dedicated post");
    }
    if let Some(place) = def.kind.image() {
        crate::sides::side_job(&def.name, def.kind.cut_side(), true, setup)?;
        let key = crate::image::image_key(&place.image);
        let Some(g) = crate::image::kept_image(meta, &key) else {
            return err(format!("{}: the image '{}' isn't kept in the design; run the toolpath's command again to read it", def.name, place.image));
        };
        let area = relief_area(def, setup, &mut run)?;
        return Ok((compute_image_in(def, &g, &area)?, Side::One));
    }
    if let Some((src, tool_d)) = def.kind.relief() {
        let turn = crate::sides::side_job(&def.name, src.side, false, setup)?;
        let key = format!("{}|{}|{}", def.sketch, serde_json::to_string(src).unwrap_or_default(), tool_d);
        let mut hm = match models.get(&key) {
            Some(hm) => hm.clone(),
            None => {
                let hm = crate::sides::read_body(src, &def.sketch, tool_d, meta, &mut run)
                    .map_err(|e| Error(format!("{} ({}): {}", def.name, def.sketch, e.0)))?
                    .map;
                models.insert(key, hm.clone());
                hm
            }
        };
        // The Job Setup's model position lowers the model in the material.
        let gap = crate::setup::gap_for_map(&hm, src.top_offset, setup);
        crate::setup::lower_model(&mut hm, gap);
        let area = relief_area(def, setup, &mut run)?;
        return crate::sides::relief_ops_in(def, &hm, turn.as_ref(), &area);
    }
    let inspected = run("sketch.inspect", serde_json::json!({ "sketch": def.sketch }))?;
    let sketch = crate::parse_sketch(&inspected.to_string()).map_err(|e| Error(format!("{}: {e}", def.name)))?;
    let mut o = compute(def, &sketch)?;
    let Some(plane) = Plane::of_sketch(&inspected) else {
        return err(format!("{}: no world plane", def.sketch));
    };
    to_machine(&mut o, plane.origin, plane.x_dir, plane.y_dir).map_err(|e| Error(format!("{} ({}): {e}", def.name, def.sketch)))?;
    Ok((o, if plane.faces_down() { Side::Two } else { Side::One }))
}

/// FNV-1a of `text`, as 16 hex digits: stable across runs and builds, unlike std's hasher (and
/// text, since design metadata would round a u64 kept as a number).
pub fn fnv_hex(text: &str) -> String {
    let h = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}")
}

/// A JSON value with its numbers rounded to 0.1 µm and the keys in `drop` left out, at any
/// depth: what a source's fingerprint is taken of, so solver noise and flags don't count.
fn settled(v: &serde_json::Value, drop: &[&str]) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Number(n) => n.as_f64().map_or(Value::Null, |f| {
            let r = (f * 1e4).round() / 1e4;
            // -0 and 0 alike.
            serde_json::json!(if r == 0.0 { 0.0 } else { r })
        }),
        Value::Array(a) => Value::Array(a.iter().map(|x| settled(x, drop)).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().filter(|(k, _)| !drop.contains(&k.as_str())).map(|(k, x)| (k.clone(), settled(x, drop))).collect())
        }
        other => other.clone(),
    }
}

/// The sketch's geometry as `sketch.inspect` gives it: its curves, profiles, 3D wires and world
/// plane. Constraints, solver state and flags are left out: they don't move the toolpath.
pub fn sketch_source(inspected: &serde_json::Value) -> String {
    let keep = ["curves", "profiles", "profiles_3d", "wires", "world_plane"];
    let picked: serde_json::Map<String, serde_json::Value> =
        keep.iter().map(|k| (k.to_string(), settled(&inspected[*k], &["fixed", "fully_constrained"]))).collect();
    serde_json::Value::Object(picked).to_string()
}

/// A body's shape as `inspect.measure` gives it: volume, area, box, centre of mass and faces.
/// "missing" when the reply has no body of that name.
pub fn body_source(measured: &serde_json::Value, body: &str) -> String {
    let found = measured["bodies"].as_array().and_then(|a| a.iter().find(|b| b["name"].as_str() == Some(body)));
    match found {
        Some(b) => {
            let keep = ["volume_mm3", "area_mm2", "bbox", "center_of_mass", "faces"];
            let picked: serde_json::Map<String, serde_json::Value> = keep.iter().map(|k| (k.to_string(), settled(&b[*k], &[]))).collect();
            serde_json::Value::Object(picked).to_string()
        }
        None => "missing".into(),
    }
}

/// What `def` is made from, as a fingerprint: its sketch's geometry, its body's shape (an
/// image is kept in the design, and changes only when the toolpath is made again), and the Job
/// and Machine Setup. A sketch or body that is gone counts as "missing"; any other failed read
/// is an error (the toolpath's state is then unknown, not changed). `seen` keeps each sketch's
/// and body's source for the toolpaths after, so each is read once.
pub fn sources_fingerprint(
    def: &ToolpathDef,
    setup: &crate::setup::Setup,
    seen: &mut HashMap<String, String>,
    mut run: impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, Error>,
) -> Result<String, Error> {
    let gone = |e: Error| if is_gone(&e.0) { Ok("missing".to_string()) } else { Err(e) };
    let source = if matches!(def.kind, Kind::Rounding(_) | Kind::RotaryRelief(_)) {
        "stock-owned rotary path".to_string()
    } else if def.kind.image().is_some() {
        "image".to_string()
    } else {
        let body = def.kind.relief().is_some();
        let key = format!("{}|{}", if body { "body" } else { "sketch" }, def.sketch);
        match seen.get(&key) {
            Some(s) => s.clone(),
            None => {
                let s = if body {
                    run("inspect.measure", serde_json::json!({ "bodies": [def.sketch] })).map(|m| body_source(&m, &def.sketch)).or_else(gone)?
                } else {
                    run("sketch.inspect", serde_json::json!({ "sketch": def.sketch })).map(|s| sketch_source(&s)).or_else(gone)?
                };
                seen.insert(key, s.clone());
                s
            }
        }
    };
    // A 3D toolpath's boundary sketch: editing it moves the toolpath too.
    let source = match def.kind.boundary().filter(|b| b.kind == crate::relief::BoundaryKind::Sketch) {
        Some(b) => {
            let key = format!("sketch|{}", b.sketch);
            let s = match seen.get(&key) {
                Some(s) => s.clone(),
                None => {
                    let s = run("sketch.inspect", serde_json::json!({ "sketch": b.sketch })).map(|s| sketch_source(&s)).or_else(gone)?;
                    seen.insert(key, s.clone());
                    s
                }
            };
            format!("{source}|boundary {s}")
        }
        None => source,
    };
    // The Cut-through allowance changes no toolpath: leave it out, so setting it marks none Changed.
    let job = setup.job.map(|j| crate::setup::JobSetup { cut_through: None, ..j });
    let st = serde_json::json!({ "job": job, "machine": setup.machine });
    Ok(fnv_hex(&format!("{source}|{st}")))
}

/// Refuses a toolpath whose profiles were picked by an earlier build (bare indices) once what it
/// was made from has changed: an edited sketch may number its shapes differently (a text edited
/// to more letters keeps the first indices, other letters), so the picks no longer say what to
/// cut. Unchanged, it cuts as it always did. A toolpath made before fingerprints were kept has
/// nothing to tell an edit by: in a sketch holding text (whose words may have been edited) it is
/// refused too, even if unchanged, and needs picking once more; elsewhere it is left as it is.
/// `seen` and `run` as for [`sources_fingerprint`].
pub fn check_legacy_picks(
    job: &Job,
    def: &ToolpathDef,
    setup: &crate::setup::Setup,
    seen: &mut HashMap<String, String>,
    run: impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, Error>,
) -> Result<(), Error> {
    if !def.legacy_picks() || def.kind.relief().is_some() || def.kind.image().is_some() {
        return Ok(());
    }
    let Some(then) = job.sources.get(&def.name) else {
        let mut run = run;
        let inspected = match run("sketch.inspect", serde_json::json!({ "sketch": def.sketch })) {
            Ok(v) => v,
            // A missing sketch is refused when the toolpath is made from it.
            Err(e) if is_gone(&e.0) => return Ok(()),
            Err(e) => return Err(e),
        };
        let sketch = crate::parse_sketch(&inspected.to_string()).map_err(|e| Error(format!("{}: {e}", def.name)))?;
        if sketch.links.iter().any(|l| l.kind == "text") {
            return err(format!(
                "{}: its shapes were picked by an earlier Carvepath that kept no record of what they were, and sketch '{}' holds \
                 text whose words may have been edited since, so which shapes the picks mean is unclear: edit the toolpath and \
                 pick them again",
                def.name, def.sketch
            ));
        }
        return Ok(());
    };
    if &sources_fingerprint(def, setup, seen, run)? != then {
        return err(format!(
            "{}: its shapes were picked by an earlier Carvepath, and sketch '{}' or the setup has changed since, so which shapes \
             the picks mean now is unclear: edit the toolpath and pick them again",
            def.name, def.sketch
        ));
    }
    Ok(())
}

/// Whether a failed read says the sketch or body isn't in the design.
fn is_gone(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    ["no sketch", "no body", "unknown body", "unknown sketch", "not found"].iter().any(|k| r.contains(k))
}
