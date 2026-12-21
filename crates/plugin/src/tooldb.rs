//! The tool library: its file in the granted "library" folder, tool lookup for toolpath forms,
//! and the Tool Database panel.

use crate::craft::plugin::types::{PluginError, Value as UiValue};
use crate::craft::plugin::{files, folders, forms, ui};
use crate::panel::{datum as d, next_rev, row_key, store, stored};
use crate::toolfind;
use carvepath_engine::library::{self, Cutting, Geometry, Group, LibTool, Library, Number};
use carvepath_engine::ops::{Tool, ToolKind};
use carvepath_engine::setup;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The folder grant the library file lives in.
pub const GRANT: &str = "library";
const PANEL: &str = "tool-database";
/// Per-user: the tool being edited in the Tool Database panel.
const SELECTED_KEY: &str = "selected-tool";

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    crate::bad(field, reason)
}

// ------------------------------------------------------------------ file ----

/// The tool database made first, and the one a design uses until one is loaded for it.
pub const DEFAULT_LIBRARY: &str = "carvepath-tools";
/// Per-user: the tool database loaded last, for designs with none of their own yet.
const LAST_KEY: &str = "last-library";
/// Per-user: the tool databases opened or made so far. The library folder can't be
/// listed, so this is what the Tool Database dialog's hint names.
const KNOWN_KEY: &str = "known-libraries";

/// A tool database's file in the library folder.
fn file_name(name: &str) -> String {
    format!("{name}.json")
}

/// A database name as typed: its file's name in the library folder, without `.json`.
pub fn library_name(typed: &str) -> Result<String, PluginError> {
    let t = typed.trim();
    let n = t.strip_suffix(".json").or_else(|| t.strip_suffix(".JSON")).unwrap_or(t).trim();
    let plain = n.chars().all(|c| c.is_alphanumeric() || " -_.()".contains(c));
    if n.is_empty() || n.chars().count() > 64 || !plain || n.starts_with('.') {
        return Err(bad("name", "a tool database's name is letters, numbers, spaces and - _ . ( ), up to 64 characters"));
    }
    Ok(n.to_string())
}

/// The design's tool database: its own, else the one loaded last, else the default.
pub fn current(st: &setup::Setup) -> String {
    st.library.clone().or_else(|| stored(LAST_KEY)).unwrap_or_else(|| DEFAULT_LIBRARY.into())
}

/// A tool database in the granted folder; None when there is no such file. Any other failure is
/// an error, never an empty library: the next change would write that over the person's tools.
fn on_file(name: &str) -> Result<Option<Library>, PluginError> {
    let file = file_name(name);
    match files::read_file(GRANT, &file) {
        Ok(bytes) => {
            let text =
                String::from_utf8(bytes).map_err(|_| bad("library", format!("{file} isn't UTF-8 text, so it can't be read; fix or move it")))?;
            Library::parse(&text).map(Some).map_err(|e| bad("library", format!("{file}: {e}")))
        }
        // The host's answer for a file that isn't there.
        Err(PluginError::InvalidInput(f)) if f.field == "path" => Ok(None),
        Err(PluginError::PermissionDenied(e)) => {
            Err(bad("library", format!("the tool library folder isn't granted ({e}); reinstall Carvepath and approve the \"library\" folder")))
        }
        Err(e) => Err(e),
    }
}

/// A tool database by name: its file, or the starter set for the default before it is made.
fn read_named(name: &str) -> Result<Library, PluginError> {
    match on_file(name)? {
        Some(lib) => Ok(lib),
        None if name == DEFAULT_LIBRARY => Ok(library::starter()),
        None => Err(bad(
            "library",
            format!("there's no tool database {name} ({}) in the tool library folder: load another with Setup › Tool Database", file_name(name)),
        )),
    }
}

/// The design's tool database, from its file: for the Tool Database commands. The design's copy
/// is brought up to date from it.
pub fn read() -> Result<Library, PluginError> {
    let name = current(&crate::read_setup()?);
    let lib = read_named(&name)?;
    keep_in_design(&name, &lib)?;
    Ok(lib)
}

/// Where the design keeps a copy of its tool database: written when one is loaded or edited, read
/// by everything else (toolpaths, the panel's refresh, the exporter). A run another plugin started
/// (`plugin.run`) reaches no folder, and a refused read ends the whole run, so only the Tool
/// Database commands read the file; an edit made outside Carvepath shows once the database is
/// opened again.
pub use carvepath_engine::library::{DESIGN_KEY, copy_in, copy_value};

fn design_copy(name: &str) -> Result<Option<Library>, PluginError> {
    Ok(copy_in(&crate::doc()?["metadata"], name))
}

/// The most a design's copy of its tool database may take, as JSON.
const DESIGN_COPY_LIMIT: usize = 64 * 1024;

/// Keep `lib` (database `name`) as the design's copy, unless it already is (no needless edit).
fn keep_in_design(name: &str, lib: &Library) -> Result<(), PluginError> {
    if crate::in_preview() || design_copy(name)?.is_some_and(|have| have.to_text() == lib.to_text()) {
        return Ok(());
    }
    let copy = copy_value(name, lib);
    // SolidCraft keeps at most 64 KiB under one metadata key, and refuses more with a message
    // that doesn't say what to do.
    let size = copy.to_string().len();
    if size > DESIGN_COPY_LIMIT {
        return Err(bad(
            "library",
            format!(
                "{name} has {} tools ({} KB), more than a design can keep a copy of ({} KB): split it into smaller tool databases",
                lib.tools().count(),
                size / 1024,
                DESIGN_COPY_LIMIT / 1024
            ),
        ));
    }
    let mut m = serde_json::Map::new();
    m.insert(DESIGN_KEY.into(), copy);
    crate::set_metadata(m)
}

/// Database `name` for a run: the design's copy; without one (a design from before Carvepath kept
/// copies), its file, which then becomes the copy.
fn for_runs_named(name: &str) -> Result<Library, PluginError> {
    if let Some(lib) = design_copy(name)? {
        return Ok(lib);
    }
    let lib = read_named(name)?;
    keep_in_design(name, &lib)?;
    Ok(lib)
}

fn write_named(name: &str, lib: &Library) -> Result<(), PluginError> {
    lib.check().map_err(|e| bad("library", e))?;
    files::write_file(GRANT, &file_name(name), lib.to_text().as_bytes())
}

/// Save the design's tool database.
pub fn write(lib: &Library) -> Result<(), PluginError> {
    let st = crate::read_setup()?;
    write_named(&current(&st), lib)?;
    keep_in_design(&current(&st), lib)?;
    remember_for_forms(lib, &st)
}

/// Per-user: the tools as the toolpath forms need them (for the current material and machine).
/// The forms' dialog hook can read this, but not the library file.
const FORMS_KEY: &str = "tools-for-forms";

pub fn remember_for_forms(lib: &Library, st: &setup::Setup) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    let pinned = pins(&current(st));
    let mut tools: Vec<Value> = Vec::new();
    let mut size = 0;
    for (_, t) in lib.tools() {
        let mut v = json!({ "id": t.id, "name": t.name, "tool": t.tool_for(&material, &machine) });
        if pinned.contains(&t.id) {
            v["pinned"] = json!(true);
        }
        size += v.to_string().len();
        // Per-user storage holds 64 KiB in all: keep well under it.
        if size > 48_000 {
            break;
        }
        tools.push(v);
    }
    store(FORMS_KEY, &json!({ "library": current(st), "material": material, "machine": machine, "tools": tools }))
}

fn remembered() -> Option<Value> {
    stored(FORMS_KEY)
}

/// The job's material and machine: the design's, else the library's first.
pub fn context(lib: &Library, s: &setup::Setup) -> (String, String) {
    library::job_context(lib, s)
}

/// The materials of the design's database, from its copy (what Job Setup's Material picks from).
pub fn design_materials(st: &setup::Setup) -> Option<(String, Vec<String>)> {
    let name = st.library.clone()?;
    let lib = design_copy(&name).ok().flatten()?;
    Some((name, lib.materials))
}

fn selected() -> Option<String> {
    stored(SELECTED_KEY)
}

fn set_selected(id: &str) -> Result<(), PluginError> {
    store(SELECTED_KEY, &id)
}

// ------------------------------------------------------- toolpath forms ----

/// The library tool a toolpath form names ("tool"), with the job's cutting data.
pub fn lookup(p: &Value) -> Result<Option<Tool>, PluginError> {
    lookup_field(p, "tool")
}

/// The library tool a toolpath form's `field` names (None: the form names none, or "none").
pub fn lookup_field(p: &Value, field: &str) -> Result<Option<Tool>, PluginError> {
    let Some(key) = crate::form::text(p, field).filter(|k| *k != NO_TOOL) else { return Ok(None) };
    // A dialog's live preview runs without folder grants, and a refused read ends the run: so ask
    // first, and use the per-user copy of the tools in a preview.
    if crate::in_preview() {
        let tools = remembered_tools();
        return match find_remembered(&tools, key) {
            Some((_, _, t)) => Ok(Some(t.clone())),
            None => Err(bad(field, format!("no tool '{key}' in the Tool Database"))),
        };
    }
    let lib = for_runs_named(&current(&crate::read_setup()?))?;
    let (material, machine) = context(&lib, &crate::read_setup()?);
    let t = lib.find(key, &machine).ok_or_else(|| {
        let names: Vec<&str> = lib.tools().map(|(_, t)| t.name.as_str()).collect();
        bad(field, format!("no tool '{key}' in the library (it has: {})", names.join(", ")))
    })?;
    Ok(Some(t.tool_for(&material, &machine)))
}

