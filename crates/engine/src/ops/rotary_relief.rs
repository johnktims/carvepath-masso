//! Finish-only, cylindrical radius-grid path. MASSO Z words use the calibrated ball tip;
//! the spherical envelope, preview, and circumferential feed use the physical ball centre.
use super::{Out, Tool, ToolKind, spindle_on, startup};
use crate::setup::{Datum, Dialect, Post, Setup, Units, WrapAxis, ZZero};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

const SCHEMA: &str = "carvepath-rotary-radius-grid-v1";
const BALL: f64 = 1.5;
const MAX_POST_COORDINATE: f64 = 1_000_000.0;
const MAX_POST_INVERSE_FEED: f64 = 1_000_000.0;

fn posted_coordinate(mm: f64, scale: f64, clearance: bool) -> Result<String, String> {
    let units = mm / scale;
    if !units.is_finite() || units.abs() > MAX_POST_COORDINATE {
        return Err("rotary relief coordinate exceeds finite NC range".into());
    }
    let units = if clearance { (units * 1e8).ceil() / 1e8 } else { units };
    let posted = format!("{units:.8}");
    let parsed = posted.parse::<f64>().map_err(|_| "invalid rotary relief coordinate")?;
    if !parsed.is_finite() || (mm != 0.0 && parsed == 0.0) || (clearance && parsed * scale < mm) {
        return Err("rotary relief coordinate loses NC precision or clearance".into());
    }
    Ok(posted)
}

