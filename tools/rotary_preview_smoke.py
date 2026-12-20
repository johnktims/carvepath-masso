"""Wrapped toolpath preview in the real host. Run after tools/package.sh with solidcraft-cli
(0.63.0) on PATH, or CLI=/path/to/solidcraft-cli. Offline synthetic designs in an isolated profile.

Checks, against the exported program rather than the engine: every posted G1 endpoint
(X, A, Z) lies on the drawn wrapped cut at radius D/2 + Z and turn -A; cuts stay at a pass's
radius and run continuously over the seam; rapids rise radially and index at the clearance;
the cylinder, seam and axis sit where the developed drawing rolls up. Then redraw after a
diameter change, reopen, refusal of a wrap the post refuses, clearing the wrap, and a planar
design whose drawing gets no wrapped sketches.

--baseline-dist DIR: packages built from main; the flat drawings and exported files of the
planar and wrapped designs must be identical with both builds. --keep DIR keeps the designs.
"""
import argparse
import json
import math
import os
import pathlib
import re
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--baseline-dist", type=pathlib.Path, help="dist/ folder built from main")
parser.add_argument("--x-only-plugin", type=pathlib.Path, help="older X-only plugin ZIP for dropped Y setup recovery")
parser.add_argument("--keep", type=pathlib.Path, help="copy the saved designs into this folder")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
cli = os.environ.get("CLI", "solidcraft-cli")
D, R, LENGTH, HEIGHT, THICK = 50.8, 25.4, 152.4, 190.0, 25.4
ORIGIN = (10.0, 5.0)  # Job Setup's material corner: the developed drawing's X0 Y0 in the design
SEAM_CASE = [(20, 140), (100, 140), (80, 180), (20, 180)]  # seam case, design offset below


class Profile:
    def __init__(self, dist: pathlib.Path):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = pathlib.Path(self.tmp.name)
        for folder in ("images", "library", "plugins"):
            (self.dir / folder).mkdir()
        self.env = dict(os.environ, HOME=str(self.dir), XDG_DATA_HOME=str(self.dir / "data"), XDG_CONFIG_HOME=str(self.dir / "config"))
        self.base = [cli, "--plugins-dir", str(self.dir / "plugins"), "--keep-plugin-approvals"]
        self.approvals = {}
        for plugin in ("carvepath", "carvepath-exporter"):
            archive = str((dist / f"{plugin}.zip").resolve())
            review = self.command("plugin.install", {"path": archive, "dry_run": True})
            self.approvals[plugin] = review["approval"]
            params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
            if plugin == "carvepath":
                params["approve"] = {"folders": [
                    {"name": "images", "path": str(self.dir / "images"), "read": True, "write": False},
                    {"name": "library", "path": str(self.dir / "library"), "read": True, "write": True},
                ]}
            assert self.command("plugin.install", params)["installed"]

    def command(self, name, params):
        return json.loads(subprocess.check_output(self.base + ["exec", name, json.dumps(params)], text=True, env=self.env))

    def step(self, command, **params):
        if command.startswith("carvepath."):
            entry = command.split(".", 1)[1]
            return {"command": "plugin.run", "params": {
                "path": str(self.dir / "plugins" / "carvepath"), "entry": entry,
                "approval": self.approvals["carvepath"], "params": params}}
        return {"command": command, "params": params}

    def run(self, steps, design=None, save=None, ok=True):
        recipe = self.dir / "recipe.json"
        recipe.write_text(json.dumps({"commands": steps}))
        out = self.dir / "results.json"
        cmd = self.base + ["run", str(recipe), "--results", "--json-out", str(out)]
        if design:
            cmd += ["--in", str(self.dir / design)]
        if save:
            cmd += ["--save", str(self.dir / save)]
        proc = subprocess.run(cmd, capture_output=True, text=True, env=self.env)
        if ok:
            assert proc.returncode == 0, proc.stdout + proc.stderr
        results = json.loads(out.read_text()) if out.exists() else []
        out.unlink(missing_ok=True)
        return proc, results

    def export(self, design, name):
        zpath = self.dir / name
        self.run([self.step("file.export", path=str(zpath), format="carvepath-exporter.gcode")], design)
        with zipfile.ZipFile(zpath) as archive:
            return {n: archive.read(n).decode() for n in archive.namelist()}

    def sketches(self, design, names):
        """World points of each named sketch's 3D lines, as polylines joined end to end."""
        steps = [self.step("sketch.inspect", sketch=n) for n in names]
        steps.append(self.step("document.inspect", timeline="summary", bodies=False))
        _, results = self.run(steps, design)
        timeline = {f["name"] for f in results[-1]["timeline"]}
        return {n: polylines(r) for n, r in zip(names, results)}, timeline


