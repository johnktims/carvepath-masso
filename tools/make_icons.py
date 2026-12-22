#!/usr/bin/env python3
"""Generates Carvepath's ribbon icons (SolidCraft's icon SVG subset and palette) into
packaging/plugin/icons/. usage: make_icons.py [out dir]"""
import math, os, sys

INK, P1, P2, P3 = "#34465b", "#e2e8ef", "#b8c3cf", "#8e9faf"
A1, A2, A3, GUIDE = "#b9ddf8", "#328bd3", "#236ead", "#6f879c"
SW = 2.55
K = math.tan(math.radians(30))  # isometric y per x


def f(x):
    s = f"{x:.2f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


class Iso:
    """Stock block seen from above: (u, v) across the top, 0..1; z up (top 0, bottom -1)."""

    def __init__(self, cx=32, cy=4, s=29, t=11.64):
        self.cx, self.cy, self.s, self.t = cx, cy, s, t

    def p(self, u, v, z=0.0):
        return (self.cx + self.s * (u - v), self.cy + self.s * K * (u + v) - z * self.t)


def path(pts, close=True):
    d = "M" + "L".join(f"{f(x)} {f(y)}" for x, y in pts)
    return d + ("Z" if close else "")


class Icon:
    def __init__(self, title):
        self.title, self.parts, self.defs, self.n = title, [], [], 0

    def fill(self, pts, color, close=True):
        self.parts.append(f'<path d="{path(pts, close)}" fill="{color}"/>')

    def line(self, pts, color=INK, w=SW, close=False, fill="none"):
        self.parts.append(f'<path d="{path(pts, close)}" fill="{fill}" stroke="{color}" stroke-width="{f(w)}" stroke-linejoin="round" stroke-linecap="round"/>')

    def ellipse(self, cx, cy, rx, ry, fill=None, stroke=None, w=SW):
        d = f"M{f(cx - rx)} {f(cy)}A{f(rx)} {f(ry)} 0 1 0 {f(cx + rx)} {f(cy)}A{f(rx)} {f(ry)} 0 1 0 {f(cx - rx)} {f(cy)}Z"
        paint = f'fill="{fill or "none"}"'
        if stroke:
            paint += f' stroke="{stroke}" stroke-width="{f(w)}" stroke-linejoin="round" stroke-linecap="round"'
        self.parts.append(f'<path d="{d}" {paint}/>')

    def clip(self, pts):
        self.n += 1
        cid = f"c{self.n}"
        self.defs.append(f'<clipPath id="{cid}"><path d="{path(pts)}"/></clipPath>')
        self.parts.append(f'<g clip-path="url(#{cid})">')
        return self

    def end(self):
        self.parts.append("</g>")

    def svg(self):
        defs = f"<defs>{''.join(self.defs)}</defs>" if self.defs else ""
        body = "\n  ".join(self.parts)
        return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">\n  <title>{self.title}</title>\n  {defs}{body}\n</svg>\n'


def slab(ic, g, top=True):
    """The stock block: two side faces, then the top face (unless the caller draws it)."""
    ic.fill([g.p(0, 1), g.p(1, 1), g.p(1, 1, -1), g.p(0, 1, -1)], P2)
    ic.fill([g.p(1, 0), g.p(1, 1), g.p(1, 1, -1), g.p(1, 0, -1)], P3)
    if top:
        ic.fill([g.p(0, 0), g.p(1, 0), g.p(1, 1), g.p(0, 1)], P1)


def slab_lines(ic, g):
    ic.line([g.p(0, 0), g.p(1, 0), g.p(1, 0, -1), g.p(1, 1, -1), g.p(0, 1, -1), g.p(0, 1), g.p(0, 0)], close=True)
    ic.line([g.p(0, 1), g.p(1, 1), g.p(1, 0)])
    ic.line([g.p(1, 1), g.p(1, 1, -1)])


