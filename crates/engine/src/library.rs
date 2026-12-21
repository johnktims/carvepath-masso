//! The tool library: cutters with their exact geometry, organised in groups, with cutting data
//! (pass depth, stepover, speeds and feeds) per material and machine, and tool numbers per
//! machine. Kept as one JSON file shared by every design; a design keeps a copy of each tool its
//! toolpaths use, so it stays complete on its own.

use serde::{Deserialize, Serialize};

use crate::ops::{Tool, ToolKind};

/// The library file's name in its folder.
pub const FILE_NAME: &str = "carvepath-tools.json";
/// The format version written; older files are read and upgraded.
pub const VERSION: u32 = 1;

/// Pass depth, stepover, speeds and feeds for one material on one machine.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Cutting {
    pub material: String,
    pub machine: String,
    /// Deepest cut per pass, mm.
    pub pass_depth: f64,
    /// Stepover, a fraction of the diameter.
    pub stepover: f64,
    pub rpm: f64,
    /// Feed and plunge rates, mm/min.
    pub feed: f64,
    pub plunge_feed: f64,
    /// Laser: power, % of full (`feed` is its speed).
    #[serde(skip_serializing_if = "is_zero")]
    pub power_pct: f64,
    /// Laser: passes round each shape.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub passes: u32,
    /// Laser: air assist on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub air_assist: bool,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

impl Default for Cutting {
    fn default() -> Self {
        Cutting {
            material: String::new(),
            machine: String::new(),
            pass_depth: 1.5,
            stepover: 0.4,
            rpm: 18000.0,
            feed: 1000.0,
            plunge_feed: 300.0,
            power_pct: 0.0,
            passes: 0,
            air_assist: false,
        }
    }
}

/// A tool number on one machine.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Number {
    pub machine: String,
    pub number: u32,
}

/// What a cutter is: its type and exact shape.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Geometry {
    pub kind: ToolKind,
    /// Cutting diameter, mm (V-bit: its widest; tapered ball nose: where the taper ends).
    pub diameter: f64,
    /// V-bit or tapered ball nose: included angle, degrees.
    pub angle_deg: f64,
    /// V-bit flat tip diameter, mm.
    pub tip_diameter: f64,
    /// Tapered ball nose tip radius, mm.
    pub tip_radius: f64,
    /// Bull nose corner radius, mm.
    pub corner_radius: f64,
    pub flutes: u32,
    /// Cutting length, mm (0: not known).
    pub flute_length: f64,
}

