"""The Tool Database's Find, filters, pins and copies, through SolidCraft's plugin runs, and a copied
tool cut in a real Profile and exported. Run after tools/package.sh with solidcraft-cli on PATH.
Offline: no machine connection.

Checks:

- Find as before (`T5`, words in names) and the forgiving additions: an exact tool number (`T1` is
  not T10-T12), spacing and punctuation (`endmill`, `46202`), slips (`compresion`), sizes in mm or
  inches (`6.35mm`, `1/4"`); an empty result;
- the Type, Manufacturer, Diameter (sizes, ranges and bounds in either unit) and Pinned filters
  against a count worked out here from the database file;
- `T99` / `#99` with no tool 99 find and pick nothing, and `T5` picks and copies only the real T5,
  even with another tool's part number set to T5 and its name reading T99;
- Copy and Edit Tool: the copy keeps the original's geometry and every material's cutting data, takes
  the next tool number, and the original is unchanged; manufacturer, part number and pin are saved;
- a Profile cut with the copy (`T<n>`) and with the original exports the same program but for the
  tool number, and again byte for byte after save and reopen;
- a database of 140 tools: every Find and filter event, with the expected counts; one of 1500 tools,
  more than a design can keep a copy of, is refused with a message saying so.

Optional: `--base-plugin` and `--base-exporter` (built from the commit this work starts on) must
open the edited database and export the design byte for byte as this build does; and a design and
database the base build made export byte for byte the same with this build, the database untouched.
"""
import argparse
import json
import os
import pathlib
import shutil
import subprocess
import tempfile
import time
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("--base-plugin", type=pathlib.Path, help="Carvepath ZIP of the base commit")
parser.add_argument("--base-exporter", type=pathlib.Path, help="Exporter ZIP of the base commit")
parser.add_argument("--keep", type=pathlib.Path, help="Copy the exported programs and databases here")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library", "plugins", "base-plugins"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))


def cli(plugins):
    return ["solidcraft-cli", "--plugins-dir", str(scratch / plugins), "--keep-plugin-approvals"]


def command(plugins, name, params):
    return json.loads(subprocess.check_output(cli(plugins) + ["exec", name, json.dumps(params)], text=True))


approvals = {}


