"""Several wrapped toolpaths in one MASSO rotary design, through SolidCraft's normal Profile and
Export path. Run after tools/package.sh with solidcraft-cli on PATH. Offline synthetic design only;
no machine connection.

The witness: a 152.4 x 159.593 x 25.4 mm sheet on a 50.8 mm cylinder, `First` on the
rectangle (20, 10)-(60, 40) and `Second` on (80, 60)-(120, 90), both cut on the line 2.4 mm deep
with a 3.175 mm end mill. Checks, in mm and inches:

- a file per toolpath, each the same as a design holding only that toolpath apart from its title;
- one file for the job with one tool: no stop, inverse time throughout;
- one file for the job with `Second` on a 6 mm end mill: retract, M05, G94, prompt and M0, spindle
  start and wait, G93, and no X or A motion below clearance;
- the Toolpaths filter, save / reopen, and reordering in the Toolpaths list;
- F x developed XYZ length = the feed on every G1 under G93, to 0.001%.

Optional: `--base-exporter` (built from the commit this work starts on) must write byte-identical
single-toolpath programs, and `--old-exporter` (built at the baseline) must refuse the two-toolpath
design without writing a ZIP.
"""
import argparse
import json
import math
import os
import pathlib
import re
import shutil
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--base-exporter", type=pathlib.Path, help="Exporter ZIP of the base commit (single-toolpath byte identity)")
parser.add_argument("--base-plugin", type=pathlib.Path, help="Plugin ZIP of the exact main base, to save and reopen legacy multi-path designs")
parser.add_argument("--old-exporter", type=pathlib.Path, help="Exporter ZIP built at the baseline (one wrapped Profile only)")
parser.add_argument("--keep", type=pathlib.Path, help="Copy the exported programs here")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library", "plugins"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))
base = ["solidcraft-cli", "--plugins-dir", str(scratch / "plugins"), "--keep-plugin-approvals"]


def command(name, params):
    return json.loads(subprocess.check_output(base + ["exec", name, json.dumps(params)], text=True))


approvals = {}


