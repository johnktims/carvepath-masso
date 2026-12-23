"""Offline SolidCraft witness: Profile Tabs puts a tab wherever a line crosses the parts, and the
drawing in the design and the exported G-code hold up the same tabs.

Runs the packages in dist/ through solidcraft-cli: inside, outside and on-the-line cuts, several
passes with and without a final pass, flat and ramped tabs, one contour crossed four times, a line
drawn again, single tabs added, moved and deleted, save, reopen and redraw, and a part changed
under its tabs.

Build with `tools/package.sh`. With --baseline-dist (dist/ of exact main) it also checks that a
design with automatic tabs and no final pass, or with placed tabs, exports byte for byte as
main's.
"""
import argparse
import itertools
import json
import math
import os
import pathlib
import re
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--baseline-dist", type=pathlib.Path, help="dist/ of exact main")
args = parser.parse_args()
root = pathlib.Path(__file__).resolve().parents[1]
cli = os.environ.get("CLI", "solidcraft-cli")
TOP, DEPTH, THICK, LENGTH, TOOL = 0.0, 18.5, 1.5, 6.0, 6.35


class Host:
    def __init__(self, dist, folder):
        self.dir = folder
        for name in ("plugins", "library", "images", "data", "config"):
            (folder / name).mkdir(parents=True)
        self.env = os.environ | dict(HOME=str(folder), XDG_DATA_HOME=str(folder / "data"), XDG_CONFIG_HOME=str(folder / "config"))
        self.base = [cli, "--plugins-dir", str(folder / "plugins"), "--keep-plugin-approvals"]
        self.approvals = {}
        for name in ("carvepath", "carvepath-exporter"):
            archive = str((dist / f"{name}.zip").resolve())
            review = self.exec("plugin.install", path=archive, dry_run=True)
            self.approvals[name] = review["approval"]
            params = dict(path=archive, approval=review["approval"], archive=review["archive"], replace=True)
            if name == "carvepath":
                params["approve"] = {"folders": [
                    {"name": "images", "path": str(folder / "images"), "read": True, "write": False},
                    {"name": "library", "path": str(folder / "library"), "read": True, "write": True}]}
            assert self.exec("plugin.install", **params)["installed"]

    def exec(self, name, /, **params):
        return json.loads(subprocess.check_output(self.base + ["exec", name, json.dumps(params)], text=True, env=self.env))

    def step(self, name, /, preview=False, **params):
        if not name.startswith("carvepath."):
            return {"command": name, "params": params}
        run = dict(path=str(self.dir / "plugins/carvepath"), entry=name.split(".")[1], approval=self.approvals["carvepath"], params=params)
        return {"command": "plugin.run", "params": run | ({"preview": True} if preview else {})}

    def run(self, steps, src=None, save=None, fails=None):
        """The steps' results; with `fails`, the message the last step is refused with."""
        recipe = self.dir / "recipe.json"
        recipe.write_text(json.dumps({"commands": steps}))
        cmd = self.base + ["run", str(recipe), "--results"]
        cmd += ["--in", str(src)] if src else []
        cmd += ["--save", str(save)] if save else []
        result = subprocess.run(cmd, capture_output=True, text=True, env=self.env)
        if fails is not None:
            assert result.returncode != 0 and re.search(fails, result.stderr), (fails, result.stderr[-1500:])
            assert f"step {len(steps)} " in result.stderr or f"step {len(steps) - 1} " in result.stderr, result.stderr[-500:]
            return result.stderr
        assert result.returncode == 0, result.stdout[-1500:] + result.stderr[-1500:]
        out = json.loads(result.stdout)
        out = out["results"] if isinstance(out, dict) else out
        return [r.get("result", r) for r in out]

    def export(self, name="out"):
        return self.step("file.export", path=str(self.dir / f"{name}.zip"), format="carvepath-exporter.gcode", overwrite=True)

    def program(self, name="out"):
        with zipfile.ZipFile(self.dir / f"{name}.zip") as archive:
            (entry,) = archive.namelist()
            return archive.read(entry).decode()


def split(a, b, step=0.1):
    n = max(1, math.ceil(math.dist(a, b) / step))
    return [tuple(p + (q - p) * i / n for p, q in zip(a, b)) for i in range(n + 1)]


