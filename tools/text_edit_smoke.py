"""A sign whose words are edited after its toolpaths were made: run after tools/package.sh with
solidcraft-cli on PATH.

Offline, synthetic design only (no machine). 300 x 200 x 18 mm job, lower-left datum, Z zero on the
surface, the Masso post and the starter Tool Database. Sketch "Text" holds the text "SHOP" at
(40, 80), capital height 40, in the built-in font: six closed profiles. A V-carve (T9, 3 mm deep),
a Profile and a Pocket (T1, 1/8 in end mill) each pick all six. Saved, reopened and the words edited to WORKSHOP,
SHED and IT in turn, it checks from the exported files themselves:

* Redraw changed redraws each toolpath with nothing failed, and its export cuts every letter of
  the new word: the X extent of the cut is a fresh toolpath's of all the new profiles within
  0.05 mm, and the file is that fresh toolpath's but for the title lines;
* exporting without Redraw gives the same program as after it;
* the redrawn design saved and reopened exports the same bytes;
* a V-carve of only S and H is refused on Redraw and export, naming it, and no file is written;
  Edit still reaches its form (stale picks cleared), so they can be picked again.

With --old-dist DIR (the packages built from main before this change), also checks that a design
saved by main exports the same bytes with both builds, and that the older exporter refuses a
design saved in the new form (every letter, or some of them) without writing a file. Signs saved
by main and then edited (every letter, or S and H) are refused by name on export and on Redraw
with no file written, and Edit reopens them to pick again. An inlay pocket replaced by this build
next to a plug saved by main is still checked against that plug. Text picks saved without a
fingerprint (as before 0.2.4) are refused, unchanged or edited, until picked again.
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
parser.add_argument("--old-dist", type=pathlib.Path, help="dist/ built from main before this change")
parser.add_argument("--keep", type=pathlib.Path, help="copy the exported files here")
args = parser.parse_args()

workspace = pathlib.Path(__file__).resolve().parents[1]
tmp = tempfile.TemporaryDirectory()
scratch = pathlib.Path(tmp.name)
for folder in ("images", "library", "out"):
    (scratch / folder).mkdir()
os.environ.update(HOME=str(scratch), XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"))


class Profile:
    """An installed pair of packages in a plugins folder of its own."""

    def __init__(self, name, dist):
        self.plugins = scratch / f"plugins-{name}"
        self.plugins.mkdir()
        self.base = ["solidcraft-cli", "--plugins-dir", str(self.plugins), "--keep-plugin-approvals"]
        self.approvals = {}
        for plugin in ("carvepath", "carvepath-exporter"):
            archive = (dist / f"{plugin}.zip").resolve()
            review = self.command("plugin.install", {"path": str(archive), "dry_run": True})
            self.approvals[plugin] = review["approval"]
            params = {"path": str(archive), "approval": review["approval"], "archive": review["archive"], "replace": True}
            if plugin == "carvepath":
                params["approve"] = {"folders": [
                    {"name": "images", "path": str(scratch / "images"), "read": True, "write": False},
                    {"name": "library", "path": str(scratch / "library"), "read": True, "write": True},
                ]}
            assert self.command("plugin.install", params)["installed"]

    def command(self, name, params):
        return json.loads(subprocess.check_output(self.base + ["exec", name, json.dumps(params)], text=True))

    def step(self, command_name, **params):
        if command_name.startswith("carvepath."):
            plugin, entry = command_name.split(".")
            return {"command": "plugin.run", "params": {
                "path": str(self.plugins / plugin), "entry": entry, "approval": self.approvals[plugin], "params": params}}
        return {"command": command_name, "params": params}

    def run(self, commands, src=None, save=None):
        recipe = scratch / "recipe.json"
        recipe.write_text(json.dumps({"commands": [self.step(c, **p) for c, p in commands]}))
        cmd = self.base + ["run", str(recipe), "--results"]
        if src:
            cmd += ["--in", str(scratch / src)]
        if save:
            cmd += ["--save", str(scratch / save)]
        return subprocess.run(cmd, capture_output=True, text=True)


def ok(result):
    assert result.returncode == 0, result.stdout[-2000:] + result.stderr[-2000:]
    # A plugin's reply comes as {"result": ...}; a host command's as it is.
    return [r["result"] if isinstance(r, dict) and "result" in r else r for r in json.loads(result.stdout)]


def failed(result):
    assert result.returncode != 0, result.stdout[-1000:]
    return result.stdout + result.stderr


def export(name, **options):
    path = scratch / "out" / name
    if path.exists():
        path.unlink()
    return ("file.export", dict(path=str(path), format="carvepath-exporter.gcode", options=dict(files="job", **options), overwrite=True))


def program(name):
    """The one G-code file of an export, or None when none was written."""
    path = scratch / "out" / name
    if not path.exists():
        return None
    with zipfile.ZipFile(path) as z:
        names = z.namelist()
        assert len(names) == 1, names
        text = z.read(names[0]).decode()
    if args.keep:
        args.keep.mkdir(parents=True, exist_ok=True)
        (args.keep / name.replace(".zip", ".nc")).write_text(text)
    return text


def cut_x(code):
    """The X extent of the feed moves below the surface."""
    pos = [0.0, 0.0, 5.0]
    xs = []
    for raw in code.splitlines():
        line = re.sub(r"\(.*?\)", "", raw).strip()
        g = re.match(r"G([0-3])\b", line)
        if not g:
            continue
        w = {a: float(v) for a, v in re.findall(r"([XYZ])(-?\d*\.?\d+)", line)}
        pos = [w.get("X", pos[0]), w.get("Y", pos[1]), w.get("Z", pos[2])]
        if g.group(1) != "0" and pos[2] < 0:
            xs.append(pos[0])
    return min(xs), max(xs)


def body(code, *names):
    """The program with its title lines (comments naming the toolpath or design) left out."""
    return [l for l in design(code).splitlines() if not (l.startswith("(") and any(n in l for n in names))]


def design(code):
    return re.sub(r"^\( Carvepath: .* \)$", "( Carvepath: design )", code, count=1, flags=re.M)


def profiles(sketch_result):
    return sketch_result["profiles"]


new = Profile("new", workspace / "dist")
P = lambda n: [dict(type="profile", sketch="Text", index=i) for i in range(n)]
class Setup(list):
    """The fixture's setup steps; the starter Tool Database is made once, then opened."""

    def __add__(self, more):
        made = any(p.name.startswith("smoke") for p in (scratch / "library").iterdir())
        return [("carvepath.tool-library", dict(action="open" if made else "new", name="smoke"))] + list(self) + more


