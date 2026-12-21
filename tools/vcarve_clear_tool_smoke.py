"""V-carve's flat clearing tool from the Tool Database, through SolidCraft.

Run after tools/package.sh with solidcraft-cli on PATH, with --old-dist DIR pointing at the
packages built from main before this change. Offline, synthetic design only (no machine): a
300 x 200 x 18 mm job, lower-left datum, Z zero on the surface, the Masso post with T.. M6 changes,
the starter Tool Database (T2: 1/4 in end mill, T4: 1/8 in ball nose, T9: 90 deg V-bit, T11:
3 mm drill) and a rectangle (40, 40) to (140, 100) V-carved 5 mm deep with T9. It checks, from the
exported files themselves:

* with clearing tool T2 the file changes to T2 then T9 by number, with no load-by-hand pause; the
  clearing runs at T2's speed and feeds; its floors are no more than T2's pass depth apart down to
  Z-5, the first starting at the surface; it clears the same area as main's 6.35 mm diameter;
* an inch job with inch output makes the same moves;
* a V-bit, ball nose or drill as the clearing tool, or an end mill numbered like the V-bit, is
  refused with no file;
* clearing tool None with the diameter, and a design saved by main, export main's bytes;
* saved, reopened and run again with its saved form, the toolpath keeps T2 and the same bytes;
* with the job's material changed after saving, an automatic stepdown clears in T2's pass depth for
  the new material, and a set stepdown stays as set;
* the clearing tool is found by its library id when another tool shares its name, and on another
  machine takes that machine's number and cutting row together, refused if that number is the
  V-bit's;
* edited in the database after the toolpath was made, a clearing tool that is no longer a flat end
  mill, or is gone, is refused with no file; one with a new diameter is planned for it.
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
parser.add_argument("--old-dist", type=pathlib.Path, required=True, help="dist/ built from main before this change")
parser.add_argument("--keep", type=pathlib.Path, help="copy the exported files here")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library", "plugins"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))
base = ["solidcraft-cli", "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]
I = 25.4


def command(name, params):
    return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True))


approvals = {}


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


def export(name):
    out = scratch / name
    if out.exists():
        out.unlink()
    return step("file.export", path=str(out), format="carvepath-exporter.gcode", options={"files": "job"}, overwrite=True)


def program(name):
    with zipfile.ZipFile(scratch / name) as z:
        names = z.namelist()
        assert len(names) == 1, names
        if args.keep:
            args.keep.mkdir(parents=True, exist_ok=True)
            (args.keep / f"{pathlib.Path(name).stem}.nc").write_bytes(z.read(names[0]))
        return z.read(names[0]).decode()


def setup(units="mm", library="smoke"):
    k = I if units == "in" else 1.0
    return [
        step("carvepath.tool-library", action="open" if (scratch / "library" / f"{library}.json").exists() else "new", name=library),
        step("carvepath.job-setup", units=units, width=str(300 / k), height=str(200 / k), thickness=str(18 / k),
             z_zero="surface", xy_datum="lower_left"),
        step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5 / k, plunge_gap=2 / k,
             output_units="inch" if units == "in" else "mm", spindle_start="wait", spindle_delay_s=2.5, return_home=True),
        step("sketch.create", plane="XY", name="Panel"),
        step("sketch.rectangle.two_point", p0=[40, 40], p1=[140, 100]),  # model space: mm
        step("sketch.finish"),
    ]


def vcarve(units="mm", **over):
    k = I if units == "in" else 1.0
    p = dict(profiles=[dict(type="profile", sketch="Panel", index=0)], name="Panel", tool="T9", max_depth=5 / k, preview=False)
    if NEW_BUILD:
        # This build's V-carve cuts in T9's pass depth unless told otherwise; the clearing is
        # compared with main's single V-bit pass (tools/vcarve_pass_depth_smoke.py checks levels).
        p["pass_depth"] = 0
    p.update(over)
    return step("carvepath.v-carve", **p)


def moves(code, scale=1.0):
    """(mode, x, y, z, section) of every G0/G1/G2/G3 move, in mm."""
    pos = [0.0, 0.0, 5.0]
    section = ""
    out = []
    for raw in code.splitlines():
        m = re.match(r"\( -- (.*) -- \)", raw)
        if m:
            section = m.group(1)
        line = re.sub(r"\(.*?\)", "", raw).strip()
        g = re.match(r"G0?([0-3]) ", line + " ")
        if not g:
            continue
        w = {a: float(v) * scale for a, v in re.findall(r"([XYZ])(-?\d*\.?\d+)", line)}
        pos = [w.get("X", pos[0]), w.get("Y", pos[1]), w.get("Z", pos[2])]
        out.append((int(g.group(1)), *pos, section))
    return out


def section(code, name):
    """The text of the program's section `( -- name -- )`, up to the next section or tool change."""
    start = code.index(f"( -- {name} -- )")
    rest = code[start + 1:]
    ends = [i for i in (rest.find("( -- "), rest.find("( ==== ")) if i >= 0]
    return code[start:start + 1 + min(ends)] if ends else code[start:]