def polylines(inspected):
    """The sketch's drawn 3D lines as polylines (segments joined where one ends at the next's start)."""
    segs = [(tuple(w["start"]), tuple(w["end"])) for w in inspected.get("wires", []) if w.get("arc") is None]
    lines = []
    for a, b in segs:
        if lines and dist(lines[-1][-1], a) < 1e-9:
            lines[-1].append(b)
        else:
            lines.append([a, b])
    return lines


def dist(a, b):
    return math.dist(a, b)


def same_lines(a, b, tol=1e-5):
    """Two drawings with the same polylines, point for point within `tol` mm (an inch program is
    read back from 8 decimals of an inch)."""
    return len(a) == len(b) and all(len(x) == len(y) and all(dist(p, q) <= tol for p, q in zip(x, y)) for x, y in zip(a, b))


def polar(p, diameter=D, axis="x"):
    """Distance from the cylinder's axis and the turn from the top towards the drawing's side."""
    side = p[1] - ORIGIN[1] if axis == "x" else p[0] - ORIGIN[0]
    dz = p[2] + diameter / 2
    return math.hypot(side, dz), math.degrees(math.atan2(side, dz)) % 360.0


def motions(code):
    """Posted motion words, (mode, {axis: value})."""
    out = []
    for line in code.splitlines():
        if line.startswith(("G0 ", "G1 ")):
            mode, *words = line.split()
            out.append((mode, {w[0]: float(w[1:]) for w in words}))
    return out


def design_steps(p, wrap, axis="x"):
    """The seam case on a cylinder along `axis`: along Y, developed X and Y are swapped."""
    case = SEAM_CASE if axis == "x" else [(y, x) for x, y in SEAM_CASE]
    corners = [[x + ORIGIN[0], y + ORIGIN[1]] for x, y in case]
    width, height = (LENGTH, HEIGHT) if axis == "x" else (HEIGHT, LENGTH)
    machine = dict(post="masso", return_home=False, tool_change="pause", safe_z=5, plunge_gap=2, output_units="mm",
                   spindle_start="wait", spindle_delay_s=2.5)
    if wrap:
        machine["wrap_diameter"] = wrap
        machine["wrap_axis"] = axis
    return [
        p.step("sketch.create", plane="XY", name="Seam"),
        p.step("sketch.line", points=corners, closed=True),
        p.step("sketch.finish"),
        p.step("carvepath.job-setup", units="mm", width=str(width), height=str(height), thickness=str(THICK),
               z_zero="surface", xy_datum="lower_left", material_x=str(ORIGIN[0]), material_y=str(ORIGIN[1])),
        p.step("carvepath.tool-library", action="new", name=f"preview-smoke-{wrap or 'planar'}-{axis}"),
        p.step("carvepath.material-setup", **machine),
        p.step("carvepath.profile", profiles=[{"type": "profile", "sketch": "Seam", "index": 0}], name="Wrap", tool="T1",
               side="on", ramp_angle_deg=0, depth=2.4, pass_depth=1.2),
    ]


def design_axis(design):
    """The axis the design's material was laid out for: Y recipes are saved as y-*.sc."""
    return "y" if design.startswith("y-") else "x"


FLAT, CUTS, RAPIDS, CYL, SEAM = "Wrap toolpath", "Wrap wrapped preview", "Wrap wrapped rapids", "Rotary cylinder", "Rotary seam"


