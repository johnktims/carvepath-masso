"""Offline SolidCraft witness: a 2D toolpath that begins below the material's top.

The fixture is a 300 x 200 x 18 mm job, MASSO post, with a 5 mm deep pocket "Recess" cut by T2.
Work in its floor is drawn in sketches on a plane 5 mm down. Each kind that takes a start depth
(V-carve, Profile, Pocket, Drilling, Quick Engrave) is exported with start depth 0 and 5:

1. its cutting moves are those of start depth 0 lowered 5 mm, at the same XY (0.001 mm), and
   none is above the recess floor;
2. a Profile through the 13 mm left under the recess, depth 13.5 in 3.175 mm passes, cuts its
   first pass no deeper than Z-8.175;
3. Drilling's pecks lift to 1 mm above the start depth;
4. the Profile's 5 + 13.5 mm through 18 mm of material gives the bed warning with that depth;
5. start depth 0 exports byte for byte as main, fresh or from a design saved by main;
6. in an inch job the start depth survives save, reopen and Redraw (Edit then OK);
7. main's exporter refuses a design with a start depth instead of cutting it from the top.

Build both: `tools/package.sh` here and in a checkout of main, then pass --baseline-dist.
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

    def run(name, steps, source=None, save=None, ok=True):
        recipe = scratch / f"{name}.json"
        recipe.write_text(json.dumps({"commands": steps}))
        cmd = base + ["run", str(recipe), "--results"]
        if source:
            cmd += ["--in", str(scratch / source)]
        if save:
            cmd += ["--save", str(scratch / save)]
        result = subprocess.run(cmd, capture_output=True, text=True, env=env)
        if ok:
            assert result.returncode == 0, name + ": " + result.stdout[-3000:] + result.stderr[-3000:]
        return result

    def export(name):
        return step("file.export", path=str(scratch / name), format="carvepath-exporter.gcode", overwrite=True)

    def program(name):
        """Every file of the export (one a tool), each after its name."""
        with zipfile.ZipFile(scratch / name) as archive:
            return "".join(f"==== {entry}\n" + archive.read(entry).decode() for entry in sorted(archive.namelist()))

    def section(code, op):
        """The lines of operation `op` (from its `( -- op -- )` comment to the next one)."""
        out, inside = [], False
        for line in code.splitlines():
            if line.startswith("( --") or line.startswith("==== "):
                inside = line == f"( -- {op} -- )"
            elif inside:
                out.append(line)
        assert out, f"no operation {op}"
        return out

    def cuts(lines):
        """Each cutting move's end (X, Y, Z), the modal axes filled in from the line before."""
        at, out = {}, []
        for line in lines:
            words = dict(re.findall(r"([XYZ])(-?\d+(?:\.\d+)?)", line))
            at.update({k: float(v) for k, v in words.items()})
            if re.match(r"G[123]\b", line) and words:
                out.append((at.get("X"), at.get("Y"), at["Z"]))
        return out

    def plunges(lines):
        """The Z of each move straight down at feed (G1 Z only)."""
        return [float(m.group(1)) for line in lines for m in [re.fullmatch(r"G1 Z(-?\d+\.\d+) F\d+", line)] if m]

    rect = lambda p0, p1: step("sketch.rectangle.two_point", p0=p0, p1=p1)
    # A sketch on the recess floor, 5 mm down (Z is not taken from it: start depth sets that).
    low = lambda name, *s: [step("sketch.create", plane="XY", offset=-5, name=name), *s, step("sketch.finish")]
    pick = lambda sketch, *idx: [dict(type="profile", sketch=sketch, index=i) for i in idx]

    def setup(units="mm"):
        k = 25.4 if units == "in" else 1.0
        return [
            step("carvepath.tool-library", action="open" if (scratch / "library/smoke.json").exists() else "new", name="smoke"),
            step("carvepath.job-setup", units=units, width=str(300 / k), height=str(200 / k), thickness=str(18 / k),
                 z_zero="surface", xy_datum="lower_left"),
            step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5 / k, plunge_gap=2 / k,
                 output_units="inch" if units == "in" else "mm", spindle_start="wait", spindle_delay_s=2.5, return_home=True),
            step("sketch.create", plane="XY", name="R"), rect([30, 30], [200, 120]), step("sketch.finish"),
            step("carvepath.pocket", profiles=pick("R", 0), name="Recess", tool="T2", depth=5 / k),
        ]

    def start(sd):
        return {} if sd is None else {"start_depth": sd}

    # Each kind in the recess floor. `sd`: the start depth, None to leave the field out as main's form does.
    designs = {
        "Low": lambda sd: low("Low", rect([60, 60], [70, 90]))
        + [step("carvepath.v-carve", profiles=pick("Low", 0), name="Low", tool="T9", max_depth=3, **start(sd))],
        "Wall": lambda sd: low("W", rect([100, 50], [140, 100]))
        + [step("carvepath.profile", profiles=pick("W", 0), name="Wall", tool="T2", depth=13.5, pass_depth=3.175, side="outside", **start(sd))],
        "Floor": lambda sd: low("F", rect([60, 60], [90, 100]))
        + [step("carvepath.pocket", profiles=pick("F", 0), name="Floor", tool="T2", depth=3, **start(sd))],
        "Holes": lambda sd: low("H", step("sketch.circle.center", center=[160, 75], radius=3))
        + [step("carvepath.drilling", profiles=pick("H", 0), name="Holes", depth=6, peck=2, full_retract=True, **start(sd))],
        "Words": lambda sd: low("E", rect([60, 60], [70, 90]))
        + [step("carvepath.quick-engrave", profiles=pick("E", 0), name="Words", tool="T9", depth=0.5, **start(sd))],
    }

    # Main: each design, saved, and its program.
    install(args.baseline_dist)
    main = {}
    for op, steps in designs.items():
        run(f"main-{op}", setup() + steps(None) + [export(f"main-{op}.zip")], save=f"main-{op}.sc")
        main[op] = program(f"main-{op}.zip")
    install(root / "dist")
    report = []
    for op, steps in designs.items():
        # 5. Start depth 0, given or left out, and main's saved design reopened: main's bytes.
        run(f"zero-{op}", setup() + steps(0) + [export(f"zero-{op}.zip")])
        run(f"reopened-{op}", [step("carvepath.toolpath-redraw-changed"), export(f"reopened-{op}.zip")], source=f"main-{op}.sc")
        for name in (f"zero-{op}", f"reopened-{op}"):
            assert program(f"{name}.zip") == main[op], f"{name}: not byte for byte main"
        # 1, 3. Lowered 5 mm, the same XY.
        run(f"low-{op}", setup() + steps(5) + [export(f"low-{op}.zip")], save=f"low-{op}.sc")
        code = program(f"low-{op}.zip")
        top, deep = cuts(section(main[op], op)), cuts(section(code, op))
        assert len(top) == len(deep) and top, f"{op}: {len(top)} then {len(deep)} cutting moves"
        for a, b in zip(top, deep):
            assert all(p is None and q is None or abs(p - q) <= 0.001 for p, q in zip(a[:2], b[:2])), f"{op}: {a} then {b}"
            assert abs(b[2] - (a[2] - 5)) <= 0.001, f"{op}: {a} then {b}"
        zs = [z for _, _, z in deep]
        assert max(zs) <= -5 + 1e-9, f"{op}: cuts above the recess floor at Z{max(zs)}"
        # The recess itself, and the rest of the file but its depths, as before.
        assert section(code, "Recess") == section(main[op], "Recess"), f"{op}: the recess changed"
        warnings = [line for line in code.splitlines() if "WARNING" in line]
        if op == "Low":
            # Tool reach counts from the top too: the 90 deg V-bit's 6.35 mm cone, 8 mm down.
            assert warnings == ["( WARNING: Low cuts 8.00 mm deep; the 90 deg V-bit only reaches 6.35 mm )"], warnings
            report.append("Low: " + warnings[0])
        elif op == "Wall":
            # 4. The bed warning with the true depth: 5 + 13.5 into 18 mm of material.
            assert warnings == ["( WARNING: Wall cuts 0.50 mm into the bed the material is 18.00 mm thick )"], warnings
            assert "( Wall - 1/4 in end mill, deepest 18.500 mm )" in code, code[:800]
            report.append("Wall: " + warnings[0])
        else:
            assert not warnings, f"{op}: {warnings}"
        report.append(f"{op}: {len(deep)} cutting moves, Z{max(zs):.3f} to Z{min(zs):.3f}, XY as at the top")
        if op == "Low":
            # The issue's fixture: lettering in the recess floor carved there, Z-5.07 to Z-8.
            assert -5.08 <= max(zs) and min(zs) >= -8.0 - 1e-9 and abs(min(zs) + 8.0) < 0.001, f"Low: {max(zs)} {min(zs)}"
            header = re.search(r"\( Low - [^,]*, deepest (\d+\.\d+) mm \)", code)
            assert header and header.group(1) == "8.000", code[:800]
        if op == "Wall":
            # 2. Passes from the floor: the first at Z-8.175 or above, none above Z-5.
            text = "\n".join(section(code, op)).split("( pass ")[1:]
            levels = [min(z for _, _, z in cuts(p.splitlines())) for p in text]
            assert -8.175 - 1e-9 <= levels[0] < -5 and all(z < -5 for z in levels), f"Wall: {levels}"
            report.append(f"Wall: {len(levels)} passes, the first at Z{levels[0]:.3f}, the last Z{levels[-1]:.3f}")
        if op == "Holes":
            # 3. Rapids lift to 1 mm above the start depth between pecks, straight up and down the hole.
            lifts = sorted({float(z) for z in re.findall(r"G0 X\S+ Y\S+ Z(-?\d+\.\d+)", "\n".join(section(code, op)))})
            assert lifts == [-8.5, -6.5, -4.0], f"Holes: {lifts}"
            report.append(f"Holes: rapids to {lifts}")
        # The approach: rapids end above the material top (plunge gap Z2), the tool feeds in from there.
        approach = [float(z) for z in re.findall(r"G0 Z(-?\d+\.\d+)", "\n".join(section(code, op)))]
        assert min(approach) >= 1.0 - 1e-9, f"{op}: a rapid below the top: {sorted(set(approach))}"
        assert op == "Holes" or plunges(section(code, op)), f"{op}: no feed in"

    # 6. Inches: 0.2 in down, saved, reopened, redrawn from its kept form.
    k = 25.4
    inch = lambda sd: setup("in") + low("W", rect([100, 50], [140, 100])) + [
        step("carvepath.profile", profiles=pick("W", 0), name="Wall", tool="T2", depth=0.5, side="outside", start_depth=sd)]
    run("inch-top", inch(0) + [export("inch-top.zip")])
    run("inch", inch(0.2) + [export("inch.zip")], save="inch.sc")
    first = program("inch.zip")
    lowered = cuts(section(first, "Wall"))
    assert abs(max(z for _, _, z in lowered) - min(z for _, _, z in cuts(section(program("inch-top.zip"), "Wall")))) > 0.19
    assert abs(min(z for _, _, z in lowered) + 0.7) < 1e-4, f"inch: deepest {min(z for _, _, z in lowered)}"
    run("inch-reopened", [export("inch-reopened.zip")], source="inch.sc")
    assert program("inch-reopened.zip") == first, "inch: reopened differs"
    # Redraw makes it again from the form it was kept with, as Edit then OK does (a dialog can't
    # open here). The Job Setup changes and changes back, so each Redraw changed redraws it.
    job = lambda t: step("carvepath.job-setup", units="in", width=str(300 / k), height=str(200 / k), thickness=str(t / k),
                         z_zero="surface", xy_datum="lower_left")
    result = run("inch-redraw", [job(18.5), step("carvepath.toolpath-redraw-changed"), job(18), step("carvepath.toolpath-redraw-changed"),
                                 export("inch-redrawn.zip")], source="inch.sc", save="inch-redrawn.sc")
    redrawn = re.findall(r'"redrawn":\s*\[([^\]]*)\]', result.stdout)
    assert len(redrawn) == 2 and all('"Wall"' in r for r in redrawn), result.stdout[-2000:]
    assert program("inch-redrawn.zip") == first, "inch: redrawn from its form differs"
    report.append("inch: 0.2 in start depth, deepest 0.7000 in; the same after reopen, and after Redraw twice")

    # 7. Main's exporter, given a design with a start depth, refuses it.
    install(args.baseline_dist)
    for op in designs:
        old = run(f"old-{op}", [export(f"old-{op}.zip")], source=f"low-{op}.sc", ok=False)
        assert old.returncode != 0 and not (scratch / f"old-{op}.zip").exists(), f"{op}: main exported a start-depth design"
    reason = (old.stdout + old.stderr).strip().splitlines()
    report.append("main's exporter refuses: " + next((line for line in reason if "rotary" in line or "toolpath" in line), reason[-1])[:200])

    for line in report:
        print(line)
    print("start depth: moves lowered, XY unchanged, bed warning true, start 0 byte for byte main, inches kept, main refuses")
