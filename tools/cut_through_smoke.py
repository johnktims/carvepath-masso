"""Cut-through allowance through SolidCraft: run after tools/package.sh with solidcraft-cli on PATH.

Offline, synthetic designs only (no machine), in isolated temporary profiles, with the Masso post
and the starter Tool Database. The fixture uses a 300 x 200 x 18 mm job with a Profile
"Cut" outside the square (50, 50) to (150, 150), T2, 18.5 mm deep; then the Job Setup becomes
120 x 120 x 9 mm without touching the toolpath. It checks:

* export refuses, naming "Cut" and 9.50 mm, and writes nothing; a 10 mm allowance, or the depth
  at 9.5 mm, exports with the program's comment as before;
* the Toolpaths panel's Status (and the toolpaths command's reply) names the bed and
  off-material warnings after the Job Setup change, before any export;
* a filtered export of another toolpath in the same design is not blocked by "Cut";
* Z zero on the bed, a double-sided job and an inch job refuse the same way, and the toolpath
  commands return the warnings in their reply's `warning`;
* a negative allowance is refused by Job Setup.

With --old-dist DIR (dist/ built from main), also checks that the original 18 mm job, and a design
saved by main and opened by this build (with the default allowance), export the same bytes as
main.
"""
import argparse
import json
import os
import pathlib
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--old-dist", type=pathlib.Path, help="dist/ built from main before this change")
parser.add_argument("--keep", type=pathlib.Path, help="copy the exported files here")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library", "plugins"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))
base = ["solidcraft-cli", "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]
approvals = {}


def command(name, params):
    return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True))


