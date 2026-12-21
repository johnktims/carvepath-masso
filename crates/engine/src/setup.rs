//! The job's setup, kept in the design next to its toolpath list: the material and where the
//! machine's zero is on it (Job Setup), and how the program moves the machine (Machine Setup).
//!
//! Toolpaths are computed in design coordinates with Z0 on the material top. [`place`] moves
//! them into the machine's coordinates; [`Post`] says how the program is written.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ops::Operation;

/// Where the setup lives in the design's metadata.
pub const METADATA_KEY: &str = "org.carvepath.setup";

/// Which point of the material is X0 Y0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Datum {
    #[default]
    LowerLeft,
    LowerRight,
    UpperLeft,
    UpperRight,
    Center,
}

/// Where Z0 is. The cylinder axis is only valid for a supported rotary setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ZZero {
    #[default]
    Surface,
    Bed,
    Axis,
}

/// Cut from one side, or from both with the material turned over in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobType {
    #[default]
    SingleSided,
    DoubleSided,
}

/// How the material is turned over for side 2: about its X axis (end over end: Y mirrors) or
/// about its Y axis (side over side: X mirrors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Flip {
    #[default]
    EndOverEnd,
    SideOverSide,
}

/// The units the job's forms take. The engine and the design's own data stay in mm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobUnits {
    #[default]
    Mm,
    In,
}

impl JobUnits {
    /// mm in one of these units.
    pub fn mm(self) -> f64 {
        match self {
            JobUnits::Mm => 1.0,
            JobUnits::In => 25.4,
        }
    }
}

/// How finely 3D toolpaths sample their model, unless a toolpath sets its own spacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    #[default]
    Standard,
    High,
    VeryHigh,
}

impl Resolution {
    /// Samples across the model, relative to Standard's.
    pub fn detail(self) -> f64 {
        match self {
            Resolution::Standard => 1.0,
            Resolution::High => 1.6,
            Resolution::VeryHigh => 2.5,
        }
    }
}

/// Which face of the material a toolpath cuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum Side {
    One,
    Two,
}

/// The material and where the machine's zero is on it.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct JobSetup {
    pub job_type: JobType,
    pub units: JobUnits,
    /// Material size along X and Y, and its thickness, mm.
    pub width: f64,
    pub height: f64,
    pub thickness: f64,
    /// The material's lower-left corner in the design, mm.
    pub x: f64,
    pub y: f64,
    pub datum: Datum,
    /// Whether X0 Y0 is moved from the datum point by the offset.
    pub use_offset: bool,
    /// X0 Y0 is this far from the datum point, mm.
    pub offset_x: f64,
    pub offset_y: f64,
    pub z_zero: ZZero,
    /// Double-sided: Z0 is on the same face of the material for both sides (side 1's), rather
    /// than on whichever face is up.
    pub zero_same_side: bool,
    /// Double-sided: how the material is turned over.
    pub flip: Flip,
    pub resolution: Resolution,
    /// Where a 3D model sits in the material's thickness, and its gap, mm. `None` (designs from
    /// before Job Setup held them): the Machine Setup's, else the gap above, 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_position: Option<ModelPosition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_gap: Option<f64>,
    /// Width and height as typed, mm, kept while a wrap saves one turn of the cylinder in place
    /// of the size around it (see [`JobSetup::saved_for`]). None: width and height are as typed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typed_size: Option<[f64; 2]>,
    /// How far a cut may go below the material's underside, mm (Cut-through allowance): Export
    /// G-code refuses a toolpath that goes deeper. `None` (designs from before it, or left at the
    /// default): 1 mm, or 0.04 in for a job in inches (see [`JobSetup::cut_through_allowance`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut_through: Option<f64>,
}

impl Default for JobSetup {
    fn default() -> Self {
        JobSetup {
            job_type: JobType::SingleSided,
            units: JobUnits::Mm,
            width: 300.0,
            height: 200.0,
            thickness: 18.0,
            x: 0.0,
            y: 0.0,
            datum: Datum::LowerLeft,
            use_offset: false,
            offset_x: 0.0,
            offset_y: 0.0,
            z_zero: ZZero::Surface,
            zero_same_side: false,
            flip: Flip::EndOverEnd,
            resolution: Resolution::Standard,
            model_position: None,
            model_gap: None,
            typed_size: None,
            cut_through: None,
        }
    }
}

