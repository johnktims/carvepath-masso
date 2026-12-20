"""Run after tools/package.sh with solidcraft-cli on PATH. Offline synthetic design only."""
import argparse
import math
import os
import tempfile
import zipfile
import json
import pathlib
import subprocess

parser = argparse.ArgumentParser()
parser.add_argument("--planar-exporter", type=pathlib.Path, help="Exporter ZIP built at the planar revision for downgrade testing")
parser.add_argument("--x-only-exporter", type=pathlib.Path, help="Exporter ZIP built at the X-only revision (cylinders along X only)")
parser.add_argument("--pre-sheet-exporter", type=pathlib.Path, action="append",
                    help="Exporter ZIP built at main before the one-turn limit; repeatable")
parser.add_argument("--main-plugin", type=pathlib.Path, help="Carvepath ZIP built at main before the one-turn limit, to save designs as main did")
parser.add_argument("--x-only-plugin", type=pathlib.Path, help="Plugin ZIP built at the X-only revision, used with --x-only-exporter")
parser.add_argument("--planar-plugin", type=pathlib.Path, help="Plugin ZIP built at the planar revision, for a Machine Setup that drops the whole wrap")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library", "plugins"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))
cli = os.environ.get("CLI", "solidcraft-cli")
base = [str(cli), "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]

def command(name, params):
    return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True))

