"""Packaged SolidCraft rotary-grid witness. Writes four actual exported NC files.

Usage: CLI=solidcraft-cli python3 tools/rotary_relief_smoke.py OUTDIR
"""
import json
import math
import os
import pathlib
import shutil
import subprocess
import sys
import zipfile

root = pathlib.Path(__file__).resolve().parents[1]
out = pathlib.Path(sys.argv[1]).resolve()
out.mkdir(parents=True, exist_ok=True)
scratch = out / "host"
scratch.mkdir(exist_ok=True)
for name in ("plugins", "library", "images", "data", "config"):
    (scratch / name).mkdir(exist_ok=True)
shutil.copyfile(root / "tools/rotary_relief_grid.json", scratch / "images/grid.json")
env = os.environ.copy()
env["XDG_DATA_HOME"] = str(scratch / "data")
env["XDG_CONFIG_HOME"] = str(scratch / "config")
cli = os.environ.get("CLI", "solidcraft-cli")
base = [cli, "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]
approvals = {}


def command(name, params):
    return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True, env=env))


def install(name, path):
    path = str(path.resolve())
    review = command("plugin.install", {"path": path, "dry_run": True})
    approvals[name] = review["approval"]
    params = {"path": path, "approval": review["approval"], "archive": review["archive"], "replace": True}
    if name == "carvepath":
        params["approve"] = {"fuel": 100000000000, "folders": [
            {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
            {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
        ]}
    assert command("plugin.install", params)["installed"]


def step(command_name, **params):
    if command_name.startswith("carvepath."):
        return {"command": "plugin.run", "params": {"path": str(scratch / "plugins/carvepath"), "entry": command_name.split(".", 1)[1],
            "approval": approvals["carvepath"], "params": params}}
    return {"command": command_name, "params": params}


def run(name, steps, source=None, save=None):
    recipe = scratch / f"{name}.json"
    recipe.write_text(json.dumps({"commands": steps}))
    cmd = base + ["run", str(recipe), "--results"]
    if source: cmd += ["--in", str(scratch / source)]
    if save: cmd += ["--save", str(scratch / save)]
    result = subprocess.run(cmd, capture_output=True, text=True, env=env)
    (scratch / f"{name}.log").write_text(result.stdout + result.stderr)
    return result


def checked(result):
    assert result.returncode == 0, result.stdout + result.stderr
    return result


def export(name):
    return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode")


def program(name):
    with zipfile.ZipFile(scratch / name) as archive:
        (entry,) = archive.namelist()
        return archive.read(entry)


def design(name):
    with zipfile.ZipFile(scratch / name) as archive:
        return json.loads(archive.read("document.json"))


def owned_preview(doc):
    owner = doc["metadata"]["org.carvepath.preview_owners"]["sketches"]["flat:Relief 1"]
    return next(f["sketch"] for f in doc["features"] if f["id"] == owner["id"] and f["name"] == owner["name"])


def stored_variant(source, target, setting, value):
    with zipfile.ZipFile(scratch / source) as src, zipfile.ZipFile(scratch / target, "w") as dst:
        doc = json.loads(src.read("document.json"))
        if setting == "safe_z":
            doc["metadata"]["org.carvepath.setup"]["machine"]["safe_z"] = value
        else:
            paths = doc["metadata"]["org.carvepath.job"]["toolpaths"]
            list(paths.values())[0][0]["tool"][setting] = value
        for entry in src.infolist():
            data = json.dumps(doc).encode() if entry.filename == "document.json" else src.read(entry.filename)
            dst.writestr(entry, data)


def tag_variant(source, target, variant, mount):
    with zipfile.ZipFile(scratch / source) as src, zipfile.ZipFile(scratch / target, "w") as dst:
        doc = json.loads(src.read("document.json"))
        saved = doc["metadata"]["org.carvepath.job"]
        payload = list(saved["toolpaths"].values())[0]
        dedicated = f"rotary_relief_{mount}"
        if variant == "missing": saved["toolpaths"] = payload
        elif variant == "ordinary": saved["toolpaths"] = {f"rotary_{mount}": payload}
        elif variant == "underside": saved["toolpaths"] = {"underside_3d": payload}
        elif variant == "wrong_axis": saved["toolpaths"] = {f"rotary_relief_{'y' if mount == 'x' else 'x'}": payload}
        elif variant == "empty": saved["toolpaths"] = {dedicated: []}
        elif variant == "extra": saved["toolpaths"] = {dedicated: payload + payload}
        elif variant == "mixed": saved["toolpaths"] = {dedicated: payload, f"rotary_{mount}": []}
        elif variant == "ordinary_payload":
            payload[0]["type"] = "profile"
            saved["toolpaths"] = {dedicated: payload}
        else: raise AssertionError(variant)
        for entry in src.infolist():
            data = json.dumps(doc).encode() if entry.filename == "document.json" else src.read(entry.filename)
            dst.writestr(entry, data)


def finish(grid="grid.json", name="Relief 1", preview=True):
    return step("carvepath.3d-finishing", name=name, grid_file=grid, stock_allowance=0.2,
        tool_type="ball_nose", tool_diameter=3, feed=600, plunge_feed=200, rpm=18000, preview=preview)


for name in ("carvepath", "carvepath-exporter"):
    install(name, root / "dist" / f"{name}.zip")

for mount in ("x", "y"):
    width, height = (80, math.pi * 40) if mount == "x" else (math.pi * 40, 80)
    created = checked(run(f"create-{mount}", [
        step("carvepath.job-setup", units="mm", width=str(width), height=str(height), thickness="20", z_zero="surface", xy_datum="lower_left", preview=False),
        step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis=mount, return_home=False,
             tool_change="pause", safe_z=5, output_units="mm"),
        step("carvepath.job-setup", z_zero="axis", preview=False),
        finish(), export(f"{mount}-mm.zip"),
    ], save=f"{mount}.sc"))
    assert "Relief 1" in created.stdout
    code = program(f"{mount}-mm.zip")
    (out / f"{mount}-mm.nc").write_bytes(code)
    assert b"G0 Z25.00000000" in code and b"G93\n" in code
    checked(run(f"reopen-{mount}", [export(f"reopen-{mount}.zip")], source=f"{mount}.sc"))
    assert program(f"reopen-{mount}.zip") == code
    checked(run(f"inch-{mount}", [step("carvepath.material-setup", output_units="inch"), export(f"{mount}-inch.zip")],
        source=f"{mount}.sc", save=f"{mount}-inch.sc"))
    inch = program(f"{mount}-inch.zip")
    (out / f"{mount}-inch.nc").write_bytes(inch)
    checked(run(f"inch-reopen-{mount}", [export(f"inch-reopen-{mount}.zip")], source=f"{mount}-inch.sc"))
    assert program(f"inch-reopen-{mount}.zip") == inch

grid = json.loads((scratch / "images/grid.json").read_text())
for x in range(20, 61):
    delta = 0.02 * math.sin(math.pi * (x - 20) / 40) ** 2
    grid["radius_mm"][x] = [round(r - delta, 9) for r in grid["radius_mm"][x]]
(scratch / "images/grid.json").write_text(json.dumps(grid))
changed = checked(run("source-edit", [step("carvepath.toolpath-redraw-changed"), export("changed.zip")], source="x.sc", save="changed.sc"))
assert program("changed.zip") != program("x-mm.zip")
checked(run("changed-reopen", [export("changed-reopen.zip")], source="changed.sc"))
assert program("changed-reopen.zip") == program("changed.zip")
checked(run("setup-edit", [step("carvepath.material-setup", safe_z=6), step("carvepath.toolpath-redraw-changed"),
    export("setup-edit.zip")], source="changed.sc", save="setup-edit.sc"))
assert b"G0 Z26.00000000" in program("setup-edit.zip")
checked(run("setup-reopen", [export("setup-reopen.zip")], source="setup-edit.sc"))
assert program("setup-reopen.zip") == program("setup-edit.zip")
bad = grid.copy()
bad["radius_mm"] = [r.copy() for r in grid["radius_mm"]]
bad["radius_mm"][40][360] -= 0.2
(scratch / "images/grid.json").write_text(json.dumps(bad))
rejected = run("bad-seam", [
    step("carvepath.job-setup", units="mm", width="80", height=str(math.pi * 40), thickness="20", z_zero="surface", xy_datum="lower_left", preview=False),
    step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis="x", return_home=False,
         tool_change="pause", safe_z=5, output_units="mm"),
    step("carvepath.job-setup", z_zero="axis", preview=False),
    finish(), export("bad.zip"),
])
assert rejected.returncode and not (scratch / "bad.zip").exists()

