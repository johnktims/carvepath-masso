#!/usr/bin/env python3
"""3D roughing and finishing kept inside their machining boundary, checked offline in SolidCraft.

Usage: CLI=/path/to/solidcraft-cli python3 tools/boundary_smoke.py SCRATCH [BASELINE_DIST]

Installs dist/carvepath.zip and dist/carvepath-exporter.zip (run tools/package.sh first) in an
isolated profile under SCRATCH and makes the "fill" relief (a 100 x 70 x 12 mm plate and cone that
fills its material) and the "inset" relief (the same body in a larger blank), with 3D Roughing
(end mill 6, allowance 0.5) and 3D Finishing (ball nose 3) on a Masso post, M6, clearance 5 mm.
Checks the exported G-code: every cutting endpoint inside the boundary (Model, Material, a sketch
rectangle with offset 0 and +2), mm and inch, two separate rectangles with a retract between them,
reopen and export, an edited boundary sketch exported without Redraw, an empty boundary refused.
With BASELINE_DIST (another build's dist folder) it also checks that the "inset" files, made fresh
and from a design saved by that build, are byte-identical."""
import json, math, os, pathlib, re, shutil, subprocess, sys, zipfile

cli = os.environ["CLI"]
root = pathlib.Path(__file__).resolve().parent.parent
scratch = pathlib.Path(sys.argv[1]).resolve()
baseline = pathlib.Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else None
failures = []


def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)


class Profile:
    """An isolated SolidCraft profile with one build of the two plugins installed."""

    def __init__(self, name, dist):
        self.dir = scratch / name
        shutil.rmtree(self.dir, ignore_errors=True)
        for folder in ("images", "library", "plugins", "data", "config"):
            (self.dir / folder).mkdir(parents=True)
        self.env = dict(os.environ, HOME=str(self.dir), XDG_DATA_HOME=str(self.dir / "data"), XDG_CONFIG_HOME=str(self.dir / "config"))
        self.base = [cli, "--plugins-dir", str(self.dir / "plugins"), "--keep-plugin-approvals"]
        self.approvals = {}
        for plugin in ("carvepath", "carvepath-exporter"):
            archive = str(dist / f"{plugin}.zip")
            review = self.exec("plugin.install", {"path": archive, "dry_run": True})
            self.approvals[plugin] = review["approval"]
            params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
            if plugin == "carvepath":
                params["approve"] = {"folders": [
                    {"name": "images", "path": str(self.dir / "images"), "read": True, "write": False},
                    {"name": "library", "path": str(self.dir / "library"), "read": True, "write": True},
                ]}
            assert self.exec("plugin.install", params)["installed"]

    def exec(self, name, params):
        return json.loads(subprocess.check_output(self.base + ["exec", name, json.dumps(params)], text=True, env=self.env))

    def step(self, command, **params):
        if command.startswith("carvepath."):
            plugin, entry = command.split(".")
            return {"command": "plugin.run", "params": {"path": str(self.dir / "plugins" / plugin), "entry": entry, "approval": self.approvals[plugin], "params": params}}
        return {"command": command, "params": params}

    def run(self, name, steps, design=None):
        recipe = self.dir / f"{name}.json"
        recipe.write_text(json.dumps({"commands": steps}))
        cmd = self.base + ["run", str(recipe), "--results", "--json-out", str(self.dir / f"{name}-result.json")]
        if design:
            cmd += ["--in", str(design)]
        r = subprocess.run(cmd, capture_output=True, text=True, env=self.env)
        out = json.loads((self.dir / f"{name}-result.json").read_text()) if (self.dir / f"{name}-result.json").exists() else {}
        return r.returncode, out, r.stdout + r.stderr

    def export(self, tag, mode="toolpath"):
        return self.step("file.export", path=str(self.dir / f"{tag}.zip"), format="carvepath-exporter.gcode", options={"files": mode}, overwrite=True)


def files(path):
    with zipfile.ZipFile(path) as z:
        return {n: z.read(n).decode() for n in sorted(z.namelist())}