SETUP = Setup([
    ("carvepath.job-setup", dict(units="mm", width="300", height="200", thickness="18", z_zero="surface", xy_datum="lower_left")),
    ("carvepath.material-setup", dict(post="masso", tool_change="m6", safe_z=5, plunge_gap=2, output_units="mm",
                                      spindle_start="wait", spindle_delay_s=2.5, return_home=True)),
    ("sketch.create", dict(plane="XY", name="Text")),
    ("sketch.text", dict(text="SHOP", at=[40, 80], height=40)),
    ("sketch.finish", {}),
])
KINDS = {
    "vcarve": ("carvepath.v-carve", dict(tool="T9", max_depth=3)),
    "profile": ("carvepath.profile", dict(tool="T1", depth=1, side="outside")),
    "pocket": ("carvepath.pocket", dict(tool="T1", depth=1)),
}
WORDS = {"WORKSHOP": 12, "SHED": 5, "IT": 2}


def make(kind, name, picks):
    entry, params = KINDS[kind]
    return (entry, dict(profiles=picks, name=name, **params))


def edit(words):
    return [("sketch.edit", dict(sketch="Text")), ("sketch.edit_text", dict(link="j1", text=words)), ("sketch.finish", {})]


def check(profile, kind):
    base = f"{kind}.sc"
    res = ok(profile.run(SETUP + [make(kind, "Letters", P(6)), ("sketch.inspect", dict(sketch="Text")), export(f"{kind}-SHOP.zip")], save=base))
    assert len(profiles(res[-2])) == 6, len(profiles(res[-2]))
    shop = program(f"{kind}-SHOP.zip")
    for words, count in WORDS.items():
        # Export without Redraw.
        res = ok(profile.run(edit(words) + [("sketch.inspect", dict(sketch="Text")), export(f"{kind}-{words}-as-is.zip")], src=base))
        assert len(profiles(res[-2])) == count, (words, len(profiles(res[-2])))
        as_is = program(f"{kind}-{words}-as-is.zip")
        # Redraw changed, then export; save that and export it again after reopening.
        res = ok(profile.run(edit(words) + [("carvepath.toolpaths", {}), ("carvepath.toolpath-redraw-changed", {}),
                                            export(f"{kind}-{words}.zip")], src=base, save=f"{kind}-{words}.sc"))
        redraw = res[-2]
        assert redraw["redrawn"] == ["Letters"] and not redraw["failed"], redraw
        redrawn = program(f"{kind}-{words}.zip")
        ok(profile.run([export(f"{kind}-{words}-reopened.zip")], src=f"{kind}-{words}.sc"))
        reopened = program(f"{kind}-{words}-reopened.zip")
        # A fresh toolpath of all the new word's profiles.
        ok(profile.run([make(kind, "Fresh", P(count)), export(f"{kind}-{words}-fresh.zip", toolpaths="Fresh")], src=f"{kind}-{words}.sc"))
        fresh = program(f"{kind}-{words}-fresh.zip")
        assert as_is == redrawn, f"{kind} {words}: export without Redraw differs from after it"
        # The header names the design, which is named after its file.
        assert design(reopened) == design(redrawn), f"{kind} {words}: reopened export differs"
        assert redrawn != shop
        a, b = cut_x(redrawn), cut_x(fresh)
        assert abs(a[0] - b[0]) <= 0.05 and abs(a[1] - b[1]) <= 0.05, (kind, words, a, b)
        assert body(redrawn, "Letters", "Fresh") == body(fresh, "Letters", "Fresh"), f"{kind} {words}: differs from a fresh toolpath"
        titles = len([l for l in design(redrawn).splitlines() if l not in design(fresh).splitlines()])
        print(f"{kind:8} {words:9} X {a[0]:.1f} to {a[1]:.1f} (fresh {b[0]:.1f} to {b[1]:.1f}); {titles} title lines differ from fresh")


