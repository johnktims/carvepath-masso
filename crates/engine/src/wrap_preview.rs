//! The wrapped preview: a MASSO wrapped program drawn on its cylinder in the design.
//!
//! It reads the program [`crate::ops::wrapped_program`] posts, not the toolpath, so it shows
//! exactly the motion posted and needs nothing from the post but its text. Every G0 and G1 there
//! is linear in the axial word, A and Z; it is drawn as that line wrapped onto the cylinder.
use crate::ops::{Move, Pass, simplify_indices, with_direction_ticks};
use crate::setup::{WrapAxis, ZZero};

/// A posted motion as (along the cylinder from its zero, developed distance round it from A0,
/// Z radial from the surface), mm.
pub type CylPoint = [f64; 3];

/// One posted move to `to`: a rapid (G0) or a feed (G1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub to: CylPoint,
    pub rapid: bool,
}

/// The developed distance round a cylinder of `diameter` for a posted A word: A0 is the zero and
/// A turns negative going round, `A = -360 × around / (π × diameter)`, as the post writes it.
pub fn around_for(a_deg: f64, diameter: f64) -> f64 {
    -a_deg * std::f64::consts::PI * diameter / 360.0
}

/// The motion of a wrapped program posted for a cylinder along `axis`: every G0 and G1 once the
/// tool's axial and A positions are known (the program first rises to clearance from wherever it
/// is, so the motion starts at the first pass's index point). Inch programs are read back in mm.
/// Other words and lines (comments, spindle, dwell, feed modes) are passed over. Fails on a word
/// that isn't a number, or on a move of the other linear axis, which a wrapped program never has.
pub fn posted_motion(program: &str, axis: WrapAxis, diameter: f64) -> Result<Vec<Motion>, String> {
    posted_motion_with_datum(program, axis, diameter, ZZero::Surface)
}

/// Read a program whose posted Z origin may be the cylinder axis. Preview coordinates always
/// remain radial distances from the surface, so both datums draw the same physical path.
pub fn posted_motion_with_datum(program: &str, axis: WrapAxis, diameter: f64, zero: ZZero) -> Result<Vec<Motion>, String> {
    let shift = if zero == ZZero::Axis { diameter / 2.0 } else { 0.0 };
    let (axial, other) = match axis {
        WrapAxis::X => ('X', 'Y'),
        WrapAxis::Y => ('Y', 'X'),
    };
    let mut scale = 1.0;
    let (mut along, mut a, mut z): (Option<f64>, Option<f64>, Option<f64>) = (None, None, None);
    let mut out = Vec::new();
    for raw in program.lines() {
        let line = raw.split(['(', ';']).next().unwrap_or("").trim();
        let mut words = line.split_whitespace().filter(|w| !w.starts_with('N')).peekable();
        let Some(&first) = words.peek() else { continue };
        if first == "G20" {
            scale = 25.4;
        } else if first == "G21" {
            scale = 1.0;
        }
        let rapid = match first {
            "G0" => true,
            "G1" => false,
            _ => continue,
        };
        words.next();
        for w in words {
            let letter = w.chars().next().unwrap_or(' ');
            let value = || w[1..].parse::<f64>().map_err(|e| format!("can't read '{w}' in '{raw}': {e}"));
            match letter {
                c if c == axial => along = Some(value()? * scale),
                c if c == other => return Err(format!("a program wrapped along {axial} moves {other}: '{raw}'")),
                'A' => a = Some(value()?),
                'Z' => z = Some(value()? * scale - shift),
                _ => {}
            }
        }
        if let (Some(along), Some(a), Some(z)) = (along, a, z) {
            out.push(Motion { to: [along, around_for(a, diameter), z], rapid });
        }
    }
    Ok(out)
}

/// Where a wrapped job's cylinder lies in the design, for its preview. Its axis runs along the
/// world axis of the machine axis it is mounted on, under the developed drawing's edge where the
/// other axis is zero (Y0 along X, X0 along Y), with its top line on the material surface (world
/// Z0): the drawing is the sheet rolled onto the cylinder from that edge. That top line is the
/// seam (A0, where the sheet's ends meet) and is under the tool at A0. World units are mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cylinder {
    /// The machine axis the cylinder lies along.
    pub axis: WrapAxis,
    /// The world XY of the developed drawing's X0 Y0 (the Job Setup's lower left datum).
    pub origin: [f64; 2],
    pub diameter: f64,
    /// Along the axis from its zero, mm.
    pub length: f64,
}

impl Cylinder {
    pub fn radius(&self) -> f64 {
        self.diameter / 2.0
    }

