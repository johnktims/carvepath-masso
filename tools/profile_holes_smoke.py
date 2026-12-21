"""Offline SolidCraft 0.63 witness: a router Profile cuts a part's holes before its outline.

Designs are made and exported with the exact-main packages, then reopened and exported with the
candidate's. Profiles of shapes with holes come out with the same passes, reordered: every hole
pass before its shape's outline, one shape finished before the next. Everything else is byte for
byte main's.

Build both: `tools/package.sh` here and in a checkout of main, then pass --baseline-dist.
"""
import argparse
import collections
import json
import math
import os
import pathlib
import re
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--baseline-dist", type=pathlib.Path, required=True, help="dist/ of exact main")
args = parser.parse_args()
root = pathlib.Path(__file__).resolve().parents[1]
cli = os.environ.get("CLI", "solidcraft-cli")

with tempfile.TemporaryDirectory() as folder:
    scratch = pathlib.Path(folder)
    for name in ("plugins", "library", "images", "data", "config"):
        (scratch / name).mkdir()
    env = os.environ.copy()
    env.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))
    base = [cli, "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]
    approvals = {}

    def command(name, params):
        return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True, env=env))

    def install(dist):
        for name in ("carvepath", "carvepath-exporter"):
            archive = (dist / f"{name}.zip").resolve()
            review = command("plugin.install", {"path": str(archive), "dry_run": True})
            approvals[name] = review["approval"]
            params = {"path": str(archive), "approval": review["approval"], "archive": review["archive"], "replace": True}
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
        result = subprocess.run(cmd, capture_output=True, text=True, env=env)
        assert result.returncode == 0, name + ": " + result.stdout[-2000:] + result.stderr[-2000:]
        return result

    def export(name):
        return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode", overwrite=True)

    def program(name):
        with zipfile.ZipFile(scratch / name) as archive:
            (entry,) = archive.namelist()
            return archive.read(entry).decode()

    def passes(code):
        """Each pass's cutting moves (G1/G2/G3 lines), in the order cut."""
        out = []
        for line in code.splitlines():
            if line.startswith("( pass"):
                out.append([])
            elif line.startswith("( --") or line.startswith("( ===="):
                out.append(None)
            elif out and out[-1] is not None and re.match(r"G[123]\b", line):
                out[-1].append(line)
        return [p for p in out if p]

    def ends(p):
        return [tuple(float(v) for v in re.findall(r"[XY](-?\d+\.\d+)", line)) for line in p if " X" in line]

    def nearest(p, centres):
        """Which centre the pass runs round, and how far out."""
        pts = [q for q in ends(p) if len(q) == 2]
        best = min(centres, key=lambda c: sum(math.dist(q, c) for q in pts))
        return centres.index(best), max(math.dist(q, best) for q in pts)

    sk = lambda name, *s: [step("sketch.create", plane="XY", name=name), *s, step("sketch.finish")]
    pick = lambda sketch, *idx: [dict(type="profile", sketch=sketch, index=i) for i in idx]
    circle = lambda c, r: step("sketch.circle.center", center=c, radius=r)
    # Built when run: each install has its own approval.
    setup = lambda: [
        step("carvepath.tool-library", action="open" if (scratch / "library/smoke.json").exists() else "new", name="smoke"),
        step("carvepath.job-setup", units="mm", width="300", height="200", thickness="18", z_zero="surface", xy_datum="lower_left"),
        step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5, plunge_gap=2, output_units="mm",
             spindle_start="wait", spindle_delay_s=2.5, return_home=True),
    ]
    cut = dict(tool="T2", depth=18.5, side="outside")
    designs = {
        # The issue's fixture: one ring picked, Ø60 round Ø20.
        "washer": lambda: sk("W", circle([60, 60], 30), circle([60, 60], 10))
        + [step("carvepath.profile", profiles=pick("W", 0), name="Washer", **cut)],
        "two-washers": lambda: sk("W", circle([60, 60], 30), circle([60, 60], 10), circle([160, 60], 30), circle([160, 60], 10))
        + [step("carvepath.profile", profiles=pick("W", 0, 2), name="Washers", **cut)],
        "plate": lambda: sk("P", step("sketch.rectangle.two_point", p0=[20, 20], p1=[140, 100]),
                    *[circle(c, 6) for c in ([40, 40], [120, 40], [40, 80], [120, 80])])
        + [step("carvepath.profile", profiles=pick("P", 0), name="Plate", **cut)],
        "letter-o": lambda: sk("T", step("sketch.text", text="O", at=[40, 40], height=60))
        + [step("carvepath.profile", profiles=pick("T", 0), name="O", tool="T2", depth=6, side="outside")],
        # Unchanged: no holes, and a hole pocketed rather than profiled.
        # One closed contour, no holes, whose 4 mm opening the cutter bridges: its offset nests a
        # loop, and main's order must stay.
        "bridged-c": lambda: sk("C", step("sketch.line", closed=True, points=[
            [20, 20], [100, 20], [100, 58], [85, 58], [85, 35], [35, 35], [35, 85], [85, 85], [85, 62], [100, 62], [100, 100], [20, 100]]))
        + [step("carvepath.profile", profiles=pick("C", 0), name="C", **cut)],
        "square": lambda: sk("S", step("sketch.rectangle.two_point", p0=[50, 50], p1=[150, 150]))
        + [step("carvepath.profile", profiles=pick("S", 0), name="Cut", tabs=4, **cut)],
        "ring-pocket": lambda: sk("W", circle([60, 60], 30), circle([60, 60], 10))
        + [step("carvepath.pocket", profiles=pick("W", 0), name="Ring", tool="T2", depth=5)],
        "ring-tabs-final": lambda: sk("W", circle([60, 60], 30), circle([60, 60], 10))
        + [step("carvepath.profile", profiles=pick("W", 0), name="Washer", tabs=3, final_pass=0.5, **cut)],
    }

    install(args.baseline_dist)
    old = {}
    for name, steps in designs.items():
        run(f"main-{name}", setup() + steps() + [export(f"main-{name}.zip")], save=f"{name}.sc")
        old[name] = program(f"main-{name}.zip")
    install(root / "dist")
    new = {}
    for name in designs:
        run(f"upgraded-{name}", [step("carvepath.toolpath-redraw-changed"), export(f"new-{name}.zip")], source=f"{name}.sc")
        new[name] = program(f"new-{name}.zip")
        # A design made with the candidate exports the same as one saved by main and reopened.
        run(f"fresh-{name}", setup() + designs[name]() + [export(f"fresh-{name}.zip")])
        assert program(f"fresh-{name}.zip") == new[name], f"{name}: fresh and upgraded exports differ"

    for name in ("square", "ring-pocket", "bridged-c"):
        assert new[name] == old[name], f"{name}: not byte for byte main"

    report = []
    for name, centres, holes in (
        ("washer", [(60, 60)], 1),
        ("ring-tabs-final", [(60, 60)], 1),
        ("two-washers", [(60, 60), (160, 60)], 1),
        ("plate", [(40, 40), (120, 40), (40, 80), (120, 80), (80, 60)], 4),
        ("letter-o", None, 1),
    ):
        before, after = passes(old[name]), passes(new[name])
        assert collections.Counter(map(tuple, before)) == collections.Counter(map(tuple, after)), f"{name}: passes differ from main's"
        assert before != after, f"{name}: order unchanged"
        if name == "letter-o":
            # The O's counter is the smaller loop: its passes come first.
            size = [max(math.dist(a, b) for a in ends(p) for b in ends(p)[:: max(1, len(ends(p)) // 40)]) for p in after]
            inner = [s < 0.8 * max(size) for s in size]
            assert inner == sorted(inner, reverse=True) and inner[0], f"{name}: {size}"
            report.append(f"{name}: {inner.count(True)} counter passes, then {inner.count(False)} outline passes")
            continue
        if name == "plate":
            # Hole passes run round a hole centre within 10 mm; the outline round the plate's middle.
            kinds = ["hole" if r < 10 else "outline" for _, r in (nearest(p, centres[:4]) for p in after)]
            assert kinds == sorted(kinds), f"{name}: {kinds}"
            report.append(f"{name}: {kinds.count('hole')} hole passes, then {kinds.count('outline')} outline passes")
            continue
        seen = [(i, "hole" if r < 20 else "outline") for i, r in (nearest(p, centres) for p in after)]
        for i in range(len(centres)):
            mine = [k for j, k in seen if j == i]
            assert mine == ["hole"] * 6 + ["outline"] * 6 or mine == ["hole"] * 7 + ["outline"] * 7, f"{name}: {seen}"
        assert [j for j, _ in seen] == sorted(j for j, _ in seen), f"{name}: shapes interleaved {seen}"
        report.append(f"{name}: " + ", ".join(f"{k}x{v}" for k, v in collections.Counter(seen).items()))
    for line in report:
        print(line)
    print("SolidCraft 0.63: holes before outlines, same passes as main reordered; main-saved designs upgrade; "
          "no-hole profiles (square, bridged C) and ring pocket byte for byte main")
