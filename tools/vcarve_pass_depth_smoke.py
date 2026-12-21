"""A V-carve deeper than the V-bit's pass depth, cut in passes, through SolidCraft.

Run after tools/package.sh with solidcraft-cli on PATH, with --old-dist DIR pointing at the
packages built from main before this change. Offline, synthetic designs only (no machine): a
300 x 200 x 18 mm job, lower-left datum, Z zero on the surface, the Masso post with T.. M6 changes
and the starter Tool Database (T2: 1/4 in end mill, T9: 90 deg V-bit). It checks, from the exported
files themselves:

* a rectangle (40, 40) to (140, 100) V-carved 5 mm deep with T9 and V-bit pass depth 2: the walls
  are cut at Z-2, Z-4 and Z-5, no cutting move goes more than 2 mm deeper than what the passes
  before it cut there, and the last pass's moves are main's;
* "SHOP", 40 mm high, 3 mm deep with pass depth 2: one level at Z-2, then main's moves;
* an inlay pair (pocket and plug) with pass depth 1.5: each blank's last pass is main's moves, its
  levels 1.5 apart, and the fit notes are main's;
* pass depth 0 exports main's bytes, and a design saved by main exports main's bytes; a new form
  with the pass depth unset takes T9's from the Tool Database;
* the program's time estimate grows with the added passes.
"""
import argparse
import json
import math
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
EPS = 1e-3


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
    result = subprocess.run(cmd, capture_output=True, text=True)
    assert result.returncode == 0, result.stdout[-2000:] + result.stderr[-2000:]
    return result


def export(name):
    out = scratch / name
    if out.exists():
        out.unlink()
    return step("file.export", path=str(out), format="carvepath-exporter.gcode", options={"files": "job"}, overwrite=True)


def programs(name):
    """The exported programs, by file name."""
    with zipfile.ZipFile(scratch / name) as z:
        out = {n: z.read(n).decode() for n in sorted(z.namelist())}
    if args.keep:
        args.keep.mkdir(parents=True, exist_ok=True)
        for n, text in out.items():
            (args.keep / f"{pathlib.Path(name).stem}-{pathlib.Path(n).name}").write_text(text)
    return out


def program(name):
    out = programs(name)
    assert len(out) == 1, list(out)
    return next(iter(out.values()))


def setup(library, sketch):
    return [
        step("carvepath.tool-library", action="open" if (scratch / "library" / f"{library}.json").exists() else "new", name=library),
        step("carvepath.job-setup", units="mm", width="300", height="200", thickness="18", z_zero="surface", xy_datum="lower_left"),
        step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5, plunge_gap=2, output_units="mm",
             spindle_start="wait", spindle_delay_s=2.5, return_home=True),
        step("sketch.create", plane="XY", name="Panel"),
        *sketch,
        step("sketch.finish"),
    ]


RECT = [step("sketch.rectangle.two_point", p0=[40, 40], p1=[140, 100])]
TEXT = [step("sketch.text", text="SHOP", at=[40, 60], height=40)]


def profiles(n):
    return [dict(type="profile", sketch="Panel", index=i) for i in range(n)]


def vcarve(n=1, **over):
    p = dict(profiles=profiles(n), name="Panel", tool="T9", max_depth=5, preview=False)
    p.update(over)
    return step("carvepath.v-carve", **p)


def inlay(n=1, **over):
    p = dict(profiles=profiles(n), name="Inlay", tool="T9", part="pair", pocket_depth=5, clear_tool="T2", preview=False)
    p.update(over)
    return step("carvepath.v-carve-inlay", **p)


def cuts(code):
    """(section, [moves]) of each `( -- name -- )` section, each move (mode, x, y, z), in mm."""
    pos = [0.0, 0.0, 5.0]
    out = []
    for raw in code.splitlines():
        m = re.match(r"\( -- (.*) -- \)", raw)
        if m:
            out.append((m.group(1), []))
        line = re.sub(r"\(.*?\)", "", raw).strip()
        g = re.match(r"G0?([0-3]) ", line + " ")
        if not g or not out:
            continue
        w = {a: float(v) for a, v in re.findall(r"([XYZIJ])(-?\d*\.?\d+)", line)}
        to = [w.get("X", pos[0]), w.get("Y", pos[1]), w.get("Z", pos[2])]
        mode = int(g.group(1))
        if mode in (2, 3):
            # An arc (centre I, J from its start), as short chords, all cutting moves.
            c = (pos[0] + w.get("I", 0.0), pos[1] + w.get("J", 0.0))
            a0 = math.atan2(pos[1] - c[1], pos[0] - c[0])
            a1 = math.atan2(to[1] - c[1], to[0] - c[0])
            sweep = (a1 - a0) % (2 * math.pi) if mode == 3 else -((a0 - a1) % (2 * math.pi))
            if abs(sweep) < 1e-12:
                sweep = 2 * math.pi if mode == 3 else -2 * math.pi
            r = math.hypot(pos[0] - c[0], pos[1] - c[1])
            n = max(2, int(abs(sweep) * r / 0.05))
            for k in range(1, n):
                t = k / n
                a = a0 + sweep * t
                out[-1][1].append((1, c[0] + r * math.cos(a), c[1] + r * math.sin(a), pos[2] + (to[2] - pos[2]) * t))
            mode = 1
        pos = to
        out[-1][1].append((mode, *pos))
    return out


