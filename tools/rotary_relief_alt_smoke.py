"""Build an alternate periodic radius grid through packaged SolidCraft Redraw Changed.

Usage: CLI=solidcraft-cli python3 tools/rotary_relief_alt_smoke.py HOSTDIR
HOSTDIR is the host directory produced by rotary_relief_smoke.py.
"""
import json
import math
import os
import pathlib
import subprocess
import sys
import zipfile

host = pathlib.Path(sys.argv[1]).resolve()
grid = json.loads((pathlib.Path(__file__).resolve().parents[1] / "tools/rotary_relief_grid.json").read_text())
for x in range(81):
    w = math.sin(math.pi * (x - 20) / 40) ** 2 if 20 <= x <= 60 else 0.0
    grid["radius_mm"][x] = [round(20 - 1.2 * w * (0.5 + 0.15 * math.cos(2 * math.radians(a)) + 0.1 * math.sin(3 * math.radians(a))), 9)
                            for a in range(361)]
(host / "images/grid.json").write_text(json.dumps(grid))
recipe = json.loads((host / "source-edit.json").read_text())
recipe["commands"][1]["params"]["path"] = str(host / "alt.zip")
(host / "alt.json").write_text(json.dumps(recipe))
env = os.environ.copy()
env["XDG_DATA_HOME"] = str(host / "data")
env["XDG_CONFIG_HOME"] = str(host / "config")
cli = os.environ.get("CLI", "solidcraft-cli")
cmd = [cli, "--plugins-dir", str(host / "plugins"), "--keep-plugin-approvals", "run", str(host / "alt.json"),
       "--in", str(host / "x.sc"), "--save", str(host / "alt.sc"), "--results"]
result = subprocess.run(cmd, capture_output=True, text=True, env=env)
assert result.returncode == 0, result.stdout + result.stderr
with zipfile.ZipFile(host / "alt.zip") as archive:
    (entry,) = archive.namelist()
    (host.parent / "alt-x-mm.nc").write_bytes(archive.read(entry))
print("Alternate-grid packaged SolidCraft NC generated through Redraw Changed")