approvals = {}
def install(plugin, path):
    archive = str(path.resolve())
    review = command("plugin.install", {"path": archive, "dry_run": True})
    approvals[plugin] = review["approval"]
    params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
    if plugin == "carvepath":
        params["approve"] = {"folders": [
            {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
            {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
        ]}
    result = command("plugin.install", params)
    assert result["installed"], result

for plugin in ("carvepath", "carvepath-exporter"):
    install(plugin, workspace / f"dist/{plugin}.zip")

def step(command, **params):
    if command.startswith("carvepath."):
        plugin, entry = command.split(".")
        return {"command": "plugin.run", "params": {
            "path": str(scratch / "plugins" / plugin), "entry": entry,
            "approval": approvals[plugin], "params": params,
        }}
    return {"command": command, "params": params}

def reopen(design, commands, save=None):
    recipe.write_text(json.dumps({"commands": commands}))
    cmd = base + ["run", str(recipe), "--in", str(scratch / design), "--results"]
    if save:
        cmd.extend(["--save", str(scratch / save)])
    return subprocess.run(cmd, capture_output=True, text=True)

def export(name):
    return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode")

path_name = "org.carvepath.setup"
steps = [
    step("sketch.create", plane="XY", name="MASSO Smoke"),
    step("sketch.rectangle.two_point", p0=[25, 150], p1=[125, 170]),
    step("sketch.finish"),
    step("carvepath.job-setup", units="mm", width="150", height="180", thickness="12", z_zero="surface", xy_datum="lower_left"),
    step("carvepath.tool-library", action="new", name="masso-smoke"),
    step("carvepath.material-setup", post="masso", wrap_diameter=50.8, return_home=False, tool_change="pause", safe_z=5, output_units="mm", spindle_start="wait", spindle_delay_s=2.5),
    step("carvepath.profile", profiles=[{"type":"profile", "sketch":"MASSO Smoke", "index":0}], name=path_name, tool="T1", side="on", ramp_angle_deg=0, depth=3, pass_depth=1.5),
    step("file.export", path=str(scratch / "mm.zip"), format="carvepath-exporter.gcode"),
]
recipe = scratch / "job.json"
recipe.write_text(json.dumps({"commands": steps}, indent=2))
subprocess.run(base + ["run", str(recipe), "--results", "--save", str(scratch / "initial.sc"), "--json-out", str(scratch / "results.json")], check=True)

# A path name can equal the setup metadata key. Save each edit separately so
# the unit switch cannot repair a lost rotary tag before the downgrade check.
move = step("carvepath.toolpaths-manage", action="move", name=path_name, position=1)
reopen("initial.sc", [move], "moved.sc").check_returncode()
reopen("moved.sc", [export("moved.zip")]).check_returncode()
switch = step("carvepath.material-setup", output_units="inch")
reopen("moved.sc", [switch], "masso-smoke.sc").check_returncode()
reopen("masso-smoke.sc", [export("inch.zip")]).check_returncode()

# A malformed setup must fail before a move or units edit can replace metadata.
broken = step("document.metadata.set", values={"org.carvepath.setup": {"machine": {"wrap_diameter": "bad"}}})
reopen("initial.sc", [broken], "broken.sc").check_returncode()
for edit in (move, switch):
    result = reopen("broken.sc", [edit], "unexpected.sc")
    assert result.returncode and "invalid Carvepath setup" in result.stdout + result.stderr, result
    assert not (scratch / "unexpected.sc").exists()

def motions(unit):
    with zipfile.ZipFile(scratch / f"{unit}.zip") as archive:
        name, = archive.namelist()
        code = archive.read(name).decode()
    assert ("G21" if unit in ("mm", "moved") else "G20") + " G90 G17\nM05\nG94" in code
    assert "G4 P2500\nG93" in code and code.endswith("M05\nG94\nM30\n")
    moves = []
    for line in code.splitlines():
        if line.startswith(("G0 ", "G1 ")):
            mode, *words = line.split()
            axes = {w[0]: float(w[1:]) for w in words}
            assert "Y" not in axes and (mode == "G0" or axes["F"] > 0)
            moves.append((mode, axes))
    angles = [a["A"] for _, a in moves if "A" in a]
    assert -384 < min(angles) < -383 and -339 < max(angles) < -338
    assert sum(mode == "G0" and "A" in a for mode, a in moves) == 2
    return moves

assert motions("moved") == motions("mm")
for (mode, mm), (other, inch) in zip(motions("mm"), motions("inch"), strict=True):
    assert mode == other and mm.keys() == inch.keys()
    for key, value in mm.items():
        assert abs(value - inch[key] * (25.4 if key in ("X", "Z") else 1)) < 2e-7

# Reopen the saved design. This smaller cylinder would exceed the permitted two turns.
blocked = scratch / "blocked.zip"
result = reopen("masso-smoke.sc", [step("carvepath.material-setup", wrap_diameter=20), export(blocked.name)])
assert result.returncode and not blocked.exists() and "-720" in result.stdout + result.stderr, result
print("MASSO wrapped profile passed in mm and inches. Out-of-range export refused.")

# The same flow on a cylinder along Y. Developed X crosses the seam (159.59 mm) both ways.
y_steps = [
    step("sketch.create", plane="XY", name="MASSO Y"),
    step("sketch.rectangle.two_point", p0=[140, 20], p1=[180, 100]),
    step("sketch.finish"),
    step("carvepath.job-setup", units="mm", width="190", height="152.4", thickness="12", z_zero="surface", xy_datum="lower_left"),
    step("carvepath.tool-library", action="new", name="masso-y"),
    step("carvepath.material-setup", post="masso", wrap_diameter=50.8, wrap_axis="y", return_home=False, tool_change="pause", safe_z=5, output_units="mm", spindle_start="wait", spindle_delay_s=2.5),
    step("carvepath.profile", profiles=[{"type":"profile", "sketch":"MASSO Y", "index":0}], name="Band", tool="T1", side="on", ramp_angle_deg=0, depth=3, pass_depth=1.5),
    export("ymm.zip"),
]
recipe.write_text(json.dumps({"commands": y_steps}))
subprocess.run(base + ["run", str(recipe), "--results", "--save", str(scratch / "y.sc")], check=True)

# A wrapped Pocket on the same Y cylinder, for the restore after an older build's drop.
pocket_steps = y_steps[:4] + [step("carvepath.tool-library", action="new", name="masso-y-pocket"), y_steps[5],
    step("carvepath.pocket", profiles=[{"type":"profile", "sketch":"MASSO Y", "index":0}], name="Y Pocket", tool="T1",
         tool_diameter=6, depth=2, pass_depth=1, stepover=0.4, feed=1500, plunge_feed=400, rpm=12000, style="offset", ramp_angle_deg=0),
    export("ypocket.zip")]
recipe.write_text(json.dumps({"commands": pocket_steps}))
subprocess.run(base + ["run", str(recipe), "--results", "--save", str(scratch / "y-pocket.sc")], check=True)

def program(name):
    with zipfile.ZipFile(scratch / name) as archive:
        entry, = archive.namelist()
        return archive.read(entry).decode()

def y_motions(name, inch=False):
    code = program(name)
    assert ("G20" if inch else "G21") + " G90 G17\nM05\nG94" in code and "G4 P2500\nG93" in code
    assert "( Y cylinder diameter 50.8 mm, surface Z0, X0 = A0, +X = -A," in code
    assert code.count("G93") == 1 and code.endswith("M05\nG94\nM30\n")
    k = 25.4 if inch else 1
    moves, at, indexes = [], {}, 0
    for line in code.splitlines():
        if line.startswith(("G0 ", "G1 ")):
            mode, *words = line.split()
            axes = {w[0]: float(w[1:]) * (k if w[0] in "YZ" else 1) for w in words}
            assert "X" not in axes and (mode == "G0" or axes["F"] > 0)
            if mode == "G0" and "A" in axes:
                assert abs(at.get("Z", 0) - 5) < 1e-6, "index only at clearance"
                indexes += 1
            at.update(axes)
            if mode == "G1":
                assert at["Z"] <= 1e-9 and at["Z"] >= -3 - 1e-6
            moves.append((mode, dict(at)))
    cut = [m for mode, m in moves if mode == "G1" and "A" in m]
    assert min(m["Y"] for m in cut) > 20 - 1e-6 and max(m["Y"] for m in cut) < 100 + 1e-6
    angles = [m["A"] for m in cut]
    assert -406.04 < min(angles) < -406.03 and -315.81 < max(angles) < -315.80
    assert any(a > -360 for a in angles) and any(a < -360 for a in angles)
    assert min(m["Z"] for _, m in moves) > -3 - 1e-6
    assert indexes == 2, "one index per pass"
    return moves

def same(a, b):
    assert len(a) == len(b)
    for (m1, p1), (m2, p2) in zip(a, b):
        assert m1 == m2 and p1.keys() == p2.keys()
        assert all(abs(p1[key] - p2[key]) < 2e-7 * 25.4 for key in p1)

metric = y_motions("ymm.zip")
reopen("y.sc", [export("y-reopened.zip")]).check_returncode()
assert program("y-reopened.zip") == program("ymm.zip")
reopen("y.sc", [step("carvepath.material-setup", output_units="inch")], "y-inch.sc").check_returncode()
reopen("y-inch.sc", [export("yin.zip")]).check_returncode()
same(metric, y_motions("yin.zip", inch=True))

# Switching the saved design to X rewrites the tag; switching back restores the Y program.
reopen("y.sc", [step("carvepath.material-setup", wrap_axis="x")], "y-as-x.sc").check_returncode()
reopen("y-as-x.sc", [export("y-as-x.zip")]).check_returncode()
as_x = program("y-as-x.zip")
assert "( X cylinder" in as_x and not any(l.startswith(("G0 Y", "G1 Y")) or " Y" in l for l in as_x.splitlines() if l[:1] == "G")
reopen("y-as-x.sc", [step("carvepath.material-setup", wrap_axis="y")], "y-back.sc").check_returncode()
reopen("y-back.sc", [export("y-back.zip")]).check_returncode()
assert program("y-back.zip") == program("ymm.zip")

# A smaller cylinder exceeds two turns along developed X: refused without output.
blocked = scratch / "y-blocked.zip"
result = reopen("y.sc", [step("carvepath.material-setup", wrap_diameter=20), export(blocked.name)])
assert result.returncode and not blocked.exists() and "-720" in result.stdout + result.stderr, result
print("Cylinder along Y passed in mm and inches, reopened, switched axis and back. Out-of-range export refused.")

# The sheet around the cylinder is one turn (159.593 mm on 50.8 mm), whatever was typed, and a
# closed shape more than one turn around is refused before any file is written.
def wrap_band(top, height, units="mm", bottom=10, diameter=50.8, axis="x"):
    # Along Y the same band is transposed: developed X turns A and the cylinder's length is Y.
    corners = ([20, bottom], [100, top]) if axis == "x" else ([bottom, 20], [top, 100])
    size = dict(width="152.4", height=str(height)) if axis == "x" else dict(width=str(height), height="152.4")
    return [
        step("sketch.create", plane="XY", name="Tall"),
        step("sketch.rectangle.two_point", p0=corners[0], p1=corners[1]),
        step("sketch.finish"),
        step("carvepath.job-setup", units="mm", thickness="25.4", z_zero="surface", xy_datum="lower_left", **size),
        step("carvepath.material-setup", post="masso", tool_change="pause", safe_z=5, plunge_gap=2, output_units=units,
             spindle_start="wait", spindle_delay_s=2.5, return_home=False, wrap_diameter=diameter, wrap_axis=axis),
        step("carvepath.profile", profiles=[{"type": "profile", "sketch": "Tall", "index": 0}], name="Band", tool="none",
             tool_diameter=3.175, side="on", depth=2.4, pass_depth=1.2, feed=2740, plunge_feed=800, rpm=18000),
    ]

def build(name, commands):
    recipe.write_text(json.dumps({"commands": commands}))
    return subprocess.run(base + ["run", str(recipe), "--results", "--save", str(scratch / name)], capture_output=True, text=True)

def a_range(name):
    angles = [float(w[1:]) for l in program(name).splitlines() if l.startswith("G1 ") for w in l.split() if w[0] == "A"]
    return round(max(angles), 3), round(min(angles), 3)

# Each save this build makes here, for the older exporters below. Overlapping ones have no
# program of their own: an older exporter must refuse them.
new_saves, overlapping = [], []
summary = step("carvepath.toolpaths-manage", action="list", summary=True)
for axis in ("x", "y"):
    p = "" if axis == "x" else "y-"
    for units in ("mm", "inch"):
        over = scratch / f"{p}over-{units}.zip"
        build(f"{p}over-{units}.sc", wrap_band(180, 190, units, axis=axis)).check_returncode()
        result = reopen(f"{p}over-{units}.sc", [export(over.name)])
        out = result.stdout + result.stderr
        assert result.returncode and not over.exists(), result
        assert "Band: a closed shape spans 170.000 mm" in out and "by 10.407 mm (23.476°)" in out, out[-800:]
        build(f"{p}fits-{units}.sc", wrap_band(169, 190, units, axis=axis) + [export(f"{p}fits-{units}.zip")]).check_returncode()
        assert a_range(f"{p}fits-{units}.zip") == (-22.557, -381.22), a_range(f"{p}fits-{units}.zip")
        reopen(f"{p}fits-{units}.sc", [export(f"{p}fits-{units}-again.zip")]).check_returncode()
        assert program(f"{p}fits-{units}-again.zip") == program(f"{p}fits-{units}.zip")
        # Typed 100 or 190, the sheet is one turn: Job Setup's summary, and the same program.
        build(f"{p}short-{units}.sc", wrap_band(60, 100, units, axis=axis) + [export(f"{p}short-{units}.zip")]).check_returncode()
        build(f"{p}short-derived-{units}.sc", wrap_band(60, 159.593, units, axis=axis) + [export(f"{p}short-derived-{units}.zip")]).check_returncode()
        assert program(f"{p}short-{units}.zip") == program(f"{p}short-derived-{units}.zip")
        build(f"{p}seam-{units}.sc", wrap_band(180, 190, units, bottom=140, axis=axis) + [export(f"{p}seam-{units}.zip")]).check_returncode()
        assert a_range(f"{p}seam-{units}.zip")[1] < -360 < a_range(f"{p}seam-{units}.zip")[0]
        overlapping.append(f"{p}over-{units}")
        new_saves += [f"{p}{n}-{units}" for n in ("fits", "short", "short-derived", "seam")]
    assert len(program(f"{p}fits-mm.zip").splitlines()) == len(program(f"{p}fits-inch.zip").splitlines())
result = reopen("short-mm.sc", [summary])
assert "152.4 mm x 159.593 mm x 25.4 mm" in result.stdout, result.stdout[-1500:]
result = reopen("y-short-mm.sc", [summary])
assert "159.593 mm x 152.4 mm x 25.4 mm" in result.stdout, result.stdout[-1500:]
# A new diameter resizes the sheet and changes the program; the saved typed size is kept.
result = reopen("short-mm.sc", [step("carvepath.material-setup", wrap_diameter=40), summary, export("short-40.zip")])
assert result.returncode == 0 and "152.4 mm x 125.664 mm x 25.4 mm" in result.stdout, result.stdout[-1500:]
assert program("short-40.zip") != program("short-mm.zip")
# Turning the wrap off brings back the typed 100 mm height; turning it on again, one turn.
result = reopen("short-mm.sc", [step("carvepath.material-setup", wrap_diameter=0), summary], "short-flat.sc")
assert result.returncode == 0 and "152.4 mm x 100 mm x 25.4 mm" in result.stdout, result.stdout[-1500:]
result = reopen("short-flat.sc", [step("carvepath.material-setup", wrap_diameter=50.8), summary, export("short-rewrapped.zip")])
assert result.returncode == 0 and "152.4 mm x 159.593 mm x 25.4 mm" in result.stdout, result.stdout[-1500:]
assert program("short-rewrapped.zip") == program("short-mm.zip")
# Draw the material: the one-turn sheet, and its two seams running past both ends.
for axis, sheet in (("x", [152.4, 159.5929]), ("y", [159.5929, 190.0])):
    recipe.write_text(json.dumps({"commands": [
        step("carvepath.material-setup", post="masso", wrap_diameter=50.8, wrap_axis=axis, tool_change="pause", return_home=False),
        step("carvepath.job-setup", units="mm", width="152.4", height="190", thickness="25.4"),
        step("sketch.inspect", sketch="Job material"),
    ]}))
    subprocess.run(base + ["run", str(recipe), "--results", "--json-out", str(scratch / "draw.json")], check=True, capture_output=True)
    _, drawn, inspected = json.loads((scratch / "draw.json").read_text())
    assert drawn["result"]["material"][:2] == sheet, drawn
    around = 1 if axis == "x" else 0
    seams = [w for w in inspected.get("result", inspected)["wires"] if w["start"][2] == 0 == w["end"][2]
             and w["start"][around] == w["end"][around] and (w["start"][1 - around] < 0 or w["end"][1 - around] < 0)]
    assert sorted(round(w["start"][around], 3) for w in seams) == [0.0, 159.593], seams

# Machine Setup alone redraws a drawn material: a new diameter, the other axis, and wrap off,
# which brings back the typed 152.4 x 190 stock with no seams.
def drawing(commands):
    recipe.write_text(json.dumps({"commands": commands + [step("sketch.inspect", sketch="Job material")]}))
    subprocess.run(base + ["run", str(recipe), "--results", "--json-out", str(scratch / "draw.json")], check=True, capture_output=True)
    replies = json.loads((scratch / "draw.json").read_text())
    wires = replies[-1].get("result", replies[-1])["wires"]
    top = [w for w in wires if w["start"][2] == 0 == w["end"][2]]
    corner = [max(max(w["start"][i], w["end"][i]) for w in top) for i in (0, 1)]
    # Seams run past the stock's ends; nothing else on the top face does.
    # (The XY arrows at X0 Y0 dip below 0 too, but are short.)
    seams = [w for w in top if min(w["start"][0], w["end"][0], w["start"][1], w["end"][1]) < 0
             and math.dist(w["start"], w["end"]) > 50]
    return replies[-2]["result"], [round(v, 3) for v in corner], len(seams)

setup_steps = [
    step("carvepath.material-setup", post="masso", wrap_diameter=50.8, tool_change="pause", return_home=False),
    step("carvepath.job-setup", units="mm", width="152.4", height="190", thickness="25.4"),
]
_, corner, seams = drawing(setup_steps)
assert (corner, seams) == ([167.64, 159.593], 2), (corner, seams)
for change, size, count in (
    (dict(wrap_diameter=40), [164.966, 125.664], 2),
    (dict(wrap_axis="y"), [159.593, 205.959], 2),
    (dict(wrap_diameter=0), [152.4, 190.0], 0),
):
    reply, corner, seams = drawing(setup_steps + [step("carvepath.material-setup", **change)])
    assert reply["preview"] == "Job material", (change, reply)
    assert (corner, seams) == (size, count), (change, corner, seams)
    if not count:
        assert "152.4 mm x 190 mm x 25.4 mm" == reply["summary"]["material"] and "wrap" not in reply["summary"], reply
print("One-turn sheet in mm and inches, along X and Y: overlap refused without output, one-turn shape and seam crossing exported, typed sheet ignored, seams drawn and redrawn by Machine Setup, planar stock restored without seams.")

if args.main_plugin:
    # Designs saved by main, with whatever sheet they typed, export the same motion here.
    install("carvepath", args.main_plugin)
    for name, top, height, bottom in (("main-short", 60, 100, 10), ("main-seam", 180, 190, 140), ("main-fits", 169, 190, 10)):
        build(f"{name}.sc", wrap_band(top, height, bottom=bottom)).check_returncode()
        reopen(f"{name}.sc", [export(f"{name}.zip")]).check_returncode()
    install("carvepath", workspace / "dist/carvepath.zip")
    print("Saved three wrapped designs with the main build.")
# Saves made before any toolpath: Machine Setup is the last step. Older builds open these.
def empty_save(name, **machine):
    library = step("carvepath.tool-library", action="new", name="masso-" + name.removesuffix(".sc"))
    steps = y_steps[:4] + [library, step("carvepath.material-setup", post="masso", return_home=False, tool_change="pause", safe_z=5, output_units="mm", spindle_start="wait", spindle_delay_s=2.5, **machine)]
    recipe.write_text(json.dumps({"commands": steps}))
    subprocess.run(base + ["run", str(recipe), "--results", "--save", str(scratch / name)], check=True)

empty_save("empty-y.sc", wrap_diameter=50.8, wrap_axis="y")
empty_save("empty-x.sc", wrap_diameter=50.8)
empty_save("empty-flat.sc", wrap_diameter=0)
# Built per use: a plugin step carries the approval of the build installed at the time.
def band():
    return step("carvepath.profile", profiles=[{"type":"profile", "sketch":"MASSO Y", "index":0}], name="Band", tool="T1", side="on", ramp_angle_deg=0, depth=3, pass_depth=1.5)
# The candidate's own output for each, to compare the older build's controls with.
for design in ("empty-y", "empty-x", "empty-flat"):
    reopen(f"{design}.sc", [band(), export(f"{design}-candidate.zip")]).check_returncode()
assert program("empty-y-candidate.zip") == program("ymm.zip")
assert "( X cylinder" in program("empty-x-candidate.zip") and "G93" not in program("empty-flat-candidate.zip")

if args.planar_exporter:
    # Keep the original file unchanged. Switch modes on copies without recreating the profile.
    saved = "masso-smoke.sc"
    original = (scratch / saved).read_bytes()
    reopen(saved, [export("reopened.zip")]).check_returncode()
    assert motions("reopened") == motions("inch")
    reopen(saved, [step("carvepath.material-setup", wrap_diameter=0)], "flat.sc").check_returncode()
    reopen("flat.sc", [step("carvepath.material-setup", wrap_diameter=50.8)], "rewrapped.sc").check_returncode()

    install("carvepath-exporter", args.planar_exporter)
    for design in ("initial.sc", "moved.sc", saved, "rewrapped.sc", "y.sc", "y-inch.sc", "y-back.sc", "empty-y.sc"):
        result = reopen(design, [export("downgraded.zip")])
        assert result.returncode and "toolpath list" in result.stdout + result.stderr, result
        assert not (scratch / "downgraded.zip").exists()
    assert (scratch / saved).read_bytes() == original

    # A working planar export rules out a broken install or a missing approval.
    reopen("flat.sc", [export("flat.zip")]).check_returncode()
    with zipfile.ZipFile(scratch / "flat.zip") as archive:
        name, = archive.namelist()
        flat = archive.read(name).decode()
        assert "G1 X" in flat and " Y" in flat and "G93" not in flat
    print("Planar exporter refused all eight rotary saves, including the empty Y save, without output and exported the planar copy.")

def older_exporter_on_new_saves(label):
    """With an exporter from before the sheet followed the diameter installed: each save this
    build made either exports this build's exact program or is refused before writing. One whose
    closed shape overlaps itself is always refused."""
    counts = {"same": 0, "refused": 0}
    for name in new_saves + overlapping:
        assert (scratch / f"{name}.sc").exists(), f"missing saved design: {name}"
        out = scratch / f"{name}-{label}.zip"
        result = reopen(f"{name}.sc", [export(out.name)])
        if result.returncode:
            assert not out.exists(), (label, name)
            counts["refused"] += 1
        else:
            assert name not in overlapping, f"{label} wrote the self-overlapping {name}"
            assert program(out.name) == program(f"{name}.zip"), (label, name)
            counts["same"] += 1
    return counts

if args.x_only_exporter:
    install("carvepath-exporter", args.x_only_exporter)
    # Saves along X keep the base format. The initial design crosses the seam past the one-turn
    # sheet this build saves, so the X-only exporter refuses it rather than writing it.
    result = reopen("initial.sc", [export("x-only.zip")])
    assert result.returncode and not (scratch / "x-only.zip").exists(), result
    for design in ("y.sc", "y-inch.sc", "y-back.sc", "empty-y.sc"):
        result = reopen(design, [export("x-only-y.zip")])
        assert result.returncode and "toolpath list" in result.stdout + result.stderr, result
        assert not (scratch / "x-only-y.zip").exists()
    print("X-only exporter refused the seam-crossing X save and all four Y saves, including the empty one, without output.")
    counts = older_exporter_on_new_saves("x-only")
    # Within one turn along X it writes this build's bytes: the short saves in both units.
    assert counts["same"] >= 4, counts
    print(f"X-only exporter on this build's new X and Y saves: {counts['same']} identical, {counts['refused']} refused, none overlapping written.")
    if args.main_plugin:
        for name in ("main-short", "main-seam", "main-fits"):
            reopen(f"{name}.sc", [export(f"{name}-by-main.zip")]).check_returncode()
            assert program(f"{name}-by-main.zip") == program(f"{name}.zip"), name
        print("Designs saved by main export the same bytes with this exporter as with main's.")

if args.x_only_plugin:
    assert args.x_only_exporter, "the plugin downgrade runs with the X-only exporter installed"
    install("carvepath", args.x_only_plugin)

    def refused(design, commands, save=None):
        result = reopen(design, commands, save)
        assert result.returncode and "unknown variant `rotary_y`" in result.stdout + result.stderr, result
        assert save is None or not (scratch / save).exists()

    # An empty Y save under the X-only build: adding the first toolpath, editing Machine Setup
    # and exporting all fail without writing, so no X/A program can come from it.
    refused("empty-y.sc", [band()], "x-only-band.sc")
    refused("empty-y.sc", [step("carvepath.material-setup", safe_z=6)], "x-only-machine.sc")
    refused("empty-y.sc", [band(), export("x-only-band.zip")])
    refused("empty-y.sc", [export("x-only-empty.zip")])
    assert not (scratch / "x-only-band.zip").exists() and not (scratch / "x-only-empty.zip").exists()
    # Its Job Setup edit only rewrites the setup and drops the unknown axis. The Y tag stays,
    # so the X-only build still refuses the first toolpath and the export.
    reopen("empty-y.sc", [step("carvepath.job-setup", thickness="13")], "dropped-axis.sc").check_returncode()
    refused("dropped-axis.sc", [band()], "dropped-band.sc")
    refused("dropped-axis.sc", [export("dropped.zip")])
    assert not (scratch / "dropped.zip").exists()

    # Controls: empty X and planar saves work under the X-only build as under the candidate.
    for design in ("empty-x", "empty-flat"):
        reopen(f"{design}.sc", [band(), export(f"{design}-x-only.zip")]).check_returncode()
        assert program(f"{design}-x-only.zip") == program(f"{design}-candidate.zip"), design
    print("X-only plugin refused toolpath, Machine Setup and export on the empty Y save; X and planar controls matched.")

    # Back on the candidate: the save whose axis the older build dropped is refused, not cut along X.
    for plugin in ("carvepath", "carvepath-exporter"):
        install(plugin, workspace / f"dist/{plugin}.zip")
    result = reopen("dropped-axis.sc", [band(), export("dropped-candidate.zip")])
    assert result.returncode and "not saved for a cylinder along X" in result.stdout + result.stderr, result
    assert not (scratch / "dropped-candidate.zip").exists()
    print("Candidate refused the setup whose axis an older build dropped.")

for k, path in enumerate(args.pre_sheet_exporter or []):
    install("carvepath-exporter", path)
    counts = older_exporter_on_new_saves(f"pre-sheet-{k}")
    # These know cylinders along Y too: in-range saves on both axes export this build's bytes.
    assert counts["same"] >= 8, counts
    if args.main_plugin:
        for name in ("main-short", "main-seam", "main-fits"):
            reopen(f"{name}.sc", [export(f"{name}-pre-sheet-{k}.zip")]).check_returncode()
            assert program(f"{name}-pre-sheet-{k}.zip") == program(f"{name}.zip"), name
    print(f"Exporter {path.parent.parent.name} from before the one-turn sheet on new X and Y saves: {counts['same']} identical, {counts['refused']} refused, none overlapping written.")
if args.pre_sheet_exporter:
    install("carvepath-exporter", workspace / "dist/carvepath-exporter.zip")

def job_list(design):
    """The design's saved toolpath list, as stored."""
    result = reopen(design, [step("document.inspect", timeline=False, bodies=False)])
    result.check_returncode()
    out = json.loads(result.stdout)
    last = out[-1]
    meta = last.get("result", last)["metadata"]
    return json.dumps(meta["org.carvepath.job"]["toolpaths"], sort_keys=True), meta["org.carvepath.setup"]

def restore_flow(dropped, label, expect, keep_diameter, axis="y"):
    """An older build dropped an axis or diameter; only an explicit complete restore may read it."""
    a = axis.upper()
    restore_key = f"restore_{axis}_wrap"
    other_axis = "x" if axis == "y" else "y"
    def refuses(commands, says, save=None):
        result = reopen(dropped, commands, save)
        assert result.returncode and says in result.stdout + result.stderr, (says, result)
        assert save is None or not (scratch / save).exists()
    blocked = f"{label}-blocked.zip"
    refuses([export(blocked)], expect)
    refuses([band()], expect, f"{label}-band.sc")
    assert not (scratch / blocked).exists()
    # An ordinary Machine Setup save, a cancelled or unticked restore, an incomplete or a
    # conflicting replacement: refused, nothing saved.
    full = dict(post="masso", return_home=False, tool_change="pause", safe_z=5, output_units="mm", spindle_start="wait", spindle_delay_s=2.5)
    refuses([step("carvepath.material-setup", safe_z=6)], f"Restore the cylinder along {a}", f"{label}-plain.sc")
    refuses([step("carvepath.material-setup", wrap_axis=axis, wrap_diameter=50.8, **full)], f"Restore the cylinder along {a}", f"{label}-unticked.sc")
    # The host fills an omitted field from the form: the tick alone keeps the axis an older
    # build left (X), and an emptied diameter is 0.
    refuses([step("carvepath.material-setup", **{restore_key: True}, **full)], f"saved for a MASSO cylinder along {a}", f"{label}-tick-only.sc")
    refuses([step("carvepath.material-setup", **{restore_key: True}, wrap_axis=other_axis, wrap_diameter=50.8, **full)], f"saved for a MASSO cylinder along {a}", f"{label}-as-{other_axis}.sc")
    refuses([step("carvepath.material-setup", **{restore_key: True}, wrap_axis=axis, wrap_diameter=0, **full)], f"saved for a MASSO cylinder along {a}", f"{label}-flat.sc")
    refuses([step("carvepath.material-setup", **{restore_key: True}, wrap_axis=axis, wrap_diameter=50.8, **{**full, "post": "grbl"})], "requires MASSO", f"{label}-grbl.sc")
    before, _ = job_list(dropped)
    prior = reopen(dropped, [step("sketch.inspect", sketch="Job material")])
    prior.check_returncode()
    prior_last = json.loads(prior.stdout)[-1]
    prior_wires = prior_last.get("result", prior_last)["wires"]
    restore = step("carvepath.material-setup", **{restore_key: True}, wrap_axis=axis, wrap_diameter=50.8, **full)
    result = reopen(dropped, [restore], f"{label}-restored.sc")
    result.check_returncode()
    reply = json.loads(result.stdout)[-1]["result"]
    material_sketch = reply["preview"]
    assert isinstance(material_sketch, str) and material_sketch.startswith("Job material"), reply
    after, setup = job_list(f"{label}-restored.sc")
    assert after == before, "the toolpath list is kept byte for byte"
    assert setup["machine"].get("wrap_axis", "x") == axis and setup["machine"]["wrap_diameter"] == 50.8
    sheet_axis = "width" if axis == "y" else "height"
    assert abs(setup["job"][sheet_axis] - math.pi * 50.8) < 1e-6, f"the saved {a} sheet is one turn"
    inspected = reopen(f"{label}-restored.sc", [step("sketch.inspect", sketch=material_sketch)])
    inspected.check_returncode()
    last = json.loads(inspected.stdout)[-1]
    wires = last.get("result", last)["wires"]
    around = 0 if axis == "y" else 1
    along = 1 - around
    seams = [w for w in wires if w["start"][2] == 0 == w["end"][2]
             and abs(w["start"][around] - w["end"][around]) < 1e-6
             and min(w["start"][along], w["end"][along]) < 0
             and math.dist(w["start"], w["end"]) > 50]
    assert sorted(round(w["start"][around], 3) for w in seams) == [0.0, 159.593], seams
    if material_sketch != "Job material":
        # The old drawing has no stable ownership record after the older plugin edited it.
        # The restored sheet must use a new name and leave the ambiguous legacy sketch intact.
        assert "Carvepath" in material_sketch, material_sketch
        old = reopen(f"{label}-restored.sc", [step("sketch.inspect", sketch="Job material")])
        old.check_returncode()
        old_last = json.loads(old.stdout)[-1]
        assert old_last.get("result", old_last)["wires"] == prior_wires, label
    return f"{label}-restored.sc"

if args.x_only_plugin:
    # A Y design with its toolpath, re-saved by the X-only build's Job Setup (same values):
    # the axis is dropped, the Y list stays.
    install("carvepath", args.x_only_plugin)
    install("carvepath-exporter", args.x_only_exporter)
    same_job = step("carvepath.job-setup", units="mm", width="190", height="152.4", thickness="12", z_zero="surface", xy_datum="lower_left")
    reopen("y.sc", [same_job], "y-dropped-axis.sc").check_returncode()
    assert "wrap_axis" not in job_list("y-dropped-axis.sc")[1]["machine"]
    for plugin in ("carvepath", "carvepath-exporter"):
        install(plugin, workspace / f"dist/{plugin}.zip")
    restored = restore_flow("y-dropped-axis.sc", "x-only", "not saved for a cylinder along X but along Y", True)
    reopen(restored, [export("x-only-restored.zip")]).check_returncode()
    assert program("x-only-restored.zip") == program("ymm.zip"), "the original Y program"
    reopen(restored, [export("x-only-reopened.zip")]).check_returncode()
    assert program("x-only-reopened.zip") == program("ymm.zip")
    reopen(restored, [step("carvepath.material-setup", output_units="inch")], "x-only-restored-inch.sc").check_returncode()
    reopen("x-only-restored-inch.sc", [export("x-only-restored-inch.zip")]).check_returncode()
    assert program("x-only-restored-inch.zip") == program("yin.zip")
    # The Y Pocket, dropped and restored the same way, exports its original program.
    install("carvepath", args.x_only_plugin)
    install("carvepath-exporter", args.x_only_exporter)
    reopen("y-pocket.sc", [step("carvepath.job-setup", units="mm", width="190", height="152.4", thickness="12", z_zero="surface", xy_datum="lower_left")], "y-pocket-dropped.sc").check_returncode()
    for plugin in ("carvepath", "carvepath-exporter"):
        install(plugin, workspace / f"dist/{plugin}.zip")
    restored = restore_flow("y-pocket-dropped.sc", "x-only-pocket", "not saved for a cylinder along X but along Y", True)
    reopen(restored, [export("x-only-pocket-restored.zip")]).check_returncode()
    assert "G93" in program("ypocket.zip") and program("x-only-pocket-restored.zip") == program("ypocket.zip")
    # Restoring an overlong save must also keep the old exporters from writing a lap. The old
    # X-only Job Setup can drop Y from this saved toolpath even though neither exporter cuts it.
    install("carvepath", args.x_only_plugin)
    install("carvepath-exporter", args.x_only_exporter)
    reopen("y-over-mm.sc", [same_job], "y-over-dropped.sc").check_returncode()
    for plugin in ("carvepath", "carvepath-exporter"):
        install(plugin, workspace / f"dist/{plugin}.zip")
    restored = restore_flow("y-over-dropped.sc", "x-only-over", "not saved for a cylinder along X but along Y", True)
    result = reopen(restored, [export("y-over-restored.zip")])
    assert result.returncode and "10.407 mm" in result.stdout + result.stderr and not (scratch / "y-over-restored.zip").exists()
    for k, path in enumerate(args.pre_sheet_exporter or []):
        install("carvepath-exporter", path)
        result = reopen(restored, [export(f"y-over-old-{k}.zip")])
        assert result.returncode and not (scratch / f"y-over-old-{k}.zip").exists(), result
    if args.pre_sheet_exporter:
        install("carvepath-exporter", workspace / "dist/carvepath-exporter.zip")
    # The empty Y save whose axis the X-only build dropped: restored, a new Band exports as Y.
    restored = restore_flow("dropped-axis.sc", "x-only-empty", "not saved for a cylinder along X but along Y", True)
    reopen(restored, [band(), export("x-only-empty-restored.zip")], "x-only-empty-band.sc").check_returncode()
    y_motions("x-only-empty-restored.zip")
    reopen("x-only-empty-band.sc", [export("x-only-empty-reopened.zip")]).check_returncode()
    assert program("x-only-empty-reopened.zip") == program("x-only-empty-restored.zip")
    print("Y Profile, Pocket and empty saves whose axis the X-only build dropped: refused until an explicit, complete restore, then exported the Y programs in mm and inches.")

if args.planar_plugin:
    # The planar build's Machine Setup drops the diameter and the axis; the Y list stays.
    install("carvepath", args.planar_plugin)
    install("carvepath-exporter", args.planar_exporter or args.x_only_exporter)
    result = reopen("y.sc", [step("carvepath.material-setup", safe_z=5)], "y-dropped-wrap.sc")
    print("Planar build's Machine Setup on the Y save:", "refused" if result.returncode else "saved")
    if result.returncode:
        # Its Machine Setup may refuse the tagged list; its Job Setup then drops the wrap.
        reopen("y.sc", [step("carvepath.job-setup", units="mm", width="190", height="152.4", thickness="12", z_zero="surface", xy_datum="lower_left")], "y-dropped-wrap.sc").check_returncode()
    machine = job_list("y-dropped-wrap.sc")[1].get("machine", {})
    for plugin in ("carvepath", "carvepath-exporter"):
        install(plugin, workspace / f"dist/{plugin}.zip")
    if "wrap_diameter" in machine:
        print("Planar build kept the wrap diameter; nothing to restore.", machine)
    else:
        restored = restore_flow("y-dropped-wrap.sc", "planar", "require a wrap diameter", False)
        reopen(restored, [export("planar-restored.zip")]).check_returncode()
        assert program("planar-restored.zip") == program("ymm.zip")
        print("Y save whose wrap the planar build dropped: refused until an explicit, complete restore, then exported the original Y program.")

    # The same real planar build can drop an X cylinder's diameter while retaining its tagged
    # Profile. The newer build must refuse until an explicit X restore, with the sheet and seam
    # redrawn in that one setup save and the original NC recovered in both units.
    install("carvepath", args.planar_plugin)
    install("carvepath-exporter", args.planar_exporter or args.x_only_exporter)
    result = reopen("initial.sc", [step("carvepath.material-setup", safe_z=5)], "x-planar-machine.sc")
    source = "initial.sc" if result.returncode else "x-planar-machine.sc"
    # This older Machine Setup drops the newer Job Setup too. Re-enter the same material through
    # the old Job Setup, still under the old plugin, so the restored sheet has a real blank.
    reopen(source, [step("carvepath.job-setup", units="mm", width="150", height="180", thickness="12",
                         z_zero="surface", xy_datum="lower_left")], "x-dropped-wrap.sc").check_returncode()
    machine = job_list("x-dropped-wrap.sc")[1].get("machine", {})
    assert "wrap_diameter" not in machine, machine
    for plugin in ("carvepath", "carvepath-exporter"):
        install(plugin, workspace / f"dist/{plugin}.zip")
    restored = restore_flow("x-dropped-wrap.sc", "planar-x", "require a wrap diameter", False, axis="x")
    reopen(restored, [export("planar-x-restored.zip")]).check_returncode()
    assert program("planar-x-restored.zip") == program("mm.zip")
    reopen(restored, [step("carvepath.material-setup", output_units="inch")], "planar-x-restored-inch.sc").check_returncode()
    reopen("planar-x-restored-inch.sc", [export("planar-x-restored-inch.zip")]).check_returncode()
    assert program("planar-x-restored-inch.zip") == program("inch.zip")
    print("X save whose wrap the planar build dropped: refused until an explicit complete restore; one-turn sheet, seams and original X program recovered in mm and inches.")

# Controls on the candidate: a restore tick on an ordinary design changes nothing.
for design, original in (("initial.sc", "mm.zip"), ("y.sc", "ymm.zip")):
    reopen(design, [step("carvepath.material-setup", restore_y_wrap=True), export("ticked.zip")]).check_returncode()
    assert program("ticked.zip") == program(original), design
reopen("empty-flat.sc", [step("carvepath.material-setup", restore_y_wrap=True), band(), export("ticked-flat.zip")]).check_returncode()
assert program("ticked-flat.zip") == program("empty-flat-candidate.zip")
print("A restore tick on ordinary X, Y and planar designs changed nothing.")