def install(plugins, plugin, path):
    archive = str(path.resolve())
    review = command(plugins, "plugin.install", {"path": archive, "dry_run": True})
    approvals[(plugins, plugin)] = review["approval"]
    params = {"path": archive, "approval": review["approval"], "archive": review["archive"], "replace": True}
    if plugin == "carvepath":
        params["approve"] = {"folders": [
            {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
            {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
        ]}
    assert command(plugins, "plugin.install", params)["installed"]


for plugin in ("carvepath", "carvepath-exporter"):
    install("plugins", plugin, workspace / f"dist/{plugin}.zip")
if args.base_plugin and args.base_exporter:
    install("base-plugins", "carvepath", args.base_plugin)
    install("base-plugins", "carvepath-exporter", args.base_exporter)

recipe = scratch / "recipe.json"


def step(entry, plugins="plugins", **params):
    return {"command": "plugin.run", "params": {
        "path": str(scratch / plugins / "carvepath"), "entry": entry, "approval": approvals[(plugins, "carvepath")], "params": params,
    }}


def run(commands, design=None, save=None, plugins="plugins"):
    recipe.write_text(json.dumps({"commands": commands}))
    cmd = cli(plugins) + ["run", str(recipe), "--results"]
    if design:
        cmd += ["--in", str(scratch / design)]
    if save:
        cmd += ["--save", str(scratch / save)]
    result = subprocess.run(cmd, capture_output=True, text=True)
    assert result.returncode == 0, result.stdout + result.stderr
    return [r.get("result", r) for r in json.loads(result.stdout)]


def event(kind, path, row=None, value=None):
    """What the panel sends for a click or an edit; SolidCraft checks the panel declares it."""
    it = {"panel": "tool-database", "event": kind, "path": path, "row": row, "value": value}
    out = step("tool-library", **it)
    out["params"]["ui_event"] = it
    return out


def panel(path, value, design="job.sc"):
    """A change in the Tool Database panel: what it shows, and the tool it is editing."""
    kind = "flag" if isinstance(value, bool) else "text"
    out = run([event("change", path, value={kind: value})], design, design)[0]
    return out


def pick(tool_id, design="job.sc"):
    return run([event("select", "/tools", row=f"{tool_id}#1")], design, design)[0]


def library(name="shop"):
    return json.loads((scratch / "library" / f"{name}.json").read_text())


def tools(lib):
    return [(g["name"], t) for g in lib["groups"] for t in g["tools"]]


def number(t):
    return next((n["number"] for n in t["numbers"] if n["machine"].lower() == "my router"), None)


# A job in inches, a rectangle to cut, and a new database from the starter set.
setup = [
    step("job-setup", units="in", width="12", height="8", thickness="0.75", z_zero="surface", xy_datum="lower_left"),
    step("material-setup", post="masso", tool_change="pause", safe_z=0.2, plunge_gap=0.08, output_units="inch",
         spindle_start="wait", spindle_delay_s=2.5, return_home=False),
    {"command": "sketch.create", "params": {"plane": "XY", "name": "A"}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [25, 25], "p1": [125, 100]}},
    {"command": "sketch.finish", "params": {}},
    step("tool-library", action="new", name="shop"),
]
assert run(setup, save="job.sc")[-1]["tools"] == 13
starter = library()
by_number = {number(t): t for _, t in tools(starter)}

# ---- Find: as before, and forgiving.
found = lambda q: panel("/find/text", q)["shown"]
assert panel("/find/text", "T5")["editing"] == by_number[5]["id"], "one match becomes the tool picked"
assert found("T1") == 1, "T1 is T1, not T10-T12"
assert found("t12") == 1 and found("#9") == 1
assert found("end mill") == 3 and found("endmill") == 3 and found("End-Mill") == 3
assert found("ball nose") == found("ballnose") == found("Ball-Nose") >= 3
assert found("6.35mm") == sum(abs(t["geometry"]["diameter"] - 6.35) < 0.013 for _, t in tools(starter))
assert found('1/4"') >= found("6.35mm") and found("1/4 in end mill") == 1
assert found("6mm") == 2 and found("6 mm drill") == 1
assert found("engarver") == 1, "a slip in a longer word"
assert found("zzzz") == 0, "an empty result"
assert found("") == 13

# ---- Copy the 1/4 in end mill (T2) and edit the copy.
pick(by_number[2]["id"])
next_number = max(by_number) + 1
copy_note = run([step("tool-copy")], "job.sc", "job.sc")[0]["note"]
assert f"(T{next_number})" in copy_note, copy_note
lib = library()
copy = next(t for _, t in tools(lib) if t["name"] == "1/4 in end mill copy")
run([step("tool-edit"), step("tool-settings", manufacturer="Amana Tool", part_number="46-202", pinned=True, notes="Compression spiral")],
    "job.sc", "job.sc")
lib = library()
original = next(t for _, t in tools(lib) if t["id"] == by_number[2]["id"])
copy = next(t for _, t in tools(lib) if t["id"] == copy["id"])
assert original == by_number[2], "the original is unchanged"
assert copy["geometry"] == original["geometry"] and copy["cutting"] == original["cutting"]
assert number(copy) == next_number and copy["manufacturer"] == "Amana Tool" and copy["part_number"] == "46-202"
assert "pinned" not in copy, "pins are kept per user, not in the database"
for _, t in tools(starter):
    assert t in [x for _, x in tools(lib)], f"{t['name']} changed"

assert panel("/find/text", "46202")["editing"] == copy["id"]
assert found("amana compresion") == 1 and found("46-202") == 1
found("")

# ---- Filters, against counts worked out from the file.
live = [t for g, t in tools(library()) if g != "Deleted tools"]


def expect(kind=None, lo=0.0, hi=1e9, maker=None, pinned=False):
    return sum(
        (kind is None or t["geometry"]["kind"] == kind)
        and lo - 0.013 <= t["geometry"]["diameter"] <= hi + 0.013
        and (maker is None or maker in t.get("manufacturer", "").lower())
        and (not pinned or t["id"] == copy["id"])
        for t in live
    )


assert panel("/filter/type", "V-bit")["shown"] == expect("v_bit") == 3
assert panel("/filter/diameter", '1/4"')["shown"] == 0, "V-bits are 1/2 in and 1/8 in"
assert panel("/filter/diameter", "3-13mm")["shown"] == expect("v_bit", 3, 13)
assert panel("/filter/type", "Any type")["shown"] == expect(None, 3, 13)
assert panel("/filter/diameter", "<1/4in")["shown"] == sum(t["geometry"]["diameter"] < 6.35 - 0.013 for t in live)
assert panel("/filter/diameter", "1/8 to 1/4 in")["shown"] == expect(None, 3.175, 6.35)
assert panel("/filter/diameter", "0.25")["shown"] == expect(None, 6.35, 6.35), "a plain number is in the job's inches"
assert panel("/filter/diameter", "1/4x")["shown"] == len(live), "a diameter that can't be read filters nothing"
panel("/filter/diameter", "")
assert panel("/filter/maker", "amana")["shown"] == expect(maker="amana") == 1
assert panel("/filter/maker", "whiteside")["shown"] == 0
panel("/filter/maker", "")
assert panel("/filter/pinned", True)["shown"] == 1
assert panel("/filter/pinned", False)["shown"] == len(live)

# ---- Pin from the panel: the picked tool.
pick(by_number[9]["id"])
panel("/picked/pinned", True)
assert panel("/filter/pinned", True)["shown"] == 2
pick(by_number[9]["id"])
panel("/picked/pinned", False)
assert panel("/filter/pinned", True)["shown"] == 1
panel("/filter/pinned", False)

# ---- Cut with the copy and with the original: the same program but for the tool number.


def profile(name, tool):
    return step("profile", profiles=[{"type": "profile", "sketch": "A", "index": 0}], name=name, tool=tool, side="outside",
                depth=0.25)


def export(name):
    path = scratch / name
    path.unlink(missing_ok=True)
    return {"command": "file.export", "params": {"path": str(path), "format": "carvepath-exporter.gcode", "options": {}, "overwrite": True}}


def programs(name):
    with zipfile.ZipFile(scratch / name) as archive:
        return {n: archive.read(n).decode() for n in archive.namelist()}


run([profile("Cut", f"T{next_number}"), export("copy.zip")], "job.sc", "copy.sc")
run([profile("Cut", "T2"), export("original.zip")], "job.sc", "original.sc")
with_copy, with_original = programs("copy.zip"), programs("original.zip")
assert len(with_copy) == 1 and len(with_original) == 1
code_copy, code_original = next(iter(with_copy.values())), next(iter(with_original.values()))
tag = f"( ==== tool {next_number}: 1/4 in end mill copy ==== )"
assert tag in code_copy and "( ==== tool 2: 1/4 in end mill ==== )" in code_original
assert code_copy.replace(f"tool {next_number}:", "tool 2:").replace("end mill copy", "end mill") == code_original, "the copy cuts as the original"
# The original's Softwood feed (the job's material: the database's first), in inches per minute.
softwood = next(c for c in original["cutting"] if c["material"] == "Softwood")
assert f"F{softwood['feed'] / 25.4:.1f}" in code_copy and f"S{softwood['rpm']:.0f}" in code_copy

# Reopened: the same bytes.
run([export("reopened.zip")], "copy.sc")
assert programs("reopened.zip") == with_copy

# ---- A tool number is only the machine's number: another tool whose part number or name reads T5
# or T99 is never found, picked or copied by it.
pick(copy["id"])
run([step("tool-edit"), step("tool-settings", part_number="T5", name="T99 decoy")], "job.sc", "job.sc")
found("")
pick(by_number[9]["id"])
assert panel("/find/text", "T99") == {"editing": by_number[9]["id"], "shown": 0}, "no tool 99: nothing found or picked"
assert panel("/find/text", "#99") == {"editing": by_number[9]["id"], "shown": 0}
assert panel("/find/text", "T5") == {"editing": by_number[5]["id"], "shown": 1}, "only the real T5"
assert panel("/find/text", "#5")["shown"] == 1
note = run([step("tool-copy")], "job.sc", "job.sc")[0]["note"]
assert note == f"copied to 1/4 in ball nose copy (T{next_number + 1})", note
real_copy = next(t for _, t in tools(library()) if t["name"] == "1/4 in ball nose copy")
assert real_copy["geometry"] == by_number[5]["geometry"] and real_copy["cutting"] == by_number[5]["cutting"]
found("")

# ---- The commit this work starts on reads the edited database and exports the same program.
if args.base_plugin and args.base_exporter:
    shutil.copy(scratch / "copy.sc", scratch / "base.sc")
    run([step("tool-library", plugins="base-plugins", action="open", name="shop"), export("base.zip")], "base.sc", plugins="base-plugins")
    assert programs("base.zip") == with_copy, "the base build exports the edited design differently"
    # A design and database made by the base build: this build opens and exports them unchanged.
    base_setup = [{**c, "params": {**c["params"], "path": str(scratch / "base-plugins" / "carvepath"),
                                    "approval": approvals[("base-plugins", "carvepath")]}} if c["command"] == "plugin.run" else c
                  for c in setup[:-1]] + [step("tool-library", plugins="base-plugins", action="new", name="old")]
    run(base_setup, save="old.sc", plugins="base-plugins")
    old_db = library("old")
    cut = profile("Cut", "T2")
    cut["params"].update(path=str(scratch / "base-plugins" / "carvepath"), approval=approvals[("base-plugins", "carvepath")])
    run([cut, export("old-base.zip")], "old.sc", "old.sc", plugins="base-plugins")
    run([step("tool-library", action="open", name="old"), export("old-new.zip")], "old.sc")
    assert programs("old-new.zip") == programs("old-base.zip"), "a design from the base build exports differently"
    assert library("old") == old_db, "opening a database from the base build rewrote it"

# ---- Large databases. A design keeps a copy of its whole database in its metadata, which SolidCraft
# caps at 64 KiB: about 140 tools with one material's cutting data, 60 with five. 1500 tools is
# refused with a message that says so, and the design keeps its database; 140 tools load.


def database(per_kind):
    makers = ["Amana Tool", "Whiteside", "Freud", "SpeTool", ""]
    kinds = [("end_mill", "End Mills"), ("ball_nose", "Ball Nose"), ("v_bit", "V-Bits"), ("drill", "Drills")]
    db = {"version": 1, "materials": ["MDF"], "machines": ["My router"], "groups": []}
    for k, (kind, group) in enumerate(kinds):
        g = {"name": group, "tools": []}
        for i in range(per_kind):
            n = k * per_kind + i + 1
            t = {
                "id": f"big-{n}", "name": f"Bit {n} {group.lower()}", "notes": "Two flute", "manufacturer": makers[n % 5],
                "part_number": f"{40 + n % 50}-{n:04d}",
                "geometry": {"kind": kind, "diameter": [3.175, 6.35, 6.0, 12.7, 3.0, 9.525][n % 6], "angle_deg": 90.0, "flutes": 2},
                "cutting": [{"material": "MDF", "machine": "My router", "pass_depth": 1.5, "stepover": 0.4, "rpm": 18000, "feed": 1000,
                             "plunge_feed": 300}],
                "numbers": [{"machine": "My router", "number": n}],
            }
            if not t["manufacturer"]:
                del t["manufacturer"]
            g["tools"].append(t)
        db["groups"].append(g)
    return db


(scratch / "library" / "huge.json").write_text(json.dumps(database(375)))
recipe.write_text(json.dumps({"commands": [step("tool-library", action="open", name="huge")]}))
refused = subprocess.run(cli("plugins") + ["run", str(recipe), "--in", str(scratch / "job.sc")], capture_output=True, text=True)
assert refused.returncode != 0 and "has 1500 tools" in refused.stdout + refused.stderr, refused.stdout + refused.stderr

big = database(35)
(scratch / "library" / "big.json").write_text(json.dumps(big))
assert run([step("tool-library", action="open", name="big")], "job.sc", "big.sc")[0]["tools"] == 140
all_big = [t for g in big["groups"] for t in g["tools"]]
timings = []


def big_event(path, value, want):
    start = time.monotonic()
    got = panel(path, value, "big.sc")["shown"]
    timings.append(time.monotonic() - start)
    assert got == want, (path, value, got, want)


big_event("/find/text", "T123", 1)
big_event("/find/text", "81-0091", 1)
big_event("/find/text", "810091", 1)
big_event("/find/text", "6.35mm", sum(t["geometry"]["diameter"] == 6.35 for t in all_big))
big_event("/find/text", "nothing like this", 0)
big_event("/find/text", "", 140)
big_event("/filter/type", "Drill", 35)
big_event("/filter/maker", "whitesid", sum(t["geometry"]["kind"] == "drill" and t.get("manufacturer") == "Whiteside" for t in all_big))
big_event("/filter/diameter", "1/4in-1/2in",
          sum(t["geometry"]["kind"] == "drill" and t.get("manufacturer") == "Whiteside" and 6.35 <= t["geometry"]["diameter"] <= 12.7 for t in all_big))
for path, value in (("/filter/type", "Any type"), ("/filter/maker", ""), ("/filter/diameter", "")):
    panel(path, value, "big.sc")
assert library("big") == big, "finding and filtering never write the database"

if args.keep:
    args.keep.mkdir(parents=True, exist_ok=True)
    for name in ("copy.zip", "original.zip"):
        shutil.copy(scratch / name, args.keep / name)
    shutil.copy(scratch / "library" / "shop.json", args.keep / "shop.json")

print(json.dumps({
    "find_and_filters": "ok", "copy": copy["name"], "copy_number": number(copy),
    "program_bytes": len(code_copy), "base_build_checked": bool(args.base_plugin and args.base_exporter),
    "big_database_events": len(timings), "slowest_event_s": round(max(timings), 2),
}))