def vbit(code):
    """The V-bit's moves (the sections that aren't clearing), each section's in order."""
    return [(name, mv) for name, mv in cuts(code) if "clearing" not in name]


def strokes(moves):
    """The cutting strokes: runs of G1 moves below the surface between rapids, as point lists."""
    out, run, at = [], [], None
    for m in moves:
        if m[0] == 0:
            if len(run) >= 2:
                out.append(run)
            run, at = [], m[1:]
            continue
        if m[3] < -EPS or (run and run[-1][2] < -EPS):
            if not run and at is not None:
                run.append(at)
            run.append(m[1:])
        at = m[1:]
    if len(run) >= 2:
        out.append(run)
    return out


def check_new_depth(moves, pass_depth):
    """Every cutting point more than `pass_depth` deep lies on a stroke cut before it no more than
    `pass_depth` higher: no move takes more than `pass_depth` of new depth. Returns how many
    points were checked."""
    done = []  # earlier strokes' segments
    cell = 2.0
    grid = {}
    checked = 0

    def near(p):
        cx, cy = int(p[0] // cell), int(p[1] // cell)
        for i in (cx - 1, cx, cx + 1):
            for j in (cy - 1, cy, cy + 1):
                yield from grid.get((i, j), ())

    def z_at(p, a, b):
        dx, dy = b[0] - a[0], b[1] - a[1]
        l2 = dx * dx + dy * dy
        t = 0.0 if l2 == 0 else max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2))
        q = (a[0] + t * dx, a[1] + t * dy)
        return (abs(q[0] - p[0]) + abs(q[1] - p[1])), a[2] + t * (b[2] - a[2])

    for s in strokes(moves):
        for p in s:
            if p[2] < -pass_depth - EPS:
                checked += 1
                ok = any(d < 0.01 and z <= p[2] + pass_depth + EPS for d, z in (z_at(p, *seg) for seg in near(p)))
                assert ok, f"{p} takes more than {pass_depth} mm of new depth"
        for a, b in zip(s, s[1:]):
            seg = (a, b)
            done.append(seg)
            for x in range(int(min(a[0], b[0]) // cell), int(max(a[0], b[0]) // cell) + 1):
                for y in range(int(min(a[1], b[1]) // cell), int(max(a[1], b[1]) // cell) + 1):
                    grid.setdefault((x, y), []).append(seg)
    return checked


def flat_levels(moves):
    """The depths of the cutting moves that run level (start and end at the same depth)."""
    return sorted({round(b[3], 3) for a, b in zip(moves, moves[1:]) if b[0] == 1 and abs(a[3] - b[3]) < EPS and b[3] < -EPS}, reverse=True)


def ends_with(new, old):
    """Whether `new` ends with `old`'s moves, after its first: a section's first move (a retract)
    starts from wherever the tool was before it."""
    old = old[1:]
    return len(new) >= len(old) and new[len(new) - len(old):] == old


def seconds(text):
    """The first time estimate in the program, seconds."""
    for c in re.findall(r"\(([^)]*)\)", text):
        if re.search(r"time|run", c, re.I):
            h = re.search(r"(\d+)\s*h", c)
            mi = re.search(r"(\d+)\s*min", c)
            s = re.search(r"(\d+)\s*s\b", c)
            if h or mi or s:
                return (int(h.group(1)) * 3600 if h else 0) + (int(mi.group(1)) * 60 if mi else 0) + (int(s.group(1)) if s else 0)
    raise AssertionError("no time estimate in the program")


# ---------------------------------------------------------------- main's bytes ----
install_dist(args.old_dist)
run(setup("main", RECT) + [vcarve(), export("main.zip")], save="main.sc")
main = program("main.zip")
run(setup("main-text", TEXT), save="text.sc")
run([vcarve(4, max_depth=3), export("main-text.zip")], src="text.sc")
main_text = program("main-text.zip")
run(setup("main-inlay", RECT) + [inlay(), export("main-inlay.zip")])
main_inlay = programs("main-inlay.zip")
run([export("main-saved.zip")], src="main.sc")
main_saved = program("main-saved.zip")
print(f"main: rectangle, SHOP and an inlay pair ({len(main_inlay)} files) exported")

# ------------------------------------------------------------------ this build ----
install_dist(workspace / "dist")

# 4. Pass depth 0, a form without it, and main's saved design: main's bytes.
run(setup("zero", RECT) + [vcarve(pass_depth=0), export("zero.zip")])
assert program("zero.zip") == main, "pass depth 0 differs from main"
run([export("main-reopened.zip")], src="main.sc")
assert program("main-reopened.zip") == main_saved, "main's saved design exports differently"
print("pass depth 0 and main's saved design: main's bytes")

# A new form that leaves the pass depth unset takes the Tool Database V-bit's: T9's is 3 mm in the
# starter database's default material.
run(setup("unset", RECT) + [vcarve(), export("unset.zip")])
[(_, unset)] = vbit(program("unset.zip"))
[(_, old)] = vbit(main)
assert ends_with(unset, old) and flat_levels(unset) == [-3.0, -5.0], flat_levels(unset)
print("pass depth unset with T9: T9's 3 mm, levels Z-3 and Z-5, then main's moves")

# 1. The rectangle with pass depth 2.
run(setup("two", RECT) + [vcarve(pass_depth=2), export("two.zip")])
two = program("two.zip")
[(name, new)] = vbit(two)
[(_, old)] = vbit(main)
assert ends_with(new, old), "the last pass is not main's moves"
levels = flat_levels(new)
assert levels == [-2.0, -4.0, -5.0], levels
assert flat_levels(old) == [-5.0], flat_levels(old)
n = check_new_depth(new, 2.0)
try:
    check_new_depth(old, 2.0)
    raise AssertionError("main's single pass should take more than 2 mm at once")
except AssertionError as e:
    assert "new depth" in str(e), e
t_main, t_two = seconds(main), seconds(two)
assert t_two > t_main, (t_main, t_two)
print(f"rectangle, pass depth 2: wall levels {levels}, {n} deep points each within 2 mm of an earlier cut, "
      f"last pass = main's {len(old)} moves; estimate {t_main} s -> {t_two} s")

# 2. SHOP, 3 mm deep, pass depth 2.
run([vcarve(4, max_depth=3, pass_depth=2), export("text.zip")], src="text.sc")
text = program("text.zip")
[(_, new_t)] = vbit(text)
[(_, old_t)] = vbit(main_text)
assert ends_with(new_t, old_t), "SHOP's last pass is not main's moves"
lv = sorted({round(m[3], 3) for m in new_t[: len(new_t) - len(old_t)] if m[0] == 1 and m[3] < -EPS})
assert lv and min(lv) == -2.0, lv
n = check_new_depth(new_t, 2.0)
assert seconds(text) > seconds(main_text)
print(f"SHOP, 3 mm deep, pass depth 2: one level at Z-2 before main's {len(old_t)} moves; {n} deep points checked")

# 3. The inlay pair, pass depth 1.5.
run(setup("inlay", RECT) + [inlay(pass_depth=1.5), export("inlay.zip")])
pair = programs("inlay.zip")
assert list(pair) == list(main_inlay), (list(pair), list(main_inlay))
for f in pair:
    new_s, old_s = vbit(pair[f]), vbit(main_inlay[f])
    assert [s for s, _ in new_s] == [s for s, _ in old_s], f
    for (s, nm), (_, om) in zip(new_s, old_s):
        assert ends_with(nm, om), f"{f} {s}: the last pass is not main's moves"
        deepest = -min(m[3] for m in om if m[0] == 1)
        check_new_depth(nm, 1.5)
        lv = flat_levels(nm[: len(nm) - len(om) + 1])
        want = [-1.5 * k for k in range(1, 20) if 1.5 * k < deepest - EPS]
        assert lv == want, (f, s, lv, want)
        print(f"  {f}, {s}: {deepest:.3f} deep, levels {lv} before main's moves")
    notes = lambda c: [l for l in c.splitlines() if l.startswith("(") and not re.match(r"\( pass \d+ \)", l) and "pair ID" not in l and "time" not in l.lower()]
    assert notes(pair[f]) == notes(main_inlay[f]), f"{f}: notes differ:\n" + "\n".join(
        sorted(set(notes(pair[f])) ^ set(notes(main_inlay[f]))))
print(f"inlay pair, pass depth 1.5: {len(pair)} files, each V-bit's last pass = main's, the fit notes unchanged")
print("OK")