for kind in KINDS:
    check(new, kind)

# Only S and H of SHOP: refused on Redraw and on export once the words change, no file written.
ok(new.run(SETUP + [make("vcarve", "S and H", P(2)), export("partial-SHOP.zip")], save="partial.sc"))
assert program("partial-SHOP.zip")
for words in WORDS:
    res = ok(new.run(edit(words) + [("carvepath.toolpaths", {}), ("carvepath.toolpath-redraw-changed", {})], src="partial.sc"))
    redraw = res[-1]
    assert not redraw["redrawn"] and [f["toolpath"] for f in redraw["failed"]] == ["S and H"], redraw
    out = failed(new.run(edit(words) + [export(f"partial-{words}.zip")], src="partial.sc"))
    assert "S and H" in out and "pick again" in out, out[-600:]
    assert program(f"partial-{words}.zip") is None
    print(f"partial  {words:9} refused: {redraw['failed'][0]['error'][:160]}")

# Edit still opens a refused toolpath's form, its stale picks cleared; picked again, it exports.
# (The CLI has no app to show a form in, so reaching the form is as far as a script can see.)
def edit_reaches_the_form(src, name):
    out = failed(new.run(edit("WORKSHOP") + [("carvepath.toolpaths", {}), ("carvepath.toolpath-edit", dict(row=name))], src=src))
    assert "interactive_required" in out and "requires the app form" in out and "pick them again" not in out, out[-600:]
    return [l for l in out.splitlines() if l.startswith("error")][0]


opened = edit_reaches_the_form("partial.sc", "S and H")
ok(new.run(edit("WORKSHOP") + [make("vcarve", "S and H", P(2)), export("partial-repicked.zip")], src="partial.sc"))
assert program("partial-repicked.zip")
print("partial  Edit gets past the refusal to the form:", opened[-90:])