def cut_by(code):
    """Points along every cutting move of a program."""
    at, out = [0.0, 0.0, 0.0], []
    for line in code.splitlines():
        m = re.match(r"G([0123])\b", line)
        if not m:
            continue
        word = {k: float(v) for k, v in re.findall(r"([XYZIJ])(-?\d+\.\d+)", line)}
        to = [word.get(k, v) for k, v in zip("XYZ", at)]
        if m[1] == "1":
            out += split(at, to)
        elif m[1] in "23":
            c = (at[0] + word["I"], at[1] + word["J"])
            r, a, b = math.dist(c, at[:2]), math.atan2(at[1] - c[1], at[0] - c[0]), math.atan2(to[1] - c[1], to[0] - c[0])
            turn = (b - a) % math.tau if m[1] == "3" else -((a - b) % math.tau)
            turn = turn or (math.tau if m[1] == "3" else -math.tau)
            n = max(2, math.ceil(abs(turn) * r / 0.1))
            out += [(c[0] + r * math.cos(a + turn * i / n), c[1] + r * math.sin(a + turn * i / n), at[2] + (to[2] - at[2]) * i / n) for i in range(n + 1)]
        at = to
    return out


def drawn(sketch, arrows=True):
    out = []
    wires = sketch["wires"]
    back = {(tuple(w["end"]), tuple(w["start"])) for w in wires}
    for w in wires:
        assert w.get("arc") is None
        # An arrow along the path is drawn there and back, across the cut.
        if not arrows and (tuple(w["start"]), tuple(w["end"])) in back:
            continue
        out += split(w["start"], w["end"])
    return out


def floor(points, at, reach=0.12):
    """How deep the points go at `at`."""
    near = [z for x, y, z in points if math.hypot(x - at[0], y - at[1]) <= reach]
    assert near, f"nothing is cut at {at}"
    return min(near)


def held(points, at, along):
    """The width kept up either side of a tab's centre, stepping along a straight edge, and its height."""
    ends = []
    for sign in (1, -1):
        d = 0.0
        while floor(points, (at[0] + sign * d * along[0], at[1] + sign * d * along[1])) > -DEPTH + 0.02:
            d += 0.1
            assert d < 30
        ends.append(d)
    return sum(ends), floor(points, at)


def tabs_kept(host, design):
    meta = host.run([host.step("document.inspect")], src=design)[0]["metadata"]["org.carvepath.job"]["toolpaths"]
    (d,) = meta["placed_tabs"] if isinstance(meta, dict) else meta
    return d.get("placed_tabs", [])


