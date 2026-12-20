"""Independent full-band swept Ø3 ball check of posted NC.

Usage: python3 tools/rotary_relief_full_check.py x-mm.nc x-inch.nc y-mm.nc y-inch.nc
   or: python3 tools/rotary_relief_full_check.py alternate-x-mm.nc --alt
Checks at 0.25 mm axial and 0.5 degree angular resolution. Swept rings are sampled
at 0.25 degree, with linear Z interpolation between 1-degree NC endpoints.
"""
import math
import pathlib
import re
import sys


def target(x, angle, alternate=False):
    w = math.sin(math.pi * (x - 20) / 40) ** 2 if 20 <= x <= 60 else 0.0
    t = math.radians(angle)
    if alternate:
        return 20 - 1.2 * w * (0.5 + 0.15 * math.cos(2 * t) + 0.1 * math.sin(3 * t))
    return 20 - 1.2 * w * (0.5 + 0.25 * math.cos(t) + 0.15 * math.sin(2 * t))


def read(path, axis, unit, alternate=False):
    scale = 25.4 if unit == "inch" else 1.0
    lines = [s.strip() for s in pathlib.Path(path).read_text().splitlines() if s.strip()]
    assert any(("G20" if unit == "inch" else "G21") in s for s in lines)
    assert "G93" in lines and lines[-2:] == ["G94", "M30"]
    assert any(s.startswith("M3") for s in lines)
    position = {"X": None, "Y": None, "A": None, "Z": None}
    rings = []
    mode = None
    for line in lines:
        if line.startswith(("(", ";")): continue
        if line in ("G93", "G94"): mode = line; continue
        if not line.startswith(("G0 ", "G1 ")): continue
        words = {k: float(v) for k, v in re.findall(r"([XYZAF])([-+]?\d+(?:\.\d+)?)", line)}
        assert all(math.isfinite(v) for v in words.values())
        assert ("Y" if axis == "X" else "X") not in words
        before = position.copy()
        position.update({k: v for k, v in words.items() if k != "F"})
        if line.startswith("G0 "):
            assert "F" not in words
            if axis in words or "A" in words:
                assert before["Z"] is not None and before["Z"] * scale >= 25 - 1e-7
                assert position["Z"] * scale >= 25 - 1e-7
                rings.append([])
                assert abs(position["A"] + 5) < 1e-7
                assert abs(position[axis] * scale - (20 + (len(rings) - 1) * 0.5)) < 1e-6
            else:
                assert abs(position["Z"] * scale - 25) < 1e-7
        else:
            assert mode == "G93" and words.get("F", 0) > 0
            assert rings
            ring = rings[-1]
            angle = 5 + len(ring)
            assert abs(position["A"] + angle) < 1e-7 and -720 <= position["A"] <= 0
            assert abs(position[axis] * scale - (20 + (len(rings) - 1) * 0.5)) < 1e-6
            tip_z = position["Z"] * scale
            z = tip_z + 1.5  # MASSO calibrates the tool tip; the sphere is centred 1.5 mm above it.
            if ring:
                prev = ring[-1]
                travel = math.hypot(max(prev, z) * math.radians(1), z - prev)
                expected = 600 / travel
                assert axis in words and "A" in words
            else:
                expected = 200 / (25 - tip_z)
                assert axis not in words and "A" not in words
            assert abs(words["F"] / expected - 1) < 2e-4
            ring.append(z)
    assert len(rings) == 81 and all(len(r) == 361 for r in rings)
    assert target(40, -10, alternate) - target(40, 10, alternate) > 0.05
    return rings


def center(rings, ring, angle):
    # NC ring points are at 5, 6, ... 365. Interpolate swept cutter centre.
    a = angle if angle >= 5 else angle + 360
    k = max(0, min(359, math.floor(a - 5)))
    t = a - (5 + k)
    return rings[ring][k] * (1 - t) + rings[ring][k + 1] * t


def sweep(rings, alternate=False):
    worst_under = worst_residual = 0.0
    worst_at = None
    for ix in range(161):
        x = 20 + ix * 0.25
        lo = max(0, math.ceil((x - 1.5 - 20) / 0.5))
        hi = min(80, math.floor((x + 1.5 - 20) / 0.5))
        for ia in range(720):
            angle = ia * 0.5
            cut_radius = 20.2
            for ring in range(lo, hi + 1):
                dx = x - (20 + ring * 0.5)
                for da_i in range(-20, 21):
                    a = angle + da_i * 0.25
                    c = center(rings, ring, a)
                    da = math.radians(da_i * 0.25)
                    discr = 1.5**2 - dx**2 - (c * math.sin(da))**2
                    if discr >= 0:
                        cut_radius = min(cut_radius, c * math.cos(da) - math.sqrt(discr))
            desired = target(x, angle, alternate)
            # The declared pre-rough envelope is target +0.2, not a full blank.
            left = min(desired + 0.2, cut_radius)
            under = desired - left
            residual = left - desired
            if under > worst_under: worst_under, worst_at = under, (x, angle)
            worst_residual = max(worst_residual, residual)
    return worst_under, worst_residual, worst_at


def main():
    alternate = sys.argv[-1] == "--alt"
    paths = sys.argv[1:-1] if alternate else sys.argv[1:]
    assert len(paths) == (1 if alternate else 4)
    cases = [("X", "mm"), ("X", "inch"), ("Y", "mm"), ("Y", "inch")]
    all_rings = [read(path, *case, alternate=alternate) for path, case in zip(paths, cases)]
    base = all_rings[0]
    for rings in all_rings[1:]:
        assert all(abs(a - b) < 1e-6 for r1, r2 in zip(base, rings) for a, b in zip(r1, r2)), "mount/unit path differs"
    under, residual, at = sweep(base, alternate)
    print(f"rings=81 points_per_ring=361 axial_step_mm=0.5 angular_step_deg=1 sweep_axial_mm=0.25 sweep_angular_deg=0.5 sweep_path_deg=0.25")
    print(f"worst_undercut_mm={under:.6f} worst_residual_mm={residual:.6f} worst_undercut_at={at}")
    assert under <= 0.01 and residual <= 0.15
    # The previous candidate posted centre heights directly as tip words. Replaying those
    # words with ordinary tool calibration lifts the physical sphere 1.5 mm: no relief contact.
    old_datum = [[z + 1.5 for z in row] for row in base]
    old_under, old_residual, _ = sweep(old_datum, alternate)
    print(f"old_center_word_as_tip_undercut_mm={old_under:.6f} old_center_word_as_tip_residual_mm={old_residual:.6f}")
    assert old_under == 0 and old_residual >= 0.19
    def reflected_index(angle):
        reflected_angle = -angle % 360
        if reflected_angle < 5:
            reflected_angle += 360
        return reflected_angle - 5

    reflected = [[row[reflected_index(angle)] for angle in range(5, 366)] for row in base]
    reflected_under, reflected_residual, _ = sweep(reflected, alternate)
    print(f"reflected_control_undercut_mm={reflected_under:.6f} reflected_control_residual_mm={reflected_residual:.6f}")
    assert reflected_under > 0.01 or reflected_residual > 0.15, "asymmetric reflection control was not rejected"


if __name__ == "__main__": main()