if args.old_dist:
    old = Profile("old", args.old_dist)
    for kind in KINDS:
        # A design saved by main exports the same bytes with both builds, before any edit.
        ok(old.run(SETUP + [make(kind, "Letters", P(6)), export(f"main-{kind}.zip")], save=f"main-{kind}.sc"))
        ok(new.run([export(f"main-{kind}-new.zip")], src=f"main-{kind}.sc"))
        assert design(program(f"main-{kind}.zip")) == design(program(f"main-{kind}-new.zip")), f"{kind}: a design saved by main exports differently"
        # The older exporter refuses a design saved in the new form, edited or not.
        for src in (f"{kind}.sc", f"{kind}-WORKSHOP.sc"):
            out = failed(old.run([export(f"old-{src}.zip")], src=src))
            assert "can't be read" in out, out[-600:]
            assert program(f"old-{src}.zip") is None
    # A partial pick saved by main, unchanged, exports the same bytes with both builds; this
    # change only refuses it once the sketch changes if it was picked with this build.
    ok(old.run(SETUP + [make("vcarve", "S and H", P(2)), export("main-partial.zip")], save="main-partial.sc"))
    ok(new.run([export("main-partial-new.zip")], src="main-partial.sc"))
    assert design(program("main-partial.zip")) == design(program("main-partial-new.zip"))
    assert design(program("partial-SHOP.zip")) == design(program("main-partial.zip"))
    # Signs saved by main and then edited: their bare indices no longer say which letters to cut,
    # so export and Redraw refuse them by name and write nothing; Edit reopens them.
    for src, name in (("main-vcarve.sc", "Letters"), ("main-partial.sc", "S and H")):
        for words in WORDS:
            stem = f"legacy-{name.replace(' ', '')}-{words}"
            out = failed(new.run(edit(words) + [export(f"{stem}.zip")], src=src))
            assert name in out and "pick them again" in out, out[-600:]
            assert program(f"{stem}.zip") is None
            redraw = ok(new.run(edit(words) + [("carvepath.toolpaths", {}), ("carvepath.toolpath-redraw-changed", {})], src=src))[-1]
            assert not redraw["redrawn"] and [f["toolpath"] for f in redraw["failed"]] == [name], redraw
            out = failed(new.run(edit(words) + [("carvepath.toolpaths", {}), ("carvepath.toolpath-redraw-changed", {}),
                                                export(f"{stem}-redrawn.zip")], src=src))
            assert name in out and program(f"{stem}-redrawn.zip") is None, out[-600:]
        edit_reaches_the_form(src, name)
        print(f"main-saved {name!r} edited: refused on export and Redraw, Edit reaches its form:", redraw["failed"][0]["error"][:110])

    # Signs from before fingerprints were kept (simulated: main's saves without `sources`) can't
    # tell an edit, so their text picks are refused even unchanged, and once edited, until picked
    # again; Redraw changed lists them as failed.
    for src, name in (("main-vcarve.sc", "Letters"), ("main-partial.sc", "S and H")):
        old_job = new.run([("document.inspect", dict(timeline=False, bodies=False))], src=src)
        job = ok(old_job)[0]["metadata"]["org.carvepath.job"]
        job.pop("sources", None)
        unverified = f"unverified-{name.replace(' ', '')}.sc"
        ok(new.run([("document.metadata.set", dict(values={"org.carvepath.job": job}))], src=src, save=unverified))
        reread = ok(new.run([("document.inspect", dict(timeline=False, bodies=False))], src=unverified))[0]["metadata"]["org.carvepath.job"]
        assert "sources" not in reread and reread["toolpaths"][0]["profiles"] == job["toolpaths"][0]["profiles"], reread
        for words in [None, *WORDS]:
            steps = edit(words) if words else []
            stem = f"unverified-{name.replace(' ', '')}-{words or 'SHOP'}"
            out = failed(new.run(steps + [export(f"{stem}.zip")], src=unverified))
            assert name in out and "pick them again" in out, out[-600:]
            assert program(f"{stem}.zip") is None
            redraw = ok(new.run(steps + [("carvepath.toolpaths", {}), ("carvepath.toolpath-redraw-changed", {})], src=unverified))[-1]
            assert not redraw["redrawn"] and [f["toolpath"] for f in redraw["failed"]] == [name], redraw
            out = failed(new.run(steps + [("carvepath.toolpaths", {}), ("carvepath.toolpath-redraw-changed", {}),
                                          export(f"{stem}-redrawn.zip")], src=unverified))
            assert name in out and program(f"{stem}-redrawn.zip") is None, out[-600:]
        edit_reaches_the_form(unverified, name)
        print(f"unverified {name!r}: refused unchanged and edited, Redraw changed fails it:", redraw["failed"][0]["error"][:110])

    # An inlay pocket replaced by this build next to a plug saved by main still has to fit it.
    inlay = lambda name, part, depth: ("carvepath.v-carve-inlay", dict(
        profiles=P(1), name=name, part=part, tool="T9", clear_tool="T1", pocket_depth=depth, preview=False))
    letter = [s for s in SETUP if s[0] != "sketch.text"]
    letter.insert(len(letter) - 1, ("sketch.text", dict(text="I", at=[40, 80], height=20)))
    ok(old.run(Setup(letter) + [inlay("female", "female", 3), inlay("male", "male", 3), export("main-inlay.zip")], save="main-inlay.sc"))
    assert program("main-inlay.zip")
    out = failed(new.run([inlay("female", "female", 4), export("mixed-inlay.zip")], src="main-inlay.sc"))
    assert "no longer fit" in out and program("mixed-inlay.zip") is None, out[-600:]
    ok(new.run([inlay("female", "female", 3), export("mixed-inlay-fits.zip")], src="main-inlay.sc"))
    assert program("mixed-inlay-fits.zip")
    print("mixed inlay: a pocket replaced at 4 mm beside a main-saved 3 mm plug is refused; at 3 mm it exports")
    # The older exporter refuses a partial pick saved by this build, edited or not, rather than
    # cut other letters of the edited text.
    for words in ("SHOP", "WORKSHOP", "SHED"):
        steps = edit(words) if words != "SHOP" else []
        out = failed(old.run(steps + [export(f"old-partial-{words}.zip")], src="partial.sc"))
        assert "can't be read" in out and program(f"old-partial-{words}.zip") is None, out[-600:]
    old_msg = failed(old.run([export("old-vcarve.zip")], src="vcarve.sc"))
    print("main     designs export the same bytes; the older exporter refuses the new form:",
          [l for l in old_msg.splitlines() if "can't be read" in l][0][:200])

print("text edit smoke: ok")
