"""Offline SolidCraft 0.63 wrapped Quick Engrave witness; run after tools/package.sh."""
import argparse
import json
import math
import os
import pathlib
import subprocess
import tempfile
import zipfile


ROOT = pathlib.Path(__file__).resolve().parents[1]
C = math.pi * 40
parser = argparse.ArgumentParser()
parser.add_argument("--old-exporter", type=pathlib.Path, help="exporter ZIP built from main before this change")
parser.add_argument("--keep", type=pathlib.Path, help="retain engraving NC for an exact-base comparison")
parser.add_argument("--dist", type=pathlib.Path, default=ROOT / "dist", help="package pair to check")
parser.add_argument("--capture-dir", type=pathlib.Path, help="write generated NC for an exact package comparison")
parser.add_argument("--expect-preview-note", action="store_true", help="require the honest omitted cylinder preview note")
args = parser.parse_args()
if args.capture_dir:
    args.capture_dir.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory() as temporary:
    scratch = pathlib.Path(temporary)
    for name in ("images", "library", "plugins"):
        (scratch / name).mkdir()
    env = os.environ.copy()
    env.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))
    cli = os.environ.get("SOLIDCRAFT_CLI", "solidcraft-cli")
    base = [cli, "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]

    def command(name, params):
        return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True, env=env))

    # Read the empty isolated design first; this never touches a user's open app.
    assert command("document.inspect", {"timeline": False, "bodies": False})
    approvals = {}
    for plugin in ("carvepath", "carvepath-exporter"):
        archive = str((args.dist / f"{plugin}.zip").resolve())
        review = command("plugin.install", {"path": archive, "dry_run": True})
        approvals[plugin] = review["approval"]
        params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
        if plugin == "carvepath":
            params["approve"] = {"folders": [
                {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
                {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
            ]}
        assert command("plugin.install", params)["installed"]

    def step(command, **params):
        if command.startswith("carvepath."):
            plugin, entry = command.split(".")
            return {"command": "plugin.run", "params": {"path": str(scratch / "plugins" / plugin),
                    "entry": entry, "approval": approvals[plugin], "params": params}}
        return {"command": command, "params": params}

    recipe = scratch / "recipe.json"

    def run(commands, source=None, save=None):
        recipe.write_text(json.dumps({"commands": commands}))
        args = base + ["run", str(recipe), "--results"]
        if source:
            args += ["--in", str(scratch / source)]
        if save:
            args += ["--save", str(scratch / save)]
        return subprocess.run(args, capture_output=True, text=True, env=env)

    def good(commands, source=None, save=None):
        result = run(commands, source, save)
        assert result.returncode == 0, result.stdout + result.stderr
        return result.stdout

    def export(name):
        return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode")

    def code(name):
        with zipfile.ZipFile(scratch / name) as z:
            (member,) = z.namelist()
            return z.read(member).decode()

    def refuse(commands, source, label):
        target = scratch / "refused.zip"
        assert not target.exists()
        result = run(commands + [export(target.name)], source)
        assert result.returncode and not target.exists(), (label, result.stdout, result.stderr)
        print(f"refused {label}: {(result.stdout + result.stderr).strip().splitlines()[-1]}")

    for axis in ("x", "y"):
        along_x = axis == "x"
        line = lambda axial, a, b: [[axial, a], [axial, b]] if along_x else [[a, axial], [b, axial]]
        stem = axis
        design = f"{stem}.sc"
        mm = f"{stem}-mm.zip"
        inch = f"{stem}-inch.zip"
        first = good([
            step("sketch.create", plane="XY", name="Marks"),
            step("sketch.line", points=line(40, C - 3, C + 3)),
            step("sketch.line", points=line(48, C - 1, C + 1)),
            step("sketch.finish"),
            step("carvepath.job-setup", units="mm", width="80" if along_x else "130",
                 height="130" if along_x else "80", thickness="12", z_zero="surface", xy_datum="lower_left"),
            step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis=axis,
                 return_home=False, tool_change="pause", safe_z=5, plunge_gap=0, output_units="mm", spindle_start="wait"),
            step("carvepath.quick-engrave", profiles=[{"type":"sketch_curve", "sketch":"Marks", "id":"l1"},
                                                     {"type":"sketch_curve", "sketch":"Marks", "id":"l2"}],
                 name="SEAM", tool_type="end_mill", tool_diameter=1,
                 depth=0.25, fill="none", feed=700, plunge_feed=200, rpm=18000, preview=True),
            export(mm),
        ], save=design)
        assert "SEAM" in first
        if args.expect_preview_note:
            note = json.loads(first)[-2]["result"]["preview"]["wrapped"]["note"]
            assert "no wrapped preview" in note and "Quick Engrave" in note, note
            inspected = json.loads(good([step("document.inspect", timeline="summary", bodies=False)], design))[-1]
            names = {f["name"] for f in inspected["timeline"]}
            assert "SEAM toolpath" in names and not ({"SEAM wrapped preview", "SEAM wrapped rapids"} & names), names
        nc = code(mm)
        if args.capture_dir:
            (args.capture_dir / f"{stem}-mm.nc").write_text(nc)
        assert "G93" in nc and "G94" in nc and "M3 S18000" in nc
        assert "A-351.4056330730" in nc and "A-368.5943669270" in nc
        assert "F116.6666666667" in nc
        assert nc.index("A-351.4056330730") < nc.index("A-368.5943669270") < nc.index("G0 Z5.00000000", nc.index("A-368.5943669270"))
        assert ("G0 X40.00000000" if along_x else "G0 Y40.00000000") in nc
        assert nc.count("G0 Z5.00000000") == 3
        good([export(f"{stem}-reopen.zip")], design)
        assert nc == code(f"{stem}-reopen.zip")
        good([step("carvepath.material-setup", output_units="inch"), export(inch)], design, f"{stem}-inch.sc")
        nc_in = code(inch)
        if args.capture_dir:
            (args.capture_dir / f"{stem}-inch.nc").write_text(nc_in)
        assert "G20 G90 G17" in nc_in and "A-351.4056330730" in nc_in and "A-368.5943669270" in nc_in
        assert "F116.6666666667" in nc_in
        print(f"along {axis.upper()}: mm/in A -351.405633 to -368.594367, continuous 6 mm stroke; save/reopen identical")

        # Move one of the saved strokes, then redraw its displayed path. Export reads that edit.
        edited = f"{stem}-edited.sc"
        redraw = good([step("sketch.move", sketch="Marks", entities=["l1"], translate=[2 if along_x else -2, 0]),
                       step("carvepath.toolpath-redraw-changed"), export(f"{stem}-edited.zip")], design, edited)
        assert "SEAM" in redraw and code(f"{stem}-edited.zip") != nc
        good([export(f"{stem}-edited-reopen.zip")], edited)
        assert code(f"{stem}-edited.zip") == code(f"{stem}-edited-reopen.zip")

        refuse([step("carvepath.material-setup", wrap_diameter=10)], design, "out-of-range A")
        picks = [{"type":"sketch_curve", "sketch":"Marks", "id":"l1"}]
        refuse([step("carvepath.quick-engrave", profiles=picks, name="SEAM", tool_type="v_bit", fill="none")], design, "V-bit")
        refuse([step("carvepath.quick-engrave", profiles=picks, name="SEAM", tool_type="end_mill", fill="raster")], design, "fill")
        refuse([step("carvepath.quick-engrave", profiles=picks, name="SEAM", tool_type="end_mill", depth=2,
                     fill="none")], design, "depth beyond one pass")
        refuse([step("carvepath.quick-engrave", profiles=picks, name="Extra", tool_type="end_mill", fill="none")], design, "second toolpath")

    # A saved selection containing a closed shape and an open mark must fail at export.
    good([
        step("sketch.create", plane="XY", name="Mixed"),
        step("sketch.rectangle.two_point", p0=[20, 20], p1=[30, 30]),
        step("sketch.line", points=[[40, C - 3], [40, C + 3]]),
        step("sketch.finish"),
        step("carvepath.job-setup", units="mm", width="80", height="130", thickness="12", z_zero="surface", xy_datum="lower_left"),
        step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis="x", return_home=False,
             tool_change="pause", safe_z=5, plunge_gap=0, output_units="mm", spindle_start="wait"),
        step("carvepath.quick-engrave", profiles=[{"type":"profile", "sketch":"Mixed", "index":0},
                                                   {"type":"sketch_curve", "sketch":"Mixed", "id":"l5"}],
             name="Mixed", tool_type="end_mill", tool_diameter=1, depth=0.25, fill="none", preview=True),
    ], save="mixed.sc")
    refuse([], "mixed.sc", "closed and open selection")

    # Four 10 mm high single-line glyphs form a reproducible lettering-sized preview footprint.
    # This is a synthetic sketch, not VCarve's Helvetica font or native VCarve NC.
    glyphs = [
        [[28, C + 5], [20, C + 5], [20, C], [28, C], [28, C - 5], [20, C - 5]],  # S
        [[32, C - 5], [32, C + 5]], [[32, C + 5], [40, C + 5]],
        [[32, C], [39, C]], [[32, C - 5], [40, C - 5]],  # E
        [[44, C - 5], [48, C + 5], [52, C - 5]], [[45, C - 2], [51, C - 2]],  # A
        [[56, C - 5], [56, C + 5], [60, C], [64, C + 5], [64, C - 5]],  # M
    ]
    build = [step("sketch.create", plane="XY", name="Letters")]
    build += [step("sketch.line", points=points) for points in glyphs]
    build += [step("sketch.finish"),
              step("carvepath.job-setup", units="mm", width="80", height="130", thickness="12", z_zero="surface", xy_datum="lower_left"),
              step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis="x", return_home=False,
                   tool_change="pause", safe_z=5, plunge_gap=0, output_units="mm", spindle_start="wait")]
    good(build, save="letters.sc")
    inspected = json.loads(good([step("sketch.inspect", sketch="Letters")], "letters.sc"))[0]
    selected = [{"type":"sketch_curve", "sketch":"Letters", "id":curve["id"]} for curve in inspected["curves"]]
    result = json.loads(good([step("carvepath.quick-engrave", profiles=selected, name="SEAM lettering", tool_type="end_mill",
                                   tool_diameter=1, depth=0.25, fill="none", feed=700, plunge_feed=200, rpm=18000, preview=True),
                              export("letters.zip")], "letters.sc", "letters-path.sc"))[0]["result"]
    assert result["preview"] and "SEAM lettering" in code("letters.zip")
    nc_letters = code("letters.zip")
    if args.capture_dir:
        (args.capture_dir / "letters.nc").write_text(nc_letters)
    angles = [float(word[1:]) for line in nc_letters.splitlines() if line.startswith("G1 ") for word in line.split() if word.startswith("A")]
    assert min(angles) < -360 < max(angles)
    good([export("letters-reopened.zip")], "letters-path.sc")
    assert nc_letters == code("letters-reopened.zip")
    print("10 mm single-line SEAM sketch: preview drawn, cut spans the seam, save/reopen NC identical")

    if args.keep:
        args.keep.mkdir(parents=True, exist_ok=True)
        for name in ("x-mm.zip", "x-inch.zip", "y-mm.zip", "y-inch.zip", "letters.zip"):
            (args.keep / name.replace(".zip", ".nc")).write_text(code(name))

    if args.old_exporter:
        good([step("carvepath.material-setup", wrap_diameter=0), export("planar-new.zip")], "x.sc", "planar.sc")
        planar_new = code("planar-new.zip")
        assert "G93" not in planar_new and " A" not in planar_new
        good([step("sketch.create", plane="XY", name="Profile control"),
              step("sketch.rectangle.two_point", p0=[20, 120], p1=[60, 130]),
              step("sketch.finish"),
              step("carvepath.job-setup", units="mm", width="80", height="130", thickness="12", z_zero="surface", xy_datum="lower_left"),
              step("carvepath.tool-library", action="new", name="profile-control"),
              step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis="x", return_home=False,
                   tool_change="pause", safe_z=5, plunge_gap=0, output_units="mm", spindle_start="wait"),
              step("carvepath.profile", profiles=[{"type":"profile", "sketch":"Profile control", "index":0}],
                   name="Profile control", tool="T1", side="on", ramp_angle_deg=0, depth=0.5, pass_depth=0.5),
              export("profile-new.zip")], save="profile.sc")
        profile_new = code("profile-new.zip")
        archive = str(args.old_exporter.resolve())
        review = command("plugin.install", {"path": archive, "dry_run": True})
        assert command("plugin.install", {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True})["installed"]
        approvals["carvepath-exporter"] = review["approval"]
        good([export("planar-old.zip")], "planar.sc")
        assert planar_new == code("planar-old.zip"), "planar Quick Engrave changed"
        print("planar Quick Engrave is byte-identical with old exporter")
        good([export("profile-old.zip")], "profile.sc")
        assert profile_new == code("profile-old.zip"), "wrapped Profile changed"
        print("wrapped Profile is byte-identical with old exporter")
        refuse([], "x.sc", "old exporter with X wrapped engraving")
        refuse([], "y.sc", "old exporter with Y wrapped engraving")

    print("SolidCraft package witness passed")