impl JobSetup {
    /// X0 Y0 in design coordinates.
    pub fn origin(&self) -> [f64; 2] {
        let (fx, fy) = match self.datum {
            Datum::LowerLeft => (0.0, 0.0),
            Datum::LowerRight => (1.0, 0.0),
            Datum::UpperLeft => (0.0, 1.0),
            Datum::UpperRight => (1.0, 1.0),
            Datum::Center => (0.5, 0.5),
        };
        let (ox, oy) = if self.use_offset { (self.offset_x, self.offset_y) } else { (0.0, 0.0) };
        [self.x + fx * self.width + ox, self.y + fy * self.height + oy]
    }
    /// What to add to a Z measured from the top of side 1 to get machine Z.
    pub fn z_shift(&self) -> f64 {
        self.z_shift_for(Side::One)
    }
    /// What to add to a Z measured from the face being cut (the one facing up) to get machine Z.
    /// With `zero_same_side`, Z0 stays on the face it is on for side 1, which is underneath for
    /// side 2 (Z0 on the surface) or on top (Z0 on the bed).
    pub fn z_shift_for(&self, side: Side) -> f64 {
        let normal = match self.z_zero {
            ZZero::Surface | ZZero::Axis => 0.0,
            ZZero::Bed => self.thickness,
        };
        match side {
            Side::Two if self.double_sided() && self.zero_same_side => self.thickness - normal,
            _ => normal,
        }
    }
    /// How far a cut may go below the material's underside, mm: the Job Setup's, else the
    /// default for its units.
    pub fn cut_through_allowance(&self) -> f64 {
        self.cut_through.unwrap_or_else(|| default_cut_through(self.units))
    }
    pub fn double_sided(&self) -> bool {
        self.job_type == JobType::DoubleSided
    }
    /// A design point on side 2, as the machine sees it once the material is turned over:
    /// mirrored across the material's middle.
    pub fn flipped(&self, p: [f64; 2]) -> [f64; 2] {
        match self.flip {
            Flip::EndOverEnd => [p[0], 2.0 * self.y + self.height - p[1]],
            Flip::SideOverSide => [2.0 * self.x + self.width - p[0], p[1]],
        }
    }
    pub fn check(&self) -> Result<(), String> {
        if self.model_gap.is_some_and(|g| !(g.is_finite() && g >= 0.0)) {
            return Err("the model's gap must be 0 or more".into());
        }
        if self.cut_through.is_some_and(|c| !(c.is_finite() && c >= 0.0)) {
            return Err("the cut-through allowance must be 0 or more".into());
        }
        if self.typed_size.is_some_and(|t| !t.iter().all(|v| v.is_finite() && *v > 0.0)) {
            return Err("the material's typed size must be more than 0".into());
        }
        for (v, what) in [(self.width, "width"), (self.height, "height"), (self.thickness, "thickness")] {
            if !(v.is_finite() && v > 0.0) {
                return Err(format!("the material {what} must be more than 0"));
            }
        }
        for v in [self.x, self.y, self.offset_x, self.offset_y] {
            if !v.is_finite() {
                return Err("positions must be numbers".into());
            }
        }
        Ok(())
    }
}

/// The Cut-through allowance a job has until one is set, mm: 1 mm, or 0.04 in.
pub fn default_cut_through(units: JobUnits) -> f64 {
    match units {
        JobUnits::Mm => 1.0,
        JobUnits::In => 0.04 * 25.4,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    #[default]
    Mm,
    Inch,
}

/// How a tool change is written: a pause (M0) for a manual change, which GRBL needs, or a
/// T.. M6 for a machine that changes tools itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChange {
    #[default]
    Pause,
    M6,
}

/// What the program does after starting the spindle, before cutting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpindleStart {
    /// Pause (M0) with a message: the operator presses Continue once it is up to speed.
    #[default]
    Pause,
    /// Wait `spindle_delay_s` seconds (G4).
    Wait,
    /// Go straight on.
    None,
}

/// Where a 3D model sits in the material's thickness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPosition {
    /// The model's top is `model_gap` below the material top.
    #[default]
    GapAbove,
    /// The model's bottom is `model_gap` above the material's underside.
    GapBelow,
}

/// The Machine Setup: how the program moves over the material and how it is written. (Its model
/// position and gap are read only for designs from before the Job Setup held them.)
/// (Its thickness, XY datum and Z zero are the Job Setup's, shared with it.)
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct MachineSetup {
    /// Clearance (Z1): rapid moves happen this far above the material top, mm.
    pub safe_z: f64,
    /// Plunge (Z2): rapid down to this far above the material, then plunge at the plunge feed,
    /// mm. `None` (setups from before it existed): plunge from the clearance height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plunge_gap: Option<f64>,
    pub model_position: ModelPosition,
    /// The gap above or below the model, mm.
    pub model_gap: f64,
    /// List the material and setup above the toolpaths in the Toolpaths list.
    pub summary: bool,
    /// Home: where the program starts and, with `return_home`, ends. X and Y from X0 Y0; Z above
    /// the material top, mm.
    pub home_x: f64,
    pub home_y: f64,
    pub home_z: f64,
    pub return_home: bool,
    pub units: Units,
    pub tool_change: ToolChange,
    /// Wait after starting the spindle, seconds (with [`SpindleStart::Wait`]).
    pub spindle_delay_s: f64,
    /// After starting the spindle: pause, wait or go on. `None` (setups from before it
    /// existed): wait when a wait was set, else pause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spindle_start: Option<SpindleStart>,
    /// The controller the G-code is written for. Setups from before it existed: GRBL.
    #[serde(default)]
    pub dialect: Dialect,
    /// The cylinder's diameter for a MASSO wrap, mm. Absent for planar jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_diameter: Option<f64>,
    /// The machine axis the cylinder lies along. Kept only when not X, so X saves are unchanged.
    #[serde(default, skip_serializing_if = "WrapAxis::is_x")]
    pub wrap_axis: WrapAxis,
}

/// The machine axis a wrapped cylinder lies along. The other developed axis drives A.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WrapAxis {
    /// Developed X is axial, developed Y turns A (Vectric WrapY2A).
    #[default]
    X,
    /// Developed Y is axial, developed X turns A (Vectric WrapX2A).
    Y,
}

impl WrapAxis {
    pub fn is_x(&self) -> bool {
        *self == WrapAxis::X
    }
    /// The developed axes as letters: (along the cylinder, around it).
    pub fn letters(self) -> (char, char) {
        match self {
            WrapAxis::X => ('X', 'Y'),
            WrapAxis::Y => ('Y', 'X'),
        }
    }
}

impl MachineSetup {
    /// One turn of the wrapped cylinder, mm: the developed sheet's size around it. None for a
    /// planar job.
    pub fn circumference(&self) -> Option<f64> {
        self.wrap_diameter.map(|d| std::f64::consts::PI * d)
    }
}