fn posted_inverse_feed(feed: f64, distance: f64) -> Result<String, String> {
    if !(feed.is_finite() && feed > 0.0 && distance.is_finite() && distance > 0.0) {
        return Err("invalid rotary relief inverse-time feed or distance".into());
    }
    let value = feed / distance;
    if !value.is_finite() || value <= 0.0 || value > MAX_POST_INVERSE_FEED {
        return Err("rotary relief inverse-time feed exceeds finite NC range".into());
    }
    let posted = format!("{value:.10}");
    if !posted.parse::<f64>().is_ok_and(|f| f.is_finite() && f > 0.0 && (f / value - 1.0).abs() <= 0.001) {
        return Err("rotary relief inverse-time feed loses NC precision".into());
    }
    Ok(posted)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadiusGrid {
    pub schema: String,
    pub units: String,
    pub axis_z_zero: String,
    pub axial_mm: Vec<f64>,
    pub angle_deg: Vec<f64>,
    pub radius_mm: Vec<Vec<f64>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotaryReliefParams {
    pub tool: Tool,
    pub grid_file: String,
    /// Declared radial stock over the target. This is a setup input, not a measurement.
    pub stock_allowance_mm: f64,
    pub grid: RadiusGrid,
}

impl RadiusGrid {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SCHEMA || self.units != "mm" || self.axis_z_zero != "center" {
            return Err("expected a v1 millimetre radius grid with cylinder-centre Z0".into());
        }
        if self.axial_mm.len() != 81 || self.angle_deg.len() != 361 || self.radius_mm.len() != 81 {
            return Err("radius grid must cover X0..80 at 1 mm and A0..360 at 1 degree".into());
        }
        for (i, x) in self.axial_mm.iter().enumerate() {
            if !x.is_finite() || (*x - i as f64).abs() > 1e-8 {
                return Err("invalid axial coordinates".into());
            }
        }
        for (i, a) in self.angle_deg.iter().enumerate() {
            if !a.is_finite() || (*a - i as f64).abs() > 1e-8 {
                return Err("invalid angular coordinates".into());
            }
        }
        for (i, row) in self.radius_mm.iter().enumerate() {
            if row.len() != 361
                || row.iter().any(|r| !r.is_finite() || *r < 18.0 || *r > 20.0 || (((20.0 - *r) * 1e9).round() - (20.0 - *r) * 1e9).abs() > 1e-4)
            {
                return Err(format!("invalid radius row {i}; the supported shallow grid needs finite radii from 18 to 20 mm at 1 nm precision"));
            }
            if (row[0] - row[360]).abs() > 1e-7 || ((row[1] - row[0]) - (row[360] - row[359])).abs() > 5e-4 {
                return Err(format!("radius row {i} is not periodic in value and slope"));
            }
            if row.windows(2).any(|pair| (pair[1] - pair[0]).abs() > 0.015)
                || (i > 0 && row.iter().zip(&self.radius_mm[i - 1]).any(|(a, b)| (a - b).abs() > 0.1))
            {
                return Err(format!("radius row {i} changes too sharply for this finish-only pass"));
            }
            if !(20..=60).contains(&i) && row.iter().any(|r| (r - 20.0).abs() > 1e-6) {
                return Err("outside the supported axial band the grid must have radius 20 mm".into());
            }
        }
        Ok(())
    }

    /// An exact 1 nm fixed-point snapshot, compressed so one SolidCraft metadata value stays
    /// below its 64 KiB limit. Only a validated grid is packed.
    pub fn packed(&self) -> serde_json::Value {
        let mut raw = Vec::with_capacity(81 * 361 * 4);
        for r in self.radius_mm.iter().flatten() {
            let nm = ((20.0 - *r) * 1e9).round() as i32;
            raw.extend_from_slice(&nm.to_le_bytes());
        }
        let zipped = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 9);
        serde_json::json!({"encoding":"zlib-i32-inset-nm-v1", "data":base64::engine::general_purpose::STANDARD.encode(zipped)})
    }

    pub fn unpacked(value: &serde_json::Value) -> Result<Self, String> {
        if value["encoding"] != "zlib-i32-inset-nm-v1" {
            return Err("unknown rotary grid snapshot encoding".into());
        }
        let data = value["data"].as_str().ok_or("missing rotary grid snapshot")?;
        let compressed = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
        let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&compressed, 81 * 361 * 4)
            .map_err(|e| format!("invalid compressed rotary grid: {e:?}"))?;
        if raw.len() != 81 * 361 * 4 {
            return Err("incomplete rotary grid snapshot".into());
        }
        let values: Vec<f64> = raw.as_chunks::<4>().0.iter().map(|b| 20.0 - i32::from_le_bytes(*b) as f64 / 1e9).collect();
        let radius_mm: Vec<Vec<f64>> = values.as_chunks::<361>().0.iter().map(|row| row.to_vec()).collect();
        let grid = Self {
            schema: SCHEMA.into(),
            units: "mm".into(),
            axis_z_zero: "center".into(),
            axial_mm: (0..=80).map(f64::from).collect(),
            angle_deg: (0..=360).map(f64::from).collect(),
            radius_mm,
        };
        grid.validate()?;
        Ok(grid)
    }

    fn radius(&self, x: f64, deg: f64) -> f64 {
        let x = x.clamp(0.0, 80.0);
        let a = deg.rem_euclid(360.0);
        let i = (x.floor() as usize).min(79);
        let j = (a.floor() as usize).min(359);
        let u = x - i as f64;
        let v = a - j as f64;
        let r0 = self.radius_mm[i][j] * (1.0 - v) + self.radius_mm[i][j + 1] * v;
        let r1 = self.radius_mm[i + 1][j] * (1.0 - v) + self.radius_mm[i + 1][j + 1] * v;
        r0 * (1.0 - u) + r1 * u
    }

    /// Upper bound on the spherical envelope. Samples are tightened by a 0.025 mm margin,
    /// which covers the interpolation and sampling error of the supported smooth grid.
    /// Call after `validate`; sampling a preview must not revalidate 29,241 cells per point.
    pub fn center(&self, x: f64, deg: f64) -> f64 {
        let mut high = 0.0_f64;
        for ix in -6..=6 {
            let dx = ix as f64 * 0.25;
            for ia in -20..=20 {
                let da = ia as f64 * 0.25;
                let r = self.radius(x + dx, deg + da);
                let s = r * da.to_radians().sin();
                let disc = BALL * BALL - dx * dx - s * s;
                if disc >= 0.0 {
                    high = high.max(r * da.to_radians().cos() + disc.sqrt());
                }
            }
        }
        high + 0.025
    }
}

pub fn rotary_relief_sample(p: &RotaryReliefParams, x: f64, deg: f64) -> Result<f64, String> {
    p.grid.validate()?;
    if !(20.0..=60.0).contains(&x) {
        return Err("outside supported finishing band".into());
    }
    Ok(p.grid.center(x, deg))
}

