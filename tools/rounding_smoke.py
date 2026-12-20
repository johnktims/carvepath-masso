"""Offline SolidCraft 0.63 witness for the saved square-stock rounding operation.

Build current and exact-main packages first, then pass --baseline-dist.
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
parser.add_argument("--baseline-supports-rounding", action="store_true", help="compare exact main rounding NC instead of an older exporter's refusal")
args = parser.parse_args()
root = pathlib.Path(__file__).resolve().parents[1]
cli = os.environ.get("CLI", "solidcraft-cli")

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
        review = command("plugin.install", {"path": str(archive.resolve()), "dry_run": True})
        approvals[name] = review["approval"]
        params = {"path": str(archive.resolve()), "approval": review["approval"], "archive": review["archive"], "replace": True}
        if name == "carvepath":
            params["approve"] = {"folders": [
                {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
                {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
            ]}
        assert command("plugin.install", params)["installed"]

    def step(command_name, **params):
        if command_name.startswith("carvepath."):
            _, entry = command_name.split(".")
            return {"command": "plugin.run", "params": {"path": str(scratch / "plugins/carvepath"), "entry": entry,
                "approval": approvals["carvepath"], "params": params}}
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

    def checked(result):
        assert result.returncode == 0, result.stdout + result.stderr
        return result

    def export(name):
        return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode")

    def program(name):
        with zipfile.ZipFile(scratch / name) as archive:
            (entry,) = archive.namelist()
            return archive.read(entry).decode()

    # Exact-main controls: the existing axis-zero witness compares old and new packages
    # independently. Here the baseline exporter is also used to prove refusal of a new save.
    for name in ("carvepath", "carvepath-exporter"):
        install(name, root / "dist" / f"{name}.zip")
    for mount in ("x", "y"):
        width, height = (80, 125.663706) if mount == "x" else (125.663706, 80)
        created = checked(run(f"create-{mount}", [
            step("carvepath.job-setup", units="mm", width=str(width), height=str(height), thickness="45", z_zero="surface", xy_datum="lower_left", preview=False),
            step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis=mount,
                 return_home=False, tool_change="pause", safe_z=5, output_units="mm"),
            step("carvepath.job-setup", z_zero="axis", preview=False),
            step("carvepath.round-square-stock", name="Round 1", blank_side=45, tool_diameter=6,
                 pass_depth=2, stepover=0.4, feed=700, plunge_feed=200, rpm=18000, preview=True),
            export(f"round-{mount}.zip"),
        ], save=f"round-{mount}.sc"))
        assert "Round 1" in created.stdout
        code = program(f"round-{mount}.zip")
        assert "G0 Z36.81980516" in code and "G93\n" in code
        checked(run(f"reopen-{mount}", [export(f"reopen-{mount}.zip")], source=f"round-{mount}.sc"))
        assert program(f"reopen-{mount}.zip") == code
        checked(run(f"inch-{mount}", [step("carvepath.material-setup", output_units="inch"), export(f"inch-{mount}.zip")],
                    source=f"round-{mount}.sc", save=f"inch-{mount}.sc"))
        inch = program(f"inch-{mount}.zip")
        assert "G20 G90" in inch and "G93\n" in inch
        checked(run(f"inch-reopen-{mount}", [export(f"inch-reopen-{mount}.zip")], source=f"inch-{mount}.sc"))
        assert program(f"inch-reopen-{mount}.zip") == inch
        checked(run(f"job-inch-{mount}", [step("carvepath.job-setup", units="in", preview=False),
            step("carvepath.toolpath-redraw-changed"), export(f"job-inch-{mount}.zip")],
            source=f"inch-{mount}.sc", save=f"job-inch-{mount}.sc"))
        checked(run(f"job-inch-reopen-{mount}", [export(f"job-inch-reopen-{mount}.zip")], source=f"job-inch-{mount}.sc"))
        assert program(f"job-inch-reopen-{mount}.zip") == program(f"job-inch-{mount}.zip")
        changed = checked(run(f"changed-{mount}", [step("carvepath.material-setup", safe_z=6),
            step("carvepath.toolpath-redraw-changed"), export(f"changed-{mount}.zip")],
            source=f"round-{mount}.sc", save=f"changed-{mount}.sc"))
        assert "Round 1" in changed.stdout and "G0 Z37.81980516" in program(f"changed-{mount}.zip")
        checked(run(f"stock-edit-{mount}", [step("carvepath.job-setup", thickness="46", preview=False),
            step("carvepath.round-square-stock", name="Round 1", blank_side=46, tool_diameter=6,
                 pass_depth=2, stepover=0.4, feed=700, plunge_feed=200, rpm=18000, preview=True),
            export(f"stock-edit-{mount}.zip")], source=f"round-{mount}.sc", save=f"stock-edit-{mount}.sc"))
        stock_code = program(f"stock-edit-{mount}.zip")
        assert "G0 Z37.52691194" in stock_code and stock_code != code
        checked(run(f"stock-reopen-{mount}", [export(f"stock-reopen-{mount}.zip")], source=f"stock-edit-{mount}.sc"))
        assert program(f"stock-reopen-{mount}.zip") == stock_code
        bad = run(f"bad-{mount}", [step("carvepath.round-square-stock", name="Round 1", blank_side=40)],
                  source=f"round-{mount}.sc", save=f"bad-{mount}.sc")
        assert bad.returncode and not (scratch / f"bad-{mount}.sc").exists()
        install("carvepath-exporter", args.baseline_dist / "carvepath-exporter.zip")
        refused = run(f"old-{mount}", [export(f"old-{mount}.zip")], source=f"round-{mount}.sc")
        if args.baseline_supports_rounding:
            checked(refused)
            assert program(f"old-{mount}.zip") == code, "candidate rounding NC differs from exact main"
        else:
            assert refused.returncode and not (scratch / f"old-{mount}.zip").exists(), refused.stdout + refused.stderr
        install("carvepath-exporter", root / "dist/carvepath-exporter.zip")

        # Exact finite host inputs from the independent NC BLOCK, plus the index/plunge
        # precision edges. A rejected operation must leave no exported archive.
        for units in ("mm", "inch"):
            for case, feed, plunge, safe_z in (
                ("tiny-feed", 1e-9, 200, 5),
                ("tiny-index", 1e-8, 200, 5),
                ("imprecise-index", 1e-7, 200, 5),
                ("tiny-plunge", 700, 1e-10, 5),
                ("huge-clearance", 700, 200, 1e301),
            ):
                archive = f"invalid-{mount}-{units}-{case}.zip"
                rejected = run(f"invalid-{mount}-{units}-{case}", [
                    step("carvepath.job-setup", units="mm", width=str(width), height=str(height),
                         thickness="45", z_zero="surface", xy_datum="lower_left", preview=False),
                    step("carvepath.material-setup", post="masso", wrap_diameter=40, wrap_axis=mount,
                         return_home=False, tool_change="pause", safe_z=safe_z, output_units=units),
                    step("carvepath.job-setup", z_zero="axis", preview=False),
                    step("carvepath.round-square-stock", name="Invalid", blank_side=45, tool_diameter=6,
                         pass_depth=2, stepover=0.4, feed=feed, plunge_feed=plunge, rpm=18000, preview=False),
                    export(archive),
                ])
                assert rejected.returncode and not (scratch / archive).exists(), rejected.stdout + rejected.stderr

    base_result = "exact-main byte comparison" if args.baseline_supports_rounding else "old-exporter no-file refusal"
    print(f"SolidCraft 0.63: X/Y mm/in rounding, save/reopen bytes, changed-setup redraw, invalid precision/range no-file refusal and {base_result} passed")
