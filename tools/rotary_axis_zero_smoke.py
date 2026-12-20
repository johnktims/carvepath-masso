"""Offline SolidCraft CLI witness for surface and cylinder-axis Z0.

Build current and base packages first. Pass --baseline-dist for the exact main
packages and --old-exporter for an older package's downgrade refusal.
"""
import argparse
import json
import os
import pathlib
import subprocess
import tempfile
import zipfile


parser = argparse.ArgumentParser()
parser.add_argument("--baseline-dist", type=pathlib.Path, required=True)
parser.add_argument("--old-exporter", type=pathlib.Path)
args = parser.parse_args()
root = pathlib.Path(__file__).resolve().parents[1]
cli = os.environ.get("CLI", "solidcraft-cli")


def check(result):
    assert result.returncode == 0, result.stdout + result.stderr
    return result


with tempfile.TemporaryDirectory() as folder:
    scratch = pathlib.Path(folder)
    for name in ("plugins", "library", "images", "data", "config"):
        (scratch / name).mkdir()
    env = os.environ.copy()
    env["XDG_DATA_HOME"] = str(scratch / "data")
    env["XDG_CONFIG_HOME"] = str(scratch / "config")
    base = [cli, "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]
    approvals = {}

    def command(name, params):
        return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True, env=env))

    def install(name, archive):
        archive = str(archive.resolve())
        review = command("plugin.install", {"path": archive, "dry_run": True})
        approvals[name] = review["approval"]
        params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
        if name == "carvepath":
            params["approve"] = {"folders": [
                {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
                {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
            ]}
        assert command("plugin.install", params)["installed"]

    def step(command_name, **params):
        if command_name.startswith("carvepath."):
            plugin, entry = command_name.split(".")
            return {"command": "plugin.run", "params": {
                "path": str(scratch / "plugins" / plugin), "entry": entry,
                "approval": approvals[plugin], "params": params,
            }}
        return {"command": command_name, "params": params}

    def run(name, steps, source=None, save=None):
        recipe = scratch / f"{name}.json"
        recipe.write_text(json.dumps({"commands": steps}))
        cmd = base + ["run", str(recipe), "--results"]
        if source:
            cmd += ["--in", str(scratch / source)]
        if save:
            cmd += ["--save", str(scratch / save)]
        return subprocess.run(cmd, capture_output=True, text=True, env=env)

    def export(name):
        return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode")

    def program(name):
        with zipfile.ZipFile(scratch / name) as archive:
            (entry,) = archive.namelist()
            return archive.read(entry).decode()

    def paired(surface, axis_code, scale):
        old = [line for line in surface.splitlines() if not line.startswith("(")]
        new = [line for line in axis_code.splitlines() if not line.startswith("(")]
        assert len(old) == len(new)
        z_count = 0
        for a, b in zip(old, new, strict=True):
            left, right = a.split(), b.split()
            assert len(left) == len(right), (a, b)
            for x, y in zip(left, right, strict=True):
                if x.startswith("Z") and y.startswith("Z"):
                    assert abs((float(y[1:]) - float(x[1:])) * scale - 25.4) < 3e-7, (x, y)
                    z_count += 1
                else:
                    assert x == y, (x, y)
        assert z_count >= 7

    baseline = args.baseline_dist.resolve()
    for name in ("carvepath", "carvepath-exporter"):
        install(name, baseline / f"{name}.zip")

    for mount in ("x", "y"):
        p0, p1 = ([25, 40], [125, 60]) if mount == "x" else ([40, 25], [60, 125])
        x_length, y_length = (150, 200) if mount == "x" else (200, 150)
        create = [
            step("sketch.create", plane="XY", name=f"Axis {mount}"),
            step("sketch.rectangle.two_point", p0=p0, p1=p1),
            step("sketch.finish"),
            step("carvepath.job-setup", units="mm", width=str(x_length), height=str(y_length), thickness="30", z_zero="surface", xy_datum="lower_left", preview=False),
            step("carvepath.tool-library", action="new", name=f"axis-{mount}"),
            step("carvepath.material-setup", post="masso", wrap_diameter=50.8, wrap_axis=mount, return_home=False,
                 tool_change="pause", safe_z=5, output_units="mm", spindle_start="wait", spindle_delay_s=2.5),
            step("carvepath.profile", profiles=[{"type": "profile", "sketch": f"Axis {mount}", "index": 0}],
                 name="Profile", tool="T1", side="on", ramp_angle_deg=0, depth=2.4, pass_depth=1.2),
            export(f"base-{mount}.zip"),
        ]
        check(run(f"create-{mount}", create, save=f"base-{mount}.sc"))
        check(run(f"base-inch-{mount}", [step("carvepath.material-setup", output_units="inch"), export(f"base-inch-{mount}.zip")],
                  source=f"base-{mount}.sc", save=f"base-inch-{mount}.sc"))
        check(run(f"base-axis-{mount}", [step("carvepath.job-setup", z_zero="axis", preview=False),
            step("carvepath.toolpath-redraw-changed"), export(f"base-axis-{mount}.zip")],
            source=f"base-{mount}.sc", save=f"base-axis-{mount}.sc"))
        check(run(f"base-inch-axis-{mount}", [step("carvepath.job-setup", z_zero="axis", preview=False),
            step("carvepath.toolpath-redraw-changed"), export(f"base-inch-axis-{mount}.zip")],
            source=f"base-inch-{mount}.sc", save=f"base-inch-axis-{mount}.sc"))

    for name in ("carvepath", "carvepath-exporter"):
        install(name, root / "dist" / f"{name}.zip")

    for mount in ("x", "y"):
        check(run(f"current-{mount}", [export(f"current-{mount}.zip")], source=f"base-{mount}.sc"))
        assert program(f"base-{mount}.zip") == program(f"current-{mount}.zip"), "legacy surface NC changed"
        check(run(f"current-inch-{mount}", [export(f"current-inch-{mount}.zip")], source=f"base-inch-{mount}.sc"))
        assert program(f"base-inch-{mount}.zip") == program(f"current-inch-{mount}.zip"), "legacy inch NC changed"
        check(run(f"current-axis-{mount}", [export(f"current-axis-{mount}.zip")], source=f"base-axis-{mount}.sc"))
        assert program(f"base-axis-{mount}.zip") == program(f"current-axis-{mount}.zip"), "axis-zero mm NC changed"
        check(run(f"current-inch-axis-{mount}", [export(f"current-inch-axis-{mount}.zip")], source=f"base-inch-axis-{mount}.sc"))
        assert program(f"base-inch-axis-{mount}.zip") == program(f"current-inch-axis-{mount}.zip"), "axis-zero inch NC changed"
        axis_result = check(run(f"axis-{mount}", [step("carvepath.job-setup", z_zero="axis"), step("carvepath.toolpath-redraw-changed"), export(f"axis-{mount}.zip")],
                                source=f"base-{mount}.sc", save=f"axis-{mount}.sc"))
        results = json.loads(axis_result.stdout)
        if isinstance(results, dict):
            results = results["results"]
        assert "Profile" in results[1]["result"]["redrawn"], results[1]
        axis_code = program(f"axis-{mount}.zip")
        paired(program(f"base-{mount}.zip"), axis_code, 1.0)
        assert "axis Z0" in axis_code and "G0 Z30.40000000" in axis_code
        check(run(f"reopen-{mount}", [export(f"reopen-{mount}.zip")], source=f"axis-{mount}.sc"))
        assert axis_code == program(f"reopen-{mount}.zip")
        check(run(f"inch-surface-{mount}", [step("carvepath.material-setup", output_units="inch"),
                                           step("carvepath.job-setup", z_zero="surface", preview=False), export(f"inch-surface-{mount}.zip")],
                  source=f"axis-{mount}.sc", save=f"inch-surface-{mount}.sc"))
        check(run(f"inch-axis-{mount}", [step("carvepath.job-setup", z_zero="axis", preview=False), export(f"inch-axis-{mount}.zip")],
                  source=f"inch-surface-{mount}.sc"))
        paired(program(f"inch-surface-{mount}.zip"), program(f"inch-axis-{mount}.zip"), 25.4)
        check(run(f"restore-{mount}", [step("carvepath.job-setup", z_zero="surface", preview=False), export(f"restore-{mount}.zip")],
                  source=f"axis-{mount}.sc"))
        assert program(f"base-{mount}.zip") == program(f"restore-{mount}.zip")
        invalid = run(f"invalid-{mount}", [step("carvepath.material-setup", wrap_diameter=0)],
                      source=f"axis-{mount}.sc", save=f"invalid-{mount}.sc")
        assert invalid.returncode and not (scratch / f"invalid-{mount}.sc").exists()

    if args.old_exporter:
        install("carvepath-exporter", args.old_exporter)
        for mount in ("x", "y"):
            name = f"downgrade-{mount}.zip"
            result = run(f"downgrade-{mount}", [export(name)], source=f"axis-{mount}.sc")
            assert result.returncode and not (scratch / name).exists(), result.stdout + result.stderr
            assert "invalid Carvepath setup" in result.stdout + result.stderr, result.stdout + result.stderr

    print("SolidCraft CLI 0.63.0: exact main surface and axis-zero NC in X/Y mm/in; axis Z+25.4 mm, reopen, restore and old-exporter refusal passed")