fn check(p: &RotaryReliefParams, setup: &Setup) -> Result<(crate::setup::MachineSetup, f64), String> {
    p.grid.validate()?;
    if !p.stock_allowance_mm.is_finite() || !(0.0..=0.2).contains(&p.stock_allowance_mm) {
        return Err("declare pre-roughed radial stock allowance from 0 to 0.2 mm".into());
    }
    p.tool.validate("rotary relief").map_err(|e| e.0)?;
    if p.tool.kind != ToolKind::BallNose
        || (p.tool.diameter - 3.0).abs() > 1e-8
        || !p.tool.rpm.is_finite()
        || p.tool.rpm < 1.0
        || !(1.0..=1_000_000.0).contains(&p.tool.rpm.round())
    {
        return Err("rotary relief requires one 3 mm ball nose with finite positive posted spindle speed".into());
    }
    let j = setup.job.ok_or("missing Job Setup")?;
    let m = setup.machine.ok_or("missing Machine Setup")?;
    j.check()?;
    m.check()?;
    let len = if m.wrap_axis == WrapAxis::X { j.width } else { j.height };
    if m.dialect != Dialect::Masso
        || m.wrap_diameter != Some(40.0)
        || j.z_zero != ZZero::Axis
        || j.datum != Datum::LowerLeft
        || j.use_offset
        || j.double_sided()
        || (len - 80.0).abs() > 1e-6
        || m.safe_z < 5.0
        || !m.safe_z.is_finite()
    {
        return Err("rotary relief needs MASSO, an 80 x 40 mm cylinder, axis Z0, lower-left datum, and at least 5 mm radial clearance".into());
    }
    Ok((m, 20.0 + m.safe_z))
}

