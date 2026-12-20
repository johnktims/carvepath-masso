"""Offline X/Y recovery: restored sheet, cylinder and A0 seam persist at a new diameter.

Run after tools/package.sh with SolidCraft CLI 0.63.0. Requires older planar and X-only
plugin packages; each design is isolated and no machine is contacted.
"""
import argparse
import json
import math
import os
import pathlib
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--planar-plugin", type=pathlib.Path, required=True)
parser.add_argument("--x-only-plugin", type=pathlib.Path, required=True)
args = parser.parse_args()
root = pathlib.Path(__file__).resolve().parents[1]
cli = os.environ.get("CLI", "solidcraft-cli")


class Host:
    def __init__(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = pathlib.Path(self.tmp.name)
        for name in ("images", "library", "plugins"):
            (self.path / name).mkdir()
        self.env = dict(os.environ, HOME=str(self.path), XDG_DATA_HOME=str(self.path / "data"), XDG_CONFIG_HOME=str(self.path / "config"))
        self.base = [cli, "--plugins-dir", str(self.path / "plugins"), "--keep-plugin-approvals"]
        self.approvals = {}
        for plugin in ("carvepath", "carvepath-exporter"):
            self.install(plugin, root / "dist" / f"{plugin}.zip")

    def command(self, name, params):
        return json.loads(subprocess.check_output(self.base + ["exec", name, json.dumps(params)], env=self.env, text=True))

    def install(self, plugin, archive):
        archive = str(archive.resolve())
        reviewed = self.command("plugin.install", {"path": archive, "dry_run": True})
        params = {"path": archive, "approval": reviewed["approval"], "archive": reviewed["archive"], "replace": True}
        if plugin == "carvepath":
            params["approve"] = {"folders": [
                {"name": "images", "path": str(self.path / "images"), "read": True, "write": False},
                {"name": "library", "path": str(self.path / "library"), "read": True, "write": True},
            ]}
        assert self.command("plugin.install", params)["installed"]
        self.approvals[plugin] = reviewed["approval"]

    def step(self, command, **params):
        if command.startswith("carvepath."):
            return {"command": "plugin.run", "params": {"path": str(self.path / "plugins" / "carvepath"),
                    "entry": command.split(".", 1)[1], "approval": self.approvals["carvepath"], "params": params}}
        return {"command": command, "params": params}

    def run(self, commands, source=None, save=None):
        recipe = self.path / "recipe.json"
        recipe.write_text(json.dumps({"commands": commands}))
        results_path = self.path / "results.json"
        results_path.unlink(missing_ok=True)
        argv = self.base + ["run", str(recipe), "--results", "--json-out", str(results_path)]
        if source:
            argv += ["--in", str(self.path / source)]
        if save:
            argv += ["--save", str(self.path / save)]
        proc = subprocess.run(argv, env=self.env, capture_output=True, text=True)
        results = json.loads(results_path.read_text()) if results_path.exists() else []
        return proc, results

    def good(self, commands, source=None, save=None):
        proc, results = self.run(commands, source, save)
        assert proc.returncode == 0, proc.stdout + proc.stderr
        return results

    def summary(self, design):
        return self.good([self.step("document.inspect", timeline="summary", bodies=False)], design)[-1]

    def sketch(self, design, name):
        return self.good([self.step("sketch.inspect", sketch=name)], design)[-1]

    def export(self, design, name):
        target = self.path / name
        self.good([self.step("file.export", path=str(target), format="carvepath-exporter.gcode")], design)
        with zipfile.ZipFile(target) as archive:
            (member,) = archive.namelist()
            return archive.read(member)


def wire_z(sketch):
    return min(v["start"][2] for v in sketch["wires"])


def old_design(host, axis, collision=False):
    stock = dict(units="mm", width="120", height="120", thickness="20", z_zero="surface", xy_datum="lower_left")
    steps = [host.step("sketch.create", plane="XY", name="Source"),
             host.step("sketch.line", points=[[20, 20], [45, 20], [45, 45], [20, 45]], closed=True),
             host.step("sketch.finish"), host.step("carvepath.job-setup", **stock),
             host.step("carvepath.tool-library", action="new", name=f"restore-{axis}"),
             host.step("carvepath.material-setup", post="masso", wrap_diameter=50.8, wrap_axis=axis,
                       return_home=False, tool_change="pause", safe_z=5, plunge_gap=2, output_units="mm", spindle_start="wait"),
             host.step("carvepath.profile", profiles=[{"type": "profile", "sketch": "Source", "index": 0}],
                       name="Route", tool="T1", side="on", depth=1)]
    host.good(steps, save="original.sc")
    original_source = host.sketch("original.sc", "Source")
    original_id = next(s["id"] for s in host.summary("original.sc")["sketches"] if s["name"] == "Source")
    old_nc = host.export("original.sc", "original.zip")
    old_plugin = args.planar_plugin if axis == "x" else args.x_only_plugin
    host.install("carvepath", old_plugin)
    host.good([host.step("carvepath.job-setup", **stock)], "original.sc", "dropped.sc")
    host.install("carvepath", root / "dist/carvepath.zip")
    input_design = "dropped.sc"
    user_name = user_id = user_wires = None
    if collision:
        dropped = host.summary("dropped.sc")
        owner = dropped["metadata"]["org.carvepath.preview_owners"]["sketches"]["cylinder"]
        live = next(s for s in dropped["sketches"] if s["name"] == owner["name"])
        user_name = owner["name"]
        host.good([host.step("timeline.delete", feature=live["id"]),
                   host.step("sketch.create", plane="XY", name=user_name),
                   host.step("sketch.line", points=[[5, 5], [15, 5], [15, 15], [5, 15]], closed=True),
                   host.step("sketch.finish")], "dropped.sc", "collision.sc")
        input_design = "collision.sc"
        user_id = next(s["id"] for s in host.summary(input_design)["sketches"] if s["name"] == user_name)
        user_wires = host.sketch(input_design, user_name)["wires"]
    for label, fields in (("unticked", {}), ("wrong-axis", {f"restore_{axis}_wrap": True, "wrap_axis": "y" if axis == "x" else "x", "wrap_diameter": 60}),
                          ("zero", {f"restore_{axis}_wrap": True, "wrap_axis": axis, "wrap_diameter": 0})):
        target = f"{label}.sc"
        proc, _ = host.run([host.step("carvepath.material-setup", **fields)], input_design, target)
        assert proc.returncode and not (host.path / target).exists(), (axis, label, proc.stdout, proc.stderr)
    full = dict(post="masso", wrap_axis=axis, wrap_diameter=60, return_home=False, tool_change="pause",
                safe_z=5, plunge_gap=2, output_units="mm", spindle_start="wait")
    full[f"restore_{axis}_wrap"] = True
    reply = host.good([host.step("carvepath.material-setup", **full)], input_design, "restored.sc")[-1]["result"]
    assert "restored" in reply and f"along {axis.upper()}" in reply["restored"], reply
    restored = host.summary("restored.sc")
    assert next(s["id"] for s in restored["sketches"] if s["name"] == "Source") == original_id
    assert host.sketch("restored.sc", "Source")["wires"] == original_source["wires"]
    setup = restored["metadata"]["org.carvepath.setup"]
    assert setup["machine"].get("wrap_axis", "x") == axis and setup["machine"]["wrap_diameter"] == 60
    around = "height" if axis == "x" else "width"
    axial = "width" if axis == "x" else "height"
    assert abs(setup["job"][around] - math.pi * 60) < 1e-5 and setup["job"][axial] == 120
    owners = restored["metadata"]["org.carvepath.preview_owners"]["sketches"]
    for slot in ("material", "cylinder", "seam"):
        owner = owners[slot]
        assert any(s["id"] == owner["id"] and s["name"] == owner["name"] for s in restored["sketches"]), (axis, slot, owner)
    cyl = reply["rotary_preview"]["cylinder"]
    seam = reply["rotary_preview"]["seam"]
    assert cyl == owners["cylinder"]["name"] and seam == owners["seam"]["name"]
    if collision:
        assert cyl != user_name and user_name and user_id
        assert next(s["id"] for s in restored["sketches"] if s["name"] == user_name) == user_id
        assert host.sketch("restored.sc", user_name)["wires"] == user_wires
    assert abs(wire_z(host.sketch("restored.sc", cyl)) + 60) < 1e-4, (axis, cyl)
    assert host.sketch("restored.sc", seam)["wires"]
    material = host.sketch("restored.sc", reply["preview"])
    assert material["wires"]
    again = host.summary("restored.sc")
    assert again["metadata"]["org.carvepath.preview_owners"] == restored["metadata"]["org.carvepath.preview_owners"]
    assert abs(wire_z(host.sketch("restored.sc", cyl)) + 60) < 1e-4
    nc = host.export("restored.sc", "restored.zip")
    assert b"diameter 60 mm" in nc and nc != old_nc and b"G93" in nc, axis
    host.good([host.step("carvepath.toolpath-redraw-changed")], "restored.sc", "redrawn.sc")
    assert host.export("redrawn.sc", "redrawn.zip") == nc
    print(f"{axis.upper()} ({'colliding user cylinder' if collision else 'owned cylinder'}): Ø60 restore persisted sheet, cylinder z-min -60, seam and source; NC complete; invalid repairs refused")


for axis in ("x", "y"):
    old_design(Host(), axis)
    old_design(Host(), axis, collision=True)
print("X/Y rotary recovery preview smoke passed")