/// The per-user copy of the tools: (id, name, tool with the cutting data for the job).
fn remembered_tools() -> Vec<(String, String, Tool)> {
    remembered()
        .and_then(|mem| {
            mem["tools"].as_array().map(|a| {
                a.iter()
                    .filter_map(|v| {
                        Some((
                            v["id"].as_str()?.to_string(),
                            v["name"].as_str()?.to_string(),
                            serde_json::from_value::<Tool>(v["tool"].clone()).ok()?,
                        ))
                    })
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// The ids of the pinned tools in the per-user copy.
fn remembered_pins() -> Vec<String> {
    remembered()
        .and_then(|mem| {
            mem["tools"]
                .as_array()
                .map(|a| a.iter().filter(|v| v["pinned"] == json!(true)).filter_map(|v| v["id"].as_str().map(String::from)).collect())
        })
        .unwrap_or_default()
}

/// A tool by id, name or number (`T7`, `7`).
fn find_remembered<'a>(tools: &'a [(String, String, Tool)], key: &str) -> Option<&'a (String, String, Tool)> {
    let key = key.trim();
    tools.iter().find(|(id, name, _)| id == key || name.eq_ignore_ascii_case(key)).or_else(|| {
        let n = key.trim_start_matches(['T', 't', '#']).parse::<u32>().ok()?;
        tools.iter().find(|(_, _, t)| t.number == Some(n))
    })
}

/// The most choices SolidCraft takes from a hook for one field (`"x-solidcraft-choices": "hook"`,
/// SolidCraft 0.61.0+): a longer list is ignored whole, and the form loses its tool's defaults.
const MAX_CHOICES: usize = 256;

/// The longest title SolidCraft shows for a choice; a longer one is ignored with its whole list.
const MAX_TITLE: usize = 256;

/// A Tool dropdown choice: the tool number sent, titled with the tool's name.
fn tool_choice(number: u32, name: &str) -> Value {
    let flat: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut title = format!("T{number} - {}", flat.trim());
    if title.chars().count() > MAX_TITLE {
        title = title.chars().take(MAX_TITLE - 1).collect::<String>() + "…";
    }
    json!({ "const": format!("T{number}"), "title": title })
}

/// A pinned tool's Tool dropdown choice: starred, so the pinned tools at the top stand out.
fn pinned_choice(number: u32, name: &str) -> Value {
    let mut c = tool_choice(number, name);
    let title: String = c["title"].as_str().unwrap_or_default().chars().take(MAX_TITLE - 2).collect();
    c["title"] = json!(format!("★ {title}"));
    c
}

/// The Tool choice that names no Tool Database tool: the form's own sizes, speeds and feeds are
/// used as they are. Offered last and never the default; another plugin running a toolpath form
/// passes it, so the form's hook doesn't pick a library tool over the sizes it gives.
pub const NO_TOOL: &str = "none";

/// Dialog defaults for a toolpath form: the named library tool's sizes, speeds and feeds in the
/// form's units (only fields the form has), and a hint saying which tool matched.
pub fn form_defaults(entry: &str, values: &Value, units: setup::JobUnits, out: &mut Value) {
    let has = |f: &str| crate::units_table::PROPS.iter().any(|(e, fs)| *e == entry && fs.contains(&f));
    if !has("tool") {
        return;
    }
    let Some(mem) = remembered() else { return };
    let machine = mem["machine"].as_str().unwrap_or_default().to_string();
    let tools = remembered_tools();
    let find = |key: &str| find_remembered(&tools, key);
    // The library's tools by number, for the hint (kept short).
    let mut listing = String::new();
    for (_, name, t) in &tools {
        let item = match t.number {
            Some(n) => format!("T{n} {name}"),
            None => name.clone(),
        };
        if listing.len() + item.len() > 360 {
            listing.push_str(", …");
            break;
        }
        if !listing.is_empty() {
            listing.push_str(", ");
        }
        listing.push_str(&item);
    }
    // A Tool dropdown of the numbered tools this toolpath can use, each titled with its name.
    let mut chosen: Option<String> = None;
    if let Some(kinds) = crate::form::tools_for(entry) {
        // Pinned tools first (in number order), then the rest; a number twice is offered once.
        let pinned = remembered_pins();
        let mut numbered: Vec<(u32, &str, bool)> = tools
            .iter()
            .filter(|(_, _, t)| kinds.contains(&t.kind))
            .filter_map(|(id, name, t)| Some((t.number?, name.as_str(), pinned.contains(id))))
            .collect();
        numbered.sort_by_key(|(n, _, p)| (*n, !*p));
        numbered.dedup_by_key(|(n, _, _)| *n);
        numbered.sort_by_key(|(n, _, p)| (!*p, *n));
        numbered.truncate(MAX_CHOICES - 1);
        let none = json!({ "const": NO_TOOL, "title": "None: use the settings below" });
        if numbered.is_empty() {
            out["tool"]["choices"] = json!([none]);
            out["tool"]["hint"] = json!(format!(
                "No tool on {machine} in the Tool Database can cut this: add one there and give it a tool number, or set the tool below"
            ));
            return;
        }
        let offered: Vec<String> = numbered.iter().map(|(n, _, _)| format!("T{n}")).collect();
        // The tool picked in the Tool Database panel, when this toolpath can use it.
        let picked = selected().and_then(|id| tools.iter().find(|(tid, _, _)| *tid == id)).and_then(|(_, _, t)| t.number).map(|n| format!("T{n}"));
        let default = picked.filter(|t| offered.contains(t)).unwrap_or_else(|| offered[0].clone());
        let mut choices: Vec<Value> = numbered.iter().map(|(n, name, p)| if *p { pinned_choice(*n, name) } else { tool_choice(*n, name) }).collect();
        choices.push(none);
        out["tool"]["default"] = json!(default);
        out["tool"]["choices"] = json!(choices);
        chosen = Some(default);
    }
    // The form's tool: as set, else the default just chosen.
    let given = values.get("tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    if given == Some(NO_TOOL) {
        out["tool"]["hint"] = json!(format!("No Tool Database tool: the settings below are used as they are. On {machine}: {listing}"));
        return;
    }
    let named = given.map(String::from).or(chosen);
    let Some(named) = named else {
        out["tool"]["hint"] = json!(format!("Type a tool number or name. On {machine}: {listing}"));
        return;
    };
    let Some((_, tname, tool)) = find(&named).cloned() else {
        out["tool"]["hint"] = json!(format!("No tool '{named}' in the Tool Database. On {machine}: {listing}"));
        return;
    };
    let k = units.mm();
    let len = |v: f64| json!((v / k * 10000.0).round() / 10000.0);
    let feed = |v: f64| json!((v / k * 1000.0).round() / 1000.0);
    let mut set = |f: &str, v: Value| {
        if has(f) {
            out[f] = json!({ "default": v });
        }
    };
    set("tool_diameter", len(tool.diameter));
    if tool.kind == ToolKind::VBit {
        set("bit_angle_deg", json!(tool.angle_deg));
        set("tip_diameter", len(tool.tip_diameter));
    }
    set("pass_depth", len(tool.pass_depth));
    set("stepover", json!(tool.stepover));
    set("feed", feed(tool.feed));
    set("plunge_feed", feed(tool.plunge_feed));
    set("rpm", json!(tool.rpm));
    if tool.kind == ToolKind::Laser {
        set("power", json!(tool.power_pct));
        set("passes", json!(tool.laser_passes()));
        set("air_assist", json!(tool.air_assist));
    }
    let kind = carvepath_engine::job::kind_word(tool.kind);
    if crate::units_table::TOOL_TYPES.iter().any(|(e, ks)| *e == entry && ks.contains(&kind)) {
        out["tool_type"] = json!({ "default": kind });
    }
    // The chosen tool as the Tool Database lists it: "T2 - 1/4 in end mill".
    out["tool"]["hint"] = json!(match tool.number {
        Some(n) => format!("T{n} - {tname}"),
        None => tname.clone(),
    });
}

/// Dialog defaults for a V-carve's or an inlay's Clearing tool: a dropdown of the Tool Database's
/// numbered end mills (the smallest first), then None; the chosen one's diameter shown in the
/// diameter field and named in the hint. An inlay defaults to the smallest end mill; a V-carve to
/// None, so a new or older V-carve cuts as it did before (the diameter field, 0: V-bit only).
pub fn clear_tool_defaults(entry: &str, values: &Value, units: setup::JobUnits, out: &mut Value) {
    let has = |f: &str| crate::units_table::PROPS.iter().any(|(e, fs)| *e == entry && fs.contains(&f));
    if !has("clear_tool") {
        return;
    }
    let none = json!({ "const": NO_TOOL, "title": "None: the clearing tool diameter below" });
    let tools = remembered_tools();
    let mut mills: Vec<(u32, &str, &Tool)> = tools
        .iter()
        .filter(|(_, _, t)| t.kind == ToolKind::EndMill && t.diameter > 0.0)
        .filter_map(|(_, n, t)| Some((t.number?, n.as_str(), t)))
        .collect();
    mills.sort_by(|a, b| a.2.diameter.total_cmp(&b.2.diameter).then(a.0.cmp(&b.0)));
    mills.dedup_by_key(|m| m.0);
    mills.truncate(MAX_CHOICES - 1);
    if mills.is_empty() {
        out["clear_tool"] = json!({ "default": NO_TOOL, "choices": [none],
            "hint": "No numbered end mill in the Tool Database: the diameter below is used, and loaded by hand at a pause" });
        return;
    }
    let mut choices: Vec<Value> = mills.iter().map(|(n, name, _)| tool_choice(*n, name)).collect();
    choices.push(none);
    let default = if entry == "v-carve" { NO_TOOL.to_string() } else { format!("T{}", mills[0].0) };
    out["clear_tool"] = json!({ "default": default, "choices": choices });
    let given = values.get("clear_tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&default);
    if given == NO_TOOL {
        out["clear_tool"]["hint"] = json!("No Tool Database tool: the clearing tool diameter below, loaded by hand at a pause");
        return;
    }
    match find_remembered(&tools, given) {
        Some((_, name, t)) if t.kind == ToolKind::EndMill => {
            let k = units.mm();
            out["flat_tool_diameter"] = json!({ "default": (t.diameter / k * 10000.0).round() / 10000.0 });
            out["clear_tool"]["hint"] = json!(match t.number {
                Some(n) => format!("T{n} - {name}, {} mm: its number, feeds and pass depth are used", t.diameter),
                None => name.clone(),
            });
        }
        Some((_, name, _)) => out["clear_tool"]["hint"] = json!(format!("{name} isn't a flat end mill: pick an end mill")),
        None => out["clear_tool"]["hint"] = json!(format!("No tool '{given}' in the Tool Database")),
    }
}

// ------------------------------------------------------------------ panel ----

#[derive(Deserialize)]
struct DeclJson {
    ui_version: u32,
    panels: Vec<PanelJson>,
}
#[derive(Deserialize)]
struct PanelJson {
    id: String,
    title: String,
    zones: Vec<String>,
    layout: LayoutJson,
}
#[derive(Deserialize)]
struct LayoutJson {
    root: u32,
    nodes: Vec<NodeJson>,
}
#[derive(Deserialize)]
struct NodeJson {
    widget: Value,
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}
fn opt(v: &Value, k: &str) -> Option<String> {
    v[k].as_str().map(String::from)
}

fn widget(w: &Value) -> ui::Widget {
    let (kind, body) = w.as_object().and_then(|o| o.iter().next()).map(|(k, v)| (k.as_str(), v)).unwrap_or(("text", &Value::Null));
    match kind {
        "group" => ui::Widget::Group(body.as_array().map(|a| a.iter().filter_map(|n| n.as_u64().map(|n| n as u32)).collect()).unwrap_or_default()),
        "toolbar" => ui::Widget::Toolbar(
            body.as_array()
                .map(|a| a.iter().map(|b| ui::ButtonSpec { label: s(b, "label"), icon: opt(b, "icon"), entry: s(b, "entry") }).collect())
                .unwrap_or_default(),
        ),
        "form" => ui::Widget::Form(ui::FormSpec {
            bind: s(body, "bind"),
            fields: body["fields"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|f| ui::Field {
                            key: s(f, "key"),
                            label: s(f, "label"),
                            kind: match f["kind"].as_str() {
                                Some("number") => ui::FieldKind::Number,
                                Some("length") => ui::FieldKind::Length,
                                Some("angle") => ui::FieldKind::Angle,
                                Some("toggle") => ui::FieldKind::Toggle,
                                Some("choice") => ui::FieldKind::Choice,
                                _ => ui::FieldKind::Text,
                            },
                            choices: f["choices"]
                                .as_array()
                                .map(|c| c.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                                .unwrap_or_default(),
                            on_change: opt(f, "on_change"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }),
        "tabs" => ui::Widget::Tabs(
            body.as_array()
                .map(|a| a.iter().map(|t| ui::Tab { label: s(t, "label"), child: t["child"].as_u64().unwrap_or(0) as u32 }).collect())
                .unwrap_or_default(),
        ),
        "split" => ui::Widget::Split(ui::SplitSpec {
            vertical: body["vertical"].as_bool().unwrap_or(true),
            first: body["first"].as_u64().unwrap_or(0) as u32,
            second: body["second"].as_u64().unwrap_or(0) as u32,
        }),
        "table" => ui::Widget::Table(ui::TableSpec {
            bind: s(body, "bind"),
            row_id: s(body, "row_id"),
            columns: body["columns"]
                .as_array()
                .map(|a| a.iter().map(|c| ui::Column { key: s(c, "key"), label: s(c, "label"), unit: opt(c, "unit") }).collect())
                .unwrap_or_default(),
            select: match body["select"].as_str() {
                Some("multi") => ui::SelectionMode::Multi,
                Some("none") => ui::SelectionMode::None,
                _ => ui::SelectionMode::Single,
            },
            on_select: opt(body, "on_select"),
            on_edit: opt(body, "on_edit"),
        }),
        _ => ui::Widget::Text(body.as_str().unwrap_or_default().to_string()),
    }
}

/// The panel declarations: the same file the manifest's runtime.ui is made from.
pub fn declarations() -> ui::Declarations {
    let d: DeclJson =
        serde_json::from_str(include_str!("../../../packaging/plugin/ui.json")).unwrap_or(DeclJson { ui_version: 1, panels: Vec::new() });
    ui::Declarations {
        ui_version: d.ui_version,
        panels: d
            .panels
            .into_iter()
            .map(|p| ui::PanelSpec {
                id: p.id,
                title: p.title,
                zones: p
                    .zones
                    .iter()
                    .map(|z| match z.as_str() {
                        "left" => ui::DockZone::Left,
                        "bottom" => ui::DockZone::Bottom,
                        _ => ui::DockZone::Right,
                    })
                    .collect(),
                layout: ui::Layout {
                    root: p.layout.root,
                    nodes: p.layout.nodes.into_iter().map(|n| ui::Node { widget: widget(&n.widget) }).collect(),
                },
            })
            .collect(),
        workspaces: Vec::new(),
    }
}

const KINDS: [(ToolKind, &str); 8] = [
    (ToolKind::EndMill, "End mill"),
    (ToolKind::BallNose, "Ball nose"),
    (ToolKind::BullNose, "Bull nose"),
    (ToolKind::TaperedBallNose, "Tapered ball nose"),
    (ToolKind::VBit, "V-bit"),
    (ToolKind::Drill, "Drill"),
    (ToolKind::ThreadMill, "Thread mill"),
    (ToolKind::Laser, "Laser"),
];

fn kind_label(k: ToolKind) -> &'static str {
    KINDS.iter().find(|(x, _)| *x == k).map_or("End mill", |(_, l)| l)
}

/// Per-user: the groups folded in the panel's list.
const FOLDED_KEY: &str = "folded-groups";
/// Per-user: a counter that changes every redraw (see `panel::next_rev`).
const REV_KEY: &str = "panel-rev";
/// Delete moves a tool here first; deleting it from here removes it for good.
const DELETED: &str = "Deleted tools";

fn folded() -> Vec<String> {
    stored(FOLDED_KEY).unwrap_or_default()
}

fn set_folded(v: &[String]) -> Result<(), PluginError> {
    store(FOLDED_KEY, &v)
}

/// Per-user: the text in the panel's Find box.
const FIND_KEY: &str = "panel-find";

fn find_text() -> String {
    stored(FIND_KEY).unwrap_or_default()
}

/// Per-user: the panel's filters, as typed and picked.
const FILTER_KEY: &str = "panel-filter";
/// The Type filter's choice that lets every type through.
const ANY_TYPE: &str = "Any type";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct FilterState {
    /// Any type, or a type as the Edit Tool dialog names it.
    kind: String,
    maker: String,
    diameter: String,
    pinned: bool,
}

fn filter_state() -> FilterState {
    stored(FILTER_KEY).unwrap_or_default()
}

/// Per-user: the pinned tools, by tool id, for each tool database.
const PINS_KEY: &str = "pinned-tools";
/// The list's first group: the pinned tools.
const PINNED: &str = "★ Pinned";

fn all_pins() -> std::collections::BTreeMap<String, Vec<String>> {
    stored(PINS_KEY).unwrap_or_default()
}

/// The pinned tools of database `name`.
fn pins(name: &str) -> Vec<String> {
    all_pins().remove(name).unwrap_or_default()
}

fn set_pins(name: &str, ids: Vec<String>) -> Result<(), PluginError> {
    let mut all = all_pins();
    if ids.is_empty() {
        all.remove(name);
    } else {
        all.insert(name.to_string(), ids);
    }
    store(PINS_KEY, &all)
}

/// The tool a list row names: tool rows, and pinned rows (`pin:<id>`).
fn tool_key(row: &str) -> &str {
    let k = row_key(row);
    k.strip_prefix("pin:").unwrap_or(k)
}

/// The job's units (mm without a Job Setup): a plain number in the Diameter filter is in them.
fn job_units(st: &setup::Setup) -> setup::JobUnits {
    st.job.map_or(setup::JobUnits::Mm, |j| j.units)
}

/// What the panel lists: the Find box's words and the filters, read once per redraw.
struct Shown {
    words: Vec<toolfind::Word>,
    filters: toolfind::Filters,
    pins: Vec<String>,
    /// Why a filter was set aside (a diameter that can't be read).
    problem: Option<String>,
}

impl Shown {
    fn now(st: &setup::Setup, lib_name: &str) -> Shown {
        let f = filter_state();
        let (sizes, problem) = match toolfind::sizes(&f.diameter, job_units(st)) {
            Ok(s) => (s, None),
            Err(e) => (None, Some(e)),
        };
        let kind = KINDS.iter().find(|(_, l)| l.eq_ignore_ascii_case(f.kind.trim())).map(|(k, _)| *k);
        Shown {
            words: toolfind::words(&find_text()),
            filters: toolfind::Filters { kind, maker: f.maker, sizes, pinned_only: f.pinned },
            pins: pins(lib_name),
            problem,
        }
    }
    /// Whether the list is narrowed: groups then open, and hold only what matches.
    fn narrowed(&self) -> bool {
        !self.words.is_empty() || self.filters.any()
    }
    fn pinned(&self, t: &LibTool) -> bool {
        self.pins.contains(&t.id)
    }
    fn lets_through(&self, group: &str, t: &LibTool, machine: &str) -> bool {
        self.filters.pass(t, self.pinned(t))
            && (self.words.is_empty()
                || toolfind::matches(&self.words, &toolfind::Hay::new(t, group, kind_label(t.geometry.kind), machine), t, machine))
    }
    /// The tools shown, by id, in list order (deleted tools last, as they are listed).
    fn ids(&self, lib: &Library, machine: &str) -> Vec<String> {
        lib.tools().filter(|(g, t)| self.lets_through(&g.name, t, machine)).map(|(_, t)| t.id.clone()).collect()
    }
}

/// The tool being edited: the remembered one while it is in the library, else the first tool.
fn picked(lib: &Library) -> Option<String> {
    selected().filter(|id| lib.tools().any(|(_, t)| &t.id == id)).or_else(|| lib.tools().next().map(|(_, t)| t.id.clone()))
}

/// Drop groups left empty.
fn prune(lib: &mut Library) {
    lib.groups.retain(|g| !g.tools.is_empty());
}

/// Redraw the panel from the library: the tool list and the tool being edited.
///
/// The app keeps the list's row highlight itself and a plugin can't move it, so after New tool or
/// Delete it would mark the wrong tool. Row ids therefore carry a counter that changes on every
/// redraw: the highlight never outlives a redraw, and the tool being edited is marked » instead.
fn refresh(lib: &Library, st: &setup::Setup, sel: Option<&str>) -> Result<usize, PluginError> {
    let (material, machine) = context(lib, st);
    let rev = next_rev(REV_KEY);
    let folded = folded();
    let find = find_text();
    let f = filter_state();
    let shown = Shown::now(st, &current(st));
    let narrowed = shown.narrowed();
    let mut data = vec![
        d("/context/material".into(), UiValue::Text(material.clone())),
        d("/context/machine".into(), UiValue::Text(machine.clone())),
        d("/find/text".into(), UiValue::Text(find.clone())),
        d("/filter/type".into(), UiValue::Text(if f.kind.trim().is_empty() { ANY_TYPE.into() } else { f.kind.clone() })),
        d("/filter/maker".into(), UiValue::Text(f.maker.clone())),
        d("/filter/diameter".into(), UiValue::Text(f.diameter.clone())),
        d("/filter/pinned".into(), UiValue::Flag(f.pinned)),
    ];
    let picked_tool = sel.and_then(|id| lib.tools().find(|(_, t)| t.id == id)).map(|(_, t)| t);
    data.push(d(
        "/picked/name".into(),
        UiValue::Text(picked_tool.map_or(String::new(), |t| match t.number_on(&machine) {
            Some(n) => format!("T{n} {}", t.name),
            None => t.name.clone(),
        })),
    ));
    data.push(d("/picked/pinned".into(), UiValue::Flag(picked_tool.is_some_and(|t| shown.pinned(t)))));
    let mut i = 0;
    let mut count = 0;
    let total = lib.tools().filter(|(g, _)| g.name != DELETED).count();
    let row = |i: usize, k: &str| format!("/tools/{i}/{k}");
    let rows = |data: &mut Vec<_>, i: &mut usize, label: &str, key: String, tools: &[&LibTool], shut: bool, prefix: &str| {
        data.push(d(row(*i, "id"), UiValue::Text(format!("group:{key}#{rev}"))));
        data.push(d(row(*i, "name"), UiValue::Text(if shut { format!("+ {label} ({})", tools.len()) } else { format!("− {label}") })));
        data.push(d(row(*i, "indent"), UiValue::Integer(0)));
        // Rows are reused from one redraw to the next: a group row clears what a tool row left.
        data.push(d(row(*i, "diameter"), UiValue::Text(String::new())));
        *i += 1;
        if shut {
            return;
        }
        for t in tools {
            let mark = if Some(t.id.as_str()) == sel { "» " } else { "" };
            // The tool number leads the name: the table's columns share its width equally.
            let number = t.number_on(&machine).map(|n| format!("T{n}  ")).unwrap_or_default();
            let star = if prefix.is_empty() && shown.pinned(t) { "★ " } else { "" };
            data.push(d(row(*i, "id"), UiValue::Text(format!("{prefix}{}#{rev}", t.id))));
            data.push(d(row(*i, "name"), UiValue::Text(format!("{mark}{number}{star}{}", t.name))));
            data.push(d(row(*i, "indent"), UiValue::Integer(1)));
            data.push(d(row(*i, "diameter"), UiValue::Text(size_text(t.geometry.diameter, t.units()))));
            *i += 1;
        }
    };
    // The pinned tools first, in the order they were pinned (none in Deleted tools).
    let pinned: Vec<&LibTool> = shown
        .pins
        .iter()
        .filter_map(|id| lib.tools().find(|(g, t)| t.id == *id && g.name != DELETED))
        .filter(|(g, t)| shown.lets_through(&g.name, t, &machine))
        .map(|(_, t)| t)
        .collect();
    if !pinned.is_empty() && !shown.filters.pinned_only {
        let shut = !narrowed && folded.iter().any(|f| f == PINNED);
        rows(&mut data, &mut i, PINNED, PINNED.into(), &pinned, shut, "pin:");
    }
    for g in &lib.groups {
        // While finding or filtering: only the matching tools, in every group, unfolded.
        let tools: Vec<&LibTool> = g.tools.iter().filter(|t| shown.lets_through(&g.name, t, &machine)).collect();
        if g.name != DELETED {
            count += tools.len();
        }
        if tools.is_empty() && narrowed {
            continue;
        }
        let shut = !narrowed && folded.iter().any(|f| f == &g.name);
        let all: Vec<&LibTool> = if shut { g.tools.iter().collect() } else { tools };
        rows(&mut data, &mut i, &g.name, g.name.clone(), &all, shut, "");
    }
    let status = match (&shown.problem, narrowed) {
        (Some(p), _) => p.clone(),
        (None, true) if count == 0 => format!("No tools match, of {total}: change Find or the filters"),
        (None, true) => format!("{count} of {total} tools"),
        (None, false) => format!("{total} tools"),
    };
    data.push(d("/filter/status".into(), UiValue::Text(status)));
    // Clearing first blanks the whole panel for a moment, so only clear when the list got shorter
    // (rows left over from a longer list would otherwise stay).
    const ROWS_KEY: &str = "panel-rows";
    if i < stored::<usize>(ROWS_KEY).unwrap_or(usize::MAX) {
        ui::clear_data(PANEL)?;
    }
    store(ROWS_KEY, &i)?;
    ui::set_data(PANEL, &data)?;
    Ok(count)
}

/// A length (or a feed, per minute) in mm as shown in `u`: inches to 4 places (feeds to 1), mm to 3
/// (feeds to whole mm).
fn shown(mm: f64, u: setup::JobUnits, feed: bool) -> f64 {
    let v = mm / u.mm();
    let k = match (u, feed) {
        (setup::JobUnits::In, false) => 10_000.0,
        (setup::JobUnits::In, true) => 10.0,
        (setup::JobUnits::Mm, false) => 1000.0,
        (setup::JobUnits::Mm, true) => 1.0,
    };
    (v * k).round() / k
}

/// A typed amount: a decimal (0.25, 0,25) or a fraction (1/4, 1 1/4), optionally followed by a
/// unit (mm, in, inch, "). Returns the number and the unit it was given in, if any.
pub fn parse_amount(text: &str) -> Option<(f64, Option<setup::JobUnits>)> {
    let t = text.trim().to_lowercase().replace(',', ".");
    let (num, unit) = if let Some(n) = t.strip_suffix("mm") {
        (n, Some(setup::JobUnits::Mm))
    } else if let Some(n) =
        t.strip_suffix("inches").or_else(|| t.strip_suffix("inch")).or_else(|| t.strip_suffix("in")).or_else(|| t.strip_suffix('"'))
    {
        (n, Some(setup::JobUnits::In))
    } else {
        (t.as_str(), None)
    };
    let mut total = 0.0;
    let mut any = false;
    for part in num.split_whitespace() {
        let v = match part.split_once('/') {
            Some((a, b)) => {
                let (a, b) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
                if b == 0.0 {
                    return None;
                }
                a / b
            }
            None => part.parse::<f64>().ok()?,
        };
        total += v;
        any = true;
    }
    (any && total.is_finite()).then_some((total, unit))
}

/// A diameter for the tool list: "0.250 in" or "6.000 mm".
fn size_text(mm: f64, u: setup::JobUnits) -> String {
    match u {
        setup::JobUnits::In => format!("{:.3} in", mm / 25.4),
        setup::JobUnits::Mm => format!("{mm:.3} mm"),
    }
}

fn units_label(u: setup::JobUnits) -> &'static str {
    match u {
        setup::JobUnits::In => "Inches",
        setup::JobUnits::Mm => "Millimetres",
    }
}

/// Show the Tool Database panel with the design's tool database (scripts; the ribbon's Tool
/// Database is `load`). The default database is written the first time, from the starter set.
pub fn open() -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "opens the Tool Database panel" }));
    }
    let st = crate::read_setup()?;
    let name = current(&st);
    let lib = read_named(&name)?;
    if on_file(&name)?.is_none() {
        write_named(&name, &lib)?;
    }
    show(&lib, &st, &name)
}

/// Fill in the panel from `lib` and show it.
fn show(lib: &Library, st: &setup::Setup, name: &str) -> Result<Value, PluginError> {
    remember_for_forms(lib, st)?;
    let sel = picked(lib);
    if let Some(s) = &sel {
        set_selected(s)?;
    }
    refresh(lib, st, sel.as_deref())?;
    ui::show_panel(PANEL, true)?;
    Ok(json!({ "library": name, "file": file_name(name), "tools": lib.tools().count(), "materials": lib.materials, "machines": lib.machines }))
}

/// The Tool Database dialog's entry (Setup › Tool Database).
pub const LOAD_FORM: &str = "tool-library";

/// The Tool Database dialog's folder field: a folder the user picks (Browse…), read for this run only.
const IMPORT_GRANT: &str = "folder";
/// The largest tool database file an import reads. The starter set is about 20 KB.
const IMPORT_LIMIT: u64 = 8 << 20;

/// Read `<name>.json` from the folder picked in the Tool Database dialog.
fn read_import(name: &str) -> Result<Library, PluginError> {
    let file = file_name(name);
    let refused = |e: PluginError| match e {
        PluginError::PermissionDenied(_) | PluginError::InvalidInput(_) => {
            bad("folder", "Carvepath can't read that folder: pick it with Browse… (a script can only import from a folder approved for the plugin)")
        }
        e => e,
    };
    // The file as spelled in the folder, matching case-insensitively.
    let found = folders::resolve(IMPORT_GRANT, &file).map_err(refused)?;
    let path = found.ok_or_else(|| bad("name", format!("the folder has no {file}")))?;
    let size = folders::size(IMPORT_GRANT, &path).map_err(refused)?.ok_or_else(|| bad("name", format!("{path} isn't a file")))?;
    if size > IMPORT_LIMIT {
        return Err(bad("name", format!("{path} is {size} bytes, too big for a tool database")));
    }
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < size {
        let chunk = folders::read(IMPORT_GRANT, &path, bytes.len() as u64, 1 << 20).map_err(refused)?;
        if chunk.is_empty() {
            break;
        }
        bytes.extend(chunk);
    }
    let text = String::from_utf8(bytes).map_err(|_| bad("name", format!("{path} isn't UTF-8 text")))?;
    Library::parse(&text).map_err(|e| bad("name", format!("{path} isn't a Carvepath tool database: {e}")))
}

/// Setup › Tool Database: load a tool database for this design and show it in the panel: open one
/// in the tool library folder, make a new one there from the starter set, or import one from a
/// folder picked in the dialog by copying it into the tool library folder.
pub fn load(p: &Value) -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "loads a tool database for this design: Apply loads it" }));
    }
    let mut st = crate::read_setup()?;
    let action = crate::form::text(p, "action").unwrap_or("open");
    let typed = crate::form::text(p, "name");
    let (name, lib, note) = match action {
        "open" => {
            let name = library_name(typed.map_or_else(|| current(&st), String::from).as_str())?;
            let lib = read_named(&name)?;
            if on_file(&name)?.is_none() {
                write_named(&name, &lib)?;
            }
            (name.clone(), lib, format!("opened {name}"))
        }
        "new" => {
            let name = library_name(typed.ok_or_else(|| bad("name", "name the new tool database"))?)?;
            if on_file(&name)?.is_some() {
                return Err(bad("name", format!("the tool library folder already has {name}: open it, or give the new one another name")));
            }
            let lib = library::starter();
            write_named(&name, &lib)?;
            (name.clone(), lib, format!("made {name} from the starter set"))
        }
        "import" => {
            let name = library_name(typed.ok_or_else(|| bad("name", "name the database to import: its file in the folder, without .json"))?)?;
            if crate::form::text(p, IMPORT_GRANT).is_none() {
                return Err(bad("folder", "pick the folder that holds the database with Browse…"));
            }
            let lib = read_import(&name)?;
            match on_file(&name)? {
                Some(have) if have.to_text() == lib.to_text() => {}
                Some(_) => {
                    return Err(bad(
                        "name",
                        format!("the tool library folder already has a different {name}: rename one of the two files, then import or open it"),
                    ));
                }
                None => write_named(&name, &lib)?,
            }
            (name.clone(), lib, format!("imported {name} into the tool library folder"))
        }
        other => return Err(bad("action", format!("unknown action {other}: open, new or import"))),
    };
    st.library = Some(name.clone());
    crate::write_setup(&st)?;
    keep_in_design(&name, &lib)?;
    store(LAST_KEY, &name)?;
    // The databases loaded before, less any whose file has gone, for the dialog's hint.
    let mut known: Vec<String> = stored(KNOWN_KEY).unwrap_or_default();
    known.retain(|k| *k != name && matches!(on_file(k), Ok(Some(_))));
    known.push(name.clone());
    known.sort_by_key(|k| k.to_lowercase());
    store(KNOWN_KEY, &known)?;
    let mut out = show(&lib, &st, &name)?;
    out["note"] = json!(note);
    Ok(out)
}