def install_dist(dist):
    for plugin in ("carvepath", "carvepath-exporter"):
        archive = (dist / f"{plugin}.zip").resolve()
        review = command("plugin.install", {"path": str(archive), "dry_run": True})
        approvals[plugin] = review["approval"]
        params = {"path": str(archive), "approval": review["approval"], "archive": review["archive"], "replace": True}
        if plugin == "carvepath":
            params["approve"] = {"folders": [
                {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
                {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
            ]}
        assert command("plugin.install", params)["installed"]


def step(command_name, **params):
    if command_name.startswith("carvepath."):
        plugin, entry = command_name.split(".")
        return {"command": "plugin.run", "params": {
            "path": str(scratch / "plugins" / plugin), "entry": entry, "approval": approvals[plugin], "params": params}}
    return {"command": command_name, "params": params}


def run(commands, src=None, save=None):
    recipe = scratch / "recipe.json"
    recipe.write_text(json.dumps({"commands": commands}))
    cmd = base + ["run", str(recipe), "--results"]
    if src:
        cmd += ["--in", str(scratch / src)]
    if save:
        cmd += ["--save", str(scratch / save)]
    return subprocess.run(cmd, capture_output=True, text=True)


def ok(result):
    assert result.returncode == 0, result.stdout[-2000:] + result.stderr[-2000:]
    return result


def replies(result):
    return [r.get("result", r) for r in json.loads(result.stdout)]


def export(dest, **options):
    path = scratch / dest
    if path.exists():
        path.unlink()
    return step("file.export", path=str(path), format="carvepath-exporter.gcode", options=options or {"files": "job"}, overwrite=True)


def files(name):
    with zipfile.ZipFile(scratch / name) as z:
        return {n: z.read(n).decode() for n in z.namelist()}


def refused(result, dest, *expected):
    msg = result.stdout + result.stderr
    assert result.returncode and not (scratch / dest).exists(), msg[-1500:]
    for e in expected:
        assert e in msg, (e, msg[-1500:])
    return [line for line in msg.splitlines() if "into the bed" in line][-1]


I = 25.4


def job(units="mm", w=300, h=200, t=18, **over):
    k = I if units == "in" else 1.0
    p = dict(units=units, width=str(w / k), height=str(h / k), thickness=str(t / k), z_zero="surface", xy_datum="lower_left")
    p.update(over)
    return step("carvepath.job-setup", **p)


def machine(units="mm"):
    k = I if units == "in" else 1.0
    return step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5 / k, plunge_gap=2 / k,
                output_units="inch" if units == "in" else "mm", spindle_start="wait", spindle_delay_s=2.5, return_home=True)


def square(name, p0, p1, plane=None):
    create = dict(plane="XY", name=name)
    if plane:
        create.update(plane)
    return [step("sketch.create", **create), step("sketch.rectangle.two_point", p0=p0, p1=p1), step("sketch.finish")]


def profile(units="mm", depth=18.5, name="Cut", sketch="R"):
    k = I if units == "in" else 1.0
    return step("carvepath.profile", profiles=[dict(type="profile", sketch=sketch, index=0)], name=name, tool="T2",
                depth=depth / k, side="outside", units=units)


def fixture(units="mm", library="starter"):
    """Design: Cut made on the 18 mm job, plus a shallow pocket on the material."""
    k = I if units == "in" else 1.0
    return ([step("carvepath.tool-library", action="new", name=f"{library}-{units}"), job(units), machine(units)]
            + square("R", [50, 50], [150, 150]) + [profile(units)]
            + square("S", [20, 20], [40, 40])
            + [step("carvepath.pocket", profiles=[dict(type="profile", sketch="S", index=0)], name="Small", tool="T2",
                    depth=3 / k, units=units)])


out = {}
install_dist(workspace / "dist")

# 1. The fixture, in mm and in inches: refused after the Job Setup change, with nothing written.
for units in ("mm", "in"):
    ok(run(fixture(units), save=f"l-{units}.sc"))
    k = I if units == "in" else 1.0
    small = job(units, w=120, h=120, t=9)
    expected = ("Cut cuts 9.50 mm into the bed",) if units == "mm" else ("Cut cuts 0.374 in into the bed",)
    line = refused(run([small, export(f"l-{units}.zip")], src=f"l-{units}.sc"), f"l-{units}.zip", *expected, "Nothing was written")
    assert "Small" not in line, line
    print(f"refused fixture {units}: {line.strip()[:220]}")

    # 3. The panel, before any export: Status and the reply's warning.
    r = ok(run([small, step("carvepath.toolpaths")], src=f"l-{units}.sc"))
    listed = {t["name"]: t for t in replies(r)[-1]["toolpaths"]}
    status = listed["Cut"]["status"]
    assert "into the bed" in status and "export refuses it" in status and "goes outside the material" in status, status
    assert "into the bed" not in listed["Small"]["status"], listed["Small"]
    print(f"panel {units}: Cut: {status}")

    # 4. A filtered export of another toolpath is not blocked by Cut.
    r = ok(run([small, export(f"small-{units}.zip", toolpaths="Small", files="job")], src=f"l-{units}.sc"))
    assert not any("into the bed" in c for c in files(f"small-{units}.zip").values())
    print(f"filtered export of Small {units}: ok")

    # Within the allowance: a 10 mm allowance exports, as does the depth at 9.5 mm; each keeps the
    # program's comment.
    r = ok(run([job(units, w=120, h=120, t=9, cut_through=str(10 / k)), export(f"allow-{units}.zip")], src=f"l-{units}.sc"))
    code = "".join(files(f"allow-{units}.zip").values())
    assert "( WARNING: Cut cuts 9.50 mm into the bed the material is 9.00 mm thick )" in code
    assert "( WARNING: Cut goes outside the material" in code
    out[f"allow-{units}"] = code
    r = ok(run([small, profile(units, depth=9.5), export(f"through-{units}.zip")], src=f"l-{units}.sc"))
    reply = replies(r)[-2]
    assert "Cut cuts 0.50 mm into the bed" in (reply["warning"] or ""), reply
    assert "will refuse" not in reply["warning"], reply
    code = "".join(files(f"through-{units}.zip").values())
    assert "( WARNING: Cut cuts 0.50 mm into the bed the material is 9.00 mm thick )" in code
    print(f"allowance 10 mm and depth 9.5 mm {units}: exported")

    # The toolpath command's reply when made too deep for the job as it is.
    r = ok(run([small, profile(units)], src=f"l-{units}.sc"))
    warning = replies(r)[-1]["warning"]
    assert "Export G-code will refuse it" in warning and "goes outside the material" in warning, warning
    print(f"profile reply {units}: {warning[:160]}")

# 5. Z zero on the bed, and a double-sided job (side 2 from its own face).
line = refused(run([job(w=120, h=120, t=9, z_zero="bed"), export("bed.zip")], src="l-mm.sc"), "bed.zip", "Cut cuts 9.50 mm")
print(f"refused bed zero: {line.strip()[:120]}")
line = refused(run([job(w=120, h=120, t=9, job_type="double_sided"), export("double.zip")], src="l-mm.sc"), "double.zip",
               "Cut cuts 9.50 mm")
print(f"refused double sided, side 1: {line.strip()[:120]}")
# Side 2: a sketch on the underside, facing down, measured from its own face: 10.5 mm into a 9 mm
# job is refused (1.50 mm into the bed), 9.5 mm exports. Side 1 is shallow, so only side 2 counts.
DOWN = dict(plane=dict(origin=[0, 0, -9], normal=[0, 0, -1], x_dir=[1, 0, 0], y_dir=[0, -1, 0]))
two = ([step("carvepath.tool-library", action="new", name="two"), job(w=120, h=120, t=9, job_type="double_sided"), machine()]
       + square("T", [20, 20], [40, 40]) + [profile(depth=3, name="Top", sketch="T")]
       + square("U", [60, -100], [100, -60], DOWN))
line = refused(run(two + [profile(depth=10.5, name="Under", sketch="U"), export("two.zip")]), "two.zip", "Under cuts 1.50 mm")
assert "Top" not in line, line
two[0] = step("carvepath.tool-library", action="open", name="two")
r = ok(run(two + [profile(depth=9.5, name="Under", sketch="U"), export("two-ok.zip")]))
names = list(files("two-ok.zip"))
assert any(n.startswith("side 2") for n in names), names
print(f"double sided, side 2 against its own face: refused 10.5 mm, exported 9.5 mm ({names})")

# A two-blank inlay's plug is cut from its own blank: on a 3.5 mm job, a 3 mm pocket
# with a 0.2 mm glue gap and 2 mm surface clearance has its plug's floor 4.8 mm down, past 3.5 + 1 mm
# (the review's 6 mm example needs more reach than the starter V-bit has). Export writes it, and
# neither the panel nor the reply says it will refuse.
MOTIF, ISLAND = [[15, 20], [49, 20], [51, 45], [42, 57], [15, 55]], [[25, 31], [39, 33], [32, 45]]
pair = [step("carvepath.tool-library", action="new", name="pair"),
        step("carvepath.job-setup", units="mm", width="120", height="80", thickness="3.5", z_zero="surface", xy_datum="lower_left"),
        machine(), step("sketch.create", plane="XY", name="Motif"), step("sketch.line", points=MOTIF + [MOTIF[0]]),
        step("sketch.line", points=ISLAND + [ISLAND[0]]), step("sketch.finish"),
        step("carvepath.v-carve-inlay", profiles=[dict(type="profile", sketch="Motif", index=0)], name="Fit", part="pair",
             tool="T9", clear_tool="T1", bit_angle_deg=90, pocket_depth=3, glue_gap=0.2, surface_clearance=2, margin=8,
             stepover=0.4, stepdown=0.75, preview=False),
        step("carvepath.toolpaths"), export("pair.zip", files="toolpath")]
r = ok(run(pair))
res = replies(r)
saved, listed = res[-3], {t["name"]: t for t in res[-2]["toolpaths"]}
assert max(o["deepest_mm"] for o in saved["operations"]) > 4.5 + 1e-6, saved["operations"]
assert "refuse" not in (saved.get("warning") or ""), saved.get("warning")
assert "into the bed" not in listed["Fit"]["status"], listed["Fit"]
assert any("plug blank" in n for n in files("pair.zip")), list(files("pair.zip"))
print(f"inlay pair, plug 4.8 mm on a 3.5 mm job: exported, status {listed['Fit']['status']!r}, warning {saved.get('warning')!r}")

# A profile named like the pair's plug blank files ("Fit - plug blank") is neither exempt from the
# allowance nor filed with the plug: alone it is refused for its depth, with the pair for its name.
# Nothing is written either way.
name = "Fit - plug blank"
ok(run([step("carvepath.tool-library", action="open", name="pair")] + pair[1:-2] + square("R", [60, 20], [90, 50])
       + [profile(depth=12, name=name)], save="collide.sc"))
r = ok(run([step("carvepath.toolpaths")], src="collide.sc"))
status = {t["name"]: t for t in replies(r)[-1]["toolpaths"]}[name]["status"]
assert "8.50 mm into the bed" in status and "export refuses it" in status, status
line = refused(run([export("collide-one.zip", toolpaths=name, files="toolpath")], src="collide.sc"), "collide-one.zip",
               "Fit - plug blank cuts 8.50 mm into the bed")
r = run([export("collide-all.zip", files="toolpath")], src="collide.sc")
msg = r.stdout + r.stderr
assert r.returncode and not (scratch / "collide-all.zip").exists(), msg[-1500:]
assert "Fit - plug blank is the name of Fit's files for its plug blank" in msg, msg[-1500:]
print(f"profile named like the plug blank: refused alone ({line.strip()[-90:]}) and with the pair, nothing written")

# A negative allowance is refused.
r = run([job(cut_through="-1")], src="l-mm.sc")
assert r.returncode and "cut-through allowance must be 0 or more" in r.stdout + r.stderr, (r.stdout + r.stderr)[-800:]
print("negative allowance: refused")

# 2 and 6. The same bytes as main for designs that don't use it: the fixture's original 18 mm job,
# a two-blank inlay, a double-sided 3D job and a wrapped (MASSO rotary) pocket, each made and
# exported by main and by this build; and main's designs opened and exported by this build.
def regressions(tag):
    def library(name):
        return step("carvepath.tool-library", action="new", name=f"{tag}-{name}")

    motif = [[15, 20], [49, 20], [51, 45], [42, 57], [15, 55]]
    island = [[25, 31], [39, 33], [32, 45]]
    rough = dict(tool="none", tool_type="end_mill", tool_diameter=6, pass_depth=3, stepover=0.4, allowance=0.5, feed=1500,
                 plunge_feed=400, rpm=16000)
    finish = dict(tool="none", tool_type="ball_nose", tool_diameter=3, stepover=0.25, feed=1200, plunge_feed=400, rpm=18000)
    return {
        "fixture-mm": fixture("mm", f"{tag}-fx"),
        "fixture-in": fixture("in", f"{tag}-fx"),
        "inlay-pair": [library("inlay"), step("carvepath.job-setup", units="mm", width="120", height="80", thickness="12",
                                       z_zero="surface", xy_datum="lower_left"), machine(),
                       step("sketch.create", plane="XY", name="Motif"), step("sketch.line", points=motif + [motif[0]]),
                       step("sketch.line", points=island + [island[0]]), step("sketch.finish"),
                       step("carvepath.v-carve-inlay", profiles=[dict(type="profile", sketch="Motif", index=0)], name="Fit",
                            part="pair", tool="T9", clear_tool="T1", bit_angle_deg=90, pocket_depth=3, glue_gap=0.2,
                            surface_clearance=1, margin=8, stepover=0.4, stepdown=0.75, preview=False)],
        "two-sided-3d": [
            step("solid.box", length=100, width=70, height=4, corner=[10, 5, -12], body_name="Top"),
            step("solid.cone", radius=20, top_radius=10, height=8, base=[60, 40, -8], operation="join", targets=["Top"]),
            step("solid.box", length=100, width=70, height=4, corner=[10, 5, -16], body_name="Bottom"),
            step("solid.cone", radius=15, top_radius=5, height=-8, base=[40, 25, -16], operation="join", targets=["Bottom"]),
            step("carvepath.job-setup", units="mm", job_type="double_sided", width="140", height="110", thickness="24",
                 material_x="-10", material_y="-15", z_zero="surface", xy_datum="lower_left"),
            machine(),
            step("carvepath.3d-roughing", name="Rough top", side="1", body=[{"type": "body", "name": "Top"}], **rough),
            step("carvepath.3d-roughing", name="Rough bottom", side="2", body=[{"type": "body", "name": "Bottom"}], **rough),
            step("carvepath.3d-finishing", name="Finish top", side="1", body=[{"type": "body", "name": "Top"}], **finish),
            step("carvepath.3d-finishing", name="Finish bottom", side="2", body=[{"type": "body", "name": "Bottom"}], **finish)],
        "wrapped-pocket": [
            step("sketch.create", plane="XY", name="Ring"), step("sketch.rectangle.two_point", p0=[40, 140], p1=[110, 180]),
            step("sketch.rectangle.two_point", p0=[65, 152], p1=[85, 168]), step("sketch.finish"),
            step("carvepath.job-setup", units="mm", width="150", height="330", thickness="12", z_zero="surface", xy_datum="lower_left"),
            library("wrapped"),
            step("carvepath.material-setup", post="masso", wrap_diameter=50.8, return_home=False, tool_change="pause", safe_z=5,
                 plunge_gap=0, output_units="mm", spindle_start="wait", spindle_delay_s=2.5),
            step("carvepath.pocket", profiles=[{"type": "profile", "sketch": "Ring", "index": 0}], name="Ring Pocket", tool="T1",
                 tool_diameter=6, depth=3, pass_depth=1.5, stepover=0.4, feed=1000, plunge_feed=300, rpm=12000, style="offset",
                 ramp_angle_deg=0)],
    }


def made_and_exported(tag):
    got = {}
    for name, steps in regressions(tag).items():
        ok(run(steps + [export(f"{tag}-{name}.zip", files="toolpath", name=name)], save=f"{tag}-{name}.sc"))
        got[name] = files(f"{tag}-{name}.zip")
    return got


if args.old_dist:
    head = made_and_exported("head")
    install_dist(args.old_dist)
    main = made_and_exported("main")
    install_dist(workspace / "dist")
    for name in main:
        assert head[name] == main[name], (name, sorted(head[name]), sorted(main[name]))
        print(f"{name}: made and exported by each build, the same bytes as main ({len(main[name])} files)")
        ok(run([export(f"opened-{name}.zip", files="toolpath", name=name)], src=f"main-{name}.sc"))
        assert files(f"opened-{name}.zip") == main[name], name
        print(f"{name}: saved by main, exported by this build, the same bytes")
    for units in ("mm", "in"):
        # A design saved by main, then thinner: the default allowance refuses it.
        refused(run([job(units, w=120, h=120, t=9), export(f"main-thin-{units}.zip")], src=f"main-fixture-{units}.sc"),
                f"main-thin-{units}.zip", "Cut cuts")
        print(f"fixture saved by main {units}, then 9 mm: refused with the default allowance")

if args.keep:
    args.keep.mkdir(parents=True, exist_ok=True)
    for name, code in out.items():
        (args.keep / f"{name}.nc").write_text(code)
print("cut-through smoke: ok")