impl JobSetup {
    /// The material as `m` cuts it. For a wrap, the developed sheet is one turn of the cylinder
    /// around it (π × diameter) whatever size was typed or saved; the length along it is kept.
    pub fn sized_for(mut self, m: &MachineSetup) -> JobSetup {
        if let Some(c) = m.circumference() {
            match m.wrap_axis {
                WrapAxis::X => self.height = c,
                WrapAxis::Y => self.width = c,
            }
        }
        self
    }
    /// Width and height as the user typed them.
    pub fn typed(&self) -> [f64; 2] {
        self.typed_size.unwrap_or([self.width, self.height])
    }
    /// The Job Setup as saved with Machine Setup `m`. Wrapped, the size around the cylinder is
    /// saved as one turn, so an exporter from before the sheet followed the diameter (which bounds
    /// paths by the saved sheet) refuses what would run past one turn instead of writing it; the
    /// typed size is kept beside it, so turning the wrap off or changing the cylinder axis brings
    /// the typed sizes back. Planar: the typed size, as before.
    pub fn saved_for(self, m: Option<&MachineSetup>) -> JobSetup {
        let [width, height] = self.typed();
        let typed = JobSetup { width, height, typed_size: None, ..self };
        match m.filter(|m| m.wrap_diameter.is_some()) {
            Some(m) => JobSetup { typed_size: Some([width, height]), ..typed.sized_for(m) },
            None => typed,
        }
    }
}

impl Setup {
    /// The Job Setup with a wrapped job's sheet sized from the cylinder: what Job Setup shows,
    /// Draw the material draws and the setup saves. None without a Job Setup.
    pub fn sheet(&self) -> Option<JobSetup> {
        self.job.map(|j| match self.machine {
            Some(m) => j.sized_for(&m),
            None => j,
        })
    }
}

impl Setup {
    /// The Machine Setup, or before one is saved the defaults, with G-code in the Job Setup's
    /// units (a job set up in inches gets inch G-code until the Machine Setup says otherwise).
    pub fn machine_or_default(&self) -> MachineSetup {
        self.machine.unwrap_or_else(|| MachineSetup {
            units: match self.job.map(|j| j.units) {
                Some(JobUnits::In) => Units::Inch,
                _ => Units::Mm,
            },
            ..MachineSetup::default()
        })
    }
}

impl MachineSetup {
    /// What the program does after starting the spindle.
    pub fn spindle_start(&self) -> SpindleStart {
        self.spindle_start.unwrap_or(if self.spindle_delay_s > 0.0 { SpindleStart::Wait } else { SpindleStart::Pause })
    }
}

impl Default for MachineSetup {
    fn default() -> Self {
        MachineSetup {
            safe_z: 5.0,
            plunge_gap: None,
            model_position: ModelPosition::GapAbove,
            model_gap: 0.0,
            summary: false,
            home_x: 0.0,
            home_y: 0.0,
            home_z: 20.0,
            return_home: true,
            units: Units::Mm,
            tool_change: ToolChange::Pause,
            spindle_delay_s: 0.0,
            spindle_start: None,
            dialect: Dialect::Grbl,
            wrap_diameter: None,
            wrap_axis: WrapAxis::X,
        }
    }
}

impl MachineSetup {
    /// How far below the material top a model `model_thickness` thick has its top, for a
    /// material `thickness` thick. Gap below: what is left above it; never above the top.
    pub fn model_gap_above(&self, thickness: f64, model_thickness: f64) -> f64 {
        match self.model_position {
            ModelPosition::GapAbove => self.model_gap,
            ModelPosition::GapBelow => (thickness - self.model_gap - model_thickness).max(0.0),
        }
    }
    pub fn check(&self) -> Result<(), String> {
        if let Some(d) = self.wrap_diameter {
            if !d.is_finite() || d <= 0.0 {
                return Err("wrap diameter must be positive".into());
            }
            if self.dialect != Dialect::Masso || self.tool_change != ToolChange::Pause || self.return_home {
                return Err("wrapping requires MASSO, manual tool change and Return Home off".into());
            }
        }
        if !(self.safe_z.is_finite() && self.safe_z > 0.0) {
            return Err("safe Z must be above the material (more than 0)".into());
        }
        if let Some(z2) = self.plunge_gap {
            if !(z2.is_finite() && z2 >= 0.0) {
                return Err("the plunge gap (Z2) can't be below the material".into());
            }
            if z2 > self.safe_z {
                return Err("the plunge gap (Z2) must not be above the clearance (Z1)".into());
            }
        }
        if !(self.model_gap.is_finite() && self.model_gap >= 0.0) {
            return Err("the model gap can't be negative".into());
        }
        if !(self.home_z.is_finite() && self.home_z > 0.0) {
            return Err("home Z must be above the material (more than 0)".into());
        }
        if !(self.home_x.is_finite() && self.home_y.is_finite()) {
            return Err("the home position must be numbers".into());
        }
        if self.tool_change == ToolChange::M6 && !self.dialect.syntax().m6 {
            return Err(format!("{} has no tool change command (M6): choose Pause for tool changes", self.dialect.name()));
        }
        if !(self.spindle_delay_s.is_finite() && (0.0..=600.0).contains(&self.spindle_delay_s)) {
            return Err("the spindle wait must be 0 to 600 seconds".into());
        }
        Ok(())
    }
}