/// The Tool Database dialog's hook: the design's database by default, and which ones there are.
pub fn load_hook(st: &setup::Setup, values: &Value) -> Value {
    let known: Vec<String> = stored(KNOWN_KEY).unwrap_or_default();
    let last: Option<String> = stored(LAST_KEY);
    load_fields(st, values, &known, last)
}

/// `load_hook`, given the databases loaded before and the last of them.
fn load_fields(st: &setup::Setup, values: &Value, known: &[String], last: Option<String>) -> Value {
    let mut o = json!({});
    let action = crate::form::text(values, "action").unwrap_or("open");
    let default = match action {
        "new" | "import" => String::new(),
        _ => st.library.clone().or(last).unwrap_or_else(|| DEFAULT_LIBRARY.into()),
    };
    o["name"] = json!({ "default": default });
    let uses = match &st.library {
        Some(n) => format!("This design uses {n}."),
        None => "This design has no tool database yet.".to_string(),
    };
    let listed = if known.is_empty() { String::new() } else { format!(" Loaded before: {}.", known.join(", ")) };
    o["name"]["hint"] = json!(match action {
        "import" => format!("{uses} The file is copied into the tool library folder under this name, and the design uses that copy."),
        _ => format!("{uses}{listed}"),
    });
    o
}

/// After another Carvepath command: show the design's tool database in the panel, or hide the
/// panel when none is loaded for the design. Never fails the command.
pub fn sync_panel_quietly() {
    let Ok(st) = crate::read_setup() else { return };
    let Some(name) = st.library.clone() else {
        let _ = ui::show_panel(PANEL, false);
        return;
    };
    if let Ok(lib) = for_runs_named(&name) {
        let _ = remember_for_forms(&lib, &st);
        let sel = picked(&lib);
        let _ = refresh(&lib, &st, sel.as_deref());
    }
}