with tempfile.TemporaryDirectory() as folder:
    folder = pathlib.Path(folder)
    new = Host(root / "dist", folder / "new")
    count = itertools.count()

    def sketch(host, name, *steps):
        return [host.step("sketch.create", plane="XY", name=name), *steps, host.step("sketch.finish")]

    def rect(host, a, b):
        return host.step("sketch.rectangle.two_point", p0=a, p1=b)

    def line(host, a, b, name="Line"):
        return sketch(host, name, host.step("sketch.line", points=[a, b]))

    def picks(name="Line", *ids):
        return [dict(type="external_sketch_curve", sketch=name, id=i) for i in ids or ["l1"]]

    def setup(host):
        library = f"smoke{next(count)}"
        return [
            host.step("carvepath.tool-library", action="new", name=library),
            host.step("carvepath.job-setup", units="mm", width="300", height="200", thickness="18", z_zero="surface", xy_datum="lower_left"),
            host.step("carvepath.material-setup", post="masso", tool_change="m6", safe_z=5, plunge_gap=2, output_units="mm",
                      spindle_start="wait", spindle_delay_s=2.5, return_home=True),
        ]

    def profile(host, count=2, sketch="Parts", **more):
        form = dict(name="Cut", tool="T2", depth=DEPTH, side="outside", tabs=0, tab_length=LENGTH, tab_thickness=THICK)
        return host.step("carvepath.profile", profiles=[dict(type="profile", sketch=sketch, index=i) for i in range(count)], **form | more)

    def tabs(host, **params):
        return host.step("carvepath.profile-tabs", **params)

    two = lambda host: sketch(host, "Parts", rect(host, [20, 20], [80, 60]), rect(host, [100, 20], [160, 60]))
    across = lambda host: line(host, [10, 40], [170, 40])
    EDGES = [[20, 40], [80, 40], [100, 40], [160, 40]]

    # ---- Two rectangles through their middles: four tabs in line, in the drawing and the program.
    checked = 0
    for side, final, shape, way in itertools.product(("outside", "inside", "on"), (0, 0.5), ("flat", "ramped"), ("climb", "conventional")):
        if side == "on" and way == "conventional":
            continue
        out = new.run(setup(new) + two(new) + [profile(new, side=side, final_pass=final, tab_shape=shape, direction=way)] + across(new)
                      + [tabs(new, line=picks()), new.step("sketch.inspect", sketch="Cut toolpath"), new.step("document.inspect"), new.export()])
        reply, drawing, doc = out[-4:-1]
        off = {"outside": TOOL / 2, "inside": -TOOL / 2, "on": 0}[side]
        assert [t["at"] for t in reply["tabs"]] == EDGES and not any(t["warning"] for t in reply["tabs"]), reply
        # The cutter's centre keeps its distance from each edge.
        want = [[20 - off, 40], [80 + off, 40], [100 - off, 40], [160 + off, 40]]
        got = [t["cut_at"] for t in reply["tabs"]]
        assert all(len(g) == 1 and math.dist(g[0], w) < 1e-3 for g, w in zip(got, want)), (got, want)
        assert "Line" not in [s["name"] for s in doc["sketches"]], "the line is gone"
        program, picture = cut_by(new.program()), drawn(drawing)
        for (at,) in got:
            a, b = held(program, at, (0, 1)), held(picture, at, (0, 1))
            assert abs(a[0] - b[0]) < 0.25 and abs(a[1] - b[1]) < 1e-3, f"{side} {final} {shape}: program {a}, drawing {b}"
            assert abs(a[1] + DEPTH - THICK) < 1e-3, f"{side} {final} {shape}: held at {a[1]}"
            level = LENGTH + TOOL
            assert abs(a[0] - level) < 0.5 if shape == "flat" else level < a[0] < 30, f"{side} {final} {shape}: {a[0]} mm wide"
            checked += 1
        # Nothing else is held up.
        for x in (30, 70, 110, 150):
            for y in (20 - off, 60 + off):
                assert floor(program, (x, y)) == floor(picture, (x, y)) == -DEPTH, (side, final, shape, x, y)
    print(f"two rectangles, four tabs in line: {checked} tabs at the same place, height and width in drawing and program")

    # ---- One contour crossed four times; shapes not cut, touches and corners make no tab.
    comb = [[20, 20], [140, 20], [140, 80], [100, 80], [100, 40], [60, 40], [60, 80], [20, 80]]
    base = setup(new) + sketch(new, "Parts", new.step("sketch.line", closed=True, points=comb), rect(new, [160, 20], [200, 80]))
    design = folder / "comb.sc"
    new.run(base + [profile(new, count=1)], save=design)
    cross = lambda a, b: new.run(line(new, a, b) + [tabs(new, line=picks())], src=design)[-1]
    reply = cross([10, 60], [210, 60])
    assert [t["at"] for t in reply["tabs"]] == [[20, 60], [60, 60], [100, 60], [140, 60]], reply
    # The line touches the inside corner at 60,40 without leaving the part there.
    corner = cross([30, 70], [90, 10])
    assert [t["at"] for t in corner["tabs"]] == [[80, 20]], corner
    for a, b in ([[10, 80], [150, 80]], [[150, 60], [210, 60]], [[10, 10], [150, 10]]):
        new.run(line(new, a, b) + [tabs(new, line=picks())], src=design, fails="no tab to add")
    print("one contour crossed four times: four tabs; along an edge, over a shape not cut, past everything: none")

    # ---- A notch hardly wider than the cutter: its other side is cut through a tab that has none
    # across from it, which is said. A line straight across gives both sides one: whole, but with none of
    # the sheet left between them they join the part to itself, which is said too.
    notch = [[20, 20], [100, 20], [100, 80], [68, 80], [68, 35], [60, 35], [60, 80], [20, 80]]
    design = folder / "notch.sc"
    new.run(setup(new) + sketch(new, "Parts", new.step("sketch.line", closed=True, points=notch)) + [profile(new, count=1)], save=design)
    for b, bad in (([64, 60], [False, True]), ([110, 60], [False, True, True, False])):
        steps = line(new, [10, 60], b)
        preview = new.run(steps + [new.step("carvepath.profile-tabs", preview=True, line=picks()), new.step("inspect.measure")], src=design)
        boxes = sorted((x["bbox"]["min"][0], x["bbox"]["max"][0], x["bbox"]["max"][2] - x["bbox"]["min"][2]) for x in preview[-1]["bodies"])
        level = len(bad) == 4
        if not level:
            assert len(boxes) == 2 and abs(boxes[1][2] - 4 * THICK) < 1e-6, boxes
        else:
            # The notch's two are so near that they show one cross.
            assert len(boxes) == 3 and abs(boxes[1][2] - 4 * THICK) < 1e-6, boxes
        out = new.run(steps + [tabs(new, line=picks()), new.export("notch")], src=design)
        warned = [bool(t["warning"]) for t in out[-2]["tabs"]]
        assert warned == bad, out[-2]
        # The material itself: how low the cutter's flat end comes over the tab beside the wall at X60.
        program = cut_by(new.program("notch"))
        low = min(z for x, y, z in program if math.hypot(x - 64, y - 60) < TOOL / 2 - 0.05)
        assert (low == -DEPTH) != level, low
        assert ("cut into where the cut runs past it again" in new.program("notch")) != level
        assert ("hold on only through material thinner than half their length" in new.program("notch")) == level
    print("a tab the other side of a notch cuts through is crossed out and warned of; so are level ones, which only join its sides")

    # ---- In a slot the cuts down both sides leave a strip, which a tab holds no better than.
    for width, final in itertools.product((13, 14, 20), (0, 0.5)):
        a, b = 50 - width / 2, 50 + width / 2
        slot = [[20, 20], [80, 20], [80, 60], [b, 60], [b, 30], [a, 30], [a, 60], [20, 60]]
        design, bad = folder / "slot.sc", width < 20
        new.run(setup(new) + sketch(new, "Parts", new.step("sketch.line", closed=True, points=slot))
                + [profile(new, count=1, final_pass=final)] + line(new, [a - 5, 45], [50, 45]), save=design)
        out = new.run([tabs(new, line=picks()), new.export("slot")], src=design)
        assert [t["at"] for t in out[0]["tabs"]] == [[a, 45]], out[0]
        program = new.program("slot")
        assert bool(out[0]["tabs"][0]["warning"]) == ("holds on only through material thinner than half its length" in program) == bad, (width, final, out[0])
        # The strip in the G-code, above the tab: between the cuts either side of it, less the cutter.
        deep = [x for x, y, z in cut_by(program) if z < THICK - DEPTH - 0.01 and 53 < y < 58 and a < x < b]
        strip = min(x for x in deep if x > 50) - max(x for x in deep if x < 50) - TOOL
        assert abs(max(strip, 0) - max(width - 2 * (TOOL + final), 0)) < 0.05, (width, final, strip)
        print(f"  a {width} mm slot, final pass {final}: a strip {max(strip, 0):.2f} mm wide{', warned' if bad else ''}")
    print("a tab on a thin strip in a slot is warned of; one on a wide strip is not")

    # ---- A frame round a large opening with a 14 mm gap in one side: tabs in the opening hold on to
    # the sheet by the strip in the gap only. Neither the time nor the memory goes by the open area.
    for size in (200, 600, 1200):
        o, m = size + 40, size / 2 + 20
        frame = [[0, 0], [o, 0], [o, o], [m + 7, o], [m + 7, o - 20], [o - 20, o - 20], [o - 20, 20], [20, 20], [20, o - 20], [m - 7, o - 20], [m - 7, o], [0, o]]
        out = new.run([*setup(new)[:1], new.step("carvepath.job-setup", units="mm", width=str(o + 20), height=str(o + 20), thickness="18", z_zero="surface", xy_datum="lower_left"),
                       setup(new)[2]] + sketch(new, "Parts", new.step("sketch.line", closed=True, points=[[x + 10, y + 10] for x, y in frame]))
                      + [profile(new, count=1, tabs=8), new.export("frame")])
        assert "on only through material thinner than half their length" in new.program("frame"), (size, out[-2])
    print("tabs inside a large opening with a narrow way out are warned of")

    # ---- Two parts tabbed only to each other come loose as a pair; one more tab holds both.
    for more, bad in (([], True), ([[20, 45]], False)):
        out = new.run(setup(new) + sketch(new, "Parts", rect(new, [20, 20], [80, 80]), rect(new, [90, 20], [150, 80])) + [profile(new)]
                      + line(new, [70, 50], [100, 50]) + [tabs(new, line=picks())]
                      + [tabs(new, action="add", x=x, y=y) for x, y in more] + [new.export("pair")])
        assert ("hold on only through" in new.program("pair")) == bad, (more, out[-2])
    print("two parts tabbed only to each other are warned of; not once either is held to the sheet")

    # ---- A tab over the point where the cut starts and ends is held up on both sides of it, on the
    # way down and in the final pass.
    for (way, y, up), final, shape in itertools.product((("climb", 23.5, 1), ("conventional", 56.5, -1)), (0, 0.5), ("flat", "ramped")):
        out = new.run(setup(new) + sketch(new, "Parts", rect(new, [20, 20], [80, 60]))
                      + [profile(new, count=1, side="inside", final_pass=final, tab_shape=shape, direction=way)] + line(new, [10, y], [30, y])
                      + [tabs(new, line=picks()), new.step("sketch.inspect", sketch="Cut toolpath"), new.export("start")])
        assert [t["at"] for t in out[-3]["tabs"]] == [[20, y]], out[-3]
        # All there, but so near the corner that it holds by little: said below.
        assert "where the cut turns" in new.program("start")
        for cut in (cut_by(new.program("start")), drawn(out[-2])):
            for off in {0, final}:
                x0 = 20 + TOOL / 2 + off
                y0 = x0 if up > 0 else 80 - x0
                low = min(floor(cut, q) for i in range(56) for q in ((x0, y0 + up * i / 10), (x0 + i / 10, y0)))
                assert low > -DEPTH + THICK - 1e-3, f"{way} {final} {shape}: cut to {low} in the tab, {off} mm off the last loop"
            assert floor(cut, (50, 20 + TOOL / 2)) == floor(cut, (50, 60 - TOOL / 2)) == -DEPTH
    print("a tab where the cut starts is whole, with and without a final pass")

    # ---- Beside an inside corner the cut either side of a short tab meets and frees the middle: the
    # gap between the two in the G-code, less the cutter, is what holds.
    for (a, b, spot, bad), final in itertools.product((
            ([10, 10], [30, 30], [20, 20], True), ([24, 10], [24, 30], [24, 20], True), ([25, 10], [25, 30], [25, 20], True),
            ([50, 10], [50, 30], [50, 20], False)), (0, 0.5)):
        design = folder / "corner.sc"
        new.run(setup(new) + sketch(new, "Parts", rect(new, [20, 20], [80, 60]))
                + [profile(new, count=1, side="inside", final_pass=final, tab_length=3)] + line(new, a, b), save=design)
        block = new.run([new.step("carvepath.profile-tabs", preview=True, line=picks()), new.step("inspect.measure")], src=design)[-1]["bodies"]
        crossed = max(x["bbox"]["max"][2] for x in block) - min(x["bbox"]["min"][2] for x in block) > 2 * THICK
        out = new.run([tabs(new, line=picks()), new.export("corner")], src=design)
        assert [t["at"] for t in out[0]["tabs"]] == [spot], out[0]
        assert bool(out[0]["tabs"][0]["warning"]) == ("where the cut turns" in new.program("corner")) == crossed == bad, (spot, final, out[0], crossed)
        deep = [(x, y) for x, y, z in cut_by(new.program("corner")) if z < THICK - DEPTH - 0.01 and math.dist((x, y), spot) < 16]
        up = [q for q in deep if q[1] - 20 > q[0] - 20] if bad else [q for q in deep if q[0] < spot[0]]
        rest = [q for q in deep if q not in set(up)]
        holds = min(math.dist(p, q) for p in up for q in rest) - TOOL
        assert (holds < 1.5) == bad and (bad or abs(holds - 3) < 0.25), (spot, final, holds)
    print("a short tab beside an inside corner is crossed out and warned of; one mid-edge holds its whole length")

    # ---- The preview marks the tabs, and says nothing is wrong before a line is picked.
    design = folder / "two.sc"
    new.run(setup(new) + two(new) + [profile(new)] + across(new), save=design)
    ask = lambda **p: new.run([new.step("carvepath.profile-tabs", preview=True, **p), new.step("document.inspect")], src=design)
    assert ask()[1]["bodies"] == []
    reply, doc = ask(line=picks())
    assert len(reply["tabs"]) == 4 and len(doc["bodies"]) == 4, doc["bodies"]
    assert "Line" in [s["name"] for s in doc["sketches"]]
    # Each block fills the cut beside its part, from the bottom up: SolidCraft paints bodies only.
    out = new.run([new.step("carvepath.profile-tabs", preview=True, line=picks()), new.step("inspect.measure")], src=design)[1]
    boxes = sorted(b["bbox"]["min"] + b["bbox"]["max"] for b in out["bodies"])
    for box, (x0, x1) in zip(boxes, ((20 - TOOL, 20), (80, 80 + TOOL), (100 - TOOL, 100), (160, 160 + TOOL)), strict=True):
        assert math.dist(box, (x0, 37, -DEPTH, x1, 43, THICK - DEPTH)) < 1e-3, box
    new.run([tabs(new)], src=design, fails="pick a sketch line")

    # ---- Again along the same line, then one by one; one undo step takes all four back.
    out = new.run([tabs(new, line=picks(), delete_line=False), new.step("edit.undo"), new.step("document.inspect")], src=design)
    assert isinstance(out[-1]["metadata"]["org.carvepath.job"]["toolpaths"], list), "one undo step"
    new.run([tabs(new, line=picks(), delete_line=False), tabs(new, line=picks())], src=design, fails="already had a tab")
    placed = folder / "placed.sc"
    new.run([tabs(new, line=picks())], src=design, save=placed)
    assert tabs_kept(new, placed) == EDGES
    out = new.run([tabs(new, action="add", x=50, y=61), tabs(new, action="move", tab="2", x=80, y=30), tabs(new, action="delete", tab="1"),
                   new.export("edited")], src=placed, save=folder / "edited.sc")
    assert tabs_kept(new, folder / "edited.sc") == [[80, 30], [100, 40], [160, 40], [50, 60]]
    program = cut_by(new.program("edited"))
    assert floor(program, (16.825, 40)) == -DEPTH and floor(program, (83.175, 30)) == floor(program, (50, 63.175)) == -DEPTH + THICK
    # X and Y are in the job's units, as in every form.
    new.run([new.step("carvepath.job-setup", units="in"), tabs(new, action="add", x=2, y=2.4)], src=placed, save=folder / "inch.sc")
    assert tabs_kept(new, folder / "inch.sc")[-1] == [50.8, 60]
    print("added, moved and deleted one by one; a line drawn again adds nothing")

    # ---- Saved, reopened, redrawn and edited in the Profile's own form: the tabs stay.
    new.run([new.export("saved")], src=placed)
    new.run([new.step("carvepath.toolpath-redraw-changed"), new.export("redrawn")], src=placed)
    assert new.program("saved") == new.program("redrawn")
    doc = new.run([new.step("document.inspect")], src=placed)[0]
    form = doc["metadata"]["org.carvepath.job"]["toolpaths"]["placed_tabs"][0]["form"]["params"]
    edit = lambda **more: new.step("carvepath.profile", **form | more)
    new.run([edit(depth=12, tab_thickness=2), new.export("shallow")], src=placed, save=folder / "shallow.sc")
    assert tabs_kept(new, folder / "shallow.sc") == EDGES
    assert floor(cut_by(new.program("shallow")), (16.825, 40)) == -10
    new.run([edit(keep_placed_tabs=False)], src=placed, save=folder / "dropped.sc")
    assert tabs_kept(new, folder / "dropped.sc") == []

    # ---- A part moved from under its tabs: refused until they are moved or deleted.
    moved = folder / "moved.sc"
    new.run([new.step("sketch.move", sketch="Parts", entities=["l5", "l6", "l7", "l8"], translate=[0, 60])], src=placed, save=moved)
    new.run([new.export("stale")], src=moved, fails="placed tab.* no longer on the outline")
    out = new.run([new.step("carvepath.toolpath-redraw-changed"), new.step("document.inspect")], src=moved)
    assert "no longer on the outline" in json.dumps(out[0]), out[0]
    # Crossed out in the preview, two blocks and two crosses; put right one at a time.
    out = new.run([new.step("carvepath.profile-tabs", preview=True), new.step("inspect.measure")], src=moved)
    assert sorted(round(b["bbox"]["max"][2] - b["bbox"]["min"][2], 6) for b in out[1]["bodies"]) == [THICK, THICK, 4 * THICK, 4 * THICK]
    half = folder / "half.sc"
    out = new.run([tabs(new, action="move", tab="3", x=100, y=100)], src=moved, save=half)
    assert "placed tab 4 still off" in out[0]["note"], out
    new.run([new.export("stale")], src=half, fails="placed tab 4 of 4 is no longer on the outline")
    out = new.run([tabs(new, action="move", tab="4", x=160, y=100), new.export("fixed")], src=half)
    program = cut_by(new.program("fixed"))
    assert all(floor(program, at) == THICK - DEPTH for at in ((16.825, 40), (83.175, 40), (96.825, 100), (163.175, 100)))
    out = new.run([new.step("carvepath.profile-tabs", preview=True, action="delete_stale")], src=moved)
    assert [t["at"] for t in out[0]["tabs"]] == [[20, 40], [80, 40]]
    out = new.run([tabs(new, action="delete_stale"), new.export("fresh")], src=moved)
    assert floor(cut_by(new.program("fresh")), (16.825, 40)) == -DEPTH + THICK
    print("save, reopen, redraw and Edit keep the tabs; a part moved from under them is refused until they are fixed")

    # ---- Automatic tabs turned into placed ones cut the same.
    auto = folder / "auto.sc"
    new.run(setup(new) + two(new) + [profile(new, tabs=4), new.export("auto")], save=auto)
    new.run([tabs(new, action="convert"), new.export("converted")], src=auto, save=folder / "converted.sc")
    assert len(tabs_kept(new, folder / "converted.sc")) == 8
    a, b = cut_by(new.program("auto")), cut_by(new.program("converted"))
    assert abs(sum(1 for p in a if p[2] == -DEPTH + THICK) - sum(1 for p in b if p[2] == -DEPTH + THICK)) < 40
    print("automatic tabs turned into eight placed ones")

    # ---- Automatic tabs are held up on the way down as on the final pass, wherever they fall: the
    # one tab of the first cut is in the corner across from where the cut starts, unless it is moved.
    for (w, h, side, n, avoid), way, shape, final in itertools.product(
            ((40, 30, "inside", 1, False), (40, 30, "inside", 2, True), (60, 40, "outside", 3, True)),
            ("climb", "conventional"), ("flat", "ramped"), (0, 0.5)):
        out = new.run(setup(new) + sketch(new, "Parts", rect(new, [20, 20], [20 + w, 20 + h]))
                      + [profile(new, count=1, side=side, tabs=n, tab_avoid_corners=avoid, final_pass=final, tab_shape=shape, direction=way),
                         new.step("sketch.inspect", sketch="Cut toolpath"), new.export("automatic")])
        for what, cut in (("program", cut_by(new.program("automatic"))), ("drawing", drawn(out[-2], arrows=False))):
            for off in sorted({0, final}):
                d = TOOL / 2 + off
                if side == "inside":
                    corners = [(20 + d, 20 + d), (20 + w - d, 20 + d), (20 + w - d, 20 + h - d), (20 + d, 20 + h - d)]
                    loop = [q for a, b in zip(corners, corners[1:] + corners[:1]) for q in split(a, b)[:-1]]
                else:
                    edges = (((20, 20 - d), (20 + w, 20 - d)), ((20 + w + d, 20), (20 + w + d, 20 + h)),
                             ((20 + w, 20 + h + d), (20, 20 + h + d)), ((20 - d, 20 + h), (20 - d, 20)))
                    turn = lambda i: [(20 + w * (i in (0, 1)) + d * math.cos(t), 20 + h * (i in (1, 2)) + d * math.sin(t))
                                      for t in (math.pi / 2 * (i - 1 + k / 60) for k in range(60))]
                    loop = [q for i, (a, b) in enumerate(edges) for q in split(a, b)[:-1] + turn(i)]
                up = [floor(cut, q) > THICK - DEPTH - 0.01 for q in loop]
                runs = [i for i in range(len(up)) if up[i] and not up[i - 1]]
                level = sum(math.dist(a, b) for i, (a, b) in enumerate(zip(loop, loop[1:] + loop[:1])) if up[i])
                # floor() looks 0.12 mm either way, which takes that off both ends.
                assert len(runs) == n and level > n * (LENGTH + TOOL - 0.4), \
                    f"{w}x{h} {side} {way} {shape}, final pass {final}, {what}, {off} mm off the last loop: {len(runs)} of {n} tabs, {level:.1f} mm held"
    print("automatic tabs are whole on the way down and on the final pass, in drawing and program")

    # ---- An automatic tab in an inside corner holds by little or nothing, and that is said; moved
    # off it, or mid-edge to begin with, it holds its whole length and nothing is said.
    old = Host(args.baseline_dist, folder / "old") if args.baseline_dist else None
    said = re.compile(r"automatic tabs? holds? by less than half")
    for (w, h, n, avoid, bad), length, final, way in itertools.product(
            ((40, 30, 1, False, True), (60, 40, 1, False, True), (40, 30, 1, True, False), (60, 40, 1, True, False), (60, 40, 2, False, False)),
            (3, 6), (0, 0.5), ("climb", "conventional")):
        what = f"{w}x{h}, {n} tab(s) {length} long, avoid corners {avoid}, final pass {final}, {way}"
        steps = lambda host: (setup(host) + sketch(host, "Parts", rect(host, [20, 20], [20 + w, 20 + h]))
                              + [profile(host, count=1, side="inside", tabs=n, tab_avoid_corners=avoid, tab_length=length, final_pass=final, direction=way),
                                 host.step("sketch.inspect", sketch="Cut toolpath"), host.export("weak")])
        out = new.run(steps(new))
        assert bool(said.search(new.program("weak"))) == bool(said.search(json.dumps(out[-3]))) == bad, (what, out[-3])
        d, widths = TOOL / 2, []
        corners = [(20 + d, 20 + d), (20 + w - d, 20 + d), (20 + w - d, 20 + h - d), (20 + d, 20 + h - d)]
        loop = [q for a, b in zip(corners, corners[1:] + corners[:1]) for q in split(a, b)[:-1]]
        for cut in (cut_by(new.program("weak")), drawn(out[-2], arrows=False)):
            deep = {(round(x, 3), round(y, 3)) for x, y, z in cut if z < THICK - DEPTH - 0.01}
            cells = {(round(x * 10) + i, round(y * 10) + j) for x, y in deep for i in (-1, 0, 1) for j in (-1, 0, 1)}
            up = [(round(x * 10), round(y * 10)) not in cells for x, y in loop]
            starts = [i for i in range(len(up)) if up[i] and not up[i - 1]]
            assert len(starts) == n, (what, len(starts))
            for i in starts:
                run = next(k for k in range(len(up)) if not up[(i + k) % len(up)])
                # The cut before the tab and after it, by which end of it is nearer.
                a, b = loop[i], loop[(i + run) % len(up)]
                near = [q for q in deep if min(math.dist(q, a), math.dist(q, b)) < 8]
                before = [q for q in near if math.dist(q, a) < math.dist(q, b)]
                after = [q for q in near if math.dist(q, a) >= math.dist(q, b)]
                widths.append(max(0, min(math.dist(p, q) for p in before for q in after) - TOOL))
        # A final pass takes a little off each end mid-edge too.
        assert all(x < length / 2 if bad else x > length - 0.7 for x in widths), (what, widths)
        assert max(widths[:n]) - max(widths[n:]) < 0.25, (what, widths)
        print(f"  {what}: holds {min(widths):.2f} mm{', warned' if bad else ''}")
        if old:
            old.run(steps(old))
            moves = lambda host: [x for x in host.program("weak").splitlines() if not x.startswith("(")]
            assert moves(old) == moves(new), what
    print("automatic tabs in an inside corner are warned of; ones clear of it hold and are not")

    # ---- Tabs on many circles: SolidCraft's fuel limit stopped 35 with a final pass and 80 without.
    # More than can be calculated at once are refused with what to do, not stopped by SolidCraft.
    def many(host, n, final):
        across = math.ceil(math.sqrt(n))
        centres = [[50 + 94 * (i % across), 50 + 94 * (i // across)] for i in range(n)]
        parts = sketch(host, "Parts", *(host.step("sketch.circle.center", center=c, radius=40) for c in centres))
        return setup(host) + parts + [profile(host, n, tabs=4, final_pass=final), host.export("many")]

    for n, final in ((35, 0.5), (120, 0.5), (80, 0), (200, 0)):
        new.run(many(new, n, final))
        code = new.program("many")
        passes = [p for p in code.split("( pass ")[1:]]
        assert len(passes) % n == 0 and "hold" not in code, (n, final, len(passes))
        print(f"  {n} circles with 4 tabs each, final pass {final}: {len(code) // 1000} kB of G-code")
    for n, final in ((10, 0.5), (20, 0)) if old else ():
        for host in (old, new):
            host.run(many(host, n, final))
        assert new.program("many") == old.program("many"), (n, final)
    for final in (0.5, 0):
        new.run(many(new, 420, final)[:-1], fails="these 420 shapes are too many .* Pick about [0-9]+ for this toolpath")
    print("many circles with tabs calculate and export; too many are refused with what to do")

    if old:
        for shape, how in itertools.product(("flat", "ramped"), (
                dict(tabs=3), dict(tab_placement="spacing", tab_spacing=40), dict(tabs=0), dict(tabs=0, final_pass=0.5))):
            design = folder / f"main{next(count)}.sc"
            old.run(setup(old) + two(old) + [profile(old, tab_shape=shape, **how), old.export("main")], save=design)
            new.run([new.export("upgraded")], src=design)
            assert new.program("upgraded") == old.program("main"), (shape, how)
            new.run([new.step("carvepath.toolpath-redraw-changed"), new.export("upgraded")], src=design, save=folder / "back.sc")
            assert new.program("upgraded") == old.program("main"), (shape, how)
            old.run([old.export("back")], src=folder / "back.sc")
            assert old.program("back") == old.program("main"), (shape, how)
        for shape, final in itertools.product(("flat", "ramped"), (0, 0.5)):
            design = folder / f"placed{next(count)}.sc"
            old.run(setup(old) + two(old) + [profile(old, tab_shape=shape, final_pass=final)] + across(old) + [tabs(old, line=picks()), old.export("main")],
                    save=design)
            new.run([new.export("upgraded")], src=design)
            assert new.program("upgraded") == old.program("main"), (shape, final)
        print("main's designs without a final pass, and with placed tabs, export byte for byte the same")
print("Profile Tabs: ok")
