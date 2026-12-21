"""Offline SolidCraft witness: a Profile or Pocket that leaves picked shapes out says so.

Build the packages of this change (tools/package.sh, dist/) and of main before it, then run with
solidcraft-cli on PATH:

    python3 tools/uncut_shapes_smoke.py --baseline-dist ../main/dist

Each in its own isolated profile with the MASSO post and the starter Tool Database (T2: the 1/4 in
end mill, T11 a drill), on a 300 x 200 x 18 mm job, in mm and in inches, it checks:

* an inside Profile of a Ø5 and a Ø20 circle, and a Pocket of a 5 x 40 and a 40 x 40 rectangle,
  reply with "1 of 2 shapes not cut: the 1/4 in end mill does not fit", and their files start with
  it as a WARNING. Without that line the file is main's, byte for byte;
* the same toolpaths on only the shapes they cut, and Drilling with min and max diameters, reply
  with no warning and export main's bytes;
* saved, reopened and redrawn, the Toolpaths panel's Status and a new export still say it.
"""
import argparse
import json
import os
import pathlib
import re
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--dist", type=pathlib.Path, default=pathlib.Path(__file__).resolve().parents[1] / "dist")
parser.add_argument("--baseline-dist", type=pathlib.Path, required=True, help="dist/ built from main before this change")
args = parser.parse_args()
cli = os.environ.get("CLI", "solidcraft-cli")
I = 25.4
WARNING = "1 of 2 shapes not cut: the 1/4 in end mill does not fit"


class Profile:
    """An isolated SolidCraft profile with one build's two packages installed."""

    def __init__(self, dist, folder):
        self.scratch = pathlib.Path(folder)
        for name in ("plugins", "library", "images", "data", "config", "out"):
            (self.scratch / name).mkdir()
        self.env = dict(os.environ, HOME=str(self.scratch), XDG_DATA_HOME=str(self.scratch / "data"), XDG_CONFIG_HOME=str(self.scratch / "config"))
        self.base = [cli, "--plugins-dir", str(self.scratch / "plugins"), "--keep-plugin-approvals"]
        self.approvals = {}
        for plugin in ("carvepath", "carvepath-exporter"):
            archive = (dist / f"{plugin}.zip").resolve()
            review = self.command("plugin.install", {"path": str(archive), "dry_run": True})
            self.approvals[plugin] = review["approval"]
            params = {"path": str(archive), "approval": review["approval"], "archive": review["archive"], "replace": True}
            if plugin == "carvepath":
                params["approve"] = {"folders": [
                    {"name": "images", "path": str(self.scratch / "images"), "read": True, "write": False},
                    {"name": "library", "path": str(self.scratch / "library"), "read": True, "write": True}]}
            assert self.command("plugin.install", params)["installed"]

    def command(self, name, params):
        return json.loads(subprocess.check_output(self.base + ["exec", name, json.dumps(params)], text=True, env=self.env))

    def step(self, command, **params):
        if command.startswith("carvepath."):
            plugin, entry = command.split(".")
            return {"command": "plugin.run", "params": {"path": str(self.scratch / "plugins" / plugin), "entry": entry,
                                                        "approval": self.approvals[plugin], "params": params}}
        return {"command": command, "params": params}

    def run(self, commands, src=None, save=None):
        recipe = self.scratch / "recipe.json"
        recipe.write_text(json.dumps({"commands": commands}))
        cmd = self.base + ["run", str(recipe), "--results"]
        if src:
            cmd += ["--in", str(self.scratch / src)]
        if save:
            cmd += ["--save", str(self.scratch / save)]
        r = subprocess.run(cmd, capture_output=True, text=True, env=self.env)
        assert r.returncode == 0, r.stdout[-2000:] + r.stderr[-2000:]
        out = json.loads(r.stdout)
        return out.get("results", out) if isinstance(out, dict) else out

    def export(self, name):
        return self.step("file.export", path=str(self.scratch / "out" / name), format="carvepath-exporter.gcode",
                         options={"files": "job"}, overwrite=True)

    def files(self, name):
        with zipfile.ZipFile(self.scratch / "out" / name) as z:
            return {n: z.read(n).decode() for n in z.namelist()}

    def setup(self, unit):
        k = I if unit == "in" else 1.0
        library = f"starter-{unit}"
        made = (self.scratch / "library" / f"{library}.json").exists()
        return [self.step("carvepath.tool-library", action="open" if made else "new", name=library),
                self.step("carvepath.job-setup", units=unit, width=str(300 / k), height=str(200 / k), thickness=str(18 / k),
                          z_zero="surface", xy_datum="lower_left"),
                self.step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5 / k, plunge_gap=2 / k,
                          output_units="inch" if unit == "in" else "mm", spindle_start="wait", spindle_delay_s=2.5,
                          return_home=True)]


def sketch(p, name, *shapes):
    return [p.step("sketch.create", plane="XY", name=name), *[p.step(*s[:1], **s[1]) for s in shapes], p.step("sketch.finish")]


def circle(x, y, d):
    return ("sketch.circle.center", dict(center=[x, y], radius=d / 2))


def rect(x, y, w, h):
    return ("sketch.rectangle.two_point", dict(p0=[x, y], p1=[x + w, y + h]))