/// The event a panel action passes as the entry's params.
fn event(p: &Value) -> (String, String, Option<String>, Option<Value>) {
    let kind = p["event"].as_str().unwrap_or_default().to_string();
    let path = p["path"].as_str().unwrap_or_default().to_string();
    let row = p["row"].as_str().map(String::from);
    // A typed value: {"number": 6.35}, {"text": "x"}, {"flag": true}, {"integer": 3} or "none".
    let value = p["value"].as_object().and_then(|o| o.values().next().cloned());
    (kind, path, row, value)
}

/// Clicks in the list and edits in the panel's fields.
pub fn on_change(p: &Value) -> Result<Value, PluginError> {
    let (kind, path, row, value) = event(p);
    let mut lib = read()?;
    let mut st = crate::read_setup()?;
    let mut sel = picked(&lib);
    match (kind.as_str(), path.as_str()) {
        ("select", _) => {
            if let Some(r) = row {
                let key = tool_key(&r);
                if let Some(g) = key.strip_prefix("group:") {
                    // A group row folds or unfolds the group.
                    let mut f = folded();
                    match f.iter().position(|x| x == g) {
                        Some(i) => {
                            f.remove(i);
                        }
                        None => f.push(g.to_string()),
                    }
                    set_folded(&f)?;
                } else if lib.tools().any(|(_, t)| t.id == key) {
                    set_selected(key)?;
                    sel = Some(key.to_string());
                }
            }
        }
        (_, "/find/text") | (_, "/filter/type") | (_, "/filter/maker") | (_, "/filter/diameter") | (_, "/filter/pinned") => {
            let text = value.as_ref().and_then(Value::as_str).unwrap_or_default().to_string();
            if path == "/find/text" {
                store(FIND_KEY, &text)?;
            } else {
                let mut f = filter_state();
                match path.as_str() {
                    "/filter/type" => f.kind = if text == ANY_TYPE { String::new() } else { text },
                    "/filter/maker" => f.maker = text,
                    "/filter/diameter" => f.diameter = text,
                    _ => f.pinned = value.as_ref().and_then(Value::as_bool).unwrap_or(false),
                }
                store(FILTER_KEY, &f)?;
            }
            // Narrowed to one tool: it becomes the tool Edit, Copy, Pin and the toolpath forms use,
            // so typing its number or name is enough to pick it.
            let shown = Shown::now(&st, &current(&st));
            let (_, machine) = context(&lib, &st);
            if shown.narrowed()
                && let [only] = shown.ids(&lib, &machine).as_slice()
                && lib.tools().any(|(g, t)| t.id == *only && g.name != DELETED)
            {
                set_selected(only)?;
                sel = Some(only.clone());
            }
        }
        (_, "/picked/pinned") => {
            if let Some(id) = sel.clone() {
                set_pinned(&lib, &st, &id, value.as_ref().and_then(Value::as_bool).unwrap_or(false))?;
            }
        }
        (_, "/context/material") | (_, "/context/machine") => {
            let v = value.as_ref().and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
            if path.ends_with("material") {
                st.material_name = (!v.is_empty()).then(|| v.clone());
                if !v.is_empty() && !lib.materials.iter().any(|m| m.eq_ignore_ascii_case(&v)) {
                    lib.materials.push(v);
                    write(&lib)?;
                }
            } else {
                st.machine_name = (!v.is_empty()).then(|| v.clone());
                if !v.is_empty() && !lib.machines.iter().any(|m| m.eq_ignore_ascii_case(&v)) {
                    lib.machines.push(v);
                    write(&lib)?;
                }
            }
            crate::write_setup(&st)?;
            remember_for_forms(&lib, &st)?;
        }
        _ => {}
    }
    let shown = refresh(&lib, &st, sel.as_deref())?;
    Ok(json!({ "editing": sel, "shown": shown }))
}