def offset(pts, w):
    """Left and right offsets of a polyline in (u, v), mitred."""
    left, right = [], []
    n = len(pts)
    for i in range(n):
        a = pts[max(i - 1, 0)]
        b = pts[min(i + 1, n - 1)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        L = math.hypot(dx, dy) or 1
        nx, ny = -dy / L, dx / L
        m = 1.0
        if 0 < i < n - 1:
            d1 = (pts[i][0] - a[0], pts[i][1] - a[1]); d2 = (b[0] - pts[i][0], b[1] - pts[i][1])
            l1, l2 = math.hypot(*d1) or 1, math.hypot(*d2) or 1
            c = (d1[0] * d2[0] + d1[1] * d2[1]) / (l1 * l2)
            m = 1 / max(math.cos(math.acos(max(-1, min(1, c))) / 2), 0.35)
        left.append((pts[i][0] + nx * w * m, pts[i][1] + ny * w * m))
        right.append((pts[i][0] - nx * w * m, pts[i][1] - ny * w * m))
    return left, right


def vgroove(ic, g, pts, w):
    """A V-groove on the top face: two sloping halves meeting at the bottom line."""
    left, right = offset(pts, w)
    ic.fill([g.p(*q) for q in left + pts[::-1]], A1)
    ic.fill([g.p(*q) for q in right + pts[::-1]], A2)
    ic.line([g.p(*q) for q in pts], A3, 1.6)
    ic.line([g.p(*q) for q in left + right[::-1]], INK, 1.8, close=True)


def pocket(ic, g, u0, u1, v0, v1, k):
    """A flat-floored pocket: the far walls and the floor, seen through the opening."""
    opening = [g.p(u0, v0), g.p(u1, v0), g.p(u1, v1), g.p(u0, v1)]
    ic.clip(opening)
    ic.fill([g.p(u0, v0, -k), g.p(u1, v0, -k), g.p(u1, v1, -k), g.p(u0, v1, -k)], A1)
    ic.fill([g.p(u0, v0), g.p(u1, v0), g.p(u1, v0, -k), g.p(u0, v0, -k)], A2)
    ic.fill([g.p(u0, v0), g.p(u0, v1), g.p(u0, v1, -k), g.p(u0, v0, -k)], A3)
    ic.line([g.p(u0, v0, -k), g.p(u1, v0, -k)], INK, 1.8)
    ic.line([g.p(u0, v0, -k), g.p(u0, v1, -k)], INK, 1.8)
    ic.line([g.p(u0, v0), g.p(u0, v0, -k)], INK, 1.8)
    ic.end()
    ic.line(opening, INK, 2.2, close=True)


# ---- the tools (also the family icons) ----

def endmill(ic, x, y, h, r, flutes=True):
    """An end mill standing on (x, y), h tall: shank, fluted body, flat end."""
    ry = r * 0.45
    ic.fill([(x - r, y - h), (x + r, y - h), (x + r, y), (x - r, y)], A2)
    ic.ellipse(x, y, r, ry, fill=A2)
    ic.fill([(x, y - h), (x + r, y - h), (x + r, y), (x, y + ry)], A3)
    if flutes:
        for k in range(3):
            y0 = y - h * 0.15 - k * h * 0.22
            ic.line([(x - r, y0), (x + r, y0 - h * 0.12)], INK, 1.6)
    ic.ellipse(x, y - h, r, ry, fill=A1, stroke=INK, w=2)
    ic.line([(x - r, y - h), (x - r, y)], INK, 2.2)
    ic.line([(x + r, y - h), (x + r, y)], INK, 2.2)
    ic.parts.append(f'<path d="M{f(x - r)} {f(y)}A{f(r)} {f(ry)} 0 0 0 {f(x + r)} {f(y)}" fill="none" stroke="{INK}" stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round"/>')


def vbit(ic, x, tip, h, r):
    """A V-bit: a cone with its tip at (x, tip), h tall, radius r at the top."""
    top = tip - h
    ry = r * 0.45
    ic.fill([(x - r, top), (x + r, top), (x, tip)], A2)
    ic.fill([(x, top + ry), (x + r, top), (x, tip)], A3)
    ic.ellipse(x, top, r, ry, fill=A1, stroke=INK, w=2)
    ic.line([(x - r, top), (x, tip), (x + r, top)], INK, 2.2)


def ballnose(ic, x, y, h, r):
    """A ball-nose cutter whose ball's lowest point is at (x, y)."""
    c = y - r
    ry = r * 0.45
    ic.fill([(x - r, c - h), (x + r, c - h), (x + r, c), (x - r, c)], A2)
    ic.parts.append(f'<path d="M{f(x - r)} {f(c)}A{f(r)} {f(r)} 0 0 0 {f(x + r)} {f(c)}Z" fill="{A2}"/>')
    ic.parts.append(f'<path d="M{f(x)} {f(c - h)}L{f(x + r)} {f(c - h)}L{f(x + r)} {f(c)}A{f(r)} {f(r)} 0 0 1 {f(x)} {f(y)}Z" fill="{A3}"/>')
    ic.ellipse(x, c - h, r, ry, fill=A1, stroke=INK, w=2)
    ic.parts.append(f'<path d="M{f(x - r)} {f(c - h)}L{f(x - r)} {f(c)}A{f(r)} {f(r)} 0 0 0 {f(x + r)} {f(c)}L{f(x + r)} {f(c - h)}" fill="none" stroke="{INK}" stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round"/>')


# ---- the icons ----

def v_carve():
    ic, g = Icon("V-carve"), Iso(cy=14, s=28)
    slab(ic, g)
    vgroove(ic, g, [(0.18, 0.2), (0.62, 0.5), (0.2, 0.82)], 0.1)
    slab_lines(ic, g)
    vbit(ic, 47, 26, 20, 7)
    return ic


def profile():
    ic, g = Icon("Profile"), Iso(cy=14, s=28)
    slab(ic, g)
    # The part, cut free: a groove right round it.
    loop = [(0.2, 0.2), (0.8, 0.2), (0.8, 0.8), (0.2, 0.8)]
    outer = [g.p(0.13, 0.13), g.p(0.87, 0.13), g.p(0.87, 0.87), g.p(0.13, 0.87)]
    inner = [g.p(*q) for q in [(0.27, 0.27), (0.73, 0.27), (0.73, 0.73), (0.27, 0.73)]]
    ic.fill(outer, A3)
    ic.fill(inner, A1)
    ic.line(outer, INK, 2.2, close=True)
    ic.line(inner, INK, 2.2, close=True)
    ic.line([g.p(*q) for q in loop], "#ffffff" if False else A1, 1.4, close=True)
    slab_lines(ic, g)
    return ic


def profile_tabs():
    """Two parts seen from above, a line across them and a tab at each crossing."""
    ic = Icon("Profile Tabs")
    for x in (6, 36):
        part = [(x, 10), (x + 22, 10), (x + 22, 54), (x, 54)]
        ic.fill(part, P1)
        ic.line(part, A3, 3, close=True)
    ic.line([(2, 32), (62, 32)], INK, 2)
    for x in (6, 28, 36, 58):
        ic.line([(x, 26), (x, 38)], A2, 6)
    return ic


def pocket_icon():
    ic, g = Icon("Pocket"), Iso(cy=14, s=28)
    slab(ic, g)
    pocket(ic, g, 0.2, 0.8, 0.2, 0.8, 0.55)
    slab_lines(ic, g)
    return ic


def drilling():
    ic, g = Icon("Drilling"), Iso(cy=20, s=28)
    slab(ic, g)
    for uc, vc in [(0.3, 0.3), (0.7, 0.7)]:
        x, y = g.p(uc, vc)
        rx, ry = math.sqrt(2) * g.s * 0.13, math.sqrt(2) * g.s * 0.13 * K
        ic.ellipse(x, y, rx, ry, fill=A3)
        ic.ellipse(x, y + 2.6, rx * 0.72, ry * 0.6, fill=A2)
        ic.ellipse(x, y, rx, ry, stroke=INK, w=2.2)
    slab_lines(ic, g)
    # The drill over the far hole.
    x, y = g.p(0.3, 0.3)
    w = 3.6
    ic.fill([(x - w, 2), (x + w, 2), (x + w, y - 8), (x, y - 3), (x - w, y - 8)], A2)
    ic.fill([(x, 2), (x + w, 2), (x + w, y - 8), (x, y - 3)], A3)
    for k in range(2):
        yy = 6 + k * 4
        ic.line([(x - w, yy + 1.5), (x + w, yy - 1.5)], INK, 1.6)
    ic.line([(x - w, 2), (x + w, 2), (x + w, y - 8), (x, y - 3), (x - w, y - 8), (x - w, 2)], INK, 2.2, close=True)
    return ic


def chamfer():
    ic, g = Icon("Chamfer"), Iso(cy=10, s=29, t=14)
    c = 0.16  # chamfer width across the top, and down the sides (in z: c * s / t)
    dz = c * g.s / g.t * 0.75
    # Sides start below the chamfer; the bevel faces sit between.
    ic.fill([g.p(0, 1 , -dz), g.p(1 - c, 1, -dz), g.p(1, 1, -dz), g.p(1, 1, -1), g.p(0, 1, -1)], P2)
    ic.fill([g.p(1, 0, -dz), g.p(1, 1, -dz), g.p(1, 1, -1), g.p(1, 0, -1)], P3)
    top = [g.p(0, 0), g.p(1 - c, 0), g.p(1 - c, 1 - c), g.p(0, 1 - c)]
    ic.fill(top, P1)
    ic.fill([g.p(0, 1 - c), g.p(1 - c, 1 - c), g.p(1, 1, -dz), g.p(0, 1, -dz)], A1)
    ic.fill([g.p(1 - c, 0), g.p(1, 0, -dz), g.p(1, 1, -dz), g.p(1 - c, 1 - c)], A2)
    ic.line([g.p(0, 0), g.p(1 - c, 0), g.p(1, 0, -dz), g.p(1, 0, -1), g.p(1, 1, -1), g.p(0, 1, -1), g.p(0, 1, -dz), g.p(0, 1 - c), g.p(0, 0)], close=True)
    ic.line([g.p(0, 1 - c), g.p(1 - c, 1 - c), g.p(1 - c, 0)])
    ic.line([g.p(1 - c, 1 - c), g.p(1, 1, -dz)])
    ic.line([g.p(0, 1, -dz), g.p(1, 1, -dz), g.p(1, 0, -dz)])
    ic.line([g.p(1, 1, -dz), g.p(1, 1, -1)])
    return ic


def inlay():
    ic, g = Icon("Inlay"), Iso(cy=26, s=27, t=10)
    slab(ic, g)
    vgroove(ic, g, [(0.25, 0.3), (0.75, 0.3), (0.75, 0.7), (0.25, 0.7), (0.25, 0.3)], 0.1)
    slab_lines(ic, g)
    # The plug above, upside down, its V-ridge about to drop in.
    h = Iso(cx=32, cy=-6, s=27, t=6)
    pts = [(0.25, 0.3), (0.75, 0.3), (0.75, 0.7), (0.25, 0.7)]
    ic.fill([h.p(0.15, 0.2), h.p(0.85, 0.2), h.p(0.85, 0.8), h.p(0.15, 0.8)], A1)
    ic.fill([h.p(0.15, 0.8), h.p(0.85, 0.8), h.p(0.85, 0.8, -1), h.p(0.15, 0.8, -1)], A2)
    ic.fill([h.p(0.85, 0.2), h.p(0.85, 0.8), h.p(0.85, 0.8, -1), h.p(0.85, 0.2, -1)], A3)
    ic.line([h.p(0.15, 0.2), h.p(0.85, 0.2), h.p(0.85, 0.2, -1), h.p(0.85, 0.8, -1), h.p(0.15, 0.8, -1), h.p(0.15, 0.8), h.p(0.15, 0.2)], INK, 2.2, close=True)
    ic.line([h.p(0.15, 0.8), h.p(0.85, 0.8), h.p(0.85, 0.2)], INK, 2.2)
    ic.line([h.p(0.85, 0.8), h.p(0.85, 0.8, -1)], INK, 2.2)
    ic.line([h.p(*q, -1) for q in pts], A3, 1.6, close=True)
    x0, y0 = h.p(0.5, 0.5, -1)
    ic.line([(x0, y0 + 2), (x0, y0 + 7)], A3, 2.2)
    ic.line([(x0 - 2.5, y0 + 4.5), (x0, y0 + 7), (x0 + 2.5, y0 + 4.5)], A3, 2.2)
    return ic


def quick_engrave():
    ic, g = Icon("Quick Engrave"), Iso(cy=14, s=28)
    slab(ic, g)
    curve = [(0.15 + 0.7 * t, 0.5 + 0.22 * math.sin(t * 2 * math.pi) - 0.0 * t) for t in [i / 24 for i in range(25)]]
    ic.line([g.p(*q) for q in curve], A3, 3.2)
    curve2 = [(0.3 + 0.4 * t, 0.78 - 0.02 * math.sin(t * 6)) for t in [i / 10 for i in range(11)]]
    ic.line([g.p(*q) for q in curve2], A3, 3.2)
    slab_lines(ic, g)
    return ic


def fluting():
    ic, g = Icon("Fluting"), Iso(cy=14, s=28)
    slab(ic, g)
    for v in (0.27, 0.5, 0.73):
        n = 16
        mid = [(0.15 + 0.7 * i / n, v) for i in range(n + 1)]
        w = [0.06 * math.sin(math.pi * i / n) ** 0.7 for i in range(n + 1)]
        left = [(u, vv - wi) for (u, vv), wi in zip(mid, w)]
        right = [(u, vv + wi) for (u, vv), wi in zip(mid, w)]
        ic.fill([g.p(*q) for q in left + mid[::-1]], A2)
        ic.fill([g.p(*q) for q in right + mid[::-1]], A1)
        ic.line([g.p(*q) for q in mid], A3, 1.4)
        ic.line([g.p(*q) for q in left + right[::-1]], INK, 1.7, close=True)
    slab_lines(ic, g)
    return ic


def prism():
    ic, g = Icon("Prism"), Iso(cy=22, s=28, t=10)
    slab(ic, g)
    slab_lines(ic, g)
    # A hip roof: every side bevels up at the same angle to a ridge along the middle.
    a, b, c, d = 0.15, 0.85, 0.3, 0.7
    hw = (d - c) / 2
    H = 0.85
    r0, r1 = g.p(a + hw, 0.5, H), g.p(b - hw, 0.5, H)
    A, B, C, D = g.p(a, c), g.p(b, c), g.p(b, d), g.p(a, d)
    ic.fill([A, B, r1, r0], A1)       # far side
    ic.fill([A, D, r0], A3)           # far end
    ic.fill([D, C, r1, r0], A2)       # near side
    ic.fill([B, C, r1], A3)           # near end
    ic.line([A, B, C, D], INK, 2.2, close=True)
    ic.line([D, r0, r1, C], INK, 2.2)
    ic.line([A, r0], INK, 2.2)
    ic.line([B, r1], INK, 2.2)
    return ic

def thread_milling():
    ic, g = Icon("Thread Milling"), Iso(cy=26, s=28, t=12)
    slab(ic, g)
    x, y = g.p(0.5, 0.5)
    rx, ry = math.sqrt(2) * g.s * 0.27, math.sqrt(2) * g.s * 0.27 * K
    ic.ellipse(x, y, rx, ry, fill=A3)
    ic.ellipse(x, y + 3, rx * 0.8, ry * 0.65, fill=A2)
    # Thread crests seen inside the hole.
    for k in range(2):
        yy = y + 1 + k * 3
        ic.parts.append(f'<path d="M{f(x - rx * 0.9)} {f(yy - 1)}A{f(rx * 0.9)} {f(ry * 0.8)} 0 0 1 {f(x + rx * 0.9)} {f(yy + 1)}" fill="none" stroke="{A1}" stroke-width="1.6" stroke-linejoin="round" stroke-linecap="round"/>')
    ic.ellipse(x, y, rx, ry, stroke=INK, w=2.2)
    slab_lines(ic, g)
    # The thread mill: a shank with one cutting disc, and its helical path.
    sx = x + rx * 0.35
    ic.fill([(sx - 2, 0), (sx + 2, 0), (sx + 2, y + 1), (sx - 2, y + 1)], A2)
    ic.line([(sx - 2, 0), (sx - 2, y + 1)], INK, 2)
    ic.line([(sx + 2, 0), (sx + 2, y + 1)], INK, 2)
    ic.ellipse(sx, y + 1, 5.5, 2.2, fill=A3, stroke=INK, w=2)
    return ic


def roughing_3d():
    ic, g = Icon("3D Roughing"), Iso(cy=26, s=28, t=7)
    slab(ic, g)
    slab_lines(ic, g)
    # Terraces stepping up: each layer a smaller block.
    for k, (a, b) in enumerate([(0.1, 0.9), (0.24, 0.76), (0.38, 0.62)]):
        z0, z1 = k, k + 1
        ic.fill([g.p(a, b, z0), g.p(b, b, z0), g.p(b, b, z1), g.p(a, b, z1)], A2)
        ic.fill([g.p(b, a, z0), g.p(b, b, z0), g.p(b, b, z1), g.p(b, a, z1)], A3)
        ic.fill([g.p(a, a, z1), g.p(b, a, z1), g.p(b, b, z1), g.p(a, b, z1)], A1)
        ic.line([g.p(a, a, z1), g.p(b, a, z1), g.p(b, a, z0), g.p(b, b, z0), g.p(a, b, z0), g.p(a, b, z1), g.p(a, a, z1)], INK, 2.1, close=True)
        ic.line([g.p(a, b, z1), g.p(b, b, z1), g.p(b, a, z1)], INK, 2.1)
        ic.line([g.p(b, b, z1), g.p(b, b, z0)], INK, 2.1)
    return ic


def finishing_3d():
    ic, g = Icon("3D Finishing"), Iso(cy=22, s=28, t=9)
    slab(ic, g)
    def z(u, v):
        return 1.5 * math.sin(math.pi * u) ** 2 * (0.55 + 0.45 * math.sin(math.pi * v))
    n = 24
    rows = [0.08 + 0.84 * i / 8 for i in range(9)]
    for r in rows:  # far rows first, so nearer ones hide them
        line = [g.p(u, r, z(u, r)) for u in [i / n for i in range(n + 1)]]
        ic.fill(line + [g.p(1, r + 0.105), g.p(0, r + 0.105)], A1)
        ic.line(line, A3, 1.9)
    slab_lines(ic, g)
    return ic

def photo_v_carve():
    ic, g = Icon("Photo V-carve"), Iso(cy=14, s=28)
    slab(ic, g)
    # Grooves whose width follows the picture's darkness: a dark disc in the middle.
    n = 20
    for v in [0.2 + 0.12 * i for i in range(6)]:
        mid = [(0.12 + 0.76 * i / n, v) for i in range(n + 1)]
        w = [0.012 + 0.05 * max(0.0, 1 - ((u - 0.5) ** 2 + (v - 0.5) ** 2) / 0.1) for u, _ in mid]
        left = [(u, vv - wi) for (u, vv), wi in zip(mid, w)]
        right = [(u, vv + wi) for (u, vv), wi in zip(mid, w)]
        ic.fill([g.p(*q) for q in left + right[::-1]], A3)
    slab_lines(ic, g)
    # A small picture corner, to say "from a photo".
    ic.fill([(44, 2), (61, 2), (61, 15), (44, 15)], P1)
    ic.ellipse(49, 6.5, 2, 2, fill=A2)
    ic.fill([(45, 14), (51, 9), (54, 11.5), (57, 8.5), (60, 14)], A3)
    ic.line([(44, 2), (61, 2), (61, 15), (44, 15)], INK, 2, close=True)
    return ic


def toolpaths():
    ic = Icon("Toolpaths")
    for y in (14, 32, 50):
        ic.line([(5, y + 4), (8.5, y - 4), (12, y + 4), (15.5, y - 4)], A3, 3)
        ic.line([(24, y), (59, y)], "currentColor", 4.5)
    return ic

def _shank(ic, x, top, bottom, r):
    """The tool's plain shank, from top down to bottom (both screen y)."""
    ic.fill([(x - r, top), (x + r, top), (x + r, bottom), (x - r, bottom)], P2)
    ic.fill([(x, top), (x + r, top), (x + r, bottom), (x, bottom)], P3)
    ic.ellipse(x, top, r, r * 0.45, fill=P1, stroke=INK, w=2)
    ic.line([(x - r, top), (x - r, bottom)], INK, 2)
    ic.line([(x + r, top), (x + r, bottom)], INK, 2)


def fam_cut():
    """An end mill, fluted and flat-ended, finishing a square pocket."""
    ic, g = Icon("Cut"), Iso(cx=32, cy=30, s=26, t=9)
    slab(ic, g)
    pocket(ic, g, 0.12, 0.88, 0.12, 0.88, 0.8)
    slab_lines(ic, g)
    x, y = g.p(0.6, 0.6, -0.8)
    y -= 1
    r = 9
    _shank(ic, x, 2, y - 14, 5)
    # Fluted body: blue, with helical flute lines and a flat end.
    ry = r * 0.42
    ic.fill([(x - r, y - 14), (x + r, y - 14), (x + r, y), (x - r, y)], A2)
    ic.fill([(x, y - 14), (x + r, y - 14), (x + r, y), (x, y + ry)], A3)
    ic.ellipse(x, y, r, ry, fill=A2)
    for k in range(3):
        y0 = y - 2 - k * 4.4
        ic.line([(x - r, y0 + 2), (x + r, y0 - 3)], INK, 2)
    ic.ellipse(x, y - 14, r, ry, fill=A1, stroke=INK, w=2)
    ic.line([(x - r, y - 14), (x - r, y)], INK, 2.2)
    ic.line([(x + r, y - 14), (x + r, y)], INK, 2.2)
    ic.parts.append(f'<path d="M{f(x - r)} {f(y)}A{f(r)} {f(ry)} 0 0 0 {f(x + r)} {f(y)}" fill="none" stroke="{INK}" stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round"/>')
    return ic


def fam_carve():
    """A V-bit at the end of the V-groove it has cut."""
    ic, g = Icon("Carve"), Iso(cx=32, cy=30, s=26, t=9)
    slab(ic, g)
    vgroove(ic, g, [(0.08, 0.3), (0.6, 0.3), (0.6, 0.8)], 0.17)
    slab_lines(ic, g)
    x, tip = g.p(0.6, 0.8)
    tip -= 1
    _shank(ic, x, 2, tip - 24, 5)
    vbit(ic, x, tip, 24, 12)
    return ic


def fam_relief():
    """A ball nose over the curved surface it is finishing."""
    ic, g = Icon("Relief"), Iso(cx=32, cy=30, s=26, t=9)
    slab(ic, g)
    def z(u, v):
        return 1.25 * math.sin(math.pi * u) ** 2 * (0.5 + 0.5 * math.sin(math.pi * v))
    n = 20
    for r in [0.06 + 0.88 * i / 6 for i in range(7)]:
        line = [g.p(u, r, z(u, r)) for u in [i / n for i in range(n + 1)]]
        ic.fill(line + [g.p(1, r + 0.15), g.p(0, r + 0.15)], A1)
        ic.line(line, A3, 1.9)
    slab_lines(ic, g)
    x, y = g.p(0.5, 0.5, z(0.5, 0.5))
    _shank(ic, x, 2, y - 18, 5)
    ballnose(ic, x, y, 8, 8)
    return ic


def _laser_head(ic, x, top, bottom, w):
    """A laser module: a box with a nozzle at the bottom, seen from the front."""
    ic.fill([(x - w, top), (x + w, top), (x + w, bottom), (x - w, bottom)], P2)
    ic.fill([(x, top), (x + w, top), (x + w, bottom), (x, bottom)], P3)
    ic.line([(x - w, top), (x + w, top), (x + w, bottom), (x - w, bottom)], INK, 2.2, close=True)
    n = w * 0.45
    ic.fill([(x - n, bottom), (x + n, bottom), (x + n * 0.5, bottom + 4), (x - n * 0.5, bottom + 4)], A3)
    ic.line([(x - n, bottom), (x + n, bottom), (x + n * 0.5, bottom + 4), (x - n * 0.5, bottom + 4)], INK, 2, close=True)


def laser_profile():
    """A laser head above a sheet, its beam on a thin kerf round a part."""
    ic, g = Icon("Laser Profile"), Iso(cy=24, s=27, t=5)
    slab(ic, g)
    loop = [g.p(*q) for q in [(0.18, 0.18), (0.82, 0.18), (0.82, 0.82), (0.18, 0.82)]]
    ic.line(loop, A3, 2.4, close=True)
    slab_lines(ic, g)
    x, y = g.p(0.82, 0.5)
    _laser_head(ic, x, 3, y - 22, 7)
    ic.line([(x, y - 18), (x, y)], A2, 2.6)
    ic.ellipse(x, y, 2.6, 1.3, fill=A1, stroke=A3, w=1.4)
    return ic


def fam_laser():
    """A laser head and its beam on a sheet."""
    ic, g = Icon("Laser"), Iso(cx=32, cy=34, s=26, t=5)
    slab(ic, g)
    slab_lines(ic, g)
    x, y = g.p(0.5, 0.5)
    _laser_head(ic, x, 4, y - 20, 9)
    ic.line([(x, y - 16), (x, y)], A2, 3)
    for a in (0, 60, 120, 180, 240, 300):
        r = math.radians(a)
        ic.line([(x + 3.5 * math.cos(r), y + 1.8 * math.sin(r)), (x + 6.5 * math.cos(r), y + 3.3 * math.sin(r))], A3, 1.6)
    return ic


def arrow(ic, a, b, color=A3, w=2.8, head=4.0):
    """A line from a to b with an arrowhead at b."""
    dx, dy = b[0] - a[0], b[1] - a[1]
    L = math.hypot(dx, dy) or 1
    ux, uy = dx / L, dy / L
    l = (b[0] - head * ux - head * 0.6 * uy, b[1] - head * uy + head * 0.6 * ux)
    r = (b[0] - head * ux + head * 0.6 * uy, b[1] - head * uy - head * 0.6 * ux)
    ic.line([a, b], color, w)
    ic.fill([b, l, r], color)
    ic.line([l, b, r], color, w * 0.6, close=True)


def iso_box(ic, g, u0, u1, v0, v1, z0, z1, top=P1, left=P2, right=P3, w=2.2):
    """A box in an Iso frame, seen from above-front."""
    ic.fill([g.p(u0, v1, z0), g.p(u1, v1, z0), g.p(u1, v1, z1), g.p(u0, v1, z1)], left)
    ic.fill([g.p(u1, v0, z0), g.p(u1, v1, z0), g.p(u1, v1, z1), g.p(u1, v0, z1)], right)
    ic.fill([g.p(u0, v0, z1), g.p(u1, v0, z1), g.p(u1, v1, z1), g.p(u0, v1, z1)], top)
    ic.line([g.p(u0, v0, z1), g.p(u1, v0, z1), g.p(u1, v0, z0), g.p(u1, v1, z0), g.p(u0, v1, z0), g.p(u0, v1, z1), g.p(u0, v0, z1)], INK, w, close=True)
    ic.line([g.p(u0, v1, z1), g.p(u1, v1, z1), g.p(u1, v0, z1)], INK, w)
    ic.line([g.p(u1, v1, z1), g.p(u1, v1, z0)], INK, w)


def triad(ic, g, u, v, size, z=0.0, w=3.4, head=5.5, ball=3.6):
    """X, Y and Z arrows from a point on the top face: X along u, Y along -v, Z up."""
    o = g.p(u, v, z)
    arrow(ic, o, g.p(u + size, v, z), A3, w, head)
    arrow(ic, o, g.p(u, v - size, z), A3, w, head)
    arrow(ic, o, g.p(u, v, z + size * g.s / g.t), A2, w, head)
    ic.ellipse(o[0], o[1], ball, ball, fill=A1, stroke=INK, w=2.2)


def job_setup():
    """The material with its size marked and X0 Y0 Z0 at a corner."""
    ic, g = Icon("Job Setup"), Iso(cx=34, cy=16, s=27, t=10)
    slab(ic, g)
    slab_lines(ic, g)
    # Size: dimension lines along the two near edges, just off the block.
    a, b = g.p(0, 1, -1), g.p(1, 1, -1)
    off = (-2.5, 4.5)
    da, db = (a[0] + off[0], a[1] + off[1]), (b[0] + off[0], b[1] + off[1])
    ic.line([da, db], GUIDE, 1.6)
    for q in (da, db):
        ic.line([(q[0] - 1.6, q[1] - 2.8), (q[0] + 1.6, q[1] + 2.8)], GUIDE, 1.6)
    triad(ic, g, 0.0, 1.0, 0.5)
    return ic


def machine_setup():
    """A gantry router over the material: the machine and its moves."""
    ic, g = Icon("Machine Setup"), Iso(cx=32, cy=24, s=26, t=6)
    slab(ic, g)
    slab_lines(ic, g)
    # Uprights at either end, a beam across, and the spindle hanging from it.
    iso_box(ic, g, 0.05, 0.2, 0.42, 0.58, 0, 3.0, w=2)
    iso_box(ic, g, 0.8, 0.95, 0.42, 0.58, 0, 3.0, w=2)
    iso_box(ic, g, 0.05, 0.95, 0.42, 0.58, 3.0, 3.9, top=A1, left=A2, right=A3, w=2)
    x, y = g.p(0.5, 0.62, 3.0)
    ic.fill([(x - 4, y - 2), (x + 4, y - 2), (x + 4, y + 9), (x - 4, y + 9)], P2)
    ic.fill([(x, y - 2), (x + 4, y - 2), (x + 4, y + 9), (x, y + 9)], P3)
    ic.line([(x - 4, y - 2), (x + 4, y - 2), (x + 4, y + 9), (x - 4, y + 9)], INK, 2, close=True)
    vbit(ic, x, y + 17, 8, 3.2)
    # The safe height: a dashed rapid line.
    for k in range(3):
        a = g.p(0.12 + k * 0.1, 0.8, 1.6)
        b = g.p(0.17 + k * 0.1, 0.8, 1.6)
        ic.line([a, b], GUIDE, 1.8)
    return ic


def tool_database():
    """A rack of cutters: end mill, V-bit and ball nose standing in a holder."""
    ic = Icon("Tool Database")
    g = Iso(cx=32, cy=36, s=28, t=7)
    slab(ic, g)
    slab_lines(ic, g)
    for (u, v), kind in zip([(0.25, 0.75), (0.5, 0.5), (0.75, 0.25)], ("em", "v", "ball")):
        x, y = g.p(u, v)
        _shank(ic, x, y - 34, y - 14, 3.2)
        if kind == "em":
            ic.fill([(x - 4.5, y - 14), (x + 4.5, y - 14), (x + 4.5, y), (x - 4.5, y)], A2)
            ic.line([(x - 4.5, y - 14), (x + 4.5, y - 14), (x + 4.5, y), (x - 4.5, y)], INK, 2, close=True)
        elif kind == "v":
            vbit(ic, x, y, 14, 5)
        else:
            ballnose(ic, x, y, 9, 4.5)
    return ic


def fam_setup():
    """A large X0 Y0 Z0 origin standing on the corner of the material."""
    ic, g = Icon("Setup"), Iso(cx=40, cy=30, s=22, t=8)
    slab(ic, g)
    slab_lines(ic, g)
    triad(ic, g, 0.0, 1.0, 0.95, w=4.2, head=7.5, ball=4.6)
    return ic


def _end_mill(ic, x, y, w=4.5, h=14, fill=None):
    _shank(ic, x, y - h - 20, y - h, w * 0.7)
    ic.fill([(x - w, y - h), (x + w, y - h), (x + w, y), (x - w, y)], fill or A2)
    ic.line([(x - w, y - h), (x + w, y - h), (x + w, y), (x - w, y)], INK, 2, close=True)


def _badge(ic, kind):
    """A round badge in the lower right: + for new, x for delete."""
    cx, cy, r = 46, 46, 13
    ic.ellipse(cx, cy, r, r, fill="#c06f00" if kind == "x" else A2, stroke=INK, w=2)
    if kind == "+":
        ic.line([(cx - 7, cy), (cx + 7, cy)], "#ffffff", 3.6)
        ic.line([(cx, cy - 7), (cx, cy + 7)], "#ffffff", 3.6)
    else:
        ic.line([(cx - 5.5, cy - 5.5), (cx + 5.5, cy + 5.5)], "#ffffff", 3.6)
        ic.line([(cx - 5.5, cy + 5.5), (cx + 5.5, cy - 5.5)], "#ffffff", 3.6)


def tool_new():
    """An end mill with a + badge."""
    ic = Icon("New tool")
    _end_mill(ic, 24, 50, 6, 18)
    _badge(ic, "+")
    return ic


def tool_copy():
    """Two end mills, the copy standing in front of the original."""
    ic = Icon("Copy tool")
    _end_mill(ic, 22, 44, 5.5, 16, P2)
    _end_mill(ic, 40, 56, 5.5, 16)
    return ic


def tool_edit():
    """An end mill with a pencil across the lower right: its settings being edited."""
    ic = Icon("Edit tool")
    _end_mill(ic, 24, 50, 6, 18)
    d, n = (1 / math.sqrt(2), -1 / math.sqrt(2)), (1 / math.sqrt(2), 1 / math.sqrt(2))
    at = lambda p, a, b=0.0: (p[0] + d[0] * a + n[0] * b, p[1] + d[1] * a + n[1] * b)
    tip, w = (33, 59), 4.2
    body = [at(tip, 8, -w), at(tip, 25, -w), at(tip, 25, w), at(tip, 8, w)]
    ic.fill(body, A2)
    ic.fill([at(tip, 25, -w), at(tip, 30, -w), at(tip, 30, w), at(tip, 25, w)], P2)
    ic.fill([tip, at(tip, 8, -w), at(tip, 8, w)], P1)
    ic.fill([tip, at(tip, 3, -w * 3 / 8), at(tip, 3, w * 3 / 8)], INK)
    ic.line([tip, at(tip, 8, -w), at(tip, 30, -w), at(tip, 30, w), at(tip, 8, w)], INK, 2, close=True)
    ic.line([at(tip, 8, -w), at(tip, 8, w)], INK, 1.6)
    ic.line([at(tip, 25, -w), at(tip, 25, w)], INK, 1.6)
    return ic


def tool_delete():
    """An end mill with an x badge."""
    ic = Icon("Delete tool")
    _end_mill(ic, 24, 50, 6, 18, P2)
    _badge(ic, "x")
    return ic


def gcode():
    """A page of G-code with a send-out arrow: the program written for the machine."""
    ic = Icon("Export G-code")
    page = [(10, 4), (38, 4), (48, 14), (48, 60), (10, 60)]
    ic.fill(page, P1)
    ic.fill([(38, 4), (38, 14), (48, 14)], P2)
    ic.line(page, INK, 2.4, close=True)
    ic.line([(38, 4), (38, 14), (48, 14)], INK, 2)
    # Code lines: a word (G0, G1, ...) in blue, then its numbers.
    for y, rest in ((22, 34), (31, 40), (40, 30), (49, 36)):
        ic.line([(16, y), (21, y)], A3, 4)
        ic.line([(25, y), (rest, y)], GUIDE, 3)
    # The send-out badge: an arrow leaving the page.
    cx, cy, r = 48, 46, 13
    ic.ellipse(cx, cy, r, r, fill=A2, stroke=INK, w=2)
    ic.line([(cx - 6.5, cy), (cx + 6, cy)], "#ffffff", 3.6)
    ic.line([(cx + 0.5, cy - 6), (cx + 6.5, cy), (cx + 0.5, cy + 6)], "#ffffff", 3.6)
    return ic


# ---- option pictures for the setup forms ----
# SolidCraft draws a choice's option icons in one colour at 16 px (as it does its own menu
# icons), so these are line drawings: outlines, with only the point of each picture filled.

C = "currentColor"
LW = 4.2


def _slab_outline(ic, g, top_fill=False, w=LW):
    if top_fill:
        ic.fill([g.p(0, 0), g.p(1, 0), g.p(1, 1), g.p(0, 1)], C)
    ic.line([g.p(0, 0), g.p(1, 0), g.p(1, 0, -1), g.p(1, 1, -1), g.p(0, 1, -1), g.p(0, 1), g.p(0, 0)], C, w, close=True)
    ic.line([g.p(0, 1), g.p(1, 1), g.p(1, 0)], C, w)
    ic.line([g.p(1, 1), g.p(1, 1, -1)], C, w)


def _arrow(ic, a, b, w=LW, head=8.0):
    dx, dy = b[0] - a[0], b[1] - a[1]
    L = math.hypot(dx, dy) or 1
    ux, uy = dx / L, dy / L
    base = (b[0] - head * ux, b[1] - head * uy)
    l = (base[0] - head * 0.6 * uy, base[1] + head * 0.6 * ux)
    r = (base[0] + head * 0.6 * uy, base[1] - head * 0.6 * ux)
    ic.line([a, base], C, w)
    ic.fill([b, l, r], C)


def opt_datum(fx, fy):
    def make():
        ic = Icon("XY datum")
        x0, y0, x1, y1 = 9, 13, 55, 51
        ic.line([(x0, y0), (x1, y0), (x1, y1), (x0, y1)], C, LW, close=True)
        pick = (x0 + fx * (x1 - x0), y1 - fy * (y1 - y0))
        for q in [(x0, y1), (x1, y1), (x0, y0), (x1, y0), ((x0 + x1) / 2, (y0 + y1) / 2)]:
            if abs(q[0] - pick[0]) > 0.1 or abs(q[1] - pick[1]) > 0.1:
                ic.ellipse(q[0], q[1], 3.4, 3.4, stroke=C, w=3)
        ic.ellipse(pick[0], pick[1], 8.5, 8.5, fill=C)
        return ic
    return make


def opt_z_surface():
    ic, g = Icon("Material surface"), Iso(cx=32, cy=8, s=27, t=18)
    _slab_outline(ic, g, top_fill=True)
    return ic


def opt_z_bed():
    ic, g = Icon("Machine bed"), Iso(cx=32, cy=4, s=24, t=15)
    _slab_outline(ic, g)
    b = Iso(cx=32, cy=4, s=29, t=15)
    # The bed: a solid plate under the material.
    ic.fill([b.p(-0.04, 1.04, -1.12), b.p(1.04, 1.04, -1.12), b.p(1.04, -0.04, -1.12), b.p(1.04, -0.04, -1.45), b.p(1.04, 1.04, -1.45), b.p(-0.04, 1.04, -1.45)], C)
    return ic


def opt_single():
    ic, g = Icon("Single sided"), Iso(cx=32, cy=12, s=27, t=16)
    _slab_outline(ic, g, top_fill=True)
    return ic


def opt_double():
    ic = Icon("Double sided")
    hi, lo = Iso(cx=32, cy=3, s=25, t=8), Iso(cx=32, cy=24, s=25, t=8)
    _slab_outline(ic, lo)
    ic.fill([lo.p(-0.15, 0.5, 1.15), lo.p(0.5, -0.15, 1.15), lo.p(1.15, 0.5, 1.15), lo.p(0.5, 1.15, 1.15)], C)
    _slab_outline(ic, hi, top_fill=True)
    return ic


def opt_flip(axis):
    def make():
        ic, g = Icon("Flip"), Iso(cx=32, cy=30, s=25, t=9)
        _slab_outline(ic, g)
        n = 14
        if axis == "x":
            pts = [g.p(0.5, 1.0 - t, 0.4 + 2.7 * math.sin(math.pi * t)) for t in [i / n for i in range(n + 1)]]
        else:
            pts = [g.p(t, 0.5, 0.4 + 2.7 * math.sin(math.pi * t)) for t in [i / n for i in range(n + 1)]]
        ic.line(pts[:-2], C, LW)
        _arrow(ic, pts[-3], pts[-1], LW, 9)
        return ic
    return make


def opt_resolution(n):
    def make():
        ic = Icon("Resolution")
        x0, y0, x1, y1 = 9, 9, 55, 55
        ic.line([(x0, y0), (x1, y0), (x1, y1), (x0, y1)], C, LW, close=True)
        step = (x1 - x0) / (n + 1)
        r = max(1.6, 8.0 / n)
        for i in range(1, n + 1):
            for j in range(1, n + 1):
                ic.ellipse(x0 + i * step, y0 + j * step, r, r, fill=C)
        return ic
    return make


def opt_gap(where):
    def make():
        ic = Icon("Model position")
        x0, x1, top, bot = 6, 40, 7, 57
        my0, my1 = (28, 42) if where == "above" else (16, 30)
        wave = [(x0 + (x1 - x0) * i / 12, my0 + 3.5 * math.sin(i / 12 * 2 * math.pi)) for i in range(13)]
        ic.fill(wave + [(x1, my1), (x0, my1)], C)
        ic.line([(x0, top), (x1, top), (x1, bot), (x0, bot)], C, LW, close=True)
        a, b = (top, my0 - 3.5) if where == "above" else (my1, bot)
        x = 52
        m = (a + b) / 2
        _arrow(ic, (x, m), (x, a), 3.6, 7)
        _arrow(ic, (x, m), (x, b), 3.6, 7)
        return ic
    return make


OPTIONS = {
    "datum-lower-left": opt_datum(0, 0), "datum-lower-right": opt_datum(1, 0), "datum-upper-left": opt_datum(0, 1),
    "datum-upper-right": opt_datum(1, 1), "datum-center": opt_datum(0.5, 0.5),
    "z-surface": opt_z_surface, "z-bed": opt_z_bed, "job-single": opt_single, "job-double": opt_double,
    "flip-end": opt_flip("x"), "flip-side": opt_flip("y"),
    "res-standard": opt_resolution(3), "res-high": opt_resolution(5), "res-very-high": opt_resolution(8),
    "gap-above": opt_gap("above"), "gap-below": opt_gap("below"),
}


ICONS = {
    "v-carve": v_carve, "profile": profile, "profile-tabs": profile_tabs, "pocket": pocket_icon, "drilling": drilling,
    "chamfer": chamfer, "v-carve-inlay": inlay, "quick-engrave": quick_engrave, "fluting": fluting,
    "prism": prism, "thread-milling": thread_milling, "3d-roughing": roughing_3d,
    "3d-finishing": finishing_3d, "photo-v-carve": photo_v_carve, "toolpaths": toolpaths,
    "job-setup": job_setup, "tool-database": tool_database, "tool-new": tool_new, "tool-copy": tool_copy, "tool-edit": tool_edit, "tool-delete": tool_delete, "material-setup": machine_setup, "family-setup": fam_setup,
    "family-cut": fam_cut, "family-carve": fam_carve, "family-relief": fam_relief,
    "laser-profile": laser_profile, "family-laser": fam_laser,
}

if __name__ == "__main__":
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "packaging", "plugin", "icons")
    os.makedirs(out, exist_ok=True)
    for name, make in ICONS.items():
        open(os.path.join(out, name + ".svg"), "w").write(make().svg())
    os.makedirs(os.path.join(out, "options"), exist_ok=True)
    for name, make in OPTIONS.items():
        open(os.path.join(out, "options", name + ".svg"), "w").write(make().svg())
    # The exporter's own button, in its package.
    exp = os.path.join(os.path.dirname(__file__), "..", "packaging", "exporter", "icons")
    os.makedirs(exp, exist_ok=True)
    open(os.path.join(exp, "gcode.svg"), "w").write(gcode().svg())
    print(f"{len(ICONS)} icons and {len(OPTIONS)} option pictures in {out}; the G-code icon in {exp}")