def picks(name, *idx):
    return [dict(type="profile", sketch=name, index=i) for i in idx]


def designs(p, unit):
    """name -> (recipe steps, expected warning or None)."""
    k = I if unit == "in" else 1.0
    holes = sketch(p, "Holes", circle(50, 50, 5), circle(100, 50, 20))
    slots = sketch(p, "Slots", rect(50, 50, 5, 40), rect(80, 50, 40, 40))
    profile = lambda *i: p.step("carvepath.profile", profiles=picks("Holes", *i), name="In", tool="T2", depth=5 / k, side="inside", preview=False)
    pocket = lambda *i: p.step("carvepath.pocket", profiles=picks("Slots", *i), name="Slot", tool="T2", depth=5 / k, preview=False)
    drills = sketch(p, "Drills", circle(30, 150, 3), circle(60, 150, 6), circle(90, 150, 10))
    drill = p.step("carvepath.drilling", profiles=picks("Drills", 0, 1, 2), name="Drill", tool="T11", depth=6 / k,
                   min_diameter=4 / k, max_diameter=8 / k, preview=False)
    return {
        "profile": (holes + [profile(0, 1)], f"In: {WARNING}"),
        "pocket": (slots + [pocket(0, 1)], f"Slot: {WARNING}"),
        "all-cut": (holes + slots + [profile(1), pocket(1)], None),
        "drilling": (drills + [drill], None),
    }


def warning_of(results):
    replies = [r.get("result", r) for r in results if isinstance(r, dict)]
    ops = [o for r in replies if isinstance(r, dict) for o in r.get("operations", []) or []]
    return [o.get("warning") for o in ops if isinstance(o, dict) and "warning" in o]


def head_comments(code):
    """The comment lines before the first line of G-code."""
    out = []
    for line in code.splitlines():
        if not line.startswith("("):
            break
        out.append(line)
    return out


def panel_status(results, name):
    for r in results:
        res = r.get("result", r) if isinstance(r, dict) else None
        if isinstance(res, dict) and "toolpaths" in res and "total" in res:
            return next(t["status"] for t in res["toolpaths"] if t["name"] == name)
    raise AssertionError(f"no Toolpaths panel reply in {json.dumps(results)[:600]}")


with tempfile.TemporaryDirectory() as new_dir, tempfile.TemporaryDirectory() as old_dir:
    new, old = Profile(args.dist, new_dir), Profile(args.baseline_dist, old_dir)
    for unit in ("mm", "in"):
        for name in designs(new, unit):
            dest = f"{name}-{unit}.zip"
            got = new.run(new.setup(unit) + designs(new, unit)[name][0] + [new.export(dest)], save=f"{name}-{unit}.sc")
            old.run(old.setup(unit) + designs(old, unit)[name][0] + [old.export(dest)])
            want = designs(new, unit)[name][1]
            warnings = [w for w in warning_of(got) if w]
            after, before = new.files(dest), old.files(dest)
            assert sorted(after) == sorted(before), (name, unit, sorted(after), sorted(before))
            if want is None:
                assert not warnings, (name, unit, warnings)
                assert after == before, (name, unit, "differs from main")
                print(f"{name} {unit}: no warning, {len(after)} file(s) byte-identical to main")
                continue
            assert warnings == [want], (name, unit, warnings)
            line = f"( WARNING: {want} )"
            (file, code), = after.items()
            assert line in head_comments(code), (name, unit, head_comments(code))
            assert code.replace(line + "\n", "", 1) == before[file], (name, unit, "more than the warning line differs from main")
            print(f"{name} {unit}: reply {want!r}; file starts with the WARNING; otherwise byte-identical to main")

        # Saved, reopened, redrawn: the panel's Status and a new export still say it.
        for name, tp in (("profile", "In"), ("pocket", "Slot")):
            want = designs(new, unit)[name][1].split(": ", 1)[1]
            res = new.run([new.step("carvepath.toolpaths")], src=f"{name}-{unit}.sc")
            assert panel_status(res, tp) == want, (name, unit, panel_status(res, tp))
            res = new.run([new.step("carvepath.toolpaths", panel="toolpaths", event="select", row=f"{tp}#1"),
                           new.step("carvepath.toolpath-redraw"), new.step("carvepath.toolpaths"), new.export(f"re-{name}-{unit}.zip")],
                          src=f"{name}-{unit}.sc", save=f"re-{name}-{unit}.sc")
            assert panel_status(res, tp) == want, (name, unit, panel_status(res, tp))
            # The same program; only its title follows the design's name, which reopening gives it.
            (_, a), = new.files(f"re-{name}-{unit}.zip").items()
            (_, b), = new.files(f"{name}-{unit}.zip").items()
            assert a.replace(f"( Carvepath: {name}-{unit} )", "( Carvepath: Untitled )") == b, (name, unit, "the redrawn export differs")
            res = new.run([new.step("carvepath.toolpaths")], src=f"re-{name}-{unit}.sc")
            assert panel_status(res, tp) == want, (name, unit, panel_status(res, tp))
            print(f"{name} {unit}: Status {want!r} after save, reopen and Redraw; the export is unchanged")

print("uncut shapes smoke passed")