fn edit_field(lib: &mut Library, st: &setup::Setup, id: &str, field: &str, v: Value) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    // Numbers arrive as text from the panel (so typing is never interrupted), or as numbers.
    let amount = || v.as_f64().map(|n| (n, None)).or_else(|| v.as_str().and_then(parse_amount)).ok_or_else(|| bad(field, "must be a number"));
    let num = || amount().map(|(n, _)| n);
    let text = || v.as_str().map(|s| s.trim().to_string()).unwrap_or_default();
    if field == "group" {
        let name = text();
        if name.is_empty() {
            return Err(bad("group", "the group needs a name"));
        }
        let Some(t) = take(lib, id) else { return Ok(()) };
        match lib.groups.iter_mut().find(|g| g.name.eq_ignore_ascii_case(&name)) {
            Some(g) => g.tools.push(t),
            None => lib.groups.push(Group { name, tools: vec![t] }),
        }
        return Ok(());
    }
    let t = lib.find_mut(id).ok_or_else(|| bad("tool", "that tool is no longer in the library"))?;
    // Sizes and feeds are typed in the tool's own units; the library keeps mm.
    let k = t.units().mm();
    // A length in the tool's units, or in the unit typed after it (6mm, 1/4").
    let len = || amount().map(|(v, u)| v * u.map_or(k, |u| u.mm()));
    // Cutting data for this material and machine: edited in place, or added for them.
    let cut = |t: &mut LibTool| -> usize {
        let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        match t.cutting.iter().position(|c| eq(&c.material, &material) && eq(&c.machine, &machine)) {
            Some(i) => i,
            None => {
                let base = t.cutting_for(&material, &machine);
                t.cutting.push(Cutting { material: material.clone(), machine: machine.clone(), ..base });
                t.cutting.len() - 1
            }
        }
    };
    match field {
        "units" => t.units = Some(if text().eq_ignore_ascii_case("inches") { setup::JobUnits::In } else { setup::JobUnits::Mm }),
        "name" => t.name = text(),
        "notes" => t.notes = text(),
        "manufacturer" => t.manufacturer = text(),
        "part_number" => t.part_number = text(),
        "type" => {
            let l = text();
            t.geometry.kind =
                KINDS.iter().find(|(_, x)| x.eq_ignore_ascii_case(&l)).map(|(k, _)| *k).ok_or_else(|| bad("type", "unknown tool type"))?;
        }
        "diameter" => t.geometry.diameter = len()?,
        "angle" => t.geometry.angle_deg = num()?,
        "tip_diameter" => t.geometry.tip_diameter = len()?,
        "tip_radius" => t.geometry.tip_radius = len()?,
        "corner_radius" => t.geometry.corner_radius = len()?,
        "flutes" => t.geometry.flutes = num()?.round().max(1.0) as u32,
        "flute_length" => t.geometry.flute_length = len()?,
        "pass_depth" => {
            let i = cut(t);
            t.cutting[i].pass_depth = len()?;
        }
        "stepover" => {
            let i = cut(t);
            t.cutting[i].stepover = num()?;
        }
        "rpm" => {
            let i = cut(t);
            t.cutting[i].rpm = num()?;
        }
        "feed" => {
            let i = cut(t);
            t.cutting[i].feed = len()?;
        }
        "plunge_feed" => {
            let i = cut(t);
            t.cutting[i].plunge_feed = len()?;
        }
        "power" => {
            let i = cut(t);
            let v = num()?;
            if !(v > 0.0 && v <= 100.0) {
                return Err(bad("power", "must be above 0 and at most 100"));
            }
            t.cutting[i].power_pct = v;
        }
        "passes" => {
            let i = cut(t);
            t.cutting[i].passes = num()?.round().clamp(1.0, 100.0) as u32;
        }
        "air_assist" => {
            let i = cut(t);
            t.cutting[i].air_assist = v.as_bool().unwrap_or(false);
        }
        "number" => {
            let n = num()?.round();
            t.numbers.retain(|x| !x.machine.eq_ignore_ascii_case(&machine));
            if n >= 1.0 {
                t.numbers.push(Number { machine: machine.clone(), number: n as u32 });
            }
        }
        _ => {}
    }
    Ok(())
}