def analyse(code, clearance):
    """Cutting endpoints' XY box, deepest Z, lateral rapids below clearance."""
    x = y = z = None
    g = None
    lo, hi, deepest, low_rapids = [math.inf] * 2, [-math.inf] * 2, math.inf, 0
    for line in code.splitlines():
        line = re.sub(r"\(.*?\)", "", line).strip()
        m = re.match(r"G0*([0123])\b", line)
        if m:
            g = int(m.group(1))
        w = {a: float(v) for a, v in re.findall(r"([XYZ])(-?\d*\.?\d+)", line)}
        if not w:
            continue
        nx, ny, nz = w.get("X", x), w.get("Y", y), w.get("Z", z)
        if g == 0 and None not in (x, y, z) and (nx, ny) != (x, y) and min(z, nz) < clearance - 1e-9:
            low_rapids += 1
        if g in (1, 2, 3) and None not in (nx, ny, nz):
            lo = [min(lo[0], nx), min(lo[1], ny)]
            hi = [max(hi[0], nx), max(hi[1], ny)]
            deepest = min(deepest, nz)
        x, y, z = nx, ny, nz
    return {"x": (lo[0], hi[0]), "y": (lo[1], hi[1]), "deepest": deepest, "low_rapids": low_rapids}


def within(a, box, k=1.0):
    e = 1e-4
    return box[0] / k - e <= a["x"][0] and a["x"][1] <= box[2] / k + e and box[1] / k - e <= a["y"][0] and a["y"][1] <= box[3] / k + e


# The "fill" body: 100 x 70 x 4 plate at (10, 5) with a truncated cone on it, 12 thick.
def model(p):
    return [
        p.step("solid.box", length=100, width=70, height=4, corner=[10, 5, 0], body_name="Relief"),
        p.step("solid.cone", radius=20, top_radius=10, height=8, base=[60, 40, 4], operation="join"),
    ]


def setup(p, case, units="mm"):
    job = {
        "fill": dict(units="mm", width="100", height="70", thickness="12", material_x="10", material_y="5"),
        "inset": dict(units="mm", width="140", height="110", thickness="18", material_x="-10", material_y="-15"),
    }[case]
    return [
        p.step("carvepath.job-setup", z_zero="surface", xy_datum="lower_left", **job),
        p.step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5, plunge_gap=2, output_units=units, spindle_start="wait", spindle_delay_s=2.5),
    ]


def paths(p, **boundary):
    body = [{"type": "body", "name": "Relief"}]
    return [
        p.step("carvepath.3d-roughing", name="Rough", body=body, tool="none", tool_type="end_mill", tool_diameter=6, pass_depth=2, stepover=0.4, allowance=0.5, feed=1500, plunge_feed=400, rpm=16000, **boundary),
        p.step("carvepath.3d-finishing", name="Finish", body=body, tool="none", tool_type="ball_nose", tool_diameter=3, stepover=0.2, feed=1200, plunge_feed=400, rpm=18000, **boundary),
    ]


def rects(p, name, corners):
    steps = [p.step("sketch.create", plane="XY", name=name)]
    steps += [p.step("sketch.rectangle.two_point", p0=a, p1=b) for a, b in corners]
    return steps + [p.step("sketch.finish")]


def picks(name, n):
    return [{"type": "profile", "sketch": name, "index": i} for i in range(n)]


HEADER = ["G21 G90 G17", "M05", "G94", "G4 P2500", "M30"]


def check_fill(p, tag, box, rough_z, finish_z, inch=False):
    out = files(p.dir / f"{tag}.zip")
    k = 25.4 if inch else 1.0
    for name, code in out.items():
        a = analyse(code, 5 / k)
        want = rough_z if "Rough" in name else finish_z
        check(within(a, box, k), f"{tag} {name}: cutting X {a['x'][0]:.4f}..{a['x'][1]:.4f} Y {a['y'][0]:.4f}..{a['y'][1]:.4f} inside {[round(v / k, 4) for v in box]}")
        check(abs(a["deepest"] - want / k) < 1e-3, f"{tag} {name}: deepest Z {a['deepest']:.4f} (want {want / k:.4f})")
        check(a["low_rapids"] == 0, f"{tag} {name}: no lateral rapid below clearance ({a['low_rapids']})")
        check("goes outside the material" not in code, f"{tag} {name}: no 'goes outside the material' warning")
        words = [("G20" if inch else "G21") + " G90 G17"] + HEADER[1:]
        check(all(w in code for w in words), f"{tag} {name}: {', '.join(words)} present")
    return out