def check_wrapped(p, design, nc, diameter, scale=1.0, axis="x", crossings_wanted=4, name="Wrap"):
    """`axis`: the cylinder's. Its posted axial word is that letter; the drawing's length along
    it is the material's size on that axis."""
    r = diameter / 2
    letter = axis.upper()
    k = 0 if axis == "x" else 1  # world coordinate along the axis
    width, height = (LENGTH, HEIGHT) if design_axis(design) == "x" else (HEIGHT, LENGTH)
    length = width if axis == "x" else height
    polar_ = lambda q: polar(q, diameter, axis)
    flat, cuts_name, rapids_name = f"{name} toolpath", f"{name} wrapped preview", f"{name} wrapped rapids"
    drawn, timeline = p.sketches(design, [cuts_name, rapids_name, CYL, SEAM])
    assert {flat, cuts_name, rapids_name, CYL, SEAM} <= timeline, timeline
    cuts, rapids = drawn[cuts_name], drawn[rapids_name]
    cut_pts = [q for line in cuts for q in line]
    assert cut_pts and rapids, "nothing drawn"
    # Radius: every drawn cut point (ticks too) at the plunge gap or a posted cutting depth.
    depths = {round(w["Z"] * scale, 6) for mode, w in motions(nc) if mode == "G1" and "Z" in w}
    radii = {round(r + 2.0, 6)} | {round(r + z, 6) for z in depths}
    if crossings_wanted is not None:  # the seam Profile has no ramps: every point at a level
        assert all(min(abs(polar_(q)[0] - x) for x in radii) < 1e-6 for q in cut_pts)
    else:  # ramps go between levels
        assert all(min(radii) - 1e-6 <= polar_(q)[0] <= max(radii) + 1e-6 for q in cut_pts)
    # Every posted G1 endpoint is on the drawing, at turn -A from the top.
    at = None
    feeds = 0
    for mode, w in motions(nc):
        at = {**(at or {}), **{key: v * scale if key in "XYZ" else v for key, v in w.items()}}
        assert set(at) <= {letter, "A", "Z", "F"}, f"only {letter}, A and Z move: {w}"
        if mode == "G1" and "A" in at and letter in at:
            turn = math.radians(-at["A"])
            radius = r + at["Z"]
            side, down = radius * math.sin(turn), -r + radius * math.cos(turn)
            if axis == "x":
                want = (ORIGIN[0] + at["X"], ORIGIN[1] + side, down)
            else:
                want = (ORIGIN[0] + side, ORIGIN[1] + at["Y"], down)
            assert min(dist(q, want) for q in cut_pts) < 1e-5, (mode, w, want)
            feeds += 1
    assert feeds >= 10, feeds
    # Continuous over the seam: the cut lines cross the top line, with no drawn step turning over 1°.
    crossings = 0
    for line in cuts:
        for a, b in zip(line, line[1:]):
            step = (polar_(b)[1] - polar_(a)[1] + 540) % 360 - 180
            assert abs(step) <= 1.0 + 1e-6, step
            crossings += abs(polar_(b)[1] - polar_(a)[1]) > 180
    # The seam case's 140 to 180 round crosses one turn (π × 50.8 = 159.59) on Ø50.8: each pass
    # crosses out and back. On Ø60 (188.50), or wrapped the other way round, it does not.
    assert crossings_wanted is None or crossings == crossings_wanted, f"seam crossings {crossings}, want {crossings_wanted}"
    # Rapids: index moves at the clearance.
    rapid_r = {round(polar_(q)[0], 4) for line in rapids for q in line}
    assert round(r + 5.0, 4) in rapid_r and round(r + 2.0, 4) in rapid_r, rapid_r
    # Seam: the top line, at the design's Z0, from the zero end to the far end of the material.
    seam = drawn[SEAM]
    far = list((ORIGIN[0], ORIGIN[1], 0.0))
    far[k] += length
    top = [line for line in seam if all(abs(q[2]) < 1e-9 for q in line)]
    assert any(dist(l[0], (ORIGIN[0], ORIGIN[1], 0)) < 1e-9 and dist(l[-1], far) < 1e-9 for l in top), seam
    # Cylinder: end rings at the surface radius, and the axis out past both ends.
    cyl = drawn[CYL]
    rings = [l for l in cyl if len(l) > 40 and all(abs(polar_(q)[0] - r) < 1e-6 for q in l)]
    assert sorted(round(l[0][k], 6) for l in rings) == [ORIGIN[k], ORIGIN[k] + length], rings
    line = [l for l in cyl if all(abs(polar_(q)[0]) < 1e-9 for q in l)]
    assert line and min(q[k] for q in line[0]) < ORIGIN[k] and max(q[k] for q in line[0]) > ORIGIN[k] + length
    return {CUTS: drawn[cuts_name], RAPIDS: drawn[rapids_name], CYL: drawn[CYL], SEAM: drawn[SEAM]}