fn take(lib: &mut Library, id: &str) -> Option<LibTool> {
    for g in &mut lib.groups {
        if let Some(i) = g.tools.iter().position(|t| t.id == id) {
            return Some(g.tools.remove(i));
        }
    }
    None
}

// ------------------------------------------------------------ Edit Tool ----

/// The Edit Tool dialog's entry.
pub const EDIT_FORM: &str = "tool-settings";
/// Per-user: the tool the Edit Tool dialog is editing, as it was when the dialog opened. The
/// dialog's hook can't read the library file, so it fills the fields in from this; Apply saves
/// only the fields that differ from it.
const EDITING_KEY: &str = "editing-tool";

#[derive(Clone, Serialize, Deserialize)]
struct Editing {
    tool: LibTool,
    group: String,
    material: String,
    machine: String,
    /// Pinned (for this user, in this database) when the dialog opened.
    #[serde(default)]
    pinned: bool,
}

/// Whether an entry was run from a panel (a button or a double-click), where it may open a dialog.
/// A script can't: the app refuses the dialog and ends the run.
fn from_panel(p: &Value) -> bool {
    p.get("panel").is_some()
}

/// Make `id` the tool Edit Tool edits, and open the dialog on it when `show`.
fn open_editor(lib: &Library, st: &setup::Setup, id: &str, show: bool) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    let (g, t) = lib.tools().find(|(_, t)| t.id == id).ok_or_else(|| bad("tool", "that tool is no longer in the library"))?;
    let pinned = pins(&current(st)).contains(&t.id);
    store(EDITING_KEY, &Editing { tool: t.clone(), group: g.name.clone(), material, machine, pinned })?;
    if show {
        // Units set from the start: the hook fills the sizes in once the dialog opens, and in the
        // Units the dialog shows then. A default it sets later doesn't run the hook again, so an
        // inch tool opened on the form's mm default would show its sizes in mm.
        forms::open(EDIT_FORM, &json!({ "units": crate::form::word(t.units()) }).to_string())?;
    }
    Ok(())
}

/// Edit: the double-clicked tool, else the one picked in the list.
pub fn edit(p: &Value) -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "opens the picked tool's settings" }));
    }
    let lib = read()?;
    let st = crate::read_setup()?;
    let clicked = p["row"].as_str().map(|r| tool_key(r).to_string()).filter(|k| lib.tools().any(|(_, t)| &t.id == k));
    let id = clicked.or_else(|| picked(&lib)).ok_or_else(|| bad("tool", "the library has no tools yet: use New tool"))?;
    set_selected(&id)?;
    refresh(&lib, &st, Some(&id))?;
    open_editor(&lib, &st, &id, from_panel(p))?;
    if !from_panel(p) {
        return Ok(
            json!({ "editing": id, "note": format!("Edit Tool opens from the panel; from a script, run {EDIT_FORM} with the fields to change") }),
        );
    }
    Ok(json!({ "editing": id }))
}