scratch.mkdir(parents=True, exist_ok=True)
cand = Profile("candidate", root / "dist")
p = cand
FILL = [0, 0, 100, 70]

# 1. Fill, defaults (Model), mm and inch; then Material; then a sketch rectangle at 0 and +2.
for units in ("mm", "inch"):
    rc, _, log = p.run(f"fill-{units}", model(p) + setup(p, "fill", units) + paths(p) + [p.export(f"fill-model-{units}"), p.step("file.save", path=str(p.dir / f"fill-{units}.sc"))])
    check(rc == 0, f"fill Model {units} runs" + ("" if rc == 0 else f": {log[-600:]}"))
    if rc == 0:
        check_fill(p, f"fill-model-{units}", FILL, -7.5, -8.0, inch=units == "inch")
    rc, _, log = p.run(f"fill-material-{units}", model(p) + setup(p, "fill", units) + paths(p, boundary="material") + [p.export(f"fill-material-{units}")])
    check(rc == 0, f"fill Material {units} runs" + ("" if rc == 0 else f": {log[-600:]}"))
    if rc == 0:
        check_fill(p, f"fill-material-{units}", FILL, -7.5, -8.0, inch=units == "inch")
    for offset, box in ((0, [20, 10, 80, 60]), (2, [18, 8, 82, 62])):
        tag = f"fill-sketch{offset}-{units}"
        steps = model(p) + setup(p, "fill", units) + rects(p, "Boundary", [([30, 15], [90, 65])])
        steps += paths(p, boundary="sketch", boundary_profiles=picks("Boundary", 1), boundary_offset=offset)
        rc, _, log = p.run(tag, steps + [p.export(tag), p.step("file.save", path=str(p.dir / f"{tag}.sc"))])
        check(rc == 0, f"{tag} runs" + ("" if rc == 0 else f": {log[-600:]}"))
        if rc == 0:
            out = files(p.dir / f"{tag}.zip")
            k = 25.4 if units == "inch" else 1.0
            for name, code in out.items():
                a = analyse(code, 5 / k)
                check(within(a, box, k), f"{tag} {name}: cutting X {a['x'][0]:.4f}..{a['x'][1]:.4f} Y {a['y'][0]:.4f}..{a['y'][1]:.4f} inside {[round(v / k, 4) for v in box]}")
                check(a["low_rapids"] == 0, f"{tag} {name}: no lateral rapid below clearance")

    # Review witness: a picked Sketch extends past every edge of the blank. Its signed offset
    # still applies, but the cutter must stay in the material in both output units.
    for offset in (0, 2, -2):
        tag = f"outside-sketch{offset}-{units}"
        steps = model(p) + setup(p, "fill", units) + rects(p, "Outside", [([0, -5], [120, 85])])
        steps += paths(p, boundary="sketch", boundary_profiles=picks("Outside", 1), boundary_offset=offset)
        rc, _, log = p.run(tag, steps + [p.export(tag)])
        check(rc == 0, f"{tag} runs" + ("" if rc == 0 else f": {log[-600:]}"))
        if rc == 0:
            k = 25.4 if units == "inch" else 1.0
            for name, code in files(p.dir / f"{tag}.zip").items():
                a = analyse(code, 5 / k)
                check(within(a, FILL, k), f"{tag} {name}: all cutting endpoints inside the blank")
                check(a["low_rapids"] == 0, f"{tag} {name}: no lateral rapid below clearance")
                check("goes outside the material" not in code, f"{tag} {name}: no outside-material warning")

    # The angled planner's interior rows and four perimeter sweeps must obey the same clipped
    # Sketch, even when its two areas extend past stock. High stepover stresses corner coverage.
    tag = f"angled-sketch-{units}"
    steps = model(p) + setup(p, "fill", units) + rects(p, "Angled", [([0, -5], [50, 85]), ([70, -5], [120, 85])])
    angled = paths(p, boundary="sketch", boundary_profiles=picks("Angled", 2))
    angled[0]["params"]["params"].update(strategy="raster", raster_angle_deg=45, stepover=1.0)
    angled[1]["params"]["params"].update(raster_angle_deg=45, stepover=1.0)
    rc, _, log = p.run(tag, steps + angled + [p.export(tag)])
    check(rc == 0, f"{tag} runs" + ("" if rc == 0 else f": {log[-600:]}"))
    if rc == 0:
        k = 25.4 if units == "inch" else 1.0
        for name, code in files(p.dir / f"{tag}.zip").items():
            a = analyse(code, 5 / k)
            check(within(a, FILL, k), f"{tag} {name}: angled cuts inside material")
            check(a["low_rapids"] == 0, f"{tag} {name}: no lateral rapid below clearance")
            x = None
            motion = None
            across_gap = 0
            for line in code.splitlines():
                line = re.sub(r"\(.*?\)", "", line).strip()
                m = re.match(r"G0*([0123])\b", line)
                if m:
                    motion = int(m.group(1))
                w = {axis: float(v) for axis, v in re.findall(r"([XYZ])(-?\d*\.?\d+)", line)}
                nx = w.get("X", x)
                if motion in (1, 2, 3) and x is not None and nx is not None:
                    across_gap += 40 / k + 1e-4 < nx < 60 / k - 1e-4 or (min(x, nx) < 40 / k and max(x, nx) > 60 / k)
                x = nx
            check(across_gap == 0, f"{tag} {name}: no angled cutting link across the gap")
            # global-map edge sweeps missed corners of each clipped component.
            state = [None, None, None]
            motion = None
            segments = []
            for line in code.splitlines():
                line = re.sub(r"\(.*?\)", "", line).strip()
                m = re.match(r"G0*([0123])\b", line)
                if m:
                    motion = int(m.group(1))
                words = {axis: float(v) * k for axis, v in re.findall(r"([XYZ])(-?\d*\.?\d+)", line)}
                new = [words.get(axis, state[i]) for i, axis in enumerate("XYZ")]
                if motion in (1, 2, 3) and None not in (*state, *new) and min(state[2], new[2]) < -0.001:
                    segments.append((state, new))
                state = new
            radius = 3.0 if "Rough" in name else 1.5
            for x in (0, 40, 60, 100):
                for y in (0, 70):
                    def distance(seg):
                        a, b = seg
                        dx, dy = b[0] - a[0], b[1] - a[1]
                        length2 = dx * dx + dy * dy
                        t = max(0.0, min(1.0, ((x - a[0]) * dx + (y - a[1]) * dy) / length2)) if length2 else 0.0
                        return math.hypot(x - a[0] - t * dx, y - a[1] - t * dy)
                    reach = min(map(distance, segments), default=math.inf)
                    check(reach <= radius + 0.003, f"{tag} {name}: ({x},{y}) reached within cutter radius ({reach:.3f} mm)")

