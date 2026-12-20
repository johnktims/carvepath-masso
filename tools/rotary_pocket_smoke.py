"""Wrapped Pocket through SolidCraft's normal Pocket and Export path. Run after tools/package.sh
with solidcraft-cli on PATH. Offline synthetic design only; no machine connection.

A 70 x 40 mm developed pocket crosses the seam of a 50.8 mm cylinder (pi x 50.8 = 159.59 mm) and
keeps a 20 x 16 mm island. Exports in mm and inches, then checks depth, A over the seam, indexing
only at clearance, inverse-time feeds on every cutting line, the island and the walls. Optional
older exporters must refuse the saved design without writing a ZIP.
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
parser.add_argument("--base-exporter", type=pathlib.Path, help="Exporter ZIP built from the exact main base for single-Pocket byte comparison")
parser.add_argument("--planar-exporter", type=pathlib.Path, help="Exporter ZIP built at the planar revision (planar only)")
parser.add_argument("--x-only-exporter", type=pathlib.Path, help="Exporter ZIP built at the X-only revision (Profile, cylinder along X)")
parser.add_argument("--profile-exporter", type=pathlib.Path, help="Exporter ZIP built at the legacy profile revision (Profile, cylinder along X or Y)")
parser.add_argument("--keep", type=pathlib.Path, help="Copy the exported programs here")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library", "plugins"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))
base = ["solidcraft-cli", "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]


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
    assert command("plugin.install", params)["installed"]


for plugin in ("carvepath", "carvepath-exporter"):
    install(plugin, workspace / f"dist/{plugin}.zip")


def step(name, /, **params):
    if name.startswith("carvepath."):
        plugin, entry = name.split(".")
        return {"command": "plugin.run", "params": {
            "path": str(scratch / "plugins" / plugin), "entry": entry, "approval": approvals[plugin], "params": params,
        }}
    return {"command": name, "params": params}


recipe = scratch / "recipe.json"


def run(commands, design=None, save=None):
    recipe.write_text(json.dumps({"commands": commands}))
    cmd = base + ["run", str(recipe), "--results"]
    if design:
        cmd += ["--in", str(scratch / design)]
    if save:
        cmd += ["--save", str(scratch / save)]
    return subprocess.run(cmd, capture_output=True, text=True)


def export(name):
    return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode")


D, SAFE, DEPTH, R = 50.8, 5.0, 3.0, 3.0
FEED, PLUNGE = 1000.0, 300.0
OUTER, ISLAND = (40, 140, 110, 180), (65, 152, 85, 168)
pocket = step(
    "carvepath.pocket", profiles=[{"type": "profile", "sketch": "Ring", "index": 0}], name="Ring Pocket",
    tool="T1", tool_diameter=6, depth=DEPTH, pass_depth=1.5, stepover=0.4, feed=FEED, plunge_feed=PLUNGE,
    rpm=12000, style="offset", ramp_angle_deg=0,
)
setup = step(
    "carvepath.material-setup", post="masso", wrap_diameter=D, return_home=False, tool_change="pause",
    safe_z=SAFE, plunge_gap=0, output_units="mm", spindle_start="wait", spindle_delay_s=2.5,
)
result = run([
    step("sketch.create", plane="XY", name="Ring"),
    step("sketch.rectangle.two_point", p0=list(OUTER[:2]), p1=list(OUTER[2:])),
    step("sketch.rectangle.two_point", p0=list(ISLAND[:2]), p1=list(ISLAND[2:])),
    step("sketch.finish"),
    step("carvepath.job-setup", units="mm", width="150", height="330", thickness="12", z_zero="surface", xy_datum="lower_left"),
    step("carvepath.tool-library", action="new", name="masso-pocket"),
    setup,
    pocket,
    export("mm.zip"),
], save="pocket.sc")
assert result.returncode == 0, result.stdout + result.stderr
run([step("carvepath.material-setup", output_units="inch")], "pocket.sc", "pocket-inch.sc").check_returncode()
run([export("inch.zip")], "pocket-inch.sc").check_returncode()


def program(name):
    with zipfile.ZipFile(scratch / name) as archive:
        (inner,) = archive.namelist()
        return archive.read(inner).decode()


def motion(code, inch, axis="x"):
    """Developed (x, y, z) mm of every moving line, checking each one as it goes. Along X the
    program has X (axial) and A (turning developed Y); along Y it has Y (axial) and A (turning X)."""
    k = 25.4 if inch else 1.0
    along, other = ("X", "Y") if axis == "x" else ("Y", "X")
    axial, turning = (0, 1) if axis == "x" else (1, 0)
    assert ("G20" if inch else "G21") + " G90 G17\nM05\nG94\n" in code
    assert "G4 P2500\nG93\n" in code and code.endswith("M05\nG94\nM30\n") and code.count("G93") == 1
    at, moves, minutes = [math.nan] * 3, [], 0.0
    for line in code.splitlines():
        if not line.startswith(("G0 ", "G1 ")):
            continue
        mode, *words = line.split()
        axes = {w[0]: float(w[1:]) for w in words}
        assert set(axes) <= {along, "A", "Z", "F"} and other not in axes, line
        to = list(at)
        if along in axes:
            to[axial] = axes[along] * k
        if "A" in axes:
            to[turning] = -axes["A"] * D * math.pi / 360
        if "Z" in axes:
            to[2] = axes["Z"] * k
        if mode == "G0":
            assert "F" not in axes
            if along in axes or "A" in axes:
                assert abs(at[2] - SAFE) < 1e-6, f"indexing below clearance: {line}"
        else:
            planar = math.hypot(to[0] - at[0], to[1] - at[1])
            length = math.hypot(planar, to[2] - at[2])
            want = PLUNGE if planar < 1e-6 else FEED
            minutes += 1 / axes["F"]
            assert abs(length * axes["F"] - want) < 1e-3 * want, f"{line}: {length * axes['F']} mm/min"
            assert to[2] <= 1e-9 and to[2] >= -DEPTH - 1e-6, line
        moves.append((mode, tuple(to)))
        at = to
    return moves, minutes


def inside(q, rect, by):
    x0, y0, x1, y1 = rect
    return x0 + by <= q[0] <= x1 - by and y0 + by <= q[1] <= y1 - by


def rect_distance(q, rect):
    x0, y0, x1, y1 = rect
    return math.hypot(max(x0 - q[0], 0, q[0] - x1), max(y0 - q[1], 0, q[1] - y1))


def check_pocket(mm_zip, inch_zip, outer, island, axis):
    mm, mm_minutes = motion(program(mm_zip), False, axis)
    inch, inch_minutes = motion(program(inch_zip), True, axis)
    assert len(mm) == len(inch) and abs(mm_minutes - inch_minutes) < 1e-9
    for (a, p), (b, q) in zip(mm, inch):
        assert a == b and all(math.isnan(u) and math.isnan(v) or abs(u - v) < 2e-6 for u, v in zip(p, q))
    turning = 1 if axis == "x" else 0
    cuts = [p for mode, p in mm if mode == "G1"]
    angles = [-p[turning] * 360 / (math.pi * D) for p in cuts]
    deepest = min(p[2] for p in cuts)
    assert abs(deepest + DEPTH) < 1e-9
    assert min(angles) < -360 < max(angles), "the floor crosses the seam"
    for (m0, p0), (m1, p1) in zip(mm, mm[1:]):
        if m1 == "G1" and p0[2] < 0 and p1[2] < 0:
            for i in range(21):
                t = i / 20
                q = (p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t)
                assert inside(q, outer, R - 1e-3), f"wall cut at {q}"
                assert rect_distance(q, island) >= R - 1e-3, f"island cut at {q}"
    indexes = sum(mode == "G0" and math.isfinite(p[turning]) for mode, p in mm)
    print(f"Wrapped pocket along {axis.upper()}: {len(cuts)} cutting lines, {indexes} indexes at Z{SAFE:g}, "
          f"A {max(angles):.3f} to {min(angles):.3f} deg, floor Z{deepest:g}, {mm_minutes:.3f} min of G93 feed in mm and inch.")


check_pocket("mm.zip", "inch.zip", OUTER, ISLAND, "x")
if args.keep:
    args.keep.mkdir(parents=True, exist_ok=True)
    for name in ("mm", "inch"):
        (args.keep / f"wrapped-pocket-{name}.nc").write_text(program(f"{name}.zip"))

# Refused before any ZIP: a cylinder too small for two turns of A.
out = scratch / "refused.zip"
result = run([step("carvepath.material-setup", wrap_diameter=20), export(out.name)], "pocket.sc")
assert result.returncode and "-720" in result.stdout + result.stderr and not out.exists(), result.stdout + result.stderr
# A second wrapped toolpath exports beside the pocket, which stays as it was.
for second in (
    step("carvepath.profile", profiles=[{"type": "profile", "sketch": "Ring", "index": 1}], name="Island Profile",
         tool="T1", tool_diameter=6, side="outside", depth=1, pass_depth=1),
    step("carvepath.pocket", profiles=[{"type": "profile", "sketch": "Ring", "index": 1}], name="Island Pocket",
         tool="T1", tool_diameter=6, depth=1, pass_depth=1),
):
    both = scratch / "both.zip"
    both.unlink(missing_ok=True)
    result = run([second, export(both.name)], "pocket.sc")
    assert result.returncode == 0, result.stdout + result.stderr
    with zipfile.ZipFile(both) as archive:
        names = archive.namelist()
        first = archive.read(names[0]).decode()
    assert len(names) == 2 and names[0] == "1 Ring Pocket.nc", names
    assert first.split("\n", 1)[1] == program("mm.zip").split("\n", 1)[1]
# witness: 200 mm of developed Y with an island at Y20-40. On Ø50.8 the second turn
# would clear the island at full depth, so the export stops before writing anything.
long = step(
    "carvepath.pocket", profiles=[{"type": "profile", "sketch": "Long", "index": 0}], name="Long Pocket",
    tool="T1", tool_diameter=6, depth=DEPTH, pass_depth=1.5, stepover=0.4, feed=FEED, plunge_feed=PLUNGE,
    rpm=12000, style="offset", ramp_angle_deg=0,
)
result = run([
    step("carvepath.toolpaths-manage", action="remove", name="Ring Pocket"),
    step("sketch.create", plane="XY", name="Long"),
    step("sketch.rectangle.two_point", p0=[40, 0], p1=[110, 200]),
    step("sketch.rectangle.two_point", p0=[65, 20], p1=[85, 40]),
    step("sketch.finish"),
    long,
], "pocket.sc", "long.sc")
assert result.returncode == 0, result.stdout + result.stderr
result = run([export(out.name)], "long.sc")
assert result.returncode and "must fit in one turn" in result.stdout + result.stderr and not out.exists(), result.stdout + result.stderr
run([step("carvepath.material-setup", wrap_diameter=0), export("long-flat.zip")], "long.sc").check_returncode()
print("Out-of-range cylinder and a pocket longer than one turn refused without output. A second wrapped toolpath exports beside the pocket.")

# Planar regression: the same pocket with the wrap removed exports flat XY motion.
run([step("carvepath.material-setup", wrap_diameter=0)], "pocket.sc", "flat.sc").check_returncode()
run([export("flat.zip")], "flat.sc").check_returncode()
flat = program("flat.zip")
assert "G93" not in flat and " A" not in flat and " Y" in flat and "Z-3.0000" in flat
print("Planar copy exports flat XY pocket motion.")

# The same checks on a cylinder along Y: developed X turns A. The ring crosses the seam in X.
OUTER_Y, ISLAND_Y = (140, 40, 180, 110), (152, 65, 168, 85)
result = run([
    step("sketch.create", plane="XY", name="RingY"),
    step("sketch.rectangle.two_point", p0=list(OUTER_Y[:2]), p1=list(OUTER_Y[2:])),
    step("sketch.rectangle.two_point", p0=list(ISLAND_Y[:2]), p1=list(ISLAND_Y[2:])),
    step("sketch.finish"),
    step("carvepath.job-setup", units="mm", width="330", height="150", thickness="12", z_zero="surface", xy_datum="lower_left"),
    step("carvepath.tool-library", action="new", name="masso-pocket-y"),
    step("carvepath.material-setup", post="masso", wrap_diameter=D, wrap_axis="y", return_home=False, tool_change="pause",
         safe_z=SAFE, plunge_gap=0, output_units="mm", spindle_start="wait", spindle_delay_s=2.5),
    step("carvepath.pocket", profiles=[{"type": "profile", "sketch": "RingY", "index": 0}], name="Ring Pocket",
         tool="T1", tool_diameter=6, depth=DEPTH, pass_depth=1.5, stepover=0.4, feed=FEED, plunge_feed=PLUNGE,
         rpm=12000, style="offset", ramp_angle_deg=0),
    export("y-mm.zip"),
], save="y.sc")
assert result.returncode == 0, result.stdout + result.stderr
run([step("carvepath.material-setup", output_units="inch")], "y.sc", "y-inch.sc").check_returncode()
run([export("y-inch.zip")], "y-inch.sc").check_returncode()
assert "( Y cylinder diameter 50.8 mm, surface Z0, X0 = A0, +X = -A," in program("y-mm.zip")
check_pocket("y-mm.zip", "y-inch.zip", OUTER_Y, ISLAND_Y, "y")
if args.keep:
    for name in ("y-mm", "y-inch"):
        (args.keep / f"wrapped-pocket-{name}.nc").write_text(program(f"{name}.zip"))

# witness turned for Y: 200 mm of developed X with an island at X20-40 is refused and
# the message names developed X. Controls: the same design along X (200 mm is then axial)
# exports, and so does a planar copy.
result = run([
    step("carvepath.toolpaths-manage", action="remove", name="Ring Pocket"),
    step("sketch.create", plane="XY", name="LongY"),
    step("sketch.rectangle.two_point", p0=[0, 40], p1=[200, 110]),
    step("sketch.rectangle.two_point", p0=[20, 65], p1=[40, 85]),
    step("sketch.finish"),
    step("carvepath.pocket", profiles=[{"type": "profile", "sketch": "LongY", "index": 0}], name="Long Pocket",
         tool="T1", tool_diameter=6, depth=DEPTH, pass_depth=1.5, stepover=0.4, feed=FEED, plunge_feed=PLUNGE,
         rpm=12000, style="offset", ramp_angle_deg=0),
], "y.sc", "long-y.sc")
assert result.returncode == 0, result.stdout + result.stderr
result = run([export(out.name)], "long-y.sc")
text = result.stdout + result.stderr
assert result.returncode and "must fit in one turn" in text and "developed X" in text and not out.exists(), text
run([step("carvepath.material-setup", wrap_axis="x"), export("long-y-as-x.zip")], "long-y.sc").check_returncode()
assert " Y" not in program("long-y-as-x.zip").split("G93", 1)[1]
run([step("carvepath.material-setup", wrap_diameter=0), export("long-y-flat.zip")], "long-y.sc").check_returncode()
assert " A" not in program("long-y-flat.zip")
print("Along Y: a pocket longer than one turn of developed X refused without output; X and planar controls export.")

# A Pocket whose cutter sweep exceeds one turn must name the toolpath and the actual excess,
# in the same mm surface units as the circumference, even when G-code would be in inches.
for axis in ("x", "y"):
    p0, p1 = ([20, 10], [100, 180]) if axis == "x" else ([10, 20], [180, 100])
    width, height = (152.4, 190) if axis == "x" else (190, 152.4)
    for units in ("mm", "inch"):
        design = f"wide-{axis}-{units}.sc"
        result = run([
            step("sketch.create", plane="XY", name="Wide"),
            step("sketch.rectangle.two_point", p0=p0, p1=p1),
            step("sketch.finish"),
            step("carvepath.job-setup", units="mm", width=str(width), height=str(height), thickness="12",
                 z_zero="surface", xy_datum="lower_left"),
            step("carvepath.material-setup", post="masso", wrap_diameter=D, wrap_axis=axis,
                 return_home=False, tool_change="pause", safe_z=SAFE, output_units=units),
            step("carvepath.pocket", profiles=[{"type": "profile", "sketch": "Wide", "index": 0}],
                 name="Wide Pocket", tool="none", tool_diameter=6, depth=2, pass_depth=1,
                 stepover=0.4, feed=FEED, plunge_feed=PLUNGE, rpm=12000, style="offset", ramp_angle_deg=0),
        ], save=design)
        assert result.returncode == 0 and (scratch / design).exists(), result.stdout + result.stderr
        output = f"wide-{axis}-{units}.zip"
        result = run([export(output)], design)
        error = result.stdout + result.stderr
        assert result.returncode and all(s in error for s in ("Wide Pocket", "170.531 mm", "159.593 mm", "10.938 mm", "°")), error
        excess = re.search(r"exceeding one turn by ([0-9.]+) mm \(([0-9.]+)°\)", error)
        assert excess and abs(float(excess[2]) - float(excess[1]) * 360 / (math.pi * D)) < 0.002, error
        assert not (scratch / output).exists()
print("Wide Pocket cutter-sweep refusal names the toolpath and 10.938 mm excess, with no ZIP along X/Y in mm/inch.")

if args.base_exporter:
    cases = (("pocket.sc", "mm.zip"), ("pocket-inch.sc", "inch.zip"),
             ("y.sc", "y-mm.zip"), ("y-inch.sc", "y-inch.zip"))
    expected = {design: program(archive) for design, archive in cases}
    install("carvepath-exporter", args.base_exporter)
    for design, want in expected.items():
        archive = f"base-{design}.zip"
        result = run([export(archive)], design)
        assert result.returncode == 0, result.stdout + result.stderr
        assert program(archive) == want, design
    install("carvepath-exporter", workspace / "dist/carvepath-exporter.zip")
    print("Four single-Pocket programs are byte-identical to the base exporter: X/Y in mm/inch.")

# Older exporters must refuse every saved wrapped pocket, X or Y, before writing a ZIP.
for label, exporter, needles in (
    ("planar the planar revision", args.planar_exporter, ("toolpath list",)),
    ("X-only Profile the X-only revision", args.x_only_exporter, ("only one Profile", "rotary_y")),
    ("X/Y Profile the legacy profile revision", args.profile_exporter, ("only one Profile",)),
):
    if not exporter:
        continue
    install("carvepath-exporter", exporter)
    for design in ("pocket.sc", "pocket-inch.sc", "y.sc", "y-inch.sc"):
        out = scratch / "downgraded.zip"
        result = run([export(out.name)], design)
        text = result.stdout + result.stderr
        assert result.returncode and any(n in text for n in needles), (label, design, text)
        assert not out.exists()
    run([export("flat-old.zip")], "flat.sc").check_returncode()
    print(f"{label} exporter refused the four wrapped pocket saves (X and Y, mm and inch) without output and exported the planar copy.")
    install("carvepath-exporter", workspace / "dist/carvepath-exporter.zip")