/// The dialog's fields as it shows them for `e` with sizes and feeds in `u`.
fn editor_fields(e: &Editing, u: setup::JobUnits) -> Vec<(&'static str, Value)> {
    let t = &e.tool;
    let g = &t.geometry;
    let c = t.cutting_for(&e.material, &e.machine);
    let len = |mm: f64| json!(crate::form::length_text(mm, u));
    let feed = |mm: f64| json!(shown(mm, u, true));
    vec![
        ("name", json!(t.name)),
        ("type", json!(kind_label(g.kind))),
        ("group", json!(e.group)),
        ("number", json!(t.number_on(&e.machine).unwrap_or(0))),
        ("notes", json!(t.notes)),
        ("manufacturer", json!(t.manufacturer)),
        ("part_number", json!(t.part_number)),
        ("pinned", json!(e.pinned)),
        ("diameter", len(g.diameter)),
        ("angle", json!(g.angle_deg)),
        ("tip_diameter", len(g.tip_diameter)),
        ("tip_radius", len(g.tip_radius)),
        ("corner_radius", len(g.corner_radius)),
        ("flutes", json!(g.flutes)),
        ("flute_length", len(g.flute_length)),
        ("pass_depth", len(c.pass_depth)),
        ("stepover", json!(c.stepover)),
        ("rpm", json!(c.rpm)),
        ("feed", feed(c.feed)),
        ("plunge_feed", feed(c.plunge_feed)),
        ("power", json!(c.power_pct)),
        ("passes", json!(c.passes.max(1))),
        ("air_assist", json!(c.air_assist)),
    ]
}

/// The units the dialog shows sizes and feeds in: as picked, else the tool's own.
fn editor_units(values: &Value, e: &Editing) -> setup::JobUnits {
    crate::form::choice(values, "units", &crate::form::word(e.tool.units()), "mm, in").unwrap_or_else(|_| e.tool.units())
}

/// The Edit Tool dialog's hook: the tool's values in the units picked (so switching Units converts
/// every size still showing the tool's value), and its chip load as feed, speed and flutes change.
pub fn editor_hook(values: &Value) -> Value {
    let Some(e) = stored::<Editing>(EDITING_KEY) else { return json!({}) };
    let u = editor_units(values, &e);
    let mut o = json!({});
    for (k, v) in editor_fields(&e, u) {
        o[k] = json!({ "default": v });
    }
    o["units"] = json!({ "default": crate::form::word(e.tool.units()) });
    o["number"]["hint"] = json!(format!("On {} (0: none)", e.machine));
    o["pass_depth"]["hint"] = json!(format!("Cutting data for {} on {}", e.material, e.machine));
    if values.get("type").and_then(Value::as_str).unwrap_or(kind_label(e.tool.geometry.kind)) == kind_label(ToolKind::Laser) {
        o["diameter"]["hint"] = json!("For a laser, its kerf: the width the beam burns away");
        o["feed"]["hint"] = json!(format!("Laser speed for {} on {}", e.material, e.machine));
        return o;
    }
    let shown_now = |k: &str, d: f64| values.get(k).and_then(Value::as_f64).unwrap_or(d);
    let c = e.tool.cutting_for(&e.material, &e.machine);
    let feed = shown_now("feed", shown(c.feed, u, true));
    let rpm = shown_now("rpm", c.rpm);
    let flutes = shown_now("flutes", f64::from(e.tool.geometry.flutes));
    if feed > 0.0 && rpm > 0.0 && flutes >= 1.0 {
        let chip = feed / (rpm * flutes.round());
        let places = if u == setup::JobUnits::In { 10_000.0 } else { 1000.0 };
        o["feed"]["hint"] = json!(format!("Chip load {} {} per tooth", (chip * places).round() / places, crate::form::word(u)));
    }
    o
}

/// Whether a submitted value is the one the dialog showed.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64(), a.as_str(), b.as_str()) {
        (Some(x), Some(y), _, _) => (x - y).abs() < 1e-9,
        (_, _, Some(x), Some(y)) => x.trim() == y.trim(),
        // Toggles (Pinned, Air assist), and a value of another kind than shown.
        _ => a == b,
    }
}

/// Apply in the Edit Tool dialog: save the fields that differ from what it showed, so a size left
/// alone keeps its exact value even when shown rounded in other units.
pub fn apply_edit(p: &Value) -> Result<Value, PluginError> {
    // A tool's settings change the library, not the design, so there is nothing to preview. No
    // dialog has a Preview box (`x-solidcraft-preview: false`), but a script can still ask for a
    // preview, which runs without folder grants.
    if crate::in_preview() {
        return Ok(json!({ "note": "a tool's settings change the Tool Database, not the design: Apply saves them" }));
    }
    let e: Editing = stored(EDITING_KEY).ok_or_else(|| bad("tool", "open a tool with Edit in the Tool Database first"))?;
    let mut lib = read()?;
    let st = crate::read_setup()?;
    let id = e.tool.id.clone();
    if !lib.tools().any(|(_, t)| t.id == id) {
        return Err(bad("tool", format!("{} is no longer in the Tool Database", e.tool.name)));
    }
    let was = e.tool.units();
    let u = editor_units(p, &e);
    let mut changed: Vec<&str> = Vec::new();
    // Units first: the sizes typed after it are read in them.
    if u != was {
        edit_field(&mut lib, &st, &id, "units", json!(units_label(u)))?;
        changed.push("units");
    }
    for (k, v) in editor_fields(&e, u) {
        // A field the dialog hid (an angle on an end mill) isn't sent: it stays as it is.
        if let Some(new) = p.get(k).filter(|new| !same(new, &v)) {
            if k == "pinned" {
                // Kept per user, not in the database.
                set_pinned(&lib, &st, &id, new.as_bool().unwrap_or(false))?;
            } else {
                edit_field(&mut lib, &st, &id, k, new.clone())?;
            }
            changed.push(k);
        }
    }
    prune(&mut lib);
    let name = lib.tools().find(|(_, t)| t.id == id).map(|(_, t)| t.name.clone()).unwrap_or_default();
    if !changed.is_empty() {
        write(&lib)?;
    }
    set_selected(&id)?;
    refresh(&lib, &st, Some(&id))?;
    Ok(json!({ "tool": name, "changed": changed }))
}

/// The panel's buttons (also on the ribbon): New tool, Copy and Delete, on the tool being edited.
pub fn action(entry: &str, p: &Value) -> Result<Value, PluginError> {
    let mut lib = read()?;
    let st = crate::read_setup()?;
    let (material, machine) = context(&lib, &st);
    let mut sel = picked(&lib);
    let group_of = |lib: &Library, id: &Option<String>| -> Option<String> {
        let id = id.as_deref()?;
        lib.tools().find(|(_, t)| t.id == id).map(|(g, _)| g.name.clone())
    };
    // New tools and copies go in the edited tool's group, unless that is Deleted tools.
    let home = group_of(&lib, &sel)
        .filter(|g| g != DELETED)
        .or_else(|| lib.groups.iter().find(|g| g.name != DELETED).map(|g| g.name.clone()))
        .unwrap_or_else(|| "My tools".into());
    let next_number = |lib: &Library| lib.tools().filter_map(|(_, t)| t.number_on(&machine)).max().unwrap_or(0) + 1;
    let place = |lib: &mut Library, t: LibTool| match lib.groups.iter_mut().find(|g| g.name == home) {
        Some(g) => g.tools.push(t),
        None => lib.groups.insert(0, Group { name: home.clone(), tools: vec![t] }),
    };
    let note = match entry {
        "tool-new" => {
            let name = (1..).map(|k| format!("New tool {k}")).find(|n| lib.find(n, "").is_none()).unwrap_or_default();
            let number = next_number(&lib);
            let t = LibTool {
                id: lib.fresh_id(&name),
                name: name.clone(),
                geometry: Geometry::default(),
                cutting: vec![Cutting { material: material.clone(), machine: machine.clone(), ..Cutting::default() }],
                numbers: vec![Number { machine: machine.clone(), number }],
                ..LibTool::default()
            };
            sel = Some(t.id.clone());
            place(&mut lib, t);
            format!("added {name} (T{number}) to {home}")
        }
        "tool-copy" => {
            let id = sel.clone().ok_or_else(|| bad("tool", "the library has no tools to copy"))?;
            let t = lib.tools().find(|(_, t)| t.id == id).map(|(_, t)| t.clone()).ok_or_else(|| bad("tool", "no such tool"))?;
            let name = (1..)
                .map(|k| if k == 1 { format!("{} copy", t.name) } else { format!("{} copy {k}", t.name) })
                .find(|n| lib.find(n, "").is_none())
                .unwrap_or_default();
            let number = next_number(&lib);
            let copy = LibTool { id: lib.fresh_id(&name), name: name.clone(), numbers: vec![Number { machine: machine.clone(), number }], ..t };
            sel = Some(copy.id.clone());
            place(&mut lib, copy);
            format!("copied to {name} (T{number})")
        }
        "tool-delete" => {
            let id = sel.clone().ok_or_else(|| bad("tool", "the library has no tools to delete"))?;
            let order: Vec<String> = lib.tools().map(|(_, t)| t.id.clone()).collect();
            let at = order.iter().position(|x| *x == id).unwrap_or(0);
            let from = group_of(&lib, &sel).unwrap_or_default();
            let t = take(&mut lib, &id).ok_or_else(|| bad("tool", "no such tool"))?;
            // The tool now edited: the next in the list, else the one before.
            sel = order.get(at + 1).or_else(|| at.checked_sub(1).and_then(|i| order.get(i))).cloned();
            if from == DELETED {
                let name = current(&st);
                let mut ids = pins(&name);
                if ids.contains(&t.id) {
                    ids.retain(|x| *x != t.id);
                    set_pins(&name, ids)?;
                }
                format!("removed {} for good", t.name)
            } else {
                let name = t.name.clone();
                match lib.groups.iter_mut().find(|g| g.name == DELETED) {
                    Some(g) => g.tools.push(t),
                    None => lib.groups.push(Group { name: DELETED.into(), tools: vec![t] }),
                }
                format!("moved {name} to {DELETED}; delete it there to remove it for good")
            }
        }
        _ => return Err(PluginError::Unsupported(format!("unknown action {entry}"))),
    };
    prune(&mut lib);
    write(&lib)?;
    if let Some(s) = &sel {
        set_selected(s)?;
        // Show the edited tool: unfold its group.
        if let Some(g) = group_of(&lib, &sel) {
            let mut f = folded();
            f.retain(|x| *x != g);
            set_folded(&f)?;
        }
    }
    refresh(&lib, &st, sel.as_deref())?;
    ui::show_panel(PANEL, true)?;
    // From the panel, a new tool or a copy opens straight in Edit Tool.
    if let Some(s) = sel.as_deref().filter(|_| matches!(entry, "tool-new" | "tool-copy")) {
        open_editor(&lib, &st, s, from_panel(p))?;
    }
    Ok(json!({ "note": note }))
}

