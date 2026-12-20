//! 3D toolpaths on either face of a double-sided job.
//!
//! A 3D toolpath set to side 2 reads its body from below, as the cutter will meet it once the
//! material is turned over, in the design's own XY (as for a sketch on the material's underside).
//! Its model then sits in the material from the face it cuts exactly as a side 1 model does from
//! the top: its face toward side 2 on that face, less the toolpath's own offset and the Job
//! Setup's model position.
//!
//! The path is worked out on the material as it lies turned over (the Job Setup's flip), then
//! turned back to design XY. The export's mirroring for side 2 (`setup::place_side`) turns it over
//! again, so the machine gets exactly the path worked out: climb stays climb, and raster lines
//! keep their order. Each side's operations go only to that side's files.

use serde_json::Value;

use crate::job::{Kind, Plane, ToolpathDef};
use crate::ops::Operation;
use crate::relief::{Area, CutSide, Heightmap, ReadModel, ReliefSource};
use crate::setup::{Flip, JobSetup, Setup, Side};
use crate::{Error, err};

impl Kind {
    /// The face a 3D toolpath cuts; every other toolpath's follows its sketch.
    pub fn cut_side(&self) -> CutSide {
        match self {
            Kind::Roughing3d(p) => p.source.side,
            Kind::Finishing3d(p) => p.source.side,
            _ => CutSide::One,
        }
    }
}

/// The Job Setup a 3D toolpath cutting `side` is placed by: none needed for side 1. Side 2 needs
/// a double-sided Job Setup (its flip turns the model over) and a body: an image has no
/// underside, and a wrapped job cuts only its top. `name`: the toolpath, for messages.
pub fn side_job(name: &str, side: CutSide, image: bool, setup: &Setup) -> Result<Option<JobSetup>, Error> {
    if side == CutSide::One {
        return Ok(None);
    }
    if image {
        return err(format!(
            "{name} is set to cut side 2, but it is made from an image, which has no underside: \
             machine a body for side 2 (its carved face turned down), or set side 1"
        ));
    }
    if setup.machine.is_some_and(|m| m.wrap_diameter.is_some()) {
        return err(format!("{name} is set to cut side 2, but a wrapped (rotary) job cuts only from the top: set side 1"));
    }
    match setup.job {
        Some(j) if j.double_sided() => Ok(Some(j)),
        Some(_) => err(format!(
            "{name} is set to cut side 2, but the Job Setup is single sided: set its job type to double sided \
             (Setup › Job Setup) so side 2 gets its own files, mirrored for the flip"
        )),
        None => err(format!(
            "{name} is set to cut side 2, which needs a double-sided Job Setup (the material, and how it is turned over): \
             set one in Setup › Job Setup"
        )),
    }
}

/// `run` for reading a body from below: the design as seen with Z turned upside down, so a reader
/// that looks down at the body's top meets its underside. Boxes, mesh corners and ray hits come
/// back with Z negated; rays go up from below. Any other command is refused, so a new way of
/// reading a model can't quietly read the top for side 2.
pub fn from_below<'a>(mut run: impl FnMut(&str, Value) -> Result<Value, Error> + 'a) -> impl FnMut(&str, Value) -> Result<Value, Error> + 'a {
    // Z of a point [x, y, z], if it has one (never indexing into what isn't there: a mesh body's
    // centre of mass, say, is null).
    fn negate(v: Option<&mut Value>) {
        if let Some(v) = v.and_then(|p| p.get_mut(2))
            && let Some(z) = v.as_f64()
        {
            *v = serde_json::json!(-z);
        }
    }
    move |cmd: &str, mut params: Value| match cmd {
        "inspect.measure" => {
            let mut reply = run(cmd, params)?;
            if let Some(bodies) = reply.get_mut("bodies").and_then(Value::as_array_mut) {
                for b in bodies {
                    let (lo, hi) = (b["bbox"]["min"][2].as_f64(), b["bbox"]["max"][2].as_f64());
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        // Both are arrays of three here (read above).
                        if let Some(z) = b.pointer_mut("/bbox/min/2") {
                            *z = serde_json::json!(-hi);
                        }
                        if let Some(z) = b.pointer_mut("/bbox/max/2") {
                            *z = serde_json::json!(-lo);
                        }
                    }
                    negate(b.get_mut("center_of_mass"));
                }
            }
            Ok(reply)
        }
        "model.mesh" => {
            let mut reply = run(cmd, params)?;
            if let Some(pos) = reply.get_mut("positions").and_then(Value::as_array_mut) {
                for p in pos {
                    negate(Some(p));
                }
            }
            Ok(reply)
        }
        "view.pick" => {
            if let Some(rays) = params.get_mut("rays").and_then(Value::as_array_mut) {
                for r in rays {
                    negate(r.get_mut("origin"));
                    negate(r.get_mut("dir"));
                }
            }
            let mut reply = run(cmd, params)?;
            if let Some(hits) = reply.get_mut("hits").and_then(Value::as_array_mut) {
                for h in hits {
                    match h {
                        Value::Array(list) => list.iter_mut().for_each(|x| negate(x.get_mut("point"))),
                        Value::Object(_) => negate(h.get_mut("point")),
                        _ => {}
                    }
                }
            }
            Ok(reply)
        }
        other => err(format!("{other}: a model for side 2 can't be read from below this way")),
    }
}