def floor_path(code, name, z):
    """The section's straight cuts at depth z: their end points and the segments between them."""
    mv = moves(section(code, name))
    points, segments = set(), []
    for a, b in zip(mv, mv[1:]):
        if b[0] == 1 and abs(b[3] - z) < 1e-3:
            points.add((b[1], b[2]))
            if abs(a[3] - z) < 1e-3:
                segments.append(((a[1], a[2]), (b[1], b[2])))
    return points, segments


def off_path(points, segments):
    """How far the farthest of `points` lies from the path `segments`, mm."""
    def dist(p, a, b):
        dx, dy = b[0] - a[0], b[1] - a[1]
        t = 0.0 if dx == dy == 0 else max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)))
        return ((p[0] - a[0] - t * dx) ** 2 + (p[1] - a[1] - t * dy) ** 2) ** 0.5
    return max(min(dist(p, a, b) for a, b in segments) for p in points)


CLEARING = "Panel clearing"

# ---------------------------------------------------------------- main's bytes ----
NEW_BUILD = False
install_dist(args.old_dist)
ok(run(setup() + [vcarve(flat_tool_diameter=6.35), export("main.zip")], save="main.sc"))
main = program("main.zip")
assert "Load the 6.35 mm end mill by hand" in main and "T9 M6" in main, main[:1500]
ok(run(setup("in", library="main-inch") + [vcarve("in", flat_tool_diameter=0.25), export("main-in.zip")]))
main_inch = program("main-in.zip")
ok(run([export("main-saved.zip")], src="main.sc"))
main_saved = program("main-saved.zip")
print("main: the 6.35 mm clearing is loaded by hand at an M0, then T9 M6")

# ------------------------------------------------------------------ this build ----
install_dist(workspace / "dist")
NEW_BUILD = True

# 5. None with a diameter, and main's saved design, export main's bytes.
ok(run(setup(library="none") + [vcarve(flat_tool_diameter=6.35), export("none.zip")]))
assert program("none.zip") == main, "a fresh None + diameter V-carve differs from main"
ok(run(setup(library="none-explicit") + [vcarve(clear_tool="none", flat_tool_diameter=6.35), export("none2.zip")]))
assert program("none2.zip") == main, "clear_tool none differs from main"
ok(run([export("main-reopened.zip")], src="main.sc"))
assert program("main-reopened.zip") == main_saved, "main's saved design exports differently"
print("None + 6.35 mm diameter (fresh, explicit, and main's saved design): main's bytes")

# 1. Clearing tool T2.
ok(run(setup() + [vcarve(clear_tool="T2"), export("t2.zip")], save="t2.sc"))
t2 = program("t2.zip")
changes = re.findall(r"^T(\d+) M6$", t2, re.M)
assert changes == ["2", "9"], changes
assert "by hand" not in t2 and not re.search(r"^M0\b", t2, re.M), "a load-by-hand pause is left"
clear = section(t2, CLEARING)
assert re.search(r"\bS16000\b", t2.split(f"( -- {CLEARING} -- )")[0].split("T2 M6")[1]), "T2's spindle speed"
feeds = {float(f) for f in re.findall(r"F(\d+\.?\d*)", clear)}
assert feeds == {3660.0, 1000.0}, feeds
print(f"T2: changes {changes}, no M0, clearing at S16000 with feeds {sorted(feeds)}")