p = Profile(workspace / "dist")
_, made = p.run(design_steps(p, D), save="wrapped.sc")
reply = made[-1]["result"]
assert reply["preview"]["sketch"] == FLAT
wrapped_reply = reply["preview"]["wrapped"]
assert wrapped_reply["cuts"] == CUTS and "not a material removal simulation" in wrapped_reply["note"], wrapped_reply
files = p.export("wrapped.sc", "wrapped.zip")
(nc,) = files.values()
assert "A-315.80350912" in nc and "A-406.03308316" in nc
first = check_wrapped(p, "wrapped.sc", nc, D)
print(f"Ø{D}: {sum(len(l) for l in first[CUTS])} cut and {sum(len(l) for l in first[RAPIDS])} rapid points match every posted G1 endpoint.")

# Reopen: the drawing and program are kept as they were.
again, _ = p.sketches("wrapped.sc", [CUTS, RAPIDS])
assert again[CUTS] == first[CUTS] and again[RAPIDS] == first[RAPIDS]
assert p.export("wrapped.sc", "again.zip") == files
print("Reopened: same wrapped drawing and same program.")

# Inch output: the same drawing, matching the inch program's endpoints.
p.run([p.step("carvepath.material-setup", output_units="inch"), p.step("carvepath.toolpath-redraw-changed")], "wrapped.sc", save="inch.sc")
(nc_in,) = p.export("inch.sc", "inch.zip").values()
assert "G20 G90 G17" in nc_in
inch = check_wrapped(p, "inch.sc", nc_in, D, scale=25.4)
assert same_lines(inch[CUTS], first[CUTS]) and same_lines(inch[RAPIDS], first[RAPIDS])
print("Inch output: the same wrapped drawing within 1e-5 mm, matching the inch program.")

# A wrapped Pocket (landed in #3) is drawn from its own posted program too.
_, res = p.run([p.step("carvepath.toolpaths-manage", action="remove", name="Wrap"),
                p.step("carvepath.pocket", profiles=[{"type": "profile", "sketch": "Seam", "index": 0}], name="Pocket", tool="T1", depth=1)],
               "wrapped.sc", save="pocket.sc")
assert res[-1]["result"]["preview"]["wrapped"]["cuts"] == "Pocket wrapped preview", res[-1]
_, timeline = p.sketches("pocket.sc", ["Pocket toolpath"])
assert "Pocket toolpath" in timeline and not ({FLAT, CUTS, RAPIDS} & timeline), "removing Wrap removed its drawings"
(nc_pocket,) = p.export("pocket.sc", "pocket.zip").values()
pocket = check_wrapped(p, "pocket.sc", nc_pocket, D, crossings_wanted=None, name="Pocket")
print(f"Wrapped Pocket: {sum(len(l) for l in pocket[CUTS])} cut points match every posted G1 endpoint.")

# A new diameter redraws the cylinder at once; the toolpath's wrapped drawing waits for Redraw.
_, res = p.run([p.step("carvepath.material-setup", wrap_diameter=60)], "wrapped.sc", save="d60.sc")
assert res[-1]["result"]["rotary_preview"]["cylinder"] == CYL
stale, _ = p.sketches("d60.sc", [CUTS, CYL])
assert stale[CUTS] == first[CUTS], "the wrapped drawing is stale until Redraw"
_, res = p.run([p.step("carvepath.toolpath-redraw-changed")], "d60.sc", save="d60-redrawn.sc")
assert "Wrap" in json.dumps(res[-1]["result"]), res
(nc60,) = p.export("d60-redrawn.sc", "d60.zip").values()
check_wrapped(p, "d60-redrawn.sc", nc60, 60.0, crossings_wanted=0)
print("Ø60: cylinder redrawn by Machine Setup, toolpath redrawn by Redraw changed, matching the new program.")