/// Both halves, as kept in the design. Either may be missing: toolpaths then keep the design's
/// own XY and Z0 on the material top, and the program the built-in defaults.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Setup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobSetup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineSetup>,
    /// The material and machine the job is cut in and on: the tool library's cutting data for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_name: Option<String>,
    /// The tool database the job's tools come from: a file's name in the tool library folder,
    /// without `.json`. None until one is loaded for the design.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    /// The laser's output settings (Machine Setup › Laser); None until saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub laser: Option<crate::laser::LaserSetup>,
    /// The 3D model's thickness as last read by a 3D toolpath, mm: shown in the Job Setup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_thickness: Option<f64>,
}

impl Setup {
    /// Refuse an axis datum without a supported cylinder before any metadata or output changes.
    pub fn check_axis_zero(&self) -> Result<(), String> {
        if self.job.is_some_and(|j| j.z_zero == ZZero::Axis) {
            let j = self.job.ok_or("axis Z0 needs Job Setup")?;
            let m = self.machine.ok_or("axis Z0 needs a MASSO wrap in Machine Setup")?;
            if m.wrap_diameter.is_none() || j.double_sided() || j.use_offset || j.datum != Datum::LowerLeft {
                return Err("axis Z0 needs a single-sided MASSO cylinder, lower-left datum and no offset".into());
            }
            m.check()?;
        }
        Ok(())
    }

    /// The laser's settings, or the defaults (the xTool D1 Pro's) before any are saved.
    pub fn laser_or_default(&self) -> crate::laser::LaserSetup {
        self.laser.unwrap_or_default()
    }
    /// Where a 3D model sits: the Job Setup's position and gap, else (designs from before) the
    /// Machine Setup's, else the gap above, 0.
    pub fn model_placement(&self) -> (ModelPosition, f64) {
        let m = self.machine;
        let j = self.job;
        let position = j.and_then(|j| j.model_position).or(m.map(|m| m.model_position)).unwrap_or_default();
        let gap = j.and_then(|j| j.model_gap).or(m.map(|m| m.model_gap)).unwrap_or(0.0);
        (position, gap)
    }
    /// How far below the material top a model `model_thickness` thick sits, mm; `None` without
    /// a Job Setup (no material to place it in).
    pub fn model_gap_above(&self, model_thickness: f64) -> Option<f64> {
        let j = self.job?;
        let (position, gap) = self.model_placement();
        Some(match position {
            ModelPosition::GapAbove => gap,
            ModelPosition::GapBelow => (j.thickness - gap - model_thickness).max(0.0),
        })
    }
}

/// Only an absent setup means a new design. Never replace malformed metadata
/// with defaults when rewriting a job or changing its output units.
pub fn stored(metadata: &Value) -> Result<Setup, String> {
    let setup = stored_alone(metadata)?;
    setup.check_axis_zero()?;
    let mut raw_paths = crate::job::stored(metadata).map(|job| &job["toolpaths"]);
    if let Some(inner) = raw_paths.and_then(crate::job::start_depth_tagged) {
        raw_paths = Some(inner);
    }
    let relief_in = |list: &Value| list.as_array().is_some_and(|items| items.iter().any(|item| item["type"] == "rotary_relief"));
    if raw_paths.is_some_and(|paths| paths.is_array() && relief_in(paths)) {
        return Err("rotary relief requires its dedicated cylinder-axis tag".into());
    }
    if let Some(paths) = raw_paths.and_then(Value::as_object) {
        let wrap = setup.machine.filter(|m| m.wrap_diameter.is_some());
        if paths.len() == 1 && paths.contains_key(crate::job::UNDERSIDE_TAG) {
            if paths.values().any(relief_in) {
                return Err("rotary relief cannot use the underside 3D tag".into());
            }
            if wrap.is_some() {
                return Err("side 2 3D toolpaths can't be cut in a wrapped (rotary) job".into());
            }
            return Ok(setup);
        }
        if let Some((axis, _)) = dropped_wrap(metadata) {
            return Err(dropped_wrap_message(axis, &setup));
        }
        let Some(m) = wrap else {
            return Err("rotary toolpaths require a wrap diameter in Machine Setup".into());
        };
        // A list saved for one cylinder axis must never be posted for the other.
        let tag = crate::job::rotary_tag(m.wrap_axis);
        let relief = crate::job::rotary_relief_tag(m.wrap_axis);
        if paths.len() != 1 || !(paths.contains_key(tag) || paths.contains_key(relief)) {
            return Err(format!("rotary toolpaths were not saved for a cylinder along {}", if m.wrap_axis.is_x() { "X" } else { "Y" }));
        }
        if let Some(list) = paths.get(relief) {
            if !list.as_array().is_some_and(|items| items.len() == 1 && items[0]["type"] == "rotary_relief") {
                return Err("dedicated rotary relief tag requires exactly one relief operation".into());
            }
        } else if paths.values().any(relief_in) {
            return Err("rotary relief payload cannot use the ordinary rotary tag".into());
        }
    }
    Ok(setup)
}