# 2. Two separate rectangles: each its own run, retracted to clearance between them.
steps = model(p) + setup(p, "fill") + rects(p, "Two", [([20, 10], [45, 70]), ([75, 10], [100, 70])])
steps += paths(p, boundary="sketch", boundary_profiles=picks("Two", 2))
rc, _, log = p.run("two", steps + [p.export("two")])
check(rc == 0, "two rectangles run" + ("" if rc == 0 else f": {log[-600:]}"))
if rc == 0:
    for name, code in files(p.dir / "two.zip").items():
        a = analyse(code, 5)
        check(a["low_rapids"] == 0, f"two {name}: every lateral rapid at or above clearance")
        # No cutting move between the rectangles' gap (X 35..65 in machine coordinates).
        x = y = None
        g = None
        crossing = 0
        for line in code.splitlines():
            line = re.sub(r"\(.*?\)", "", line).strip()
            m = re.match(r"G0*([0123])\b", line)
            if m:
                g = int(m.group(1))
            w = {k: float(v) for k, v in re.findall(r"([XYZ])(-?\d*\.?\d+)", line)}
            nx = w.get("X", x)
            if g in (1, 2, 3) and x is not None and nx is not None and (35 + 1e-6 < nx < 65 - 1e-6 or (min(x, nx) < 35 + 1e-6 and max(x, nx) > 65 - 1e-6)):
                crossing += 1
            x = nx
        check(crossing == 0, f"two {name}: no cutting move in the gap between the rectangles ({crossing})")
        passes = code.count("( pass ")
        check(passes >= 2, f"two {name}: {passes} passes")

