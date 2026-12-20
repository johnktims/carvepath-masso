"""Force a preview-owner metadata write failure after drawing and verify old NC survives.

Usage: CLI=solidcraft-cli python3 tools/rotary_relief_failure_smoke.py HOSTDIR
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
source = host / "x.sc"
data = json.loads(zipfile.ZipFile(source).read("document.json"))
before_job = data["metadata"]["org.carvepath.job"]
before_owner = data["metadata"]["org.carvepath.preview_owners"]["sketches"]["flat:Relief 1"]
owners = data["metadata"]["org.carvepath.preview_owners"]
sketches = owners["sketches"]
size = lambda: len(json.dumps(owners, separators=(",", ":")))
i = 0
while size() < 65470:
    sketches[f"unused:{i:04d}"] = {"id": 100000 + i, "name": "unused"}
    i += 1
sketches["unused:padding"] = {"id": 999999, "name": ""}
remaining = 65530 - size()
assert remaining >= 0
sketches["unused:padding"]["name"] = "p" * remaining
assert size() == 65530
with zipfile.ZipFile(source) as src, zipfile.ZipFile(host / "owner-limit.sc", "w") as dst:
    for entry in src.infolist():
        payload = json.dumps(data).encode() if entry.filename == "document.json" else src.read(entry.filename)
        dst.writestr(entry, payload)

grid = json.loads((host / "images/grid.json").read_text())
# The main smoke leaves an invalid seam in the file; rebuild the valid altered source.
grid["radius_mm"][40][360] = grid["radius_mm"][40][0]
for x in range(20, 61):
    delta = 0.02 * math.sin(math.pi * (x - 20) / 40) ** 2
    grid["radius_mm"][x] = [round(r - delta, 9) for r in grid["radius_mm"][x]]
(host / "images/grid.json").write_text(json.dumps(grid))
recipe = json.loads((host / "source-edit.json").read_text())
recipe["commands"][1]["params"]["path"] = str(host / "owner-limit.zip")
(host / "owner-limit.json").write_text(json.dumps(recipe))
cli = os.environ.get("CLI", "solidcraft-cli")
env = os.environ.copy()
env["XDG_DATA_HOME"] = str(host / "data")
env["XDG_CONFIG_HOME"] = str(host / "config")
cmd = [cli, "--plugins-dir", str(host / "plugins"), "--keep-plugin-approvals", "run", str(host / "owner-limit.json"),
       "--in", str(host / "owner-limit.sc"), "--save", str(host / "owner-limit-result.sc"), "--results"]
result = subprocess.run(cmd, capture_output=True, text=True, env=env)
# SolidCraft aborts the whole plugin command on a refused metadata write, so it saves no
# intermediate design. Reopen the input to check its persisted source, owner and output.
assert result.returncode and "larger than 64 KiB" in result.stdout, result.stdout + result.stderr
assert not (host / "owner-limit-result.sc").exists() and not (host / "owner-limit.zip").exists()
recipe = {"commands": [{"command": "file.export", "params": {"path": str(host / "owner-limit-after.zip"), "format": "carvepath-exporter.gcode"}}]}
(host / "owner-limit-after.json").write_text(json.dumps(recipe))
cmd = [cli, "--plugins-dir", str(host / "plugins"), "--keep-plugin-approvals", "run", str(host / "owner-limit-after.json"),
       "--in", str(host / "owner-limit.sc"), "--save", str(host / "owner-limit-after.sc"), "--results"]
reopened = subprocess.run(cmd, capture_output=True, text=True, env=env)
assert reopened.returncode == 0, reopened.stdout + reopened.stderr
after = json.loads(zipfile.ZipFile(host / "owner-limit-after.sc").read("document.json"))
assert after["metadata"]["org.carvepath.job"] == before_job
assert after["metadata"]["org.carvepath.preview_owners"]["sketches"]["flat:Relief 1"] == before_owner
with zipfile.ZipFile(host / "owner-limit-after.zip") as current, zipfile.ZipFile(host / "x-mm.zip") as original:
    assert current.read(current.namelist()[0]) == original.read(original.namelist()[0])
print("Forced preview-owner write failure: no intermediate save/ZIP; reopened source, owned drawing and NC stayed paired")