#[cfg(test)]
#[test]
fn relief_payload_requires_one_matching_dedicated_tag() {
    let tagged = |tag: &str, items: Value| {
        let mut value = serde_json::json!({});
        value[tag] = items;
        value
    };
    for axis in [WrapAxis::X, WrapAxis::Y] {
        let job = JobSetup {
            width: if axis == WrapAxis::X { 80.0 } else { 40.0 * std::f64::consts::PI },
            height: if axis == WrapAxis::Y { 80.0 } else { 40.0 * std::f64::consts::PI },
            thickness: 20.0,
            z_zero: ZZero::Axis,
            ..JobSetup::default()
        };
        let machine =
            MachineSetup { dialect: Dialect::Masso, wrap_diameter: Some(40.0), wrap_axis: axis, return_home: false, ..MachineSetup::default() };
        let setup = Setup { job: Some(job), machine: Some(machine), ..Setup::default() };
        let relief = serde_json::json!({"type":"rotary_relief"});
        let ordinary = serde_json::json!({"type":"profile"});
        let mut meta = serde_json::json!({});
        meta[METADATA_KEY] = serde_json::json!(setup);
        let mut check = |paths: Value, expected: bool| {
            meta[crate::job::METADATA_KEY]["toolpaths"] = paths;
            assert_eq!(stored(&meta).is_ok(), expected, "axis {axis:?}");
        };
        check(serde_json::json!([relief]), false);
        check(tagged(crate::job::rotary_tag(axis), serde_json::json!([relief])), false);
        check(tagged(crate::job::UNDERSIDE_TAG, serde_json::json!([relief])), false);
        check(tagged(crate::job::rotary_relief_tag(axis), serde_json::json!([])), false);
        check(tagged(crate::job::rotary_relief_tag(axis), serde_json::json!([ordinary])), false);
        check(tagged(crate::job::rotary_relief_tag(axis), serde_json::json!([relief, ordinary])), false);
        check(serde_json::json!({"rotary_relief_x": [relief], "rotary_relief_y": [relief]}), false);
        let other = if axis == WrapAxis::X { WrapAxis::Y } else { WrapAxis::X };
        check(tagged(crate::job::rotary_relief_tag(other), serde_json::json!([relief])), false);
        check(tagged(crate::job::rotary_relief_tag(axis), serde_json::json!([relief])), true);
        check(serde_json::json!([ordinary]), true);
    }
}

/// The setup on its own: read and checked, but not yet matched to the toolpath list's tag.
fn stored_alone(metadata: &Value) -> Result<Setup, String> {
    let setup: Setup = match metadata.get(METADATA_KEY) {
        None => Setup::default(),
        Some(v) if v.is_object() => serde_json::from_value(v.clone()).map_err(|e| format!("invalid Carvepath setup: {e}"))?,
        Some(_) => return Err("invalid Carvepath setup: expected an object".into()),
    };
    if let Some(j) = setup.job {
        j.check()?;
    }
    if let Some(m) = setup.machine {
        m.check()?;
    }
    if let Some(l) = setup.laser {
        l.check()?;
    }
    Ok(setup)
}

/// A design whose toolpath list carries one cylinder's tag, and nothing else, while its Machine
/// Setup no longer describes that wrap: which cylinder, and the setup as stored (otherwise valid).
/// Older builds keep the tag but drop what they don't know when they re-save the setup:
/// - Y lists: an X-only build drops the axis, a planar build the axis and the diameter.
/// - X lists: a planar build drops the diameter. (Empty X lists are saved untagged, so an older
///   build leaves those an ordinary planar design that a Machine Setup save makes X again.)
///
/// The tag still says which cylinder the toolpaths were made for, so Machine Setup may restore
/// that wrap (see `MachineSetup::restores_wrap`). Every other reader keeps refusing the design.
/// An X list whose setup names a Y cylinder without a diameter is no older build's doing, and is
/// not offered a restore.
pub fn dropped_wrap(metadata: &Value) -> Option<(WrapAxis, Setup)> {
    let paths = crate::job::stored(metadata)?.get("toolpaths")?.as_object()?;
    let [(tag, list)] = paths.iter().collect::<Vec<_>>()[..] else { return None };
    if !list.is_array() {
        return None;
    }
    let axis = [WrapAxis::X, WrapAxis::Y].into_iter().find(|&a| crate::job::rotary_tag(a) == tag)?;
    let setup = stored_alone(metadata).ok()?;
    let m = setup.machine;
    let dropped = match axis {
        WrapAxis::Y => !m.is_some_and(|m| m.wrap_diameter.is_some() && m.wrap_axis == WrapAxis::Y),
        WrapAxis::X => m.is_none_or(|m| m.wrap_diameter.is_none() && m.wrap_axis == WrapAxis::X),
    };
    dropped.then_some((axis, setup))
}

/// The axis as the Machine Setup form names it.
fn along(axis: WrapAxis) -> &'static str {
    if axis.is_x() { "X" } else { "Y" }
}

/// Why a design `dropped_wrap` found can't be read, and how to restore it.
fn dropped_wrap_message(axis: WrapAxis, s: &Setup) -> String {
    let a = along(axis);
    let what = if axis == WrapAxis::Y && s.machine.is_some_and(|m| m.wrap_diameter.is_some()) {
        "rotary toolpaths were not saved for a cylinder along X but along Y, and Machine Setup no longer says Y".to_string()
    } else {
        format!(
            "rotary toolpaths require a wrap diameter in Machine Setup: they were saved for a cylinder along {a}, and Machine Setup no longer has one"
        )
    };
    let choose = if axis.is_x() { "keep Along X" } else { "choose Along Y" };
    format!(
        "{what} (an older Carvepath build may have re-saved it). To restore it, open Machine Setup, {choose}, \
         enter the cylinder's diameter and tick Restore the cylinder along {a}; or Undo the older build's change"
    )
}

impl MachineSetup {
    /// Whether this Machine Setup may replace a setup `dropped_wrap` found for a cylinder along
    /// `axis`: a complete, valid MASSO wrap on that cylinder. Anything else would read the
    /// toolpaths as something they weren't made for.
    pub fn restores_wrap(&self, axis: WrapAxis) -> Result<(), String> {
        self.check()?;
        if self.wrap_diameter.is_none() || self.wrap_axis != axis {
            let a = along(axis);
            return Err(format!(
                "this design's toolpaths were saved for a MASSO cylinder along {a}: restore it with Along {a} and the cylinder's diameter, or Undo the older build's change"
            ));
        }
        Ok(())
    }
}