# Axis change X to Y: Machine Setup turns the cylinder along Y at once; Redraw changed wraps the
# same drawing the other way round (developed X now turns A, so this shape no longer crosses the
# seam), matching the Y/A/Z program.
_, res = p.run([p.step("carvepath.material-setup", wrap_axis="y")], "wrapped.sc", save="to-y.sc")
assert res[-1]["result"]["rotary_preview"]["cylinder"] == CYL
p.run([p.step("carvepath.toolpath-redraw-changed")], "to-y.sc", save="to-y-redrawn.sc")
(nc_y,) = p.export("to-y-redrawn.sc", "to-y.zip").values()
assert "G0 Y" in nc_y and "G1 X" not in nc_y
check_wrapped(p, "to-y-redrawn.sc", nc_y, D, axis="y", crossings_wanted=0)
# And back to X: the original drawing and program.
p.run([p.step("carvepath.material-setup", wrap_axis="x"), p.step("carvepath.toolpath-redraw-changed")], "to-y-redrawn.sc", save="back-x.sc")
back, _ = p.sketches("back-x.sc", [CUTS, RAPIDS])
assert back[CUTS] == first[CUTS] and back[RAPIDS] == first[RAPIDS]
assert p.export("back-x.sc", "back-x.zip") == files
print("Axis change: X to Y redraws along Y matching the Y/A/Z program; back to X restores the drawing and bytes.")

# A cylinder mounted along Y from the start: the seam case laid out along Y crosses the seam.
p.run(design_steps(p, D, "y"), save="y-wrapped.sc")
y_files = p.export("y-wrapped.sc", "y.zip")
(nc_yy,) = y_files.values()
assert "G0 Y" in nc_yy and "G1 X" not in nc_yy and "A-315.80350912" in nc_yy and "A-406.03308316" in nc_yy
y_first = check_wrapped(p, "y-wrapped.sc", nc_yy, D, axis="y")
y_again, _ = p.sketches("y-wrapped.sc", [CUTS, RAPIDS])
assert y_again[CUTS] == y_first[CUTS] and p.export("y-wrapped.sc", "y-again.zip") == y_files
p.run([p.step("carvepath.material-setup", output_units="inch"), p.step("carvepath.toolpath-redraw-changed")], "y-wrapped.sc", save="y-inch.sc")
(nc_yin,) = p.export("y-inch.sc", "y-inch.zip").values()
y_inch = check_wrapped(p, "y-inch.sc", nc_yin, D, scale=25.4, axis="y")
assert same_lines(y_inch[CUTS], y_first[CUTS])
print(f"Along Y: {sum(len(l) for l in y_first[CUTS])} cut points match every posted Y/A/Z endpoint, mm and inch; reopen identical.")

if args.x_only_plugin:
    # An older X-only plugin re-saves Job Setup and drops the Y axis. Restore through the current
    # explicit Machine Setup path, then compare the retained drawing to the restored Y program.
    q = Profile(workspace / "dist")
    q.run(design_steps(q, D, "y"), save="y-healthy.sc")
    original = q.export("y-healthy.sc", "y-healthy.zip")

    def replace_plugin(archive):
        archive = str(archive.resolve())
        review = q.command("plugin.install", {"path": archive, "dry_run": True})
        q.approvals["carvepath"] = review["approval"]
        assert q.command("plugin.install", {"path": archive, "approval": review["approval"],
                                            "archive": review["archive"], "replace": True,
                                            "approve": {"folders": [
                                                {"name": "images", "path": str(q.dir / "images"), "read": True, "write": False},
                                                {"name": "library", "path": str(q.dir / "library"), "read": True, "write": True},
                                            ]}})["installed"]

    replace_plugin(args.x_only_plugin)
    q.run([q.step("carvepath.job-setup", units="mm", width="190", height="152.4", thickness="25.4",
                  z_zero="surface", xy_datum="lower_left", material_x="10", material_y="5")],
          "y-healthy.sc", save="y-dropped.sc")
    replace_plugin(workspace / "dist/carvepath.zip")
    q.run([q.step("carvepath.material-setup", restore_y_wrap=True, wrap_axis="y", wrap_diameter=D)],
          "y-dropped.sc", save="y-restored.sc")
    assert q.export("y-restored.sc", "y-restored.zip") == original
    (restored_nc,) = original.values()
    check_wrapped(q, "y-restored.sc", restored_nc, D, axis="y")
    print("Dropped Y setup: explicit restore retains the Y sketch and restores byte-identical Y/A/Z output.")