# 2. Floors no more than T2's pass depth (3.2 mm softwood) apart, the first from the surface; the
# same area cleared as main's.
PASS = 3.2
cut = [m for m in moves(clear) if m[0] == 1]
assert abs(cut[0][3]) < 1e-3 and cut[1][3] < 0, cut[:3]  # feeds down to the surface, then ramps in
levels = sorted({round(m[3], 3) for m in cut}, reverse=True)
flat = [lv for lv in levels if lv < 0 and sum(1 for m in cut if round(m[3], 3) == lv) > 4]
assert flat[-1] == -5.0 and flat[0] >= -PASS - 1e-3, flat
assert all(a - b <= PASS + 1e-3 for a, b in zip(flat, flat[1:])), flat
(p_main, s_main), (p_t2, s_t2) = floor_path(main, CLEARING, -5.0), floor_path(t2, CLEARING, -5.0)
apart = max(off_path(p_t2, s_main), off_path(p_main, s_t2))
assert apart <= 0.01, apart
xs, ys = [p[0] for p in p_t2], [p[1] for p in p_t2]
print(f"T2 floors {flat} (pass depth {PASS}); the Z-5 floor path lies within {apart:.4f} mm of main's both ways, "
      f"X {min(xs)}..{max(xs)}, Y {min(ys)}..{max(ys)}")
# The V-bit's moves are main's.
assert section(t2, "Panel") == section(main, "Panel"), "the V-bit section changed"
print("V-bit section: identical to main's")

# 3. Inch job, inch output: the same moves.
ok(run(setup("in", library="inch") + [vcarve("in", clear_tool="T2"), export("t2-in.zip")]))
inch = program("t2-in.zip")
assert re.findall(r"^T(\d+) M6$", inch, re.M) == ["2", "9"] and "G20" in inch
mm_moves, in_moves = moves(section(t2, CLEARING)), moves(section(inch, CLEARING), I)
assert len(mm_moves) == len(in_moves), (len(mm_moves), len(in_moves))
worst = max(max(abs(a[i] - b[i]) for i in (1, 2, 3)) for a, b in zip(mm_moves, in_moves))
assert worst <= 0.002, worst
# The V-bit's moves are main's in inches too. (They differ from the mm file's by up to about
# 0.009 mm, as on main: 5 mm deep is entered as 0.1969 in, 5.0013 mm.)
assert section(inch, "Panel") == section(main_inch, "Panel"), "the inch V-bit section changed"
print(f"inch job + inch output: clearing {len(in_moves)} moves, worst difference {worst:.4f} mm; V-bit section identical to main's inch file")

# 4. Refused with no file.
refusals = {"the V-bit T9": "T9", "a ball nose T4": "T4", "a drill T11": "T11"}
for why, tool in refusals.items():
    r = run([vcarve(clear_tool=tool), export("refused.zip")], src="t2.sc")
    assert r.returncode and not (scratch / "refused.zip").exists(), (why, r.stdout[-800:])
    print(f"refused, no file: {why}: {(r.stdout + r.stderr).strip().splitlines()[-1][:180]}")


# An end mill numbered T9 like the V-bit: the form refuses it (engine test); and T2 renumbered 9
# in the design's Tool Database after the toolpath was made is refused at export, as the job
# would cut it.
def saved_job(design):
    with zipfile.ZipFile(scratch / design) as z:
        return json.loads(z.read("document.json"))["metadata"]["org.carvepath.job"]


with zipfile.ZipFile(scratch / "t2.sc") as z:
    tools_copy = json.loads(z.read("document.json"))["metadata"]["org.carvepath.tools"]
for t in (t for g in tools_copy["database"]["groups"] for t in g["tools"]):
    for n in t["numbers"]:
        if n["number"] == 2:
            n["number"] = 9
ok(run([step("document.metadata.set", values={"org.carvepath.tools": tools_copy})], src="t2.sc", save="clash.sc"))
r = run([export("refused.zip")], src="clash.sc")
assert r.returncode and not (scratch / "refused.zip").exists() and "same T9" in r.stdout + r.stderr, r.stdout[-800:]
print(f"refused, no file: T2 renumbered T9 like the V-bit: {(r.stdout + r.stderr).strip().splitlines()[-1][:220]}")