    /// The world point `along` the axis from its zero, at `radius` from it, turned `deg` from the
    /// top towards the developed drawing's side (world +Y along X, world +X along Y).
    pub fn at(&self, along: f64, deg: f64, radius: f64) -> [f64; 3] {
        let (sin, cos) = deg.to_radians().sin_cos();
        let z = -self.radius() + radius * cos;
        match self.axis {
            WrapAxis::X => [self.origin[0] + along, self.origin[1] + radius * sin, z],
            WrapAxis::Y => [self.origin[0] + radius * sin, self.origin[1] + along, z],
        }
    }

    /// A posted point (see [`CylPoint`]) in world mm. The cylinder is shown as it sits at A0:
    /// the part of it the tool cuts at angle A is turned −A from the top, so the developed drawing
    /// keeps its handedness and reads as drawn from outside. Physical rotation sense on the
    /// machine is unverified (see the README).
    pub fn point(&self, [along, around, z]: CylPoint) -> [f64; 3] {
        self.at(along, self.turned(around), self.radius() + z)
    }

    /// Degrees turned from the top for a developed distance `around`: −A.
    pub fn turned(&self, around: f64) -> f64 {
        around / (std::f64::consts::PI * self.diameter) * 360.0
    }

    /// The axis's world point `along` it from its zero.
    pub fn on_axis(&self, along: f64) -> [f64; 3] {
        self.at(along, 0.0, 0.0)
    }
}

/// The most degrees a drawn piece of a wrapped move turns: at Ø50.8 its chord strays 4 µm.
const WRAP_STEP_DEG: f64 = 1.0;

/// A wrapped job's preview lines, world mm: one polyline per run of cuts, one per run of rapids.
#[derive(Debug, Clone, PartialEq)]
pub struct WrappedDrawing {
    /// Feed moves (G1), each run from the plunge to the last cut before the retract.
    pub cuts: Vec<Vec<[f64; 3]>>,
    /// Rapid moves (G0): retract, index at the clearance, approach to the plunge gap.
    pub rapids: Vec<Vec<[f64; 3]>>,
    /// How far, mm, the lines may stray from the motion to fit (0: only the 1° steps).
    pub tolerance: f64,
    /// False when even simplified they did not fit and were cut short.
    pub complete: bool,
}

/// The posted motion wrapped onto `cyl`, in steps of at most [`WRAP_STEP_DEG`]. `ticks` adds the
/// flat drawing's direction ticks to the cuts, sized to `tool_diameter` (made in developed
/// space, so they wrap with the path). Cuts and rapids each fit in at most `max_points` points,
/// simplified as the flat drawing is when needed.
pub fn wrapped_drawing(motion: &[Motion], cyl: &Cylinder, tool_diameter: f64, ticks: bool, max_points: usize) -> WrappedDrawing {
    let (cuts, rapids) = developed_runs(motion);
    let total: f64 = cuts.iter().map(|c| c.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>()).sum();
    let spacing = (total / 600.0).max(20.0);
    let size = (tool_diameter * 0.5).clamp(1.5, 5.0);
    let mut budget = if ticks { 600usize } else { 0 };
    let cuts: Lines = cuts
        .iter()
        .map(|run| {
            let pass = Pass { moves: run.iter().map(|&to| Move { to, rapid: false }).collect() };
            let developed = if ticks { with_direction_ticks(&pass, spacing, size, &mut budget) } else { run.clone() };
            wrapped_line(&developed, cyl)
        })
        .collect();
    let rapids: Lines = rapids.iter().map(|run| wrapped_line(run, cyl)).collect();
    let (cuts, t1, c1) = fitted(cuts, max_points);
    let (rapids, t2, c2) = fitted(rapids, max_points);
    WrappedDrawing { cuts, rapids, tolerance: t1.max(t2), complete: c1 && c2 }
}

/// Polylines, mm.
type Lines = Vec<Vec<[f64; 3]>>;

/// The motion as polylines in (along, around, Z): runs of feeds and runs of rapids, in order.
fn developed_runs(motion: &[Motion]) -> (Lines, Lines) {
    let (mut cuts, mut rapids) = (Vec::new(), Vec::new());
    let mut run: Vec<[f64; 3]> = Vec::new();
    let mut cutting = false;
    for m in motion {
        let feed = !m.rapid;
        if feed != cutting {
            let last = run.last().copied();
            if run.len() >= 2 {
                if cutting { cuts.push(std::mem::take(&mut run)) } else { rapids.push(std::mem::take(&mut run)) }
            }
            run = last.into_iter().collect();
            cutting = feed;
        }
        if run.last() != Some(&m.to) {
            run.push(m.to);
        }
    }
    if run.len() >= 2 {
        if cutting { cuts.push(run) } else { rapids.push(run) }
    }
    (cuts, rapids)
}