/// Move side-1 operations from design coordinates (Z0 on the material top) to the machine's.
pub fn place(ops: &mut [Operation], job: &JobSetup) {
    place_side(ops, job, Side::One);
}

/// Move operations for one side from design coordinates to the machine's. Their XY are design
/// XY (as seen from above, side 1 up) and Z is measured from the face being cut. Side 2 is
/// mirrored for the turned-over material, so the same datum point lands on the turned material.
pub fn place_side(ops: &mut [Operation], job: &JobSetup, side: Side) {
    let [x0, y0] = job.origin();
    let dz = job.z_shift_for(side);
    for o in ops {
        for p in &mut o.passes {
            for m in &mut p.moves {
                let [x, y] = if side == Side::Two { job.flipped([m.to[0], m.to[1]]) } else { [m.to[0], m.to[1]] };
                m.to[0] = x - x0;
                m.to[1] = y - y0;
                m.to[2] += dz;
            }
        }
    }
}

/// Where an operation's cuts reach, in design coordinates with Z measured from the face it cuts:
/// how deep, and the XY its cutting moves span. Kept with each toolpath when it is made, so the
/// Toolpaths panel can check it against the Job Setup as it is now without rebuilding it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Reach {
    /// The operation's name, as its warnings name it.
    pub name: String,
    /// The deepest point below the face it cuts, mm (0 or more).
    pub deepest: f64,
    /// The cutting moves' extent: [x min, y min, x max, y max], mm; `None` without any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<[f64; 4]>,
    /// A laser's: it marks the surface, so it never cuts the bed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub laser: bool,
}

impl Reach {
    pub fn of(o: &Operation) -> Reach {
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for m in o.passes.iter().flat_map(|p| &p.moves).filter(|m| !m.rapid) {
            for i in 0..2 {
                lo[i] = lo[i].min(m.to[i]);
                hi[i] = hi[i].max(m.to[i]);
            }
        }
        let span = (lo[0] <= hi[0]).then_some([lo[0], lo[1], hi[0], hi[1]]);
        Reach { name: o.name.clone(), deepest: o.deepest(), span, laser: o.is_laser() }
    }
    /// How far it cuts below the material's underside, mm, if it does.
    pub fn into_bed(&self, job: &JobSetup) -> Option<f64> {
        (self.deepest > job.thickness + 1e-6).then_some(self.deepest - job.thickness)
    }
    /// How far it cuts below the material's underside, mm, when that is past the Job Setup's
    /// Cut-through allowance (lasers never are).
    pub fn past_allowance(&self, job: &JobSetup) -> Option<f64> {
        self.into_bed(job).filter(|_| !self.laser && self.deepest > job.thickness + job.cut_through_allowance() + 1e-6)
    }
    /// Whether its cutting moves leave the material.
    pub fn off_material(&self, job: &JobSetup) -> bool {
        let tol = 1e-3;
        self.span
            .is_some_and(|[x0, y0, x1, y1]| x0 < job.x - tol || y0 < job.y - tol || x1 > job.x + job.width + tol || y1 > job.y + job.height + tol)
    }
    /// Its warnings against the material, as the exported program's comments give them.
    pub fn notes(&self, job: &JobSetup) -> Vec<String> {
        let mut notes = Vec::new();
        if let Some(d) = self.into_bed(job) {
            notes.push(format!("{} cuts {:.2} mm into the bed (the material is {:.2} mm thick)", self.name, d, job.thickness));
        }
        if let (Some([x0, y0, x1, y1]), true) = (self.span, self.off_material(job)) {
            notes
                .push(format!("{} goes outside the material (it spans X {:.1} to {:.1}, Y {:.1} to {:.1} in the design)", self.name, x0, x1, y0, y1));
        }
        notes
    }
    /// Its warnings in a few words, in the job's units, for the Toolpaths panel's Status.
    pub fn brief(&self, job: &JobSetup) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(d) = self.into_bed(job) {
            out.push(match self.past_allowance(job) {
                Some(_) => format!(
                    "cuts {} into the bed, past the {} allowance: export refuses it",
                    length_words(d, job.units),
                    length_words(job.cut_through_allowance(), job.units)
                ),
                None => format!("cuts {} into the bed", length_words(d, job.units)),
            });
        }
        if self.off_material(job) {
            out.push("goes outside the material".into());
        }
        out
    }
}

/// A length in the job's units, for messages: 9.50 mm, 0.374 in.
pub fn length_words(mm: f64, units: JobUnits) -> String {
    match units {
        JobUnits::Mm => format!("{mm:.2} mm"),
        JobUnits::In => format!("{:.3} in", mm / 25.4),
    }
}

/// Warnings about the job against its material: cuts through the bottom, or outside it.
pub fn check_against(ops: &[Operation], job: &JobSetup) -> Vec<String> {
    ops.iter().flat_map(|o| Reach::of(o).notes(job)).collect()
}

/// Refuse operations that cut deeper below the material than the Job Setup's Cut-through
/// allowance: the reason names each and how far it goes.
pub fn check_cut_through<'a>(reaches: impl IntoIterator<Item = &'a Reach>, job: &JobSetup) -> Result<(), String> {
    let deep: Vec<String> = reaches
        .into_iter()
        .filter_map(|r| r.past_allowance(job).map(|d| format!("{} cuts {} into the bed", r.name, length_words(d, job.units))))
        .collect();
    if deep.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{}: deeper than the material ({} thick) and its {} cut-through allowance. Nothing was written. \
         Make the material thicker in Setup › Job Setup and redraw, cut less deep, or raise the Job Setup's Cut-through allowance",
        deep.join("; "),
        length_words(job.thickness, job.units),
        length_words(job.cut_through_allowance(), job.units)
    ))
}