# 6. Saved and reopened: the same bytes (but the title, the design's name); the saved form names
# T2, and run again it gives the same file.
ok(run([export("t2-reopened.zip")], src="t2.sc"))
reopened = program("t2-reopened.zip")
assert reopened.split("\n", 1)[1] == t2.split("\n", 1)[1], "reopened, the export changed"
panel = next(t for t in saved_job("t2.sc")["toolpaths"] if t["name"] == "Panel")
form = panel["form"]
assert form["entry"] == "v-carve" and form["params"]["clear_tool"] == "T2", form
assert panel["clear_tool"]["number"] == 2 and panel["clear_tool"]["rpm"] == 16000, panel["clear_tool"]
# Edit opens the saved form (interactive only); submitting it unchanged runs it with these params.
ok(run([step("carvepath.v-carve", **form["params"]), export("t2-edited.zip")], src="t2.sc"))
assert program("t2-edited.zip") == reopened, "edited with the same settings, the export changed"
print("saved, reopened, and run again with T2: byte-identical")
# 7. Material changed after saving: an automatic stepdown follows T2's pass depth for the new
# material (aluminium: 0.5 mm, 12000 rpm, 1100/200), without editing the toolpath; a set stepdown
# stays as set.
def layers(code):
    cut = [m for m in moves(section(code, CLEARING)) if m[0] == 1]
    return sorted({round(m[3], 3) for m in cut if m[3] < -1e-3 and sum(1 for n in cut if abs(n[3] - m[3]) < 1e-3) > 4}, reverse=True)


alu_job = step("carvepath.job-setup", units="mm", width="300", height="200", thickness="18", z_zero="surface",
               xy_datum="lower_left", material="Aluminium")
ok(run([alu_job, export("t2-alu.zip")], src="t2.sc"))
alu = program("t2-alu.zip")
alu_clear = section(alu, CLEARING)
alu_layers = layers(alu)
assert re.findall(r"^T(\d+) M6$", alu, re.M) == ["2", "9"]
assert re.search(r"\bS12000\b", alu.split(f"( -- {CLEARING} -- )")[0].split("T2 M6")[1]), "aluminium spindle speed"
assert {float(f) for f in re.findall(r"F(\d+\.?\d*)", alu_clear)} == {1100.0, 200.0}
assert len(alu_layers) == 10 and alu_layers[0] >= -0.5 - 1e-3 and alu_layers[-1] == -5.0, alu_layers
assert all(a - b <= 0.5 + 1e-3 for a, b in zip(alu_layers, alu_layers[1:])), alu_layers
ok(run([alu_job, step("carvepath.v-carve", **form["params"]), export("t2-alu-resubmitted.zip")], src="t2.sc"))
# Resubmitted, the clearing is the same. (The V-bit keeps the feeds typed in the saved softwood
# form, as a resubmitted form always has; the dialog would offer aluminium's.)
assert section(program("t2-alu-resubmitted.zip"), CLEARING) == alu_clear, "resubmitting the saved form changes the clearing"
ok(run(setup(library="explicit") + [vcarve(clear_tool="T2", stepdown=1), export("t2-1mm.zip")], save="t2-1mm.sc"))
ok(run([alu_job, export("t2-1mm-alu.zip")], src="t2-1mm.sc"))
explicit = layers(program("t2-1mm-alu.zip"))
assert len(explicit) == 5 and all(abs(a - b - 1.0) < 1e-3 for a, b in zip([0.0] + explicit, explicit)), explicit
print(f"material changed to aluminium after saving: automatic stepdown gives {len(alu_layers)} layers of 0.5 mm at S12000 "
      f"F1100/F200 (the same clearing as resubmitting the form); a set 1 mm stepdown stays {len(explicit)} layers")
# 8. A clearing tool is found by its library id: with T1 renamed like T2 (T1's softwood passes
# 3.2 mm, T2's 0.5 mm), T2 still clears in 0.5 mm layers, from the first export.
def tools_named(library):
    return [t for g in library["groups"] for t in g["tools"]]


def softwood(tool, depth):
    for c in tool["cutting"]:
        if c["material"] == "Softwood":
            c["pass_depth"] = depth


dupes = json.loads((scratch / "library" / "smoke.json").read_text())
by_number = {n["number"]: t for t in tools_named(dupes) for n in t["numbers"]}
by_number[1]["name"] = by_number[2]["name"]
softwood(by_number[1], 3.2)
softwood(by_number[2], 0.5)
(scratch / "library" / "dupes.json").write_text(json.dumps(dupes))
ok(run(setup(library="dupes") + [vcarve(clear_tool="T2"), export("dupes.zip")]))
dupe = program("dupes.zip")
dupe_layers = layers(dupe)
assert re.findall(r"^T(\d+) M6$", dupe, re.M) == ["2", "9"] and len(dupe_layers) == 10, dupe_layers
print(f"T1 named like T2: T2 still clears in {len(dupe_layers)} layers of 0.5 mm")