if len(sys.argv) > 2:
    install("carvepath-exporter", pathlib.Path(sys.argv[2]) / "carvepath-exporter.zip")
    for mount in ("x", "y"):
        refused = run(f"old-exporter-{mount}", [export(f"old-{mount}.zip")], source=f"{mount}.sc")
        assert refused.returncode and not (scratch / f"old-{mount}.zip").exists(), refused.stdout + refused.stderr
    install("carvepath-exporter", root / "dist/carvepath-exporter.zip")

# Direct form reapply after reopen, with a same-name but changed source, must update the
# snapshot, owned geometry and export together. Repeat with drawing disabled.
(scratch / "images/grid.json").write_text(json.dumps(grid))
for mount in ("x", "y"):
    source = f"{mount}.sc"
    before = design(source)
    before_code = program(f"{mount}-mm.zip")
    checked(run(f"reapply-{mount}", [finish(), export(f"reapply-{mount}.zip")], source=source, save=f"reapply-{mount}.sc"))
    after = design(f"reapply-{mount}.sc")
    assert after["metadata"]["org.carvepath.job"] != before["metadata"]["org.carvepath.job"]
    assert owned_preview(after) != owned_preview(before)
    assert program(f"reapply-{mount}.zip") != before_code
    checked(run(f"reapply-reopen-{mount}", [export(f"reapply-reopen-{mount}.zip")], source=f"reapply-{mount}.sc"))
    assert program(f"reapply-reopen-{mount}.zip") == program(f"reapply-{mount}.zip")