# A cylinder the post refuses (over two turns) gets no wrapped drawing, and a note says why.
p.run([p.step("carvepath.material-setup", wrap_diameter=20)], "wrapped.sc", save="d20.sc")
_, res = p.run([p.step("carvepath.toolpath-redraw-changed")], "d20.sc", save="d20-redrawn.sc")
text = json.dumps(res[-1]["result"])
_, timeline = p.sketches("d20-redrawn.sc", [FLAT])
assert CUTS not in timeline and RAPIDS not in timeline and FLAT in timeline, (text, timeline)
print("Ø20: the post refuses it, so the wrapped drawing is removed; the flat drawing stays.")

# Planar again: the cylinder, seam and wrapped drawings go; the flat drawing stays.
p.run([p.step("carvepath.material-setup", wrap_diameter=0)], "wrapped.sc", save="flat.sc")
_, timeline = p.sketches("flat.sc", [FLAT])
assert FLAT in timeline and not ({CUTS, RAPIDS, CYL, SEAM} & timeline), timeline
print("Wrap cleared: only the flat drawing is left.")

# A planar design draws no wrapped sketches.
p.run(design_steps(p, None), save="planar.sc")
planar, timeline = p.sketches("planar.sc", [FLAT])
assert not ({CUTS, RAPIDS, CYL, SEAM} & timeline), timeline
planar_files = p.export("planar.sc", "planar.zip")
print("Planar design: flat drawing only.")


def timeline_of(profile, design):
    _, result = profile.run([profile.step("document.inspect", timeline="summary", bodies=False)], design)
    return {feature["name"] for feature in result[-1]["timeline"]}


# A second Profile keeps multi-operation export available. The first path's old wrapped
# sketches must be removed; both flat drawings still exist and the save succeeds.
_, result = p.run([p.step("carvepath.profile", profiles=[{"type": "profile", "sketch": "Seam", "index": 0}],
                          name="Second", tool="T1", side="on", depth=1)], "wrapped.sc", save="two.sc")
assert "no wrapped preview" in result[-1]["result"]["preview"]["wrapped"]["note"], result[-1]
assert {FLAT, "Second toolpath"} <= timeline_of(p, "two.sc")
assert not ({CUTS, RAPIDS, "Second wrapped preview", "Second wrapped rapids"} & timeline_of(p, "two.sc"))
two_files = p.export("two.sc", "two.zip")
assert two_files and all("G93" in program for program in two_files.values()), two_files
print("Two Profiles: both flat drawings remain, wrapped path sketches removed, and multi-operation export succeeds.")


# The reviewer found 120 passes (40 squares, three depths) exhausted the plugin's 256 host
# calls. An omitted wrapped drawing is acceptable here; saving and Redraw must still work.
squares = [[(15 + 12 * col, 12 + 12 * row), (21 + 12 * col, 12 + 12 * row),
            (21 + 12 * col, 18 + 12 * row), (15 + 12 * col, 18 + 12 * row)]
           for row in range(5) for col in range(8)]
many = [p.step("sketch.create", plane="XY", name="Many")]
many += [p.step("sketch.line", points=points, closed=True) for points in squares]
many += [p.step("sketch.finish")]
many += design_steps(p, D)[3:4] + [p.step("carvepath.tool-library", action="new", name="many-profile")] + design_steps(p, D)[5:6]
many += [p.step("carvepath.profile", profiles=[{"type": "profile", "sketch": "Many", "index": i} for i in range(40)], name="Many", tool="T1", side="on",
                ramp_angle_deg=0, depth=2.4, pass_depth=0.8)]