impl Default for Geometry {
    fn default() -> Self {
        Geometry {
            kind: ToolKind::EndMill,
            diameter: 6.35,
            angle_deg: 90.0,
            tip_diameter: 0.0,
            tip_radius: 0.0,
            corner_radius: 0.0,
            flutes: 2,
            flute_length: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
#[derive(Default)]
pub struct LibTool {
    /// Stable id: toolpaths refer to it.
    pub id: String,
    pub name: String,
    pub notes: String,
    pub geometry: Geometry,
    pub cutting: Vec<Cutting>,
    pub numbers: Vec<Number>,
    /// Who makes it (Amana, Whiteside, ...), when known: Find and the panel's Manufacturer filter
    /// look here. Absent from the file when not set, so a database without it reads and writes
    /// as before.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub manufacturer: String,
    /// The maker's part number (46202, RD1600), when known: Find matches it with or without its
    /// punctuation.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub part_number: String,
    /// The units its sizes and feeds are shown and typed in (the library keeps mm). Absent: worked
    /// out from its name, so a "1/4 in" tool is in inches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<crate::setup::JobUnits>,
}

impl LibTool {
    /// The units its sizes and feeds are shown in: its own, else inches when its name says so.
    pub fn units(&self) -> crate::setup::JobUnits {
        self.units.unwrap_or_else(|| {
            let n = format!(" {} ", self.name.to_lowercase());
            if n.contains(" in ") || n.contains('"') || n.contains("inch") { crate::setup::JobUnits::In } else { crate::setup::JobUnits::Mm }
        })
    }

    /// The cutting data for a material on a machine: that pair, else that material on any machine,
    /// else the first entry, else defaults.
    pub fn cutting_for(&self, material: &str, machine: &str) -> Cutting {
        let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        self.cutting
            .iter()
            .find(|c| eq(&c.material, material) && eq(&c.machine, machine))
            .or_else(|| self.cutting.iter().find(|c| eq(&c.material, material)))
            .or_else(|| self.cutting.first())
            .cloned()
            .unwrap_or_default()
    }
    pub fn number_on(&self, machine: &str) -> Option<u32> {
        self.numbers.iter().find(|n| n.machine.eq_ignore_ascii_case(machine)).map(|n| n.number)
    }
    /// The engine's tool: this geometry with the cutting data for a material and machine.
    pub fn tool_for(&self, material: &str, machine: &str) -> Tool {
        let g = &self.geometry;
        let c = self.cutting_for(material, machine);
        Tool {
            kind: g.kind,
            diameter: g.diameter,
            angle_deg: g.angle_deg,
            tip_diameter: g.tip_diameter,
            tip_radius: g.tip_radius,
            corner_radius: g.corner_radius,
            flutes: g.flutes,
            flute_length: g.flute_length,
            feed: c.feed,
            plunge_feed: c.plunge_feed,
            rpm: c.rpm,
            pass_depth: c.pass_depth,
            stepover: c.stepover,
            number: self.number_on(machine),
            library_name: Some(self.name.clone()),
            library_id: Some(self.id.clone()),
            material: Some(material.to_string()),
            power_pct: c.power_pct,
            passes: c.passes,
            air_assist: c.air_assist,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
#[derive(Default)]
pub struct Group {
    pub name: String,
    pub tools: Vec<LibTool>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Library {
    pub version: u32,
    pub materials: Vec<String>,
    pub machines: Vec<String>,
    pub groups: Vec<Group>,
}

impl Default for Library {
    fn default() -> Self {
        Library { version: VERSION, materials: Vec::new(), machines: Vec::new(), groups: Vec::new() }
    }
}

impl Library {
    pub fn tools(&self) -> impl Iterator<Item = (&Group, &LibTool)> {
        self.groups.iter().flat_map(|g| g.tools.iter().map(move |t| (g, t)))
    }
    /// A tool by id, by name (any case), or by its number on `machine`.
    pub fn find(&self, key: &str, machine: &str) -> Option<&LibTool> {
        let key = key.trim();
        let by = |f: &dyn Fn(&LibTool) -> bool| self.tools().map(|(_, t)| t).find(|t| f(t));
        by(&|t| t.id == key)
            .or_else(|| by(&|t| t.name.eq_ignore_ascii_case(key)))
            .or_else(|| key.trim_start_matches(['T', 't', '#']).parse::<u32>().ok().and_then(|n| by(&|t| t.number_on(machine) == Some(n))))
    }
    pub fn find_mut(&mut self, id: &str) -> Option<&mut LibTool> {
        self.groups.iter_mut().flat_map(|g| g.tools.iter_mut()).find(|t| t.id == id)
    }
    /// An id not yet used, from a name: "6-35-mm-end-mill", then "-2", ...
    pub fn fresh_id(&self, name: &str) -> String {
        let base: String = name.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let base = base.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
        let base = if base.is_empty() { "tool".to_string() } else { base };
        let taken = |id: &str| self.tools().any(|(_, t)| t.id == id);
        if !taken(&base) {
            return base;
        }
        (2..).map(|k| format!("{base}-{k}")).find(|id| !taken(id)).unwrap_or(base)
    }
    /// Read a library file; an empty or missing file is an empty library.
    pub fn parse(text: &str) -> Result<Library, String> {
        if text.trim().is_empty() {
            return Ok(Library::default());
        }
        let mut lib: Library = serde_json::from_str(text).map_err(|e| format!("the tool library can't be read: {e}"))?;
        if lib.version > VERSION {
            return Err(format!("the tool library is format {}, newer than this Carvepath reads ({VERSION})", lib.version));
        }
        lib.version = VERSION;
        Ok(lib)
    }
    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
    pub fn check(&self) -> Result<(), String> {
        let mut ids = std::collections::BTreeSet::new();
        for (_, t) in self.tools() {
            if t.name.trim().is_empty() {
                return Err("every tool needs a name".into());
            }
            if !ids.insert(t.id.as_str()) {
                return Err(format!("two tools share the id '{}'", t.id));
            }
            let g = &t.geometry;
            if !(g.diameter > 0.0) {
                return Err(format!("{}: the diameter must be above 0", t.name));
            }
            if g.kind == ToolKind::Laser {
                for c in &t.cutting {
                    if !(c.feed > 0.0 && c.power_pct > 0.0 && c.power_pct <= 100.0) {
                        return Err(format!(
                            "{} ({}, {}): a laser needs a speed above 0 and a power above 0 and at most 100%",
                            t.name, c.material, c.machine
                        ));
                    }
                }
                continue;
            }
            if g.flutes == 0 {
                return Err(format!("{}: it needs at least one flute", t.name));
            }
            for c in &t.cutting {
                if !(c.feed > 0.0 && c.plunge_feed > 0.0 && c.rpm > 0.0 && c.pass_depth > 0.0) {
                    return Err(format!("{} ({}, {}): feeds, speed and pass depth must be above 0", t.name, c.material, c.machine));
                }
            }
        }
        Ok(())
    }
}

/// Starting values: a common set of router bits, with cutting data for a few materials on one
/// machine: a hobby router with a 1.5 kW, 24,000 rpm spindle, such as a Onefinity.
///
/// Feed = rpm x flutes x chip load, with chip loads at or below the low end of the bit makers'
/// charts (Amana's, Freud's and SpeTool's, for industrial routers cutting 1 x the diameter deep), since a
/// hobby gantry flexes more: passes about half the diameter deep in wood, 0.1-0.5 mm in aluminium.
/// Speeds drop for 1/4 in bits, acrylic and aluminium so the bit cuts chips instead of rubbing
/// (which melts acrylic and welds aluminium to the flutes); drills run at 8,000 rpm, about the
/// lowest such a spindle turns. Plunge is about 30% of the feed. They are starting points: check
/// them against the bit maker's figures and a cut in scrap.
pub fn starter() -> Library {
    const MACHINE: &str = "My router";
    const MATERIALS: [&str; 5] = ["Softwood", "Hardwood", "MDF", "Acrylic", "Aluminium"];
    // Per material, in MATERIALS' order: (pass depth mm, stepover, rpm, feed, plunge feed mm/min).
    type Rows = [(f64, f64, f64, f64, f64); 5];
    let end_mill_18: Rows = [
        (1.6, 0.4, 18000.0, 2740.0, 800.0),
        (1.2, 0.4, 18000.0, 2290.0, 640.0),
        (1.6, 0.4, 18000.0, 3200.0, 960.0),
        (1.0, 0.4, 16000.0, 2030.0, 500.0),
        (0.5, 0.3, 12000.0, 610.0, 150.0),
    ];
    let end_mill_14: Rows = [
        (3.2, 0.4, 16000.0, 3660.0, 1000.0),
        (2.5, 0.4, 16000.0, 3250.0, 900.0),
        (3.2, 0.4, 16000.0, 4060.0, 1000.0),
        (2.0, 0.4, 14000.0, 2840.0, 700.0),
        (0.5, 0.25, 12000.0, 1100.0, 200.0),
    ];
    let end_mill_6mm: Rows = [
        (3.0, 0.4, 16000.0, 3500.0, 1000.0),
        (2.4, 0.4, 16000.0, 3100.0, 900.0),
        (3.0, 0.4, 16000.0, 3900.0, 1000.0),
        (1.9, 0.4, 14000.0, 2700.0, 700.0),
        (0.5, 0.25, 12000.0, 1050.0, 200.0),
    ];
    let ball_18: Rows = [
        (1.6, 0.1, 18000.0, 3200.0, 1000.0),
        (1.2, 0.1, 18000.0, 2740.0, 800.0),
        (1.6, 0.1, 18000.0, 3200.0, 1000.0),
        (0.8, 0.1, 16000.0, 2030.0, 600.0),
        (0.3, 0.1, 14000.0, 710.0, 200.0),
    ];
    let ball_14: Rows = [
        (3.2, 0.1, 16000.0, 4060.0, 1000.0),
        (2.5, 0.1, 16000.0, 3250.0, 900.0),
        (3.2, 0.1, 16000.0, 4060.0, 1000.0),
        (1.6, 0.1, 14000.0, 2840.0, 700.0),
        (0.4, 0.1, 12000.0, 910.0, 200.0),
    ];
    let bull_14: Rows = end_mill_14.map(|(d, _, rpm, f, p)| (d, 0.2, rpm, f, p));
    let tapered: Rows = [
        (1.5, 0.12, 18000.0, 1370.0, 450.0),
        (1.0, 0.12, 18000.0, 1200.0, 400.0),
        (1.5, 0.12, 18000.0, 1370.0, 450.0),
        (0.5, 0.12, 18000.0, 1000.0, 300.0),
        (0.2, 0.12, 18000.0, 730.0, 200.0),
    ];
    let v_bit: Rows = [
        (3.0, 0.2, 18000.0, 1830.0, 600.0),
        (2.0, 0.2, 18000.0, 1650.0, 550.0),
        (3.0, 0.2, 18000.0, 3000.0, 1000.0),
        (1.0, 0.2, 16000.0, 1630.0, 500.0),
        (0.2, 0.2, 12000.0, 610.0, 150.0),
    ];
    let engraver: Rows = [
        (0.5, 0.2, 18000.0, 910.0, 300.0),
        (0.4, 0.2, 18000.0, 690.0, 230.0),
        (0.5, 0.2, 18000.0, 910.0, 300.0),
        (0.3, 0.2, 16000.0, 610.0, 200.0),
        (0.1, 0.2, 12000.0, 400.0, 100.0),
    ];
    // A drill only plunges; its pass depth is a peck: twice the diameter in wood, once in the rest.
    let drill_3: Rows = [
        (6.0, 0.4, 8000.0, 810.0, 810.0),
        (6.0, 0.4, 8000.0, 610.0, 610.0),
        (6.0, 0.4, 8000.0, 810.0, 810.0),
        (3.0, 0.4, 8000.0, 610.0, 610.0),
        (3.0, 0.4, 8000.0, 410.0, 410.0),
    ];
    let drill_6: Rows = [
        (12.0, 0.4, 8000.0, 1220.0, 1220.0),
        (12.0, 0.4, 8000.0, 1020.0, 1020.0),
        (12.0, 0.4, 8000.0, 1220.0, 1220.0),
        (6.0, 0.4, 8000.0, 810.0, 810.0),
        (6.0, 0.4, 8000.0, 410.0, 410.0),
    ];
    let cutting = |rows: Rows| -> Vec<Cutting> {
        MATERIALS
            .iter()
            .zip(rows)
            .map(|(m, (pass_depth, stepover, rpm, feed, plunge_feed))| Cutting {
                material: m.to_string(),
                machine: MACHINE.to_string(),
                pass_depth,
                stepover,
                rpm,
                feed,
                plunge_feed,
                ..Cutting::default()
            })
            .collect()
    };
    let mut lib = Library {
        version: VERSION,
        materials: MATERIALS.iter().map(|m| m.to_string()).collect(),
        machines: vec![MACHINE.to_string()],
        groups: Vec::new(),
    };
    let mut number = 0;
    let mut tool = |name: &str, g: Geometry, rows: Rows, notes: &str| {
        number += 1;
        LibTool {
            id: String::new(),
            name: name.to_string(),
            notes: notes.to_string(),
            cutting: cutting(rows),
            geometry: g,
            numbers: vec![Number { machine: MACHINE.to_string(), number }],
            units: None,
            ..LibTool::default()
        }
    };
    let em = |d: f64, fl: f64| Geometry { kind: ToolKind::EndMill, diameter: d, flutes: 2, flute_length: fl, ..Geometry::default() };
    let groups = vec![
        (
            "End Mills",
            vec![
                tool("1/8 in end mill", em(3.175, 12.7), end_mill_18, "2-flute upcut"),
                tool("1/4 in end mill", em(6.35, 25.4), end_mill_14, "2-flute upcut"),
                tool("6 mm end mill", em(6.0, 22.0), end_mill_6mm, "2-flute upcut"),
            ],
        ),
        (
            "Ball Nose",
            vec![
                tool(
                    "1/8 in ball nose",
                    Geometry { kind: ToolKind::BallNose, diameter: 3.175, flutes: 2, flute_length: 12.7, ..Geometry::default() },
                    ball_18,
                    "",
                ),
                tool(
                    "1/4 in ball nose",
                    Geometry { kind: ToolKind::BallNose, diameter: 6.35, flutes: 2, flute_length: 25.4, ..Geometry::default() },
                    ball_14,
                    "",
                ),
                tool(
                    "1/4 in bull nose r1",
                    Geometry { kind: ToolKind::BullNose, diameter: 6.35, corner_radius: 1.0, flutes: 2, flute_length: 19.0, ..Geometry::default() },
                    bull_14,
                    "corner radius 1 mm",
                ),
            ],
        ),
        (
            "Tapered Ball Nose",
            vec![tool(
                "1/16 in tapered ball nose",
                Geometry {
                    kind: ToolKind::TaperedBallNose,
                    diameter: 6.35,
                    angle_deg: 7.2,
                    tip_radius: 0.79375,
                    flutes: 2,
                    flute_length: 25.4,
                    ..Geometry::default()
                },
                tapered,
                "1/32 in tip radius, 3.6 degrees per side, 1/4 in shank",
            )],
        ),
        (
            "V-Bits",
            vec![
                tool(
                    "60 deg V-bit",
                    Geometry { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 60.0, flutes: 2, flute_length: 11.0, ..Geometry::default() },
                    v_bit,
                    "1/2 in",
                ),
                tool(
                    "90 deg V-bit",
                    Geometry { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 90.0, flutes: 2, flute_length: 6.35, ..Geometry::default() },
                    v_bit,
                    "1/2 in",
                ),
            ],
        ),
        (
            "Engraving",
            vec![tool(
                "30 deg engraver 0.2 mm tip",
                Geometry {
                    kind: ToolKind::VBit,
                    diameter: 3.175,
                    angle_deg: 30.0,
                    tip_diameter: 0.2,
                    flutes: 1,
                    flute_length: 5.5,
                    ..Geometry::default()
                },
                engraver,
                "",
            )],
        ),
        (
            "Drills",
            vec![
                tool(
                    "3 mm drill",
                    Geometry { kind: ToolKind::Drill, diameter: 3.0, angle_deg: 118.0, flutes: 2, flute_length: 30.0, ..Geometry::default() },
                    drill_3,
                    "",
                ),
                tool(
                    "6 mm drill",
                    Geometry { kind: ToolKind::Drill, diameter: 6.0, angle_deg: 118.0, flutes: 2, flute_length: 50.0, ..Geometry::default() },
                    drill_6,
                    "",
                ),
            ],
        ),
    ];
    for (name, tools) in groups {
        let mut g = Group { name: name.to_string(), tools: Vec::new() };
        for mut t in tools {
            t.id = lib.fresh_id(&t.name);
            g.tools.push(t);
            // Ids must be unique as tools are added.
            lib.groups.retain(|x| x.name != name);
            lib.groups.push(g.clone());
        }
    }
    // A diode laser, for Laser Profile: an xTool D1 Pro's 10 W module cutting 3 mm sheet. Starting
    // points well short of the maker's figures; a diode doesn't cut clear acrylic or metal.
    let laser_rows = [("Softwood", 300.0, 2), ("Hardwood", 200.0, 3), ("MDF", 240.0, 3)];
    let laser = LibTool {
        id: lib.fresh_id("xTool D1 Pro 10 W laser"),
        name: "xTool D1 Pro 10 W laser".into(),
        notes: "Kerf about 0.1 mm. Speeds for 3 mm sheet at full power: check on scrap. Diode lasers don't cut clear acrylic or metal".into(),
        geometry: Geometry { kind: ToolKind::Laser, diameter: 0.1, flutes: 1, ..Geometry::default() },
        cutting: laser_rows
            .iter()
            .map(|&(m, feed, passes)| Cutting {
                material: m.into(),
                machine: MACHINE.into(),
                feed,
                power_pct: 100.0,
                passes,
                air_assist: true,
                ..Cutting::default()
            })
            .collect(),
        numbers: vec![Number { machine: MACHINE.to_string(), number: 90 }],
        units: Some(crate::setup::JobUnits::Mm),
        ..LibTool::default()
    };
    lib.groups.push(Group { name: "Lasers".into(), tools: vec![laser] });
    lib
}

/// Where the design keeps a copy of its tool database (`{"library": name, "database": …}`):
/// written by the plugin when one is loaded or edited, read by toolpaths, the panel and the
/// exporter, none of which may read the database's file in every run.
pub const DESIGN_KEY: &str = "org.carvepath.tools";

/// The metadata value of the design's copy of database `name`.
pub fn copy_value(name: &str, lib: &Library) -> serde_json::Value {
    let tools: serde_json::Value = serde_json::from_str(&lib.to_text()).unwrap_or(serde_json::Value::Null);
    serde_json::json!({ "library": name, "database": tools })
}

/// Database `name` from the design's metadata, when the design keeps a copy of it.
pub fn copy_in(metadata: &serde_json::Value, name: &str) -> Option<Library> {
    let v = metadata.get(DESIGN_KEY)?;
    (v["library"].as_str() == Some(name)).then_some(())?;
    Library::parse(&v["database"].to_string()).ok()
}

/// The design's own tool database: its copy of the one its setup names.
pub fn design_library(metadata: &serde_json::Value, setup: &crate::setup::Setup) -> Option<Library> {
    copy_in(metadata, setup.library.as_deref()?)
}

/// The job's material and machine: the setup's (spelled as the database spells them), else the
/// database's first.
pub fn job_context(lib: &Library, setup: &crate::setup::Setup) -> (String, String) {
    let pick = |chosen: &Option<String>, names: &[String]| match chosen {
        Some(c) => names.iter().find(|n| n.eq_ignore_ascii_case(c)).cloned().unwrap_or_else(|| c.clone()),
        None => names.first().cloned().unwrap_or_default(),
    };
    (pick(&setup.material_name, &lib.materials), pick(&setup.machine_name, &lib.machines))
}

/// The library entry a saved tool came from: by its stable id; for tools saved before ids were
/// kept, by its name together with its number (names may be shared), then by name. (Never by
/// number alone: another cutter may have taken it.)
pub fn entry_for<'a>(tool: &Tool, lib: &'a Library) -> Option<&'a LibTool> {
    if let Some(id) = &tool.library_id {
        return lib.tools().map(|(_, t)| t).find(|t| &t.id == id);
    }
    let named = |t: &&LibTool| tool.library_name.as_ref().is_some_and(|n| t.name.eq_ignore_ascii_case(n));
    let numbered = |t: &&LibTool| tool.number.is_some_and(|n| t.numbers.iter().any(|x| x.number == n));
    let tools = || lib.tools().map(|(_, t)| t);
    tools().find(|t| named(t) && numbered(t)).or_else(|| tools().find(named))
}

/// A V-carve's or an inlay's Tool Database clearing tool as the job cuts it now: its entry's
/// shape, its number on the job's machine, and that machine's and the job material's speed, feeds
/// and (with `automatic` stepdown) pass depth, all from one cutting row. A tool not numbered on
/// this machine loses its number (loaded by hand rather than changing to another machine's
/// cutter). Refused when its entry is no longer a flat end mill, or (saved with an id) is gone
/// from the database, so no stale number is sent. A tool saved without an id and not found is left
/// alone. The caller replans the clearing for a changed diameter.
pub fn clear_tool_for_job(tool: &mut Tool, lib: &Library, setup: &crate::setup::Setup, automatic: bool) -> Result<(), crate::Error> {
    let (material, machine) = job_context(lib, setup);
    let saved = match (tool.number, &tool.library_name) {
        (Some(n), Some(name)) => format!("T{n} - {name}"),
        (None, Some(name)) => name.clone(),
        (Some(n), None) => format!("T{n}"),
        (None, None) => "its clearing end mill".into(),
    };
    let Some(lt) = entry_for(tool, lib) else {
        if tool.library_id.is_some() {
            return crate::err(format!(
                "its clearing tool {saved} is no longer in the Tool Database: edit the toolpath and pick its clearing tool again"
            ));
        }
        return Ok(());
    };
    let g = &lt.geometry;
    if g.kind != ToolKind::EndMill {
        return crate::err(format!(
            "its clearing tool {saved} is now a {:?} ({}) in the Tool Database; the clearing tool must be a flat end mill: edit the toolpath and pick one",
            g.kind, lt.name
        ));
    }
    if !(g.diameter > 0.0) {
        return crate::err(format!("its clearing tool {} has no diameter in the Tool Database", lt.name));
    }
    let c = lt.cutting_for(&material, &machine);
    tool.kind = g.kind;
    tool.diameter = g.diameter;
    tool.flutes = g.flutes;
    tool.flute_length = g.flute_length;
    tool.number = lt.number_on(&machine);
    tool.library_name = Some(lt.name.clone());
    tool.rpm = c.rpm;
    tool.feed = c.feed;
    tool.plunge_feed = c.plunge_feed;
    if automatic && c.pass_depth > 0.0 {
        tool.pass_depth = c.pass_depth;
    }
    tool.material = Some(material);
    Ok(())
}

/// `tool` with the feeds and speed of the job's material, when it came from the Tool Database
/// for another material: a toolpath made for MDF, exported for a job in hardwood, takes the
/// hardwood feeds. A tool whose feeds are already the job material's keeps its own (an edit made
/// in the toolpath's form stays). Returns whether it changed.
pub fn feeds_for_job(tool: &mut Tool, lib: &Library, setup: &crate::setup::Setup) -> bool {
    let (material, machine) = job_context(lib, setup);
    let Some(made_for) = tool.material.as_deref() else { return false };
    if material.is_empty() || made_for.eq_ignore_ascii_case(&material) {
        return false;
    }
    let key = tool.library_name.clone().or_else(|| tool.number.map(|n| format!("T{n}")));
    let Some(lt) = key.and_then(|k| lib.find(&k, &machine)) else { return false };
    let c = lt.cutting_for(&material, &machine);
    tool.feed = c.feed;
    tool.plunge_feed = c.plunge_feed;
    tool.rpm = c.rpm;
    if tool.kind == ToolKind::Laser {
        tool.power_pct = c.power_pct;
    }
    tool.material = Some(material);
    true
}
