//! Offline full-band NC producer for the independent swept-ball checker.
use carvepath_engine::ops::{RadiusGrid, RotaryReliefParams, Tool, ToolKind, rotary_relief_program};
use carvepath_engine::setup::{Dialect, JobSetup, MachineSetup, Setup, Units, WrapAxis, ZZero};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        return Err("usage: rotary_relief_witness GRID.json x|y mm|inch OUT.nc".into());
    }
    let grid: RadiusGrid = serde_json::from_slice(&std::fs::read(&args[1])?)?;
    let axis = match args[2].as_str() {
        "x" => WrapAxis::X,
        "y" => WrapAxis::Y,
        _ => return Err("mount must be x or y".into()),
    };
    let units = match args[3].as_str() {
        "mm" => Units::Mm,
        "inch" => Units::Inch,
        _ => return Err("output units must be mm or inch".into()),
    };
    let tool = Tool { kind: ToolKind::BallNose, diameter: 3.0, feed: 600.0, plunge_feed: 200.0, ..Tool::default() };
    let params = RotaryReliefParams { tool, grid_file: args[1].clone(), stock_allowance_mm: 0.2, grid };
    let job = JobSetup {
        width: if axis == WrapAxis::X { 80.0 } else { 40.0 * std::f64::consts::PI },
        height: if axis == WrapAxis::X { 40.0 * std::f64::consts::PI } else { 80.0 },
        thickness: 20.0,
        z_zero: ZZero::Axis,
        ..JobSetup::default()
    };
    let machine =
        MachineSetup { dialect: Dialect::Masso, wrap_diameter: Some(40.0), wrap_axis: axis, units, return_home: false, ..MachineSetup::default() };
    let code = rotary_relief_program(&params, "full-band witness", &Setup { job: Some(job), machine: Some(machine), ..Setup::default() })?;
    std::fs::write(&args[4], code)?;
    Ok(())
}