_, result = p.run(many, save="many.sc")
assert "no wrapped preview" in result[-1]["result"]["preview"]["wrapped"]["note"], result[-1]
assert "Many toolpath" in timeline_of(p, "many.sc")
assert not ({"Many wrapped preview", "Many wrapped rapids"} & timeline_of(p, "many.sc"))
many_nc = p.export("many.sc", "many.zip")
assert sum("G0 Z" in line for line in next(iter(many_nc.values())).splitlines()) >= 120
p.run([p.step("carvepath.material-setup", output_units="inch"),
       p.step("carvepath.toolpath-redraw-changed")], "many.sc", save="many-inch.sc")
assert "Many toolpath" in timeline_of(p, "many-inch.sc")
assert not ({"Many wrapped preview", "Many wrapped rapids"} & timeline_of(p, "many-inch.sc"))
print("120-pass X Profile: save, export and inch redraw completed with flat drawing and no partial wrapped sketch.")


# Dense pockets must never leave a plausible but truncated or over-coarsened blue path.
for tool_diameter in (3.175, 1):
    dense = [p.step("sketch.create", plane="XY", name="Dense"),
             p.step("sketch.line", points=[(15, 10), (157, 10), (157, 155), (15, 155)], closed=True),
             p.step("sketch.finish")]
    dense += design_steps(p, D)[3:4] + [p.step("carvepath.tool-library", action="new", name=f"dense-pocket-{tool_diameter}")] + design_steps(p, D)[5:6]
    dense += [p.step("carvepath.pocket", profiles=[{"type": "profile", "sketch": "Dense", "index": 0}], name="Dense", tool="T1",
                     tool_diameter=tool_diameter, depth=3, pass_depth=1.5, stepover=0.3)]
    design = f"dense-{tool_diameter}.sc"
    _, result = p.run(dense, save=design)
    assert "no wrapped preview" in result[-1]["result"]["preview"]["wrapped"]["note"], result[-1]
    assert "Dense toolpath" in timeline_of(p, design)
    assert not ({"Dense wrapped preview", "Dense wrapped rapids"} & timeline_of(p, design))
    assert p.export(design, f"dense-{tool_diameter}.zip")
print("Dense pockets: complete flat drawing and export; no incomplete or over-coarsened wrapped sketch.")

if args.baseline_dist:
    b = Profile(args.baseline_dist)
    b.run(design_steps(b, None), save="planar.sc")
    b.run(design_steps(b, D), save="wrapped.sc")
    b.run(design_steps(b, D, "y"), save="y-wrapped.sc")
    for design in ("planar.sc", "wrapped.sc", "y-wrapped.sc"):
        theirs, _ = b.sketches(design, [FLAT])
        ours, _ = p.sketches(design, [FLAT])
        assert theirs[FLAT] == ours[FLAT], design
    assert b.export("planar.sc", "planar.zip") == planar_files
    assert b.export("wrapped.sc", "wrapped.zip") == files
    assert b.export("y-wrapped.sc", "y.zip") == y_files
    print("Baseline: flat drawings and exported files identical to the baseline build: planar, X and Y wraps.")

# All suggested drawing names are legal user sketch names. They must survive setup, Profile save,
# reopen, redraw, clearing the wrap and removing the toolpath, including a name later reused after
# its formerly owned generated sketch was deleted. This also exercises the no-delete legacy path:
# an unregistered sketch is ambiguous regardless of its name.
c = Profile(workspace / "dist")
user_names = ["Rotary cylinder", "Rotary seam", "Job material", "Wrap toolpath",
              "Wrap wrapped preview", "Wrap wrapped rapids"]
collision_steps = []
for i, name in enumerate(user_names):
    x, y = 20 + 2 * i, 20 + 2 * i
    collision_steps += [c.step("sketch.create", plane="XY", name=name),
                        c.step("sketch.line", points=[(x, y), (x + 20, y), (x + 20, y + 20), (x, y + 20)], closed=True),
                        c.step("sketch.finish")]