def install(plugin, path):
    archive = str(path.resolve())
    review = command("plugin.install", {"path": archive, "dry_run": True})
    approvals[plugin] = review["approval"]
    params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
    if plugin == "carvepath":
        params["approve"] = {"folders": [
            {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
            {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
        ]}
    assert command("plugin.install", params)["installed"]


for plugin in ("carvepath", "carvepath-exporter"):
    install(plugin, workspace / f"dist/{plugin}.zip")


def step(name, /, **params):
    if name.startswith("carvepath."):
        plugin, entry = name.split(".")
        return {"command": "plugin.run", "params": {
            "path": str(scratch / "plugins" / plugin), "entry": entry, "approval": approvals[plugin], "params": params,
        }}
    return {"command": name, "params": params}


recipe = scratch / "recipe.json"


def run(commands, design=None, save=None):
    recipe.write_text(json.dumps({"commands": commands}))
    cmd = base + ["run", str(recipe), "--results"]
    if design:
        cmd += ["--in", str(scratch / design)]
    if save:
        cmd += ["--save", str(scratch / save)]
    return subprocess.run(cmd, capture_output=True, text=True)


def ok(commands, design=None, save=None):
    result = run(commands, design, save)
    assert result.returncode == 0, result.stdout + result.stderr
    return result


def export(name, **options):
    path = scratch / name
    path.unlink(missing_ok=True)
    return step("file.export", path=str(path), format="carvepath-exporter.gcode", options=options, overwrite=True)


def files(name):
    with zipfile.ZipFile(scratch / name) as archive:
        return {n: archive.read(n).decode() for n in archive.namelist()}


D, SAFE, FEED, PLUNGE = 50.8, 5.0, 2740.0, 800.0
FIRST, SECOND = (20, 10, 60, 40), (80, 60, 120, 90)


def rect(name, r):
    return [step("sketch.create", plane="XY", name=name), step("sketch.rectangle.two_point", p0=list(r[:2]), p1=list(r[2:])), step("sketch.finish")]


def profile(name, sketch, diameter=3.175):
    return step(
        "carvepath.profile", profiles=[{"type": "profile", "sketch": sketch, "index": 0}], name=name, tool="none",
        tool_diameter=diameter, side="on", depth=2.4, pass_depth=1.2, feed=FEED, plunge_feed=PLUNGE, rpm=18000,
    )


setup = [
    step("carvepath.job-setup", units="mm", width="152.4", height="159.593", thickness="25.4", z_zero="surface", xy_datum="lower_left"),
    step("carvepath.material-setup", post="masso", tool_change="pause", safe_z=SAFE, plunge_gap=2, output_units="mm",
         spindle_start="wait", spindle_delay_s=2.5, return_home=False, wrap_diameter=D),
]
ok(rect("A", FIRST) + setup + [profile("First", "A")], save="first.sc")
ok(rect("B", SECOND) + setup + [profile("Second", "B")], save="second.sc")
ok(rect("A", FIRST) + rect("B", SECOND) + setup + [profile("First", "A"), profile("Second", "B")], save="two.sc")
ok([profile("Second", "B", 6.0)], "two.sc", "two6.sc")
for design in ("first", "second", "two", "two6"):
    ok([step("carvepath.material-setup", output_units="inch")], f"{design}.sc", f"{design}-inch.sc")


def motion(code, inch, along="X"):
    """Every G0/G1 as developed mm, checking feed mode, clearance and inverse-time feeds. `along`:
    the axial word (the cylinder's axis); A turns the other developed coordinate."""
    k = 25.4 if inch else 1.0
    other = "Y" if along == "X" else "X"
    axial, turning = (0, 1) if along == "X" else (1, 0)
    at, g93, out = [math.nan] * 3, False, []
    # After a tool-change prompt the operator touches off Z: from its M0 on, Z is unknown until
    # the program sets it again, so an index before a fresh retract fails below.
    touch_off = False
    for line in code.splitlines():
        if "change to the" in line:
            touch_off = True
        elif line == "M0" and touch_off:
            at[2], touch_off = math.nan, False
        if line in ("G93", "G94"):
            g93 = line == "G93"
            continue
        if not line.startswith(("G0 ", "G1 ")):
            continue
        mode, *words = line.split()
        w = {x[0]: float(x[1:]) for x in words}
        assert other not in w, line
        to = list(at)
        if along in w:
            to[axial] = w[along] * k
        if "A" in w:
            to[turning] = -w["A"] * math.pi * D / 360
        if "Z" in w:
            to[2] = w["Z"] * k
        if mode == "G0":
            assert "F" not in w
            if along in w or "A" in w:
                assert abs(at[2] - SAFE) < 1e-6, f"{along}/A motion below clearance: {line}"
        else:
            assert g93, f"cut outside inverse time: {line}"
            planar = math.hypot(to[0] - at[0], to[1] - at[1])
            length = math.hypot(planar, to[2] - at[2])
            feed = PLUNGE if planar == 0 else FEED
            assert abs(w["F"] * length - feed) <= feed * 1e-5, (line, w["F"] * length, feed)
        at = to
        out.append((mode, to))
    assert not g93, "program ends in inverse time"
    return out


def a_span(code):
    angles = [float(a) for line in code.splitlines() if line.startswith(("G0 ", "G1 ")) for a in re.findall(r" A(-?[\d.]+)", line)]
    return round(max(angles), 3), round(min(angles), 3)


def without_title(code):
    return code.split("\n", 1)[1]


def between(code):
    """The lines from the last cut before `Second` through its first index. `First`'s two passes
    both start where it starts; `Second`'s first pass is the first index anywhere else."""
    lines = code.splitlines()
    index = [i for i, l in enumerate(lines) if l.startswith("G0 X")]
    second = next(i for i in index if lines[i] != lines[index[0]])
    last = max(i for i, l in enumerate(lines[:second]) if l.startswith("G1 "))
    return lines[last + 1:second + 1]


def check(unit):
    inch = unit == "inch"
    sfx = "-inch" if inch else ""
    safe = f"G0 Z{SAFE / (25.4 if inch else 1):.8f}"
    code_unit = "G20" if inch else "G21"
    results = {}

    # One file per toolpath: each the same as its single-toolpath design apart from the title.
    ok([export(f"single-first{sfx}.zip")], f"first{sfx}.sc")
    ok([export(f"single-second{sfx}.zip")], f"second{sfx}.sc")
    ((_, only_first),) = files(f"single-first{sfx}.zip").items()
    ((_, only_second),) = files(f"single-second{sfx}.zip").items()
    ok([export(f"per{sfx}.zip", files="toolpath")], f"two{sfx}.sc")
    per = files(f"per{sfx}.zip")
    assert sorted(per) == ["1 First.nc", "2 Second.nc"], sorted(per)
    assert without_title(per["1 First.nc"]) == without_title(only_first)
    assert without_title(per["2 Second.nc"]) == without_title(only_second)
    assert a_span(per["1 First.nc"]) == (-22.557, -90.230), a_span(per["1 First.nc"])
    assert a_span(per["2 Second.nc"]) == (-135.344, -203.017), a_span(per["2 Second.nc"])
    for code in per.values():
        assert code.splitlines()[2].startswith(code_unit) and code.endswith(f"{safe}\nM05\nG94\nM30\n")
        motion(code, inch)
    results["per"] = per

    # Toolpaths: First exports only First, as the single-toolpath design does.
    ok([export(f"filter{sfx}.zip", toolpaths="First")], f"two{sfx}.sc")
    assert files(f"filter{sfx}.zip") == {"First.nc": only_first}

    # Whole job, one tool: no stop, one retract and one index between the toolpaths.
    ok([export(f"job{sfx}.zip", files="job")], f"two{sfx}.sc")
    ((name, job),) = files(f"job{sfx}.zip").items()
    gap = between(job)
    assert gap[0] == safe and len(gap) == 2, gap
    assert job.count("G93") == 1 and "\nM0\n" not in job and job.count("M3 S") == 1
    assert job.endswith(f"{safe}\nM05\nG94\nM30\n") and job.count("M05\n") == 2
    motion(job, inch)
    results["job"] = {name: job}

    # Whole job with Second on a 6 mm end mill: a manual change at clearance.
    ok([export(f"job6{sfx}.zip", files="job")], f"two6{sfx}.sc")
    ((name, job6),) = files(f"job6{sfx}.zip").items()
    gap = between(job6)
    assert gap[:3] == [safe, "M05", "G94"], gap
    assert gap[3].startswith("( ==== change to the ") and "re-zero Z on the stock top" in gap[3], gap
    assert gap[4].startswith("MSG Load ") and len(gap[4][4:]) <= 34, gap
    assert gap[5:11] == ["M0", safe, "M3 S18000", "G4 P2500", "G93", safe], gap
    assert len(gap) == 12 and job6.count("G93") == 2
    motion(job6, inch)
    results["job6"] = {name: job6}

    # A file per tool with two tools: two files, each a whole wrapped program.
    ok([export(f"tool6{sfx}.zip", files="tool")], f"two6{sfx}.sc")
    tool6 = files(f"tool6{sfx}.zip")
    assert len(tool6) == 2 and all("\nM0\n" not in c and c.count("G93") == 1 for c in tool6.values()), sorted(tool6)
    results["tool6"] = tool6

    # Save, reopen and export gives identical files.
    ok([export(f"again{sfx}.zip", files="toolpath")], f"two{sfx}.sc")
    assert files(f"again{sfx}.zip") == per
    return results


mm = check("mm")
inch = check("inch")
for key in mm:
    for (name, a), (other, b) in zip(sorted(mm[key].items()), sorted(inch[key].items()), strict=True):
        assert name == other or key != "per", (name, other)  # whole-job files take the design name
        assert len(motion(a, False)) == len(motion(b, True))
        for (m1, p), (m2, q) in zip(motion(a, False), motion(b, True), strict=True):
            assert m1 == m2 and all(abs(u - v) < 1e-5 or (math.isnan(u) and math.isnan(v)) for u, v in zip(p, q)), (p, q)
print("Several wrapped toolpaths: per toolpath, per tool and whole job pass in mm and inches.")

# Reordering in the Toolpaths list reorders the output.
ok([step("carvepath.toolpaths-manage", action="move", name="Second", position=1)], "two.sc", "reordered.sc")
ok([export("reordered.zip", files="toolpath")], "reordered.sc")
re_per = files("reordered.zip")
assert sorted(re_per) == ["1 Second.nc", "2 First.nc"], sorted(re_per)
assert without_title(re_per["1 Second.nc"]) == without_title(mm["per"]["2 Second.nc"])
ok([export("reordered-job.zip", files="job")], "reordered.sc")
((_, job),) = files("reordered-job.zip").items()
assert job.index(" A-135.344") < job.index(" A-22.557")
print("Reordering the Toolpaths list reorders the files and the whole-job program.")

# An unsupported kind anywhere in a wrapped design refuses every export before a file.
ok(rect("C", (90, 100, 110, 120)) + [step("carvepath.quick-engrave", profiles=[{"type": "profile", "sketch": "C", "index": 0}],
                                         name="Engrave", tool="none", tool_diameter=3, depth=0.5)], "two.sc", "engrave.sc")
for options in ({}, {"toolpaths": "First"}):
    result = run([export("engrave.zip", **options)], "engrave.sc")
    assert result.returncode and "only Profiles and Pockets" in result.stdout + result.stderr, result
    assert not (scratch / "engrave.zip").exists()
print("A wrapped design with a Quick Engrave refuses export, even of one Profile, without a file.")

# A cylinder along Y: a Pocket on a 6 mm end mill, then a Profile on the 3.175 mm one, with the
# spindle start paused for the operator. Developed X turns A; Y is the axial word.
pocket_y = step(
    "carvepath.pocket", profiles=[{"type": "profile", "sketch": "PY", "index": 0}], name="Pocket Y", tool="none",
    tool_diameter=6, depth=2.4, pass_depth=1.2, stepover=0.4, feed=FEED, plunge_feed=PLUNGE, rpm=18000, style="offset",
    ramp_angle_deg=0,
)
setup_y = [
    step("carvepath.job-setup", units="mm", width="159.593", height="152.4", thickness="25.4", z_zero="surface", xy_datum="lower_left"),
    step("carvepath.material-setup", post="masso", tool_change="pause", safe_z=SAFE, plunge_gap=2, output_units="mm",
         spindle_start="pause", return_home=False, wrap_diameter=D, wrap_axis="y"),
]
ok(rect("PY", (10, 20, 50, 60)) + rect("RY", (70, 80, 110, 120)) + setup_y + [pocket_y, profile("Profile Y", "RY")], save="ypair.sc")
ok([step("carvepath.material-setup", output_units="inch")], "ypair.sc", "ypair-inch.sc")
ok(rect("RY", (70, 80, 110, 120)) + setup_y + [profile("Profile Y", "RY")], save="yprofile.sc")
ok([step("carvepath.material-setup", output_units="inch")], "yprofile.sc", "yprofile-inch.sc")
for design in ("yprofile", "yprofile-inch"):
    ok([export(f"single-{design}.zip")], f"{design}.sc")
ypair = {}
for unit, design in (("mm", "ypair.sc"), ("inch", "ypair-inch.sc")):
    in_inch = unit == "inch"
    safe = f"G0 Z{SAFE / (25.4 if in_inch else 1):.8f}"
    ok([export(f"ypair-{unit}.zip", files="job")], design)
    ((_, code),) = files(f"ypair-{unit}.zip").items()
    lines = code.splitlines()
    assert "( Y cylinder diameter 50.8 mm" in code and not any("X" in l for l in lines if not l.startswith("(")), "X word along Y"
    prompt = next(i for i, l in enumerate(lines) if "change to the" in l)
    assert lines[prompt - 3:prompt] == [safe, "M05", "G94"], lines[prompt - 3:prompt]
    assert lines[prompt + 1].startswith("MSG Load ") and len(lines[prompt + 1][4:]) <= 34
    assert lines[prompt + 2:prompt + 6] == ["M0", safe, "M3 S18000", "MSG Wait for spindle speed"], lines[prompt:prompt + 7]
    assert lines[prompt + 6:prompt + 9] == ["M0", "G93", safe], lines[prompt:prompt + 9]
    assert lines[prompt + 9].startswith("G0 Y") and " A" in lines[prompt + 9], lines[prompt + 9]
    assert code.count("G93") == 2 and code.endswith(f"{safe}\nM05\nG94\nM30\n")
    ypair[unit] = motion(code, in_inch, along="Y")
    # One file per toolpath: each restarts as a single wrapped toolpath does.
    ok([export(f"ypair-per-{unit}.zip")], design)
    per = files(f"ypair-per-{unit}.zip")
    assert sorted(per) == ["1 Pocket Y.nc", "2 Profile Y.nc"] and all("change to the" not in c for c in per.values()), sorted(per)
for (m1, p), (m2, q) in zip(ypair["mm"], ypair["inch"], strict=True):
    assert m1 == m2 and all(abs(u - v) < 1e-5 or (math.isnan(u) and math.isnan(v)) for u, v in zip(p, q)), (p, q)
# The same paused spindle restart on the cylinder along X.
for unit, design in (("mm", "two6.sc"), ("inch", "two6-inch.sc")):
    ok([step("carvepath.material-setup", spindle_start="pause"), export(f"x-pause-{unit}.zip", files="job")], design)
    ((_, code),) = files(f"x-pause-{unit}.zip").items()
    lines = code.splitlines()
    prompt = next(i for i, l in enumerate(lines) if "change to the" in l)
    assert lines[prompt - 2:prompt] == ["M05", "G94"] and lines[prompt + 1].startswith("MSG Load "), lines[prompt - 3:prompt + 7]
    safe = f"G0 Z{SAFE / (25.4 if unit == 'inch' else 1):.8f}"
    assert lines[prompt + 2:prompt + 6] == ["M0", safe, "M3 S18000", "MSG Wait for spindle speed"], lines[prompt:prompt + 7]
    assert lines[prompt + 6:prompt + 9] == ["M0", "G93", safe], lines[prompt:prompt + 9]
    assert lines[prompt + 9].startswith("G0 X")
    motion(code, unit == "inch")
print("Cylinders along Y and X: tools change at clearance with a paused spindle restart in mm and inches.")

if args.keep:
    args.keep.mkdir(parents=True, exist_ok=True)
    for unit, results in (("mm", mm), ("inch", inch)):
        for key, programs in results.items():
            for name, code in programs.items():
                (args.keep / f"{unit} {key} {name}").write_text(code)

if args.base_exporter:
    singles = {design: files(f"single-{design}.zip") for design in ("first", "second")}
    singles |= {f"{d}-inch": files(f"single-{d}-inch.zip") for d in ("first", "second")}
    singles |= {d: files(f"single-{d}.zip") for d in ("yprofile", "yprofile-inch")}
    planar = {}
    for design in ("two", "two6"):
        for suffix in ("", "-inch"):
            saved = f"flat-{design}{suffix}.sc"
            ok([step("carvepath.material-setup", wrap_diameter=0)], f"{design}{suffix}.sc", saved)
            for grouping in ("toolpath", "tool", "job"):
                key = (saved, grouping)
                archive = f"planar-{design}{suffix}-{grouping}.zip"
                ok([export(archive, files=grouping)], saved)
                planar[key] = files(archive)
    install("carvepath-exporter", args.base_exporter)
    for design, expected in singles.items():
        ok([export(f"base-{design}.zip")], f"{design}.sc")
        assert files(f"base-{design}.zip") == expected, design
    for (saved, grouping), expected in planar.items():
        archive = f"base-{saved}-{grouping}.zip"
        ok([export(archive, files=grouping)], saved)
        assert files(archive) == expected, (saved, grouping)
    install("carvepath-exporter", workspace / "dist/carvepath-exporter.zip")
    print("Single-toolpath wrapped programs (X and Y) are byte-identical to the base exporter in mm and inches.")
    print(f"{len(planar)} planar file bundles are byte-identical to the base exporter across tool sets, units and grouping modes.")

if args.old_exporter:
    install("carvepath-exporter", args.old_exporter)
    for design in ("two.sc", "two6.sc", "reordered.sc", "two-inch.sc"):
        for options in ({}, {"toolpaths": "First"}):
            result = run([export("old.zip", **options)], design)
            assert result.returncode and "only one Profile" in result.stdout + result.stderr, result
            assert not (scratch / "old.zip").exists()
    # It still exports a single-toolpath design: the install works.
    ok([export("old-single.zip")], "first.sc")
    install("carvepath-exporter", workspace / "dist/carvepath-exporter.zip")
    print(f"The older exporter ({args.old_exporter.name}) refuses every multi-toolpath wrapped design without output.")

if args.base_plugin:
    # The exact-main plugin stores multi-path designs but its exporter cannot post them. Reopen
    # those real saves in the candidate before testing both absent and complete tool IDs.
    install("carvepath", args.base_plugin)

    def old_setup(axis):
        y = axis == "y"
        return [
            step("carvepath.job-setup", units="mm", width="159.593" if y else "152.4", height="152.4" if y else "159.593",
                 thickness="25.4", z_zero="surface", xy_datum="lower_left"),
            step("carvepath.material-setup", post="masso", tool_change="pause", safe_z=SAFE, plunge_gap=2,
                 output_units="mm", spindle_start="wait", spindle_delay_s=2.5, return_home=False,
                 wrap_diameter=D, wrap_axis=axis),
        ]

    for axis in ("x", "y"):
        ok(rect(f"Old A {axis}", FIRST) + rect(f"Old B {axis}", SECOND) + old_setup(axis)
           + [profile("First", f"Old A {axis}"), profile("Second", f"Old B {axis}", 6.0)], save=f"legacy-{axis}.sc")
    ok(rect("Same A", FIRST) + rect("Same B", SECOND) + old_setup("x")
       + [profile("First", "Same A"), profile("Second", "Same B")], save="legacy-same.sc")
    ok(rect("Collision A", FIRST) + rect("Collision B", SECOND) + old_setup("x")
       + [profile("A/B", "Collision A"), profile("A-B", "Collision B", 6.0)], save="legacy-collision.sc")
    install("carvepath", workspace / "dist/carvepath.zip")

    def saved_job(design):
        report = json.loads(ok([step("document.inspect", timeline=False, bodies=False)], design).stdout)
        return report[0]["metadata"]["org.carvepath.job"]

    def edited_job(design, saved, edit):
        job = json.loads(json.dumps(saved_job(design)))
        edit(job)
        ok([step("document.metadata.set", values={"org.carvepath.job": job})], design, saved)
        assert saved_job(saved) == job, "the edited legacy list survives save/reopen"

    def mark(job, axis, first_id, second_id, first_label, second_label, speed=12000):
        a, b = job["toolpaths"][f"rotary_{axis}"]
        for defn, number, label in ((a, first_id, first_label), (b, second_id, second_label)):
            tool = defn["tool"]
            tool.pop("number", None)
            if number is not None:
                tool["number"] = number
            tool["library_name"] = label
            tool["rpm"] = speed

    def no_file(design, reason):
        for grouping in ("toolpath", "tool", "job"):
            for selected in (None, "First"):
                options = {"files": grouping}
                if selected:
                    options["toolpaths"] = selected
                archive = "identity-refused.zip"
                result = run([export(archive, **options)], design)
                assert result.returncode and reason in result.stdout + result.stderr, (design, options, result.stdout, result.stderr)
                assert not (scratch / archive).exists(), (design, options)

    edited_job("legacy-x.sc", "duplicate-numbered.sc",
               lambda job: mark(job, "x", 1, 2, "Shared cutter label", "Shared cutter label"))
    no_file("duplicate-numbered.sc", "ambiguous")
    for axis in ("x", "y"):
        saved = f"display-collision-{axis}.sc"
        edited_job(f"legacy-{axis}.sc", saved,
                   lambda job, a=axis: mark(job, a, 1, 2, "A(B)", "AB"))
        for unit in ("mm", "inch"):
            source = saved
            if unit == "inch":
                source = f"display-collision-{axis}-inch.sc"
                ok([step("carvepath.material-setup", output_units="inch")], saved, source)
            for grouping in ("toolpath", "tool", "job"):
                for selected in (None, "First", "Second"):
                    options = {"files": grouping}
                    if selected:
                        options["toolpaths"] = selected
                    archive = f"display-refused-{axis}-{unit}-{grouping}-{selected or 'all'}.zip"
                    result = run([export(archive, **options)], source)
                    error = result.stdout + result.stderr
                    assert result.returncode and not (scratch / archive).exists(), (source, options, error)
                    assert "ambiguous startup load labels" in error and "A(B)" in error and "'AB' and 'AB'" in error, error
                    assert "distinct names" in error and "tool numbers" not in error, error
    print("Real reopened A(B)/AB cutters refuse all 36 X/Y, mm/in, split and selection exports without ZIP.")
    edited_job("legacy-x.sc", "reused-number.sc",
               lambda job: mark(job, "x", 7, 7, "First cutter", "Second cutter"))
    no_file("reused-number.sc", "T7 has conflicting cutter geometry")
    edited_job("legacy-x.sc", "duplicate-unnumbered.sc",
               lambda job: mark(job, "x", None, None, "Shared cutter label", "Shared cutter label"))
    no_file("duplicate-unnumbered.sc", "ambiguous")
    edited_job("legacy-x.sc", "mixed-identifier.sc",
               lambda job: mark(job, "x", 1, None, "Shared cutter label", "Shared cutter label"))
    no_file("mixed-identifier.sc", "ambiguous")
    print("Real legacy/reopened ambiguous or reused cutter IDs refuse all splits and selected First without ZIP.")

    for axis in ("x", "y"):
        edited_job(f"legacy-{axis}.sc", f"numbered-{axis}.sc",
                   lambda job, a=axis: mark(job, a, 1, 2, "First cutter", "Second cutter"))
        for unit in ("mm", "inch"):
            source = f"numbered-{axis}.sc"
            if unit == "inch":
                source = f"numbered-{axis}-inch.sc"
                ok([step("carvepath.material-setup", output_units="inch")], f"numbered-{axis}.sc", source)
            safe = f"G0 Z{SAFE / (25.4 if unit == 'inch' else 1):.8f}"
            for grouping, count in (("toolpath", 2), ("tool", 2), ("job", 1)):
                archive = f"numbered-{axis}-{unit}-{grouping}.zip"
                ok([export(archive, files=grouping)], source)
                written = files(archive)
                assert len(written) == count, (axis, unit, grouping, written.keys())
                if grouping == "job":
                    ((_, code),) = written.items()
                    assert f"MSG Load T2; Z0 stock top\nM0\n{safe}\nM3 S12000" in code, code
                    assert code.count("M3 S12000") == 2 and code.count("G93") == 2
                    motion(code, unit == "inch", along=axis.upper())
                else:
                    assert all("MSG Load T2" not in code for code in written.values())
            for selected in ("First", "Second"):
                archive = f"selected-{axis}-{unit}-{selected}.zip"
                ok([export(archive, files="tool", toolpaths=selected)], source)
                ((filename, code),) = files(archive).items()
                assert selected in filename and code.count("M3 S12000") == 1 and "MSG Load T2" not in code
    print("Numbered distinct cutters from real saved designs split and prompt on X/Y in mm/in; selected paths export alone.")

    ok([export("legacy-same-job.zip", files="job")], "legacy-same.sc")
    ((_, code),) = files("legacy-same-job.zip").items()
    assert code.count("M3 S18000") == 1 and "MSG Load" not in code
    ok([export("legacy-same-tool.zip", files="tool")], "legacy-same.sc")
    assert len(files("legacy-same-tool.zip")) == 1
    edited_job("legacy-same.sc", "renamed-same-id.sc",
               lambda job: mark(job, "x", 9, 9, "First library label", "Renamed library label", 18000))
    ok([export("renamed-same-id.zip", files="tool")], "renamed-same-id.sc")
    assert len(files("renamed-same-id.zip")) == 1
    print("Missing IDs on a real legacy save and one reused consistent ID keep true same-cutter continuation.")

    edited_job("legacy-collision.sc", "collision-numbered.sc",
               lambda job: mark(job, "x", 1, 2, "First cutter", "Second cutter"))
    ok([export("collision.zip", files="tool", numbered=False)], "collision-numbered.sc")
    assert sorted(files("collision.zip")) == ["A-B (2).nc", "A-B.nc"]
    print("Per-tool unnumbered filenames resolve sanitized-name collisions without merging cutters.")