/// Full 0.5 mm axial by 1 degree circumferential ring finish. Each ring crosses A0
/// continuously from 5 to 365 degrees; all indices occur after a Z clearance retract.
pub fn rotary_relief_program(p: &RotaryReliefParams, title: &str, setup: &Setup) -> Result<String, String> {
    let (m, clear) = check(p, setup)?;
    let scale = if m.units == Units::Inch { 25.4 } else { 1.0 };
    let clear_nc = posted_coordinate(clear, scale, true)?;
    let post = Post::from_setup(setup, m.safe_z);
    let mut out = Out { g: String::new(), syntax: &post.syntax, n: 0 };
    out.comment(title);
    out.comment("Rotary radius-grid finish; declared pre-roughed stock, tip Z, axis Z0");
    startup(&mut out, &post);
    out.line(&format!("G0 Z{clear_nc}"));
    spindle_on(&mut out, p.tool.rpm.round(), &post);
    out.line("G93");
    let along = if m.wrap_axis == WrapAxis::X { "X" } else { "Y" };
    for ix in 0..=80 {
        let x = 20.0 + ix as f64 * 0.5;
        out.line(&format!("G0 {along}{:.8} A-5.0000000000", x / scale));
        let mut z = p.grid.center(x, 5.0);
        let z_nc = posted_coordinate(z - BALL, scale, false)?;
        let f = posted_inverse_feed(p.tool.plunge_feed, clear - (z - BALL))?;
        out.line(&format!("G1 Z{z_nc} F{f}"));
        for a in 6..=365 {
            let next = p.grid.center(x, a as f64);
            // Use the larger tool-centre radius for conservative rotary travel time.
            let length = (z.max(next) * 1.0_f64.to_radians()).hypot(next - z);
            let f = posted_inverse_feed(p.tool.feed, length)?;
            let next_nc = posted_coordinate(next - BALL, scale, false)?;
            out.line(&format!("G1 {along}{:.8} A-{a:.10} Z{next_nc} F{f}", x / scale));
            z = next;
        }
        out.line(&format!("G0 Z{clear_nc}"));
    }
    out.line("M05");
    out.line("G94");
    out.line("M30");
    Ok(out.g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::{JobSetup, MachineSetup};

    fn fixture() -> (RotaryReliefParams, Setup) {
        let grid: RadiusGrid = serde_json::from_str(include_str!("../../../../tools/rotary_relief_grid.json")).unwrap();
        let tool = Tool { kind: ToolKind::BallNose, diameter: 3.0, feed: 600.0, plunge_feed: 200.0, ..Tool::default() };
        let params = RotaryReliefParams { tool, grid_file: "reference.json".into(), stock_allowance_mm: 0.2, grid };
        let job = JobSetup { width: 80.0, height: 40.0 * std::f64::consts::PI, thickness: 20.0, z_zero: ZZero::Axis, ..JobSetup::default() };
        let machine = MachineSetup { dialect: Dialect::Masso, wrap_diameter: Some(40.0), return_home: false, ..MachineSetup::default() };
        (params, Setup { job: Some(job), machine: Some(machine), ..Setup::default() })
    }

    #[test]
    fn full_finish_has_continuous_seam_and_retracted_indices() {
        let (p, s) = fixture();
        let code = rotary_relief_program(&p, "reference", &s).unwrap();
        assert_eq!(code.lines().filter(|l| l.starts_with("G0 X")).count(), 81);
        assert_eq!(code.lines().filter(|l| l.starts_with("G1 X")).count(), 81 * 360);
        assert!(code.contains("A-360 ") && code.contains("A-361 "));
        assert!(code.contains("G0 Z25.00000000\nG0 X20.50000000 A-5"));
    }

    #[test]
    fn malformed_source_and_unsafe_setup_refuse() {
        let (mut p, mut s) = fixture();
        p.grid.radius_mm[40][360] -= 0.1;
        assert!(rotary_relief_program(&p, "", &s).is_err());
        p.grid.radius_mm[40][360] += 0.1;
        let original_radius = p.grid.radius_mm[40][10];
        p.grid.radius_mm[40][10] = f64::NAN;
        assert!(rotary_relief_program(&p, "", &s).is_err());
        p.grid.radius_mm[40][10] = original_radius;
        p.stock_allowance_mm = 0.201;
        assert!(rotary_relief_program(&p, "", &s).is_err());
        p.stock_allowance_mm = 0.2;
        s.machine.as_mut().unwrap().safe_z = 4.0;
        assert!(rotary_relief_program(&p, "", &s).is_err());
        s.machine.as_mut().unwrap().safe_z = 5.0;
        s.job.as_mut().unwrap().datum = Datum::Center;
        assert!(rotary_relief_program(&p, "", &s).is_err());
        s.job.as_mut().unwrap().datum = Datum::LowerLeft;
        p.tool.diameter = 3.175;
        assert!(rotary_relief_program(&p, "", &s).is_err());
        p.tool.diameter = 3.0;
        p.tool.rpm = 1e300;
        assert!(rotary_relief_program(&p, "", &s).is_err());
        p.tool.rpm = 18_000.0;
        p.tool.feed = 1e12;
        assert!(rotary_relief_program(&p, "", &s).is_err());
    }

    #[test]
    fn posted_feed_and_clearance_limits_cover_both_axes_and_units() {
        assert_eq!(posted_inverse_feed(1e-10, 1.0).unwrap(), "0.0000000001");
        assert!(posted_inverse_feed(0.999e-10, 1.0).is_err());
        assert!(posted_inverse_feed(1.001e-10, 1.0).is_ok());
        assert!(posted_inverse_feed(1e-12, 1.0).is_err());
        let (mut p, mut s) = fixture();
        for axis in [WrapAxis::X, WrapAxis::Y] {
            for units in [Units::Mm, Units::Inch] {
                s.machine.as_mut().unwrap().wrap_axis = axis;
                s.machine.as_mut().unwrap().units = units;
                (s.job.as_mut().unwrap().width, s.job.as_mut().unwrap().height) =
                    if axis == WrapAxis::X { (80.0, 40.0 * std::f64::consts::PI) } else { (40.0 * std::f64::consts::PI, 80.0) };
                p.tool.feed = 1e-12;
                assert!(rotary_relief_program(&p, "", &s).is_err(), "cut feed {axis:?} {units:?}");
                p.tool.feed = 600.0;
                p.tool.plunge_feed = 1e-12;
                assert!(rotary_relief_program(&p, "", &s).is_err(), "plunge feed {axis:?} {units:?}");
                p.tool.plunge_feed = 200.0;
                s.machine.as_mut().unwrap().safe_z = 5.0000000001;
                let code = rotary_relief_program(&p, "", &s).unwrap();
                let first_z = code.lines().find(|line| line.starts_with("G0 Z")).unwrap()[4..].parse::<f64>().unwrap();
                assert!(first_z * if units == Units::Inch { 25.4 } else { 1.0 } >= 25.0000000001);
                s.machine.as_mut().unwrap().safe_z = 1e9;
                assert!(rotary_relief_program(&p, "", &s).is_err(), "excess clearance {axis:?} {units:?}");
                s.machine.as_mut().unwrap().safe_z = 5.0;
            }
        }
    }

    #[test]
    fn packed_snapshot_is_exact_and_fits_design_metadata() {
        let (p, setup) = fixture();
        let packed = p.grid.packed();
        assert!(packed.to_string().len() < 60_000);
        let restored = RadiusGrid::unpacked(&packed).unwrap();
        for (before, after) in p.grid.radius_mm.iter().flatten().zip(restored.radius_mm.iter().flatten()) {
            assert!((before - after).abs() < 1e-12);
        }
        let mut broken = packed;
        broken["data"] = serde_json::json!("AA");
        assert!(RadiusGrid::unpacked(&broken).is_err());
        let job = crate::job::Job {
            toolpaths: vec![crate::job::ToolpathDef {
                name: "Relief 1".into(),
                sketch: String::new(),
                profiles: vec![],
                follow: None,
                picked_from: None,
                curves: vec![],
                drawn: Some(false),
                form: None,
                start_depth: 0.0,
                kind: crate::job::Kind::RotaryRelief(p),
            }],
            ..Default::default()
        };
        let stored = job.metadata_value(&setup);
        assert!(stored.to_string().len() < 65_536);
        assert!(stored["toolpaths"]["rotary_relief_x"][0]["grid"]["data"].is_string());
        let mut metadata = serde_json::json!({});
        metadata[crate::job::METADATA_KEY] = stored;
        metadata[crate::setup::METADATA_KEY] = serde_json::json!(setup);
        let (read, _) = crate::job::Job::from_metadata(&metadata).unwrap();
        let crate::job::Kind::RotaryRelief(restored) = &read.toolpaths[0].kind else { panic!("lost relief kind") };
        let crate::job::Kind::RotaryRelief(original) = &job.toolpaths[0].kind else { panic!("lost original relief kind") };
        assert!((restored.grid.radius_mm[40][10] - original.grid.radius_mm[40][10]).abs() < 1e-12);
    }

    #[test]
    fn sampled_preview_tracks_posted_ball_centres_on_both_mounts() {
        use crate::wrap_preview::{Cylinder, around_for, posted_motion_with_datum};
        let (p, mut setup) = fixture();
        for axis in [WrapAxis::X, WrapAxis::Y] {
            for units in [Units::Mm, Units::Inch] {
                let m = setup.machine.as_mut().unwrap();
                m.wrap_axis = axis;
                m.units = units;
                let j = setup.job.as_mut().unwrap();
                (j.width, j.height) = if axis == WrapAxis::X { (80.0, 40.0 * std::f64::consts::PI) } else { (40.0 * std::f64::consts::PI, 80.0) };
                let code = rotary_relief_program(&p, "preview", &setup).unwrap();
                let moves = posted_motion_with_datum(&code, axis, 40.0, ZZero::Axis).unwrap();
                let around = around_for(-11.0, 40.0);
                let posted = moves.iter().find(|mv| !mv.rapid && (mv.to[0] - 40.0).abs() < 1e-6 && (mv.to[1] - around).abs() < 1e-6).unwrap();
                let cyl = Cylinder { axis, origin: [0.0, 0.0], diameter: 40.0, length: 80.0 };
                let preview = cyl.at(40.0, 11.0, p.grid.center(40.0, 11.0));
                let actual = cyl.point([posted.to[0], posted.to[1], posted.to[2] + BALL]);
                assert!(preview.iter().zip(actual).all(|(a, b)| (a - b).abs() < 1e-6));
            }
        }
    }

    #[test]
    fn constant_radius_tip_datum_reaches_the_blank() {
        let (mut p, s) = fixture();
        for row in &mut p.grid.radius_mm {
            row.fill(20.0);
        }
        let code = rotary_relief_program(&p, "constant", &s).unwrap();
        let cut = code.lines().find(|line| line.starts_with("G1 X20.00000000 A-6 ")).unwrap();
        let tip = cut.split_whitespace().find_map(|word| word.strip_prefix('Z')).unwrap().parse::<f64>().unwrap();
        let physical_center = tip + BALL;
        assert!((tip - 20.025).abs() < 1e-8);
        assert!((physical_center - BALL - 20.0).abs() < 0.03);
        // Interpreting the old centre-height word as a tip command would miss R20 entirely.
        let old_physical_bottom = p.grid.center(20.0, 6.0);
        assert!(old_physical_bottom > 20.2);
    }
}