/// How the program is written, in machine coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Post {
    /// Rapid height, machine Z, mm.
    pub safe_z: f64,
    /// Start and end position, machine coordinates, mm; `None`: no home moves.
    pub home: Option<[f64; 3]>,
    pub return_home: bool,
    pub units: Units,
    pub tool_change: ToolChange,
    pub spindle_delay_s: f64,
    pub spindle_start: SpindleStart,
    /// What Z0 is, for the program's comments.
    pub z_zero: ZZero,
    /// Machine Z of the material top (0, or the thickness with Z0 on the bed), for depths.
    pub surface_z: f64,
    /// Plunge (Z2), machine Z: rapid down to here before feeding into the material.
    pub plunge_z: Option<f64>,
    /// Write a run of moves along a circle as one arc (G2/G3) rather than many short lines.
    pub arcs: bool,
    /// How the controller wants it spelled: comments, pauses, dwells, line numbers.
    pub syntax: Syntax,
}

/// The parts of a G-code program that differ between controllers. The writer reads only this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Syntax {
    pub comment: Comment,
    pub pause: Pause,
    pub dwell: Dwell,
    /// Number each line of code (N10, N20, ...); comment lines are not numbered.
    pub line_numbers: bool,
    /// A `%` line first and last.
    pub percent: bool,
    /// The program's last line: `M30` or `M2`; `None`: none (Marlin's M30 deletes a file).
    pub end: Option<&'static str>,
    /// One command a line: `G21` and `G90` on lines of their own, and no `G17` (Marlin runs
    /// only a line's first command, and knows G17 only in some builds).
    pub one_code_per_line: bool,
    /// The controller has an `M6` tool change; without one, tool changes are pauses.
    pub m6: bool,
    /// After `T.. M6`, `G43 H..` applies the tool table's length for that tool.
    pub tool_offset: bool,
    /// Extra startup commands before the first motion.
    pub start_codes: &'static [&'static str],
    /// The extension of its files, without the dot.
    pub extension: &'static str,
}

impl Syntax {
    /// The line that waits `s` seconds, with `places` decimals where it is written in seconds.
    pub fn dwell_code(&self, s: f64, places: usize) -> String {
        match self.dwell {
            Dwell::PSeconds => format!("G4 P{s:.places$}"),
            Dwell::PMillis => format!("G4 P{:.0}", s * 1000.0),
            Dwell::SSeconds => format!("G4 S{s:.places$}"),
        }
    }

    /// GRBL, as Carvepath has always written it. Buildbotics and LinuxCNC read it too.
    pub const GRBL: Syntax = Syntax {
        comment: Comment::Paren,
        pause: Pause::MsgM0,
        dwell: Dwell::PSeconds,
        line_numbers: false,
        percent: false,
        end: Some("M30"),
        one_code_per_line: false,
        m6: true,
        tool_offset: false,
        start_codes: &[],
        extension: "nc",
    };
}

/// The controller the G-code is written for (Machine Setup › Post).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    /// GRBL, grblHAL, FluidNC and Buildbotics (Onefinity, Shapeoko, LongMill, X-Carve).
    #[default]
    Grbl,
    /// Mach3, Mach4 and UCCNC.
    Mach,
    /// Masso G3.
    Masso,
    LinuxCnc,
    /// Marlin (MPCNC, LowRider).
    Marlin,
}

impl Dialect {
    pub const ALL: [Dialect; 5] = [Dialect::Grbl, Dialect::Mach, Dialect::Masso, Dialect::LinuxCnc, Dialect::Marlin];

    /// Its name in messages.
    pub fn name(self) -> &'static str {
        match self {
            Dialect::Grbl => "GRBL",
            Dialect::Mach => "Mach",
            Dialect::Masso => "Masso",
            Dialect::LinuxCnc => "LinuxCNC",
            Dialect::Marlin => "Marlin",
        }
    }

    /// How its G-code is spelled. Taken from each controller's documentation; only GRBL (on a
    /// Buildbotics controller) has been run on a machine.
    pub fn syntax(self) -> Syntax {
        let g = Syntax::GRBL;
        match self {
            Dialect::Grbl => g,
            // G4 P is seconds or milliseconds by a General Config checkbox (Mach3, UCCNC): seconds,
            // as NIST's G-code has it. A tool's length comes from the tool table with G43 H.
            Dialect::Mach => Syntax { tool_offset: true, extension: "tap", ..g },
            // G04 P is milliseconds. Stop the spindle before the first M6 and explicitly select
            // units-per-minute feed mode in case the previous program used inverse time.
            Dialect::Masso => Syntax { dwell: Dwell::PMillis, start_codes: &["M05", "G94"], ..g },
            // M6 loads the tool; G43 H applies its length from the tool table.
            Dialect::LinuxCnc => Syntax { tool_offset: true, end: Some("M2"), extension: "ngc", ..g },
            // ; comments, M117 messages, G4 P in milliseconds, one command a line, no M6 or M30.
            Dialect::Marlin => Syntax {
                comment: Comment::Semicolon,
                pause: Pause::M117M0,
                dwell: Dwell::PMillis,
                end: None,
                one_code_per_line: true,
                m6: false,
                extension: "gcode",
                ..g
            },
        }
    }
}

