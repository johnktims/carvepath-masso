"""Raster roughing and the finishing raster angle through SolidCraft's own forms and Export.

Run after tools/package.sh with solidcraft-cli 0.63.0 on PATH. Offline, in an isolated profile:
an asymmetric shallow relief (an STL written here) on a 80 x 60 x 12 mm MASSO job is roughed by
raster at 37 degrees and finished at 30 degrees, exported in mm and inches, saved, reopened and
exported again. Infeasible settings must be refused without adding a toolpath.

--baseline DIST: a dist folder packaged at the baseline revision. The default 3D toolpaths
(Z level roughing, finishing along X) are then exported with both builds and must be identical.
"""
import argparse
import json
import math
import os
import pathlib
import struct
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--baseline", type=pathlib.Path, help="dist folder packaged at the baseline")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))


def relief(x, y):
    """The engine test's relief (tests/relief_raster.rs), its background at 0, top at 3.2."""
    a, b = math.cos(math.radians(30)), math.sin(math.radians(30))
    u, v = (x - 22) * a + (y - 18) * b, -(x - 22) * b + (y - 18) * a
    e = (u / 14) ** 2 + (v / 9) ** 2
    dome = 3.2 * (1 - e) if e < 1 else 0.0
    well = 0.5 if math.hypot(x - 25, y - 19) < 1 else 1e9
    t = max(0.0, min(1.0, ((x - 35) * 17 + (y - 25) * 7) / (17 * 17 + 7 * 7)))
    off = math.hypot(x - 35 - t * 17, y - 25 - t * 7)
    ridge = (1 + 1.5 * t) * (1 - off / 3) if off < 3 else 0.0
    return max(min(dome, well), ridge)


def write_stl(path, at=(10.0, 10.0), step=0.6, plinth=1.0):
    """A closed relief: 60 x 40 mm, on a 1 mm plinth, its corner at `at`."""
    nx, ny = int(60 / step) + 1, int(40 / step) + 1
    xs = [min(60.0, i * step) for i in range(nx)]
    ys = [min(40.0, j * step) for j in range(ny)]
    top = [[plinth + relief(x, y) for x in xs] for y in ys]
    P = lambda i, j, z: (at[0] + xs[i], at[1] + ys[j], z)
    tris = []
    for j in range(ny - 1):
        for i in range(nx - 1):
            a, b, c, d = P(i, j, top[j][i]), P(i + 1, j, top[j][i + 1]), P(i + 1, j + 1, top[j + 1][i + 1]), P(i, j + 1, top[j + 1][i])
            tris += [(a, b, c), (a, c, d)]
    edge = [(i, 0) for i in range(nx)] + [(nx - 1, j) for j in range(1, ny)] + [(i, ny - 1) for i in range(nx - 2, -1, -1)] + [(0, j) for j in range(ny - 2, 0, -1)]
    for k in range(len(edge)):
        (i0, j0), (i1, j1) = edge[k], edge[(k + 1) % len(edge)]
        a, b = P(i0, j0, top[j0][i0]), P(i1, j1, top[j1][i1])
        a0, b0 = P(i0, j0, 0.0), P(i1, j1, 0.0)
        tris += [(a0, b0, b), (a0, b, a)]
    c = (at[0] + 30, at[1] + 20, 0.0)
    for k in range(len(edge)):
        (i0, j0), (i1, j1) = edge[k], edge[(k + 1) % len(edge)]
        tris.append((c, P(i1, j1, 0.0), P(i0, j0, 0.0)))
    with open(path, "wb") as f:
        f.write(b"\0" * 80 + struct.pack("<I", len(tris)))
        for t in tris:
            f.write(struct.pack("<3f", 0, 0, 0) + b"".join(struct.pack("<3f", *v) for v in t) + b"\0\0")
    return len(tris)


stl = scratch / "relief.stl"
triangles = write_stl(stl)
assert triangles <= 16384, triangles