checked(run("preview-off", [finish(preview=False), export("preview-off.zip")], source="x.sc", save="preview-off.sc"))
off = design("preview-off.sc")
assert off["metadata"]["org.carvepath.job"]["toolpaths"]["rotary_relief_x"][0]["drawn"] is False
assert "flat:Relief 1" not in off["metadata"]["org.carvepath.preview_owners"]["sketches"]
checked(run("preview-off-reopen", [export("preview-off-reopen.zip")], source="preview-off.sc"))
assert program("preview-off.zip") == program("preview-off-reopen.zip")

# A bad replacement fails before modifying the source design, making a new save or a ZIP.
(scratch / "images/grid.json").write_text(json.dumps(bad))
original_design = (scratch / "x.sc").read_bytes()
failed = run("bad-reapply", [finish(), export("bad-reapply.zip")], source="x.sc", save="bad-reapply.sc")
assert failed.returncode and not (scratch / "bad-reapply.sc").exists() and not (scratch / "bad-reapply.zip").exists()
assert (scratch / "x.sc").read_bytes() == original_design
(scratch / "images/grid.json").write_text(json.dumps(grid))

# Valid stored tool/setup entries that would format an invalid move must refuse in the
# actual older/newer host exporter before a ZIP is created.
for mount in ("x", "y"):
    for unit in ("mm", "inch"):
        source = f"{mount}.sc" if unit == "mm" else f"{mount}-inch.sc"
        for setting, value in (("feed", 1e-12), ("plunge_feed", 1e-12), ("safe_z", 1e9)):
            name = f"{mount}-{unit}-{setting}"
            stored_variant(source, f"{name}.sc", setting, value)
            rejected = run(name, [export(f"{name}.zip")], source=f"{name}.sc")
            assert rejected.returncode and not (scratch / f"{name}.zip").exists(), rejected.stdout + rejected.stderr
            if setting != "safe_z":
                form = finish()
                form["params"][setting] = 1e-12
                refused = run(f"{name}-apply", [form, export(f"{name}-apply.zip")], source=source, save=f"{name}-apply.sc")
                assert refused.returncode and not (scratch / f"{name}-apply.zip").exists() and not (scratch / f"{name}-apply.sc").exists()

for mount in ("x", "y"):
    for variant in ("missing", "ordinary", "underside", "wrong_axis", "empty", "extra", "mixed", "ordinary_payload"):
        name = f"tag-{mount}-{variant}"
        tag_variant(f"{mount}.sc", f"{name}.sc", variant, mount)
        rejected = run(name, [export(f"{name}.zip")], source=f"{name}.sc")
        assert rejected.returncode and not (scratch / f"{name}.zip").exists(), rejected.stdout + rejected.stderr

print("Packaged SolidCraft: X/Y mm/in, direct reapply, preview off, save/reopen bytes, source edit, invalid/stored-value and old-exporter refusals passed")