/// How a comment is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comment {
    /// `( text )`
    Paren,
    /// `; text`
    Semicolon,
}

/// How the program stops for the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    /// `(MSG, text)` then `M0`: controllers that show MSG comments show the text.
    MsgM0,
    /// `M117 text` (a message on the screen) then `M0`. Marlin's `M0 text` would read a
    /// message starting `S2`... or `P5`... as a time-out.
    M117M0,
}

/// How a dwell of some seconds is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dwell {
    /// `G4 P<seconds>`
    PSeconds,
    /// `G4 P<milliseconds>`
    PMillis,
    /// `G4 S<seconds>`
    SSeconds,
}

impl Post {
    /// With Z0 on the face for `side` (see [`JobSetup::z_shift_for`]).
    pub fn for_side(setup: &Setup, fallback_safe_z: f64, side: Side) -> Post {
        let mut post = Post::from_setup(setup, fallback_safe_z);
        if let Some(j) = setup.job {
            let d = j.z_shift_for(side) - j.z_shift();
            post.safe_z += d;
            post.surface_z += d;
            if let Some(z) = post.plunge_z.as_mut() {
                *z += d;
            }
            if let Some(h) = post.home.as_mut() {
                h[2] += d;
            }
        }
        post
    }
    /// The program as Carvepath has always written it: mm, Z0 on the material top, no home moves.
    pub fn plain(safe_z: f64) -> Post {
        Post {
            safe_z,
            home: None,
            return_home: false,
            units: Units::Mm,
            tool_change: ToolChange::Pause,
            spindle_delay_s: 0.0,
            spindle_start: SpindleStart::None,
            z_zero: ZZero::Surface,
            surface_z: 0.0,
            plunge_z: None,
            arcs: true,
            syntax: Syntax::GRBL,
        }
    }
    /// From the design's setup; `fallback_safe_z` when there is no Machine Setup.
    pub fn from_setup(setup: &Setup, fallback_safe_z: f64) -> Post {
        let job = setup.job;
        let dz = job.map_or(0.0, |j| j.z_shift());
        let z_zero = job.map_or(ZZero::Surface, |j| j.z_zero);
        match setup.machine {
            None => Post {
                safe_z: fallback_safe_z + dz,
                z_zero,
                surface_z: dz,
                spindle_start: SpindleStart::Pause,
                units: setup.machine_or_default().units,
                ..Post::plain(fallback_safe_z)
            },
            Some(m) => Post {
                safe_z: m.safe_z + dz,
                home: Some([m.home_x, m.home_y, m.home_z + dz]),
                return_home: m.return_home,
                units: m.units,
                tool_change: if m.dialect.syntax().m6 { m.tool_change } else { ToolChange::Pause },
                spindle_delay_s: m.spindle_delay_s,
                spindle_start: m.spindle_start(),
                z_zero,
                surface_z: dz,
                plunge_z: m.plunge_gap.map(|g| g + dz),
                arcs: true,
                syntax: m.dialect.syntax(),
            },
        }
    }
}

/// How long `ops` (in design coordinates, cutting `side`) take as a G-code file of their own, as
/// the exporter writes it with this setup.
pub fn estimate_ops(ops: &[Operation], setup: &Setup, side: Side) -> crate::estimate::Estimate {
    let mut placed = ops.to_vec();
    if let Some(j) = &setup.job {
        place_side(&mut placed, j, side);
    }
    if !placed.is_empty() && placed.iter().all(Operation::is_laser) {
        let program = crate::laser::laser_gcode(&placed, "", &setup.laser_or_default(), &[]);
        return crate::estimate::estimate(&program, &Syntax::GRBL, crate::estimate::RAPID);
    }
    let post = Post::for_side(setup, MachineSetup::default().safe_z, side);
    let program = crate::ops::job_gcode_post(&placed, "", &post, None);
    crate::estimate::estimate(&program, &post.syntax, crate::estimate::RAPID)
}

/// How deep a height map's model goes below the material top (its deepest point), mm.
pub fn model_depth(hm: &crate::relief::Heightmap) -> f64 {
    hm.z.iter().copied().chain(std::iter::once(hm.floor)).map(|z| -z).fold(0.0, f64::max)
}

/// Lower a height map's model by `dz`, mm.
pub fn lower_model(hm: &mut crate::relief::Heightmap, dz: f64) {
    for z in &mut hm.z {
        *z -= dz;
    }
    hm.floor -= dz;
}

/// How far to lower a body's height map for the Job Setup's model position: the map was
/// read with the toolpath's own `top_offset`, which stays on top of the gap.
pub fn gap_for_map(hm: &crate::relief::Heightmap, top_offset: f64, setup: &Setup) -> f64 {
    setup.model_gap_above(model_depth(hm) - top_offset).unwrap_or(0.0)
}

/// Warnings about the tools themselves: a cut deeper than the tool can reach (its flute length,
/// or for a V-bit the depth at which it is full width). Then what each operation couldn't do
/// as asked (a shape too short for its tabs).
pub fn check_tools(ops: &[Operation]) -> Vec<String> {
    ops.iter()
        .flat_map(|o| {
            let too_deep = o.tool.max_cut_depth().and_then(|max| {
                let deepest = o.deepest();
                (deepest > max + 1e-6).then(|| format!("{} cuts {:.2} mm deep; the {} only reaches {:.2} mm", o.name, deepest, o.tool.name(), max))
            });
            too_deep.into_iter().chain(o.warnings.iter().map(|w| format!("{}: {w}", o.name)))
        })
        .collect()
}