collision_steps += [
    c.step("carvepath.job-setup", units="mm", width="100", height="100", thickness="20",
           z_zero="surface", xy_datum="lower_left"),
    c.step("carvepath.tool-library", action="new", name="preview-collisions"),
    c.step("carvepath.material-setup", post="masso", return_home=False, tool_change="pause",
           safe_z=5, plunge_gap=2, output_units="mm", wrap_diameter=D, wrap_axis="x"),
    c.step("carvepath.profile", profiles=[{"type": "profile", "sketch": "Rotary cylinder", "index": 0}],
           name="Wrap", tool="T1", side="on", depth=1),
]
_, collision_result = c.run(collision_steps, save="collisions.sc")
material_name = collision_result[-4]["result"]["preview"]
cylinder_name = collision_result[-2]["result"]["rotary_preview"]["cylinder"]
seam_name = collision_result[-2]["result"]["rotary_preview"]["seam"]
shown = collision_result[-1]["result"]["preview"]
generated = {material_name, cylinder_name, seam_name, shown["sketch"],
             shown["wrapped"]["cuts"], shown["wrapped"]["rapids"]}
assert generated.isdisjoint(user_names) and len(generated) == 6, generated


def snapshot(profile, design):
    _, result = profile.run([profile.step("document.inspect", timeline="summary", bodies=False)], design)
    return result[-1]


original_users = {s["name"]: s["id"] for s in snapshot(c, "collisions.sc")["sketches"] if s["name"] in user_names}
assert set(original_users) == set(user_names)
assert all(c.run([c.step("sketch.inspect", sketch=name)], "collisions.sc")[1][-1]["profiles"] for name in user_names)
collision_nc = c.export("collisions.sc", "collisions.zip")
assert collision_nc and "G93" in next(iter(collision_nc.values()))
assert {s["name"]: s["id"] for s in snapshot(c, "collisions.sc")["sketches"] if s["name"] in user_names} == original_users

# Reuse a previously generated name as a user sketch after its ID is gone. The stale registry
# record cannot authorize deletion of the new feature, even if its name is identical.
seam_id = next(s["id"] for s in snapshot(c, "collisions.sc")["sketches"] if s["name"] == seam_name)
c.run([c.step("timeline.delete", feature=seam_id), c.step("sketch.create", plane="XY", name=seam_name),
       c.step("sketch.line", points=[(5, 5), (15, 5), (15, 15), (5, 15)], closed=True),
       c.step("sketch.finish")], "collisions.sc", save="collision-reused.sc")
replacement_id = next(s["id"] for s in snapshot(c, "collision-reused.sc")["sketches"] if s["name"] == seam_name)
c.run([c.step("carvepath.material-setup", wrap_diameter=60), c.step("carvepath.toolpath-redraw-changed")],
      "collision-reused.sc", save="collision-redrawn.sc")
redrawn = snapshot(c, "collision-redrawn.sc")
assert {s["name"]: s["id"] for s in redrawn["sketches"] if s["name"] in user_names} == original_users
assert next(s["id"] for s in redrawn["sketches"] if s["name"] == seam_name) == replacement_id
assert "Rotary seam (Carvepath 3)" in {s["name"] for s in redrawn["sketches"]}
c.run([c.step("carvepath.material-setup", wrap_diameter=0), c.step("carvepath.toolpaths-manage", action="remove", name="Wrap")],
      "collision-redrawn.sc", save="collision-cleared.sc")
cleared = snapshot(c, "collision-cleared.sc")
assert {s["name"]: s["id"] for s in cleared["sketches"] if s["name"] in user_names} == original_users
assert next(s["id"] for s in cleared["sketches"] if s["name"] == seam_name) == replacement_id
assert not ({cylinder_name, shown["sketch"], shown["wrapped"]["cuts"], shown["wrapped"]["rapids"],
             "Rotary seam (Carvepath 3)"} & {s["name"] for s in cleared["sketches"]})
print("Colliding user sketches: all six keep their IDs and geometry through save, reopen, redraw and cleanup; a reused generated name is never deleted by its stale ID.")

if args.keep:
    args.keep.mkdir(parents=True, exist_ok=True)
    for design in ("wrapped.sc", "d60-redrawn.sc", "to-y-redrawn.sc", "y-wrapped.sc", "planar.sc"):
        (args.keep / design).write_bytes((p.dir / design).read_bytes())
print("Wrapped preview smoke passed.")