/// Read `body` for a 3D toolpath cutting `src.side`: from above for side 1 (as always), from
/// below for side 2 (see [`from_below`]). Side 2 refuses a body whose underside is flat: it has
/// no relief to cut there, only the edge round it (most likely a relief left face up).
pub fn read_body(
    src: &ReliefSource,
    body: &str,
    tool_diameter: f64,
    cached: &Value,
    run: impl FnMut(&str, Value) -> Result<Value, Error>,
) -> Result<ReadModel, Error> {
    if src.side == CutSide::One {
        return crate::relief::read_body(src, body, tool_diameter, cached, run);
    }
    let read = crate::relief::read_body(src, body, tool_diameter, cached, from_below(run))?;
    let m = &read.map;
    let top = m.z.iter().copied().fold(f64::MIN, f64::max);
    if m.z.iter().all(|&z| z >= top - 1e-4 || z <= m.floor + 1e-9) {
        return err("its underside is flat, so side 2 would only cut round its edge: a side 2 relief faces down \
             (turn the body over in the design), or set side 1 to machine its top");
    }
    Ok(read)
}

/// A height map in design XY, as it lies once the material is turned over by `job`'s flip:
/// mirrored across the material's middle (in Y end over end, in X side over side).
pub fn turned_map(hm: &Heightmap, job: &JobSetup) -> Heightmap {
    let (nx, ny) = (hm.nx, hm.ny);
    let mut z = Vec::with_capacity(hm.z.len());
    let (mut x0, mut y0) = (hm.x0, hm.y0);
    match job.flip {
        Flip::EndOverEnd => {
            y0 = 2.0 * job.y + job.height - hm.y_max();
            for j in 0..ny {
                let from = ny - 1 - j;
                z.extend_from_slice(&hm.z[from * nx..(from + 1) * nx]);
            }
        }
        Flip::SideOverSide => {
            x0 = 2.0 * job.x + job.width - hm.x_max();
            for j in 0..ny {
                z.extend(hm.z[j * nx..(j + 1) * nx].iter().rev());
            }
        }
    }
    Heightmap { nx, ny, x0, y0, d: hm.d, floor: hm.floor, z }
}

/// Resolve a machining boundary on the material after the physical flip. A reflection reverses
/// each loop's winding; restore outer/hole winding before offsets and clipping are computed.
pub fn turned_area(area: &Area, job: &JobSetup) -> Area {
    let material = area.material.map(|m| {
        let a = job.flipped([m[0], m[1]]);
        let b = job.flipped([m[2], m[3]]);
        [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
    });
    let flip_loop = |loop_: &Vec<[f64; 2]>| loop_.iter().rev().map(|&p| job.flipped(p)).collect();
    let sketch = area.sketch.as_ref().map(|regions| {
        regions.iter().map(|r| crate::Region { outer: flip_loop(&r.outer), holes: r.holes.iter().map(&flip_loop).collect() }).collect()
    });
    Area { material, sketch }
}

/// Operations worked out on the turned-over material, back in design XY (a flip is its own
/// inverse).
pub fn turned_ops(ops: &mut [Operation], job: &JobSetup) {
    for o in ops {
        for p in &mut o.passes {
            for m in &mut p.moves {
                let [x, y] = job.flipped([m.to[0], m.to[1]]);
                m.to[0] = x;
                m.to[1] = y;
            }
        }
    }
}

/// A 3D toolpath's operations from its model's height map (design XY, Z from the face it cuts,
/// placed in the material), in design coordinates, with the side they cut. `job`: the Job Setup
/// from [`side_job`] (side 2 only). To draw them where they cut, work them out on
/// [`turned_map`] and draw on [`face_plane`].
pub fn relief_ops(def: &ToolpathDef, hm: &Heightmap, job: Option<&JobSetup>) -> Result<(Vec<Operation>, Side), Error> {
    relief_ops_in(def, hm, job, &Area::default())
}

/// As [`relief_ops`], with the selected machining area reflected into side 2's turned frame.
pub fn relief_ops_in(def: &ToolpathDef, hm: &Heightmap, job: Option<&JobSetup>, area: &Area) -> Result<(Vec<Operation>, Side), Error> {
    match job {
        None => Ok((crate::job::compute_relief_in(def, hm, area)?, Side::One)),
        Some(j) => {
            let mut ops = crate::job::compute_relief_in(def, &turned_map(hm, j), &turned_area(area, j))?;
            turned_ops(&mut ops, j);
            Ok((ops, Side::Two))
        }
    }
}

/// Where operations worked out on a face of the material (Z0 on that face, cutting into negative
/// Z) are in the design: side 1's on the design's XY plane; side 2's (turned over by `job`'s flip)
/// on the material's underside, facing down, so a drawing shows them where they cut.
pub fn face_plane(job: Option<&JobSetup>) -> Plane {
    match job {
        None => Plane::xy(0.0),
        Some(j) => match j.flip {
            // Turned about X: design Y mirrors, Z points down from the underside.
            Flip::EndOverEnd => Plane { origin: [0.0, 2.0 * j.y + j.height, -j.thickness], x_dir: [1.0, 0.0, 0.0], y_dir: [0.0, -1.0, 0.0] },
            // Turned about Y: design X mirrors.
            Flip::SideOverSide => Plane { origin: [2.0 * j.x + j.width, 0.0, -j.thickness], x_dir: [-1.0, 0.0, 0.0], y_dir: [0.0, 1.0, 0.0] },
        },
    }
}
