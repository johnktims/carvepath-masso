"""Compare 671 saved SolidCraft preview points to actual posted tip-calibrated NC.

Usage: python3 tools/rotary_relief_preview_check.py HOSTDIR OUTDIR
"""
import json
import math
import pathlib
import re
import sys
import zipfile

host = pathlib.Path(sys.argv[1])
out = pathlib.Path(sys.argv[2])
worst = 0.0
for axis in ("x", "y"):
    with zipfile.ZipFile(host / f"{axis}.sc") as archive:
        doc = json.loads(archive.read("document.json"))
    owner = doc["metadata"]["org.carvepath.preview_owners"]["sketches"]["flat:Relief 1"]
    sketch = next(f["sketch"] for f in doc["features"] if f["id"] == owner["id"] and f["name"] == owner["name"])
    wires = sketch["wires"]
    assert len(wires) == 660
    points = []
    for i in range(11):
        group = wires[i * 60:(i + 1) * 60]
        points.extend([group[0]["pts"][0]] + [wire["pts"][1] for wire in group])
    assert len(points) == 671
    for unit in ("mm", "inch"):
        scale = 25.4 if unit == "inch" else 1.0
        moves = {}
        axial = "X" if axis == "x" else "Y"
        x = a = None
        for line in (out / f"{axis}-{unit}.nc").read_text().splitlines():
            words = {key: float(value) for key, value in re.findall(r"([XYZAF])([-+]?\d+(?:\.\d+)?)", line)}
            if not line.startswith(("G0 ", "G1 ")): continue
            x = words.get(axial, x)
            a = words.get("A", a)
            if line.startswith("G1 ") and "Z" in words:
                moves[(round(x * scale, 6), round(-a))] = words["Z"] * scale
        for i, point in enumerate(points):
            ring, j = divmod(i, 61)
            along = 20 + ring * 4
            angle = 5 + j * 6
            center = moves[(along, angle)] + 1.5
            sin, cos = math.sin(math.radians(angle)), math.cos(math.radians(angle))
            expected = [along, center * sin, center * cos - 20] if axis == "x" else [center * sin, along, center * cos - 20]
            worst = max(worst, *(abs(a - b) for a, b in zip(point, expected)))
assert worst < 5e-7, worst
print(f"Saved SolidCraft preview versus reconstructed posted ball centres: 671 points × X/Y mm/in, worst_mm={worst:.9f}")