/// Pin or unpin a tool: pinned tools head the list and the toolpath forms' Tool dropdowns. Pins
/// are per user and per tool database, by tool id, so they last through edits, renumbering and
/// reopening, and a copy starts unpinned. Returns whether that changed anything.
fn set_pinned(lib: &Library, st: &setup::Setup, id: &str, on: bool) -> Result<bool, PluginError> {
    let (g, t) = lib.tools().find(|(_, t)| t.id == id).ok_or_else(|| bad("tool", "that tool is no longer in the library"))?;
    let name = current(st);
    let mut ids = pins(&name);
    if ids.iter().any(|x| x == id) == on {
        return Ok(false);
    }
    if on && g.name == DELETED {
        return Err(bad("pinned", format!("{} is in {DELETED}: move it to another group (Edit › Group) to pin it", t.name)));
    }
    if on {
        ids.push(id.to_string());
    } else {
        ids.retain(|x| x != id);
    }
    set_pins(&name, ids)?;
    remember_for_forms(lib, st)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_design_keeps_a_copy_of_its_database() {
        let lib = library::starter();
        let meta = json!({ DESIGN_KEY: copy_value("shop", &lib) });
        assert_eq!(copy_in(&meta, "shop").map(|l| l.to_text()), Some(lib.to_text()));
        // A copy of another database, or none, isn't the design's database.
        assert!(copy_in(&meta, "other").is_none());
        assert!(copy_in(&json!({}), "shop").is_none());
    }

    fn editing(name: &str, diameter: f64) -> Editing {
        let tool = LibTool { id: "t1".into(), name: name.into(), geometry: Geometry { diameter, ..Geometry::default() }, ..LibTool::default() };
        Editing { tool, group: "My tools".into(), material: "MDF".into(), machine: "My router".into(), pinned: false }
    }

    #[test]
    fn the_edit_dialog_fills_in_only_fields_its_form_declares() {
        // A hook reply naming a field the form doesn't have is ignored whole by the app.
        let manifest: Value = serde_json::from_str(include_str!("../../../packaging/plugin/plugin.json")).unwrap_or(Value::Null);
        let entry = manifest["runtime"]["entries"].as_array().and_then(|a| a.iter().find(|e| e["name"] == EDIT_FORM)).cloned().unwrap_or(Value::Null);
        let declared: Vec<&str> = entry["input_schema"]["properties"].as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
        assert!(!declared.is_empty(), "{EDIT_FORM} is in the manifest");
        let shown: Vec<&str> = editor_fields(&editing("1/4 in end mill", 6.35), setup::JobUnits::In).iter().map(|(k, _)| *k).collect();
        for k in &shown {
            assert!(declared.contains(k), "{k} is declared");
        }
        for k in &declared {
            assert!(*k == "units" || shown.contains(k), "{k} is filled in");
        }
    }

    #[test]
    fn the_edit_dialog_shows_sizes_in_the_units_picked() {
        let e = editing("1/4 in end mill", 6.35);
        let field = |u, k: &str| editor_fields(&e, u).into_iter().find(|(f, _)| *f == k).map(|(_, v)| v);
        assert_eq!(field(setup::JobUnits::In, "diameter"), Some(json!("1/4 in")));
        assert_eq!(field(setup::JobUnits::Mm, "diameter"), Some(json!("6.35 mm")));
        assert_eq!(field(setup::JobUnits::In, "type"), Some(json!("End mill")));
        assert_eq!(field(setup::JobUnits::In, "group"), Some(json!("My tools")));
    }

    #[test]
    fn a_tool_database_is_named_by_its_file() {
        assert_eq!(library_name(" shop tools.json ").ok().as_deref(), Some("shop tools"));
        assert_eq!(library_name("Router (2026)").ok().as_deref(), Some("Router (2026)"));
        for bad in ["", "  ", ".hidden", "../up", "a/b", "a\\b", &"x".repeat(65)] {
            assert!(library_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(file_name("shop tools"), "shop tools.json");
    }

    #[test]
    fn the_tool_database_dialog_fills_in_only_fields_its_form_declares() {
        let manifest: Value = serde_json::from_str(include_str!("../../../packaging/plugin/plugin.json")).unwrap_or(Value::Null);
        let entry = manifest["runtime"]["entries"].as_array().and_then(|a| a.iter().find(|e| e["name"] == LOAD_FORM)).cloned().unwrap_or(Value::Null);
        let declared: Vec<String> = entry["input_schema"]["properties"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
        assert!(!declared.is_empty(), "{LOAD_FORM} is in the manifest");
        for action in ["open", "new", "import"] {
            let out = load_fields(&setup::Setup::default(), &json!({ "action": action, "file": "shop.json" }), &[], None);
            for k in out.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
                assert!(declared.contains(&k), "{k} is declared");
            }
        }
        let open = load_fields(&setup::Setup { library: Some("shop".into()), ..setup::Setup::default() }, &json!({ "action": "open" }), &[], None);
        assert_eq!(open["name"]["default"], json!("shop"), "the design's own database");
    }

    #[test]
    fn the_no_tool_choice_names_no_library_tool() {
        // Answered before any host call: another plugin's run can't read the library file.
        assert!(matches!(lookup(&json!({ "tool": NO_TOOL })), Ok(None)));
        assert!(matches!(lookup(&json!({ "tool": format!(" {NO_TOOL} ") })), Ok(None)));
        assert!(matches!(lookup(&json!({})), Ok(None)));
    }

    #[test]
    fn the_tool_field_takes_its_choices_from_the_hook() {
        // SolidCraft refuses the annotation beside `oneOf` or `enum` at install.
        let manifest: Value = serde_json::from_str(include_str!("../../../packaging/plugin/plugin.json")).unwrap_or(Value::Null);
        let tool = &manifest["$defs"]["tool"];
        assert_eq!(tool["type"], json!("string"));
        assert_eq!(tool["x-solidcraft-choices"], json!("hook"));
        assert!(tool.get("oneOf").is_none() && tool.get("enum").is_none(), "the hook lists the choices");
        assert_eq!(manifest["min_host_version"], json!("0.62.0"), "titled hook choices need 0.61.0, no-dialog buttons 0.62.0");
    }

    #[test]
    fn a_tool_choice_sends_its_number_and_shows_its_name() {
        assert_eq!(tool_choice(2, "1/4 in end mill"), json!({ "const": "T2", "title": "T2 - 1/4 in end mill" }));
        // A title is one printable line of at most 256 characters, or SolidCraft drops the list.
        let odd = tool_choice(150, "  two\nlines\t ");
        assert_eq!(odd["title"], json!("T150 - two lines"));
        let long = tool_choice(7, &"é".repeat(400));
        let title = long["title"].as_str().unwrap_or_default();
        assert_eq!(title.chars().count(), MAX_TITLE);
        assert!(title.starts_with("T7 - é") && title.ends_with('…'));
        assert_eq!(long["const"], json!("T7"));
    }

    #[test]
    fn no_dialog_has_a_preview_and_panels_start_hidden() {
        let manifest: Value = serde_json::from_str(include_str!("../../../packaging/plugin/plugin.json")).unwrap_or(Value::Null);
        let entries = manifest["runtime"]["entries"].as_array().cloned().unwrap_or_default();
        assert!(!entries.is_empty());
        for entry in entries {
            assert_eq!(entry["input_schema"]["x-solidcraft-preview"], json!(false), "{}: no dialog has a Preview box", entry["name"]);
            // A dialog with section headings lets them fold.
            let props = entry["input_schema"]["properties"].as_object().cloned().unwrap_or_default();
            if props.values().any(|f| f.get("x-solidcraft-section").is_some()) {
                assert_eq!(entry["input_schema"]["x-solidcraft-sections"], json!("collapsible"), "{}: its sections fold", entry["name"]);
            }
        }
        for id in [PANEL, "toolpaths"] {
            let panel = manifest["runtime"]["ui"]["panels"].as_array().and_then(|a| a.iter().find(|p| p["id"] == id)).cloned().unwrap_or(Value::Null);
            assert_eq!(panel["initially_visible"], json!(false), "{id} stays out of the dock until its command shows it");
        }
    }

    #[test]
    fn a_value_left_as_shown_is_unchanged() {
        assert!(same(&json!("1/4 in"), &json!(" 1/4 in ")));
        assert!(same(&json!(18000), &json!(18000.0)));
        assert!(!same(&json!("0.25 in"), &json!("1/4 in")), "retyped: read again, to the same size");
        assert!(!same(&json!(2), &json!(3)));
        assert!(same(&json!(true), &json!(true)) && !same(&json!(true), &json!(false)), "toggles: Pinned, Air assist");
    }
}