# 9. Switched to another machine in the saved design's own database (T2 is T22 there, with its own
# softwood row): the clearing changes to T22 with that machine's speed, feeds and passes together.
# Numbered 9 there, like the V-bit, it is refused with no file.
def on_second(number):
    meta = design_meta("t2.sc")
    db = meta["org.carvepath.tools"]["database"]
    db["machines"].append("Second")
    t2 = next(t for t in tools_named(db) if any(n["number"] == 2 for n in t["numbers"]))
    t2["numbers"].append({"machine": "Second", "number": number})
    t2["cutting"].append({"material": "Softwood", "machine": "Second", "pass_depth": 0.5, "stepover": 0.4, "rpm": 12000,
                          "feed": 1100, "plunge_feed": 200})
    meta["org.carvepath.setup"]["machine_name"] = "Second"
    saved = f"second-{number}.sc"
    ok(run([step("document.metadata.set", values={k: meta[k] for k in ("org.carvepath.tools", "org.carvepath.setup")})],
           src="t2.sc", save=saved))
    return saved


def design_meta(design):
    with zipfile.ZipFile(scratch / design) as z:
        return json.loads(z.read("document.json"))["metadata"]


ok(run([export("second.zip")], src=on_second(22)))
second = program("second.zip")
second_layers = layers(second)
assert re.findall(r"^T(\d+) M6$", second, re.M) == ["22", "9"], re.findall(r"^T(\d+) M6$", second, re.M)
assert re.search(r"\bS12000\b", second.split(f"( -- {CLEARING} -- )")[0].split("T22 M6")[1])
assert {float(f) for f in re.findall(r"F(\d+\.?\d*)", section(second, CLEARING))} == {1100.0, 200.0}
assert len(second_layers) == 10, second_layers
r = run([export("refused.zip")], src=on_second(9))
assert r.returncode and not (scratch / "refused.zip").exists() and "same T9" in r.stdout + r.stderr, r.stdout[-800:]
print(f"machine Second: T22 M6, S12000, F1100/F200, {len(second_layers)} layers; numbered T9 there: refused, no file")


# 10. T2's entry edited in the saved design's database after the toolpath was made: made a ball
# nose (renamed, T22) or deleted with its number given to the T4 ball nose, refused with no file;
# given a 10 mm diameter, the clearing is planned for 10 mm.
def edited_tools(name, edit):
    meta = design_meta("t2.sc")
    db = meta["org.carvepath.tools"]["database"]
    edit(db, next(t for t in tools_named(db) if any(n["number"] == 2 for n in t["numbers"])))
    ok(run([step("document.metadata.set", values={"org.carvepath.tools": meta["org.carvepath.tools"]})], src="t2.sc", save=name))
    return name


def ball(db, t2):
    t2["geometry"]["kind"] = "ball_nose"
    t2["name"] = "Ball nose"
    t2["numbers"][0]["number"] = 22


def deleted(db, t2):
    for g in db["groups"]:
        g["tools"] = [t for t in g["tools"] if t["id"] != t2["id"]]
    next(t for t in tools_named(db) if any(n["number"] == 4 for n in t["numbers"]))["numbers"][0]["number"] = 2


for why, edit, said in (("T2 made a ball nose", ball, "flat end mill"), ("T2 deleted, T4 ball nose numbered 2", deleted, "no longer in the Tool Database")):
    r = run([export("refused.zip")], src=edited_tools("edited.sc", edit))
    assert r.returncode and not (scratch / "refused.zip").exists() and said in r.stdout + r.stderr, (why, r.stdout[-800:])
    print(f"refused, no file: {why}: {(r.stdout + r.stderr).strip().splitlines()[-1][:220]}")
ok(run([export("wide.zip")], src=edited_tools("wide.sc", lambda db, t2: t2["geometry"].update(diameter=10.0))))
wide = program("wide.zip")
x_wide = min(m[1] for m in moves(section(wide, CLEARING)) if m[0] == 1 and abs(m[3] + 5) < 1e-3)
x_t2 = min(m[1] for m in moves(clear) if m[0] == 1 and abs(m[3] + 5) < 1e-3)
assert abs(x_t2 - 48.175) < 1e-3 and abs(x_wide - 50.0) < 1e-3, (x_t2, x_wide)
print(f"T2 widened to 10 mm in the database: the clearing's outer lap moves from X{x_t2} to X{x_wide} (a 5 mm radius)")
print("OK")