class Build:
    def __init__(self, name, dist):
        self.plugins = scratch / f"plugins-{name}"
        self.plugins.mkdir()
        self.base = ["solidcraft-cli", "--plugins-dir", str(self.plugins), "--keep-plugin-approvals"]
        self.approvals = {}
        for plugin in ("carvepath", "carvepath-exporter"):
            self.install(plugin, dist / f"{plugin}.zip")

    def command(self, name, params):
        return json.loads(subprocess.check_output(self.base + ["exec", name, json.dumps(params)], text=True))

    def install(self, plugin, path):
        archive = str(path.resolve())
        review = self.command("plugin.install", {"path": archive, "dry_run": True})
        self.approvals[plugin] = review["approval"]
        params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
        if plugin == "carvepath":
            params["approve"] = {"folders": [
                {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
                {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
            ]}
        assert self.command("plugin.install", params)["installed"]

    def step(self, command, **params):
        if command.startswith("carvepath"):
            plugin, entry = command.split(".")
            return {"command": "plugin.run", "params": {
                "path": str(self.plugins / plugin), "entry": entry, "approval": self.approvals[plugin], "params": params}}
        return {"command": command, "params": params}

    def run(self, commands, design=None, save=None):
        recipe = scratch / "recipe.json"
        recipe.write_text(json.dumps({"commands": commands}))
        cmd = self.base + ["run", str(recipe), "--results"]
        if design:
            cmd += ["--in", str(scratch / design)]
        if save:
            cmd += ["--save", str(scratch / save)]
        return subprocess.run(cmd, capture_output=True, text=True)


def setup(b, units="mm"):
    return [
        b.step("file.insert_mesh", path=str(stl)),
        b.step("carvepath.job-setup", units="mm", width="80", height="60", thickness="12", z_zero="surface", xy_datum="lower_left"),
        b.step("carvepath.material-setup", post="masso", return_home=False, tool_change="pause", safe_z=5, output_units=units),
    ]


ROUGH = dict(tool_type="end_mill", tool_diameter=6, stepover=0.4, pass_depth=1.5, allowance=0.5)
FINISH = dict(tool_type="ball_nose", tool_diameter=3.175, stepover=0.1)


def programs(name):
    with zipfile.ZipFile(scratch / name) as z:
        return {n: z.read(n).decode() for n in sorted(z.namelist())}


def motion(code):
    out = []
    for line in code.splitlines():
        if line.startswith(("G0 ", "G1 ", "G2 ", "G3 ")):
            mode, *words = line.split()
            out.append((mode, {w[0]: float(w[1:]) for w in words}))
    return out


new = Build("new", workspace / "dist")
steps = setup(new) + [
    new.step("carvepath.3d-roughing", name="Rough Raster", strategy="raster", raster_angle_deg=37, **ROUGH),
    new.step("carvepath.3d-finishing", name="Finish 30", direction="x", raster_angle_deg=30, **FINISH),
    new.step("file.export", path=str(scratch / "mm.zip"), format="carvepath-exporter.gcode"),
]
r = new.run(steps, save="raster.sc")
assert r.returncode == 0, r.stdout + r.stderr
mm = programs("mm.zip")
code = "\n".join(mm.values())
assert "G21 G90 G17\nM05\nG94" in code and "G93" not in code
moves = motion(code)
assert moves and all(m[1].get("F", 1) > 0 for m in moves)

# Separate runs: every rapid across happens at safe Z.
z = 5.0
for mode, w in moves:
    if mode == "G0" and ("X" in w or "Y" in w):
        assert z >= 5.0 - 1e-9, (mode, w, z)
    z = w.get("Z", z)

# Roughing lines at 37 degrees, finishing at 30: the longest feed moves' directions.
def directions(code):
    pos, lengths = None, {}
    for mode, w in motion(code):
        nxt = (w.get("X", pos[0] if pos else 0), w.get("Y", pos[1] if pos else 0))
        if pos and mode == "G1":
            dx, dy = nxt[0] - pos[0], nxt[1] - pos[1]
            L = math.hypot(dx, dy)
            if L > 4:
                a = round(math.degrees(math.atan2(dy, dx)) % 180)
                lengths[a % 180] = lengths.get(a % 180, 0) + L
        pos = nxt
    return max(lengths, key=lengths.get)

# One file per tool (two tools): roughing's lines at 37 degrees, finishing's at 30.
assert len(mm) == 2, list(mm)
assert sorted(directions(c) for c in mm.values()) == [30, 37], {n: directions(c) for n, c in mm.items()}
deepest = min(w["Z"] for _, w in moves if "Z" in w)
assert -4.25 < deepest < -3.6, deepest

# Reopen the saved design: the same programs; switched to inches: the same motion.
r = new.run([new.step("file.export", path=str(scratch / "reopened.zip"), format="carvepath-exporter.gcode")], design="raster.sc")
assert r.returncode == 0, r.stdout + r.stderr
assert programs("reopened.zip") == mm
r = new.run([new.step("carvepath.material-setup", output_units="inch"),
             new.step("file.export", path=str(scratch / "inch.zip"), format="carvepath-exporter.gcode")], design="raster.sc")
assert r.returncode == 0, r.stdout + r.stderr
inch = programs("inch.zip")
assert list(inch) == list(mm)
for n in mm:
    a, b = motion(mm[n]), motion(inch[n])
    assert len(a) == len(b), n
    for (ma, wa), (mb, wb) in zip(a, b):
        assert ma == mb and wa.keys() == wb.keys()
        for k, v in wa.items():
            tol = 0.01 * max(abs(v), 1) if k == "F" else 0.002
            assert abs(v - wb[k] * 25.4) <= tol, (n, k, v, wb[k])

# Refused clearly, nothing added.
for bad, why in [(dict(strategy="spiral"), "\"z_level\", \"raster\""), (dict(strategy="raster", raster_angle_deg=400), "raster angle"),
                 (dict(strategy="raster", allowance=6), "nothing to rough")]:
    params = dict(ROUGH, name="Bad", **bad)
    r = new.run([new.step("carvepath.3d-roughing", **params)], design="raster.sc", save="bad.sc")
    out = r.stdout + r.stderr
    assert r.returncode and why in out, (bad, out[-600:])
    assert not (scratch / "bad.sc").exists()
print(f"Raster roughing at 37 and finishing at 30 exported for MASSO in mm and inches ({len(moves)} moves, deepest Z{deepest}); "
      "reopened identically; infeasible settings refused.")

if args.baseline:
    old = Build("old", args.baseline)
    def defaults(b):
        return setup(b) + [
            b.step("carvepath.3d-roughing", name="Rough", **ROUGH),
            b.step("carvepath.3d-finishing", name="Finish", **FINISH),
            b.step("file.export", path=str(scratch / "defaults.zip"), format="carvepath-exporter.gcode"),
        ]
    got = {}
    for b in (old, new):
        r = b.run(defaults(b), save=f"defaults-{id(b)}.sc")
        assert r.returncode == 0, r.stdout + r.stderr
        got[id(b)] = programs("defaults.zip")
    assert got[id(old)] == got[id(new)], "default 3D programs differ from the baseline"
    # A design saved by the baseline, exported by this build: the same programs.
    r = new.run([new.step("file.export", path=str(scratch / "old-saved.zip"), format="carvepath-exporter.gcode")], design=f"defaults-{id(old)}.sc")
    assert r.returncode == 0, r.stdout + r.stderr
    assert programs("old-saved.zip") == got[id(old)]
    print("Default Z level roughing and X finishing: byte-identical to the baseline, also from a design the baseline saved.")