/// A polyline in (along, around, Z) wrapped onto the cylinder, each segment in steps of at most
/// [`WRAP_STEP_DEG`], without repeated points.
fn wrapped_line(developed: &[[f64; 3]], cyl: &Cylinder) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = Vec::with_capacity(developed.len());
    let mut push = |q: [f64; 3]| {
        if out.last().is_none_or(|l: &[f64; 3]| dist(*l, q) > 1e-6) {
            out.push(q);
        }
    };
    if let Some(&first) = developed.first() {
        push(cyl.point(first));
    }
    for w in developed.windows(2) {
        let (a, b) = (w[0], w[1]);
        let turn = (cyl.turned(b[1]) - cyl.turned(a[1])).abs();
        let steps = (turn / WRAP_STEP_DEG).ceil().max(1.0) as usize;
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            push(cyl.point(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)));
        }
    }
    out
}

/// The lines in at most `max_points` points in all: as they are, or simplified to the smallest
/// tolerance that fits (from 5 µm, doubling to 2 mm), else cut short. With that tolerance and
/// whether they are whole.
fn fitted(lines: Lines, max_points: usize) -> (Lines, f64, bool) {
    let count = |l: &[Vec<[f64; 3]>]| l.iter().map(Vec::len).sum::<usize>();
    if count(&lines) <= max_points {
        return (lines, 0.0, true);
    }
    let mut tol = 0.005;
    let simplify = |tol: f64| -> Vec<Vec<[f64; 3]>> { lines.iter().map(|l| simplify_indices(l, tol).into_iter().map(|i| l[i]).collect()).collect() };
    loop {
        let s = simplify(tol);
        if count(&s) <= max_points {
            return (s, tol, true);
        }
        if tol >= 2.0 {
            let mut left = max_points;
            let cut: Vec<Vec<[f64; 3]>> = s
                .into_iter()
                .map_while(|mut l| {
                    (left >= 2).then(|| {
                        l.truncate(left);
                        left -= l.len();
                        l
                    })
                })
                .collect();
            return (cut, tol, false);
        }
        tol *= 2.0;
    }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The cylinder for the preview, world mm polylines: both end circles on the surface, three lines
/// along it a quarter turn apart (the fourth is the seam, drawn by [`seam_line`]), the axis run
/// out past both ends with an arrow at its far end, and at the zero end a quarter-turn arrow round
/// the axis showing the way the developed drawing goes round the cylinder (A turning negative).
pub fn cylinder_outline(cyl: &Cylinder) -> Vec<Vec<[f64; 3]>> {
    let r = cyl.radius();
    let len = cyl.length;
    let ring = |along: f64, radius: f64, from: f64, to: f64, steps: usize| -> Vec<[f64; 3]> {
        (0..=steps).map(|k| cyl.at(along, from + (to - from) * k as f64 / steps as f64, radius)).collect()
    };
    let mut lines = vec![ring(0.0, r, 0.0, 360.0, 72), ring(len, r, 0.0, 360.0, 72)];
    for deg in [90.0, 180.0, 270.0] {
        lines.push(vec![cyl.at(0.0, deg, r), cyl.at(len, deg, r)]);
    }
    let run = (len * 0.1).clamp(5.0, 25.0);
    let head = (r * 0.3).clamp(1.5, 6.0);
    let tip = cyl.on_axis(len + run);
    lines.push(vec![cyl.on_axis(-run), tip]);
    lines.push(vec![cyl.at(len + run - head, 90.0, head * 0.5), tip, cyl.at(len + run - head, -90.0, head * 0.5)]);
    // The way the developed drawing goes round: from the top towards its side (`Cylinder::at`).
    let along = -run * 0.5;
    let arc_r = r * 0.6;
    let back = 100.0 - (head / arc_r).to_degrees();
    lines.push(ring(along, arc_r, 10.0, 100.0, 18));
    lines.push(vec![cyl.at(along, back, arc_r + head * 0.5), cyl.at(along, 100.0, arc_r), cyl.at(along, back, arc_r - head * 0.5)]);
    lines
}

/// The seam: the line along the cylinder where the developed drawing's zero edge (A0) and each
/// full turn meet, on top at A0, with a short mark rising from it at the zero end.
pub fn seam_line(cyl: &Cylinder) -> Vec<Vec<[f64; 3]>> {
    let r = cyl.radius();
    let start = cyl.at(0.0, 0.0, r);
    let mark = (r * 0.3).clamp(1.5, 6.0);
    vec![vec![start, cyl.at(cyl.length, 0.0, r)], vec![start, [start[0], start[1], start[2] + mark]]]
}