# A saved selection of one of two profiles must not jump to the other shape when a sketch is
# rebuilt in reverse order and the host reuses its local curve IDs.
steps = model(p) + setup(p, "fill") + rects(p, "PickOne", [([20, 10], [45, 70]), ([75, 10], [100, 70])])
steps += paths(p, boundary="sketch", boundary_profiles=picks("PickOne", 1))[:1]
rc, _, log = p.run("pick-one", steps + [p.step("file.save", path=str(p.dir / "pick-one.sc"))])
check(rc == 0, "one of two profiles saves" + ("" if rc == 0 else f": {log[-600:]}"))
if rc == 0:
    changed = [p.step("timeline.delete", feature="PickOne")]
    changed += rects(p, "PickOne", [([75, 10], [100, 70]), ([20, 10], [45, 70])])
    rc, _, log = p.run("reordered", changed + [p.export("reordered")], p.dir / "pick-one.sc")
    check(rc != 0 and not (p.dir / "reordered.zip").exists() and "pick its profiles again" in log,
          "rebuilding a multi-profile sketch in reverse order refuses the saved selection")

# 3. Reopen and export again: identical. Then edit the boundary sketch and export without Redraw.
design = p.dir / "fill-sketch0-mm.sc"
if design.exists():
    rc, _, log = p.run("reopen", [p.export("reopen")], design)
    check(rc == 0 and files(p.dir / "reopen.zip") == files(p.dir / "fill-sketch0-mm.zip"), "reopened design exports identical files")
    # Move the boundary: the rectangle's sketch made again 10 mm to the right, same name.
    edit = [p.step("timeline.delete", feature="Boundary")] + rects(p, "Boundary", [([40, 15], [100, 65])])
    rc, res, log = p.run("edited", edit + [p.step("carvepath.toolpaths"), p.export("edited")], design)
    check(rc == 0, "edited boundary exports" + ("" if rc == 0 else f": {log[-600:]}"))
    if rc == 0:
        statuses = [r for r in json.dumps(res).split('"status": ') if r.startswith('"Changed')]
        check(len(statuses) == 2, f"the Toolpaths panel shows Changed: Redraw for both ({len(statuses)})")
        for name, code in files(p.dir / "edited.zip").items():
            a = analyse(code, 5)
            check(within(a, [30, 10, 90, 60]) and a["x"][0] > 29, f"edited {name}: follows the new boundary, X {a['x'][0]:.4f}..{a['x'][1]:.4f}")
    # An edit that leaves nothing to machine (the rectangle off the model): refused, no file.
    off = [p.step("timeline.delete", feature="Boundary")] + rects(p, "Boundary", [([200, 200], [240, 240])])
    (p.dir / "empty.zip").unlink(missing_ok=True)
    rc, res, log = p.run("empty-export", off + [p.export("empty")], design)
    check(rc != 0 and not (p.dir / "empty.zip").exists() and "leaves nothing to machine" in log, "an export with an empty boundary is refused with no file")

# 4. An empty boundary is refused when the toolpath is made.
steps = model(p) + setup(p, "fill") + rects(p, "Off", [([200, 200], [240, 240])]) + paths(p, boundary="sketch", boundary_profiles=picks("Off", 1))[:1]
rc, _, log = p.run("off", steps)
check(rc != 0 and "leaves nothing to machine" in log, "a sketch boundary off the model is refused: " + (re.findall(r"leaves nothing to machine[^\"]*", log) or [log[-300:]])[0])
steps = model(p) + setup(p, "fill") + paths(p, boundary="material", boundary_offset=-40)[1:]
rc, _, log = p.run("shrunk", steps)
check(rc != 0 and "leaves nothing to machine" in log, "an offset that removes the area is refused")

# 5. The "inset" witness against another build: fresh (mm and inch), and from a design that build
# saved. Then a planar matrix (profile, pocket, drilling, V-carve; per toolpath, per tool and whole
# job; mm and inch), which the boundary must not move.
def inset(q, units):
    return model(q) + setup(q, "inset", units) + paths(q) + [q.export(f"inset-{units}-tp"), q.export(f"inset-{units}-job", "job")]


def planar(q, units):
    steps = [q.step("carvepath.job-setup", units="mm", width="120", height="80", thickness="12", z_zero="surface", xy_datum="lower_left")]
    steps.append(q.step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5, plunge_gap=2, output_units=units, spindle_start="wait", spindle_delay_s=2.5))
    steps += rects(q, "Outline", [([20, 20], [80, 55])]) + rects(q, "Recess", [([90, 20], [110, 40])]) + rects(q, "Sign", [([60, 60], [100, 75])])
    steps += [q.step("sketch.create", plane="XY", name="Holes"), q.step("sketch.circle.center", center=[30, 65], radius=3), q.step("sketch.circle.center", center=[45, 65], radius=3), q.step("sketch.finish")]
    steps += [
        q.step("carvepath.profile", name="Outline", profiles=picks("Outline", 1), tool="none", tool_diameter=6.35, side="outside", depth=3, pass_depth=1.5, ramp_angle_deg=0, feed=1500, plunge_feed=400, rpm=16000),
        q.step("carvepath.pocket", name="Recess", profiles=picks("Recess", 1), tool="none", tool_diameter=6.35, depth=2, pass_depth=1, stepover=0.4, feed=1500, plunge_feed=400, rpm=16000),
        q.step("carvepath.drilling", name="Holes", profiles=[{"type": "external_sketch_curve", "sketch": "Holes", "id": c} for c in ("c1", "c2")], tool="none", tool_diameter=6, depth=5, peck=2, feed=600, plunge_feed=300, rpm=12000),
        q.step("carvepath.v-carve", name="Sign", profiles=picks("Sign", 1), tool="none", bit_angle_deg=60, max_depth=3, feed=1200, plunge_feed=300, rpm=18000),
    ]
    return steps + [q.export(f"planar-{units}-{mode}", mode) for mode in ("toolpath", "tool", "job")]


for units in ("mm", "inch"):
    rc, _, log = p.run(f"inset-{units}", inset(p, units))
    check(rc == 0, f"inset {units} runs" + ("" if rc == 0 else f": {log[-600:]}"))
    if baseline:
        rc, _, log = p.run(f"planar-{units}", planar(p, units))
        check(rc == 0, f"planar matrix {units} runs" + ("" if rc == 0 else f": {log[-600:]}"))
if baseline:
    base = Profile("baseline", baseline)
    for units in ("mm", "inch"):
        save = [base.step("file.save", path=str(base.dir / "inset.sc"))] if units == "mm" else []
        rc, _, log = base.run(f"inset-{units}", inset(base, units) + save)
        check(rc == 0, f"baseline inset {units} runs")
        for tag in (f"inset-{units}-tp", f"inset-{units}-job"):
            check(files(p.dir / f"{tag}.zip") == files(base.dir / f"{tag}.zip"), f"{tag}: byte-identical to the baseline build")
        rc, _, log = base.run(f"planar-{units}", planar(base, units))
        check(rc == 0, f"baseline planar matrix {units} runs" + ("" if rc == 0 else f": {log[-600:]}"))
        for mode in ("toolpath", "tool", "job"):
            tag = f"planar-{units}-{mode}"
            a, b = files(p.dir / f"{tag}.zip"), files(base.dir / f"{tag}.zip")
            check(a == b and len(a) > 0, f"{tag}: {len(a)} file(s) byte-identical to the baseline build")
    # A whole-job file is titled with the design's name: compare both builds' exports of the saved file.
    rc, _, log = base.run("reopened", [base.export("reopened-tp"), base.export("reopened-job", "job")], base.dir / "inset.sc")
    check(rc == 0, "the baseline build reopens its design")
    rc, _, log = p.run("legacy", [p.export("legacy-tp"), p.export("legacy-job", "job")], base.dir / "inset.sc")
    check(rc == 0, "a design saved by the baseline build opens and exports")
    for tag in ("tp", "job"):
        check(files(p.dir / f"legacy-{tag}.zip") == files(base.dir / f"reopened-{tag}.zip"), f"legacy design inset-{tag}: byte-identical to the baseline build")

print(f"\n{len(failures)} failed" if failures else "\nall passed")
sys.exit(1 if failures else 0)
