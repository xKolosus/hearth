"""Draws Hearth's and Anvil's marks: the SVG files beside this one and the shapes hearth-icon rasters.

A small h that is a fireplace, and an anvil just struck. Flat inks, no gradients, no glow: every shape is one colour.
Change a mark here, then run `python docs/brand/make.py`; both outputs are written from the same shapes.
"""
import math
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUST = HERE.parents[1] / "crates" / "hearth-icon" / "src" / "marks.rs"
PHONE = HERE.parents[1] / "phone" / "android" / "res" / "drawable" / "mark.xml"

PAPER, INK, ORANGE, YELLOW = "#F3EADA", "#211C19", "#D9481C", "#F6B733"
RUST_RED, PALE, AMBER = "#8E2B0F", "#FFE3A0", "#B9761A"

# `lines`: the two colours of the engraved shade, ground then line. `rim`: the tile's hairline.
LOOKS = {
    "night": dict(tile=INK, rim="#403B39", front=PAPER, lines=(INK, ORANGE), wall=RUST_RED, box="#0F0C0B"),
    "paper": dict(tile=PAPER, rim="#D6CDBF", front=ORANGE, lines=(PAPER, INK), wall="#7E2410", box=INK),
    "lined": dict(tile=PAPER, rim="#D6CDBF", front=PAPER, lines=(PAPER, ORANGE), wall=RUST_RED, box=INK),
}


def curve(a, b, c, d, n=14):
    at = lambda t, k: (1 - t) ** 3 * a[k] + 3 * (1 - t) ** 2 * t * b[k] + 3 * (1 - t) * t * t * c[k] + t**3 * d[k]
    return [(at(i / n, 0), at(i / n, 1)) for i in range(1, n + 1)]


def outline(start, *curves, n=10):
    """A closed shape of cubic curves, each given as its two handles and its end."""
    points = [start]
    for c in curves:
        points += curve(points[-1], *c, n=n)
    return points[:-1] if math.dist(points[0], points[-1]) < 1e-6 else points


def round_rect(x, y, w, h, r, n=8):
    points = []
    for cx, cy, turn in ((x + w - r, y + r, -90), (x + w - r, y + h - r, 0), (x + r, y + h - r, 90), (x + r, y + r, 180)):
        for i in range(n + 1):
            a = math.radians(turn + 90 * i / n)
            points.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    return points


def turned(points, degrees, ox=0.0, oy=0.0):
    c, s = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
    return [(ox + x * c - y * s, oy + x * s + y * c) for x, y in points]


def cut(points, keep, cross):
    """The part of `points` where `keep`; `cross` gives the point where an edge leaves it."""
    out = []
    for a, b in zip(points, points[1:] + points[:1]):
        if keep(a):
            out.append(a)
        if keep(a) != keep(b):
            out.append(cross(a, b))
    return out


def between(points, x0, x1):
    at = lambda x: lambda a, b: (x, a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]))
    return cut(cut(points, lambda p: p[0] >= x0, at(x0)), lambda p: p[0] <= x1, at(x1))


def overlap(points, hull):
    """`points` cut to the convex `hull`, whose points run clockwise on screen."""
    for a, b in zip(hull, hull[1:] + hull[:1]):
        side = lambda p, a=a, b=b: (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])

        def cross(p, q):
            t = side(p) / (side(p) - side(q))
            return (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t)

        points = cut(points, lambda p: side(p) >= -1e-9, cross)
    return points


class Drawing:
    """Shapes from back to front, each `(colour, stroke width or 0 for a fill, closed, points)`."""

    def __init__(self, look, small):
        self.look, self.small, self.shapes = LOOKS[look], small, []
        self.fill(self.look["tile"], round_rect(0, 0, 100, 100, 20))
        self.stroke(self.look["rim"], 1, round_rect(0.5, 0.5, 99, 99, 19.5))

    def fill(self, colour, points):
        if len(points) > 2:
            self.shapes.append((colour, 0, True, points))

    def stroke(self, colour, width, points, closed=True):
        self.shapes.append((colour, width, closed, points))

    def shade(self, points):
        ground, line = self.look["lines"]
        if self.small:
            return self.fill(line if line != PAPER else ground, points)
        self.fill(ground, points)
        for i in range(46):
            self.fill(line, between(points, i * 2.2, i * 2.2 + 1.2))

    def solid(self, points, at, depth, front, top, side, width):
        """`points` pushed back by `depth`, with an outline round the whole. `side` None: the engraved shade."""
        face = [at(*p) for p in points]
        n = len(face)
        back = [(x + depth[0], y + depth[1]) for x, y in face]
        faces = []
        for i in range(n):
            (x0, y0), (x1, y1) = face[i], face[(i + 1) % n]
            nx, ny = y1 - y0, x0 - x1
            seen = nx * depth[0] + ny * depth[1] > 1e-6
            faces.append(None if not seen else "top" if -ny > abs(nx) * 1.05 else "side")
        self.stroke(INK, width * 2, face)
        self.stroke(INK, width * 2, back)
        for i in range(n):
            if (faces[i] is None) != (faces[i - 1] is None):
                self.stroke(INK, width * 2, [face[i], back[i]], closed=False)
        # Neighbours of one kind are one shape, so no seam shows along a curve.
        first = next(i for i in range(n) if faces[i] != faces[i - 1])
        runs = []
        for i in (j % n for j in range(first, first + n)):
            if runs and runs[-1][0] == faces[i]:
                runs[-1][1].append(i)
            else:
                runs.append((faces[i], [i]))
        near = lambda run: sum((face[i][0] + face[(i + 1) % n][0]) * depth[0] + (face[i][1] + face[(i + 1) % n][1]) * depth[1] for i in run[1]) / len(run[1])
        for kind, edges in sorted((r for r in runs if r[0]), key=near):
            line = edges + [(edges[-1] + 1) % n]
            shape = [face[i] for i in line] + [back[i] for i in reversed(line)]
            if kind == "side" and side is None:
                self.shade(shape)
            else:
                self.fill(top if kind == "top" else side, shape)
        self.fill(front, face)
        self.stroke(INK, width, face)


ARCH = 13.0
FLAME = outline((-4.8, 0), ((-12, -4.5), (-3, -11.5), (-4, -22.5)), ((4, -19), (4.2, -13.5), (3.2, -10)), ((5.2, -11), (6, -13), (5.7, -15.8)),
                ((11.4, -9.5), (11, -2.8), (5.4, 0)), ((2.5, 0.8), (-2.2, 0.8), (-4.8, 0)))
FLAME_CUTS = (
    outline((-3.9, -3.3), ((-6, -6.8), (-0.9, -9.2), (-1.6, -15.5)), ((2, -9.7), (-2.8, -7), (-1.7, -3.1)), ((-2.3, -2.3), (-3.4, -2.4), (-3.9, -3.3))),
    outline((2.1, -3), ((1.6, -5.4), (4.6, -6.6), (5.3, -10)), ((7.3, -6.4), (4.6, -5), (4.9, -3)), ((4.3, -2.2), (2.7, -2.2), (2.1, -3))),
)


def hearth(look, small):
    d = Drawing(look, small)
    c = d.look
    k = 1.12 if small else 1.0
    depth = (6 * k, -5 * k) if small else (9.0, -7.5)
    at = lambda x, y: (50 - depth[0] / 2 + x * k, 52 - depth[1] / 2 + y * k)
    arch = [(1 + ARCH * math.cos(math.pi * i / 24), 13 - ARCH * math.sin(math.pi * i / 24)) for i in range(25)]
    letter = [(-26, -33), (-10, -33), (-10, -13), (7, -13)] + curve((7, -13), (19, -13), (28, -5), (28, 7), 18)
    letter += [(28, 28), (1 + ARCH, 28)] + arch + [(1 - ARCH, 28), (-26, 28)]
    d.solid(letter, at, depth, c["front"], PAPER, None, 1.7)

    # The firebox: a lit wall and floor in front, the dark behind them.
    opening = [at(*p) for p in [(1 - ARCH, 28)] + arch[::-1] + [(1 + ARCH, 28)]]
    d.fill(c["wall"], opening)
    d.fill(c["box"], overlap([(x + 4.2 * k, y - 1.9 * k) for x, y in opening], opening))
    d.stroke(INK, 1.7, opening)

    x, y = at(2.4, 28)
    size = (1.16 if small else 1.08) * k
    lift, burn = (0.0, 1.0) if small else (-3.2, 0.93)
    place = lambda points: [(x + px * burn * size, y - 1.9 * k + (py * burn + lift) * size) for px, py in points]
    d.fill(YELLOW, place(FLAME))
    for shape in FLAME_CUTS:
        d.fill(c["box"], place(shape))
    if not small:
        for degrees, along in ((11, 0.0), (-11, 0.4)):
            log = [(x + px * size, y - 1.9 * k + py * size) for px, py in turned(round_rect(-8, -1.6, 16, 3.2, 1.6), degrees, along, -1.7)]
            d.fill(PAPER, log)
            d.stroke(c["box"], 0.9 * size, log)
    left, right = at(1 - ARCH, 28), at(1 + ARCH, 28)
    d.fill(INK, [(left[0] - 0.85, y - 0.85), (right[0] + 0.85, y - 0.85), (right[0] + 0.85, y + 1.7), (left[0] - 0.85, y + 1.7)])
    return d.shapes


def anvil(look, small):
    d = Drawing(look, small)
    k = 0.86 * (1.06 if small else 1.0)
    depth = (6 * k, -5 * k) if small else (9 * k, -7.5 * k)
    at = lambda x, y: (50 - depth[0] / 2 + x * k, 63 - depth[1] / 2 + y * k)
    body = [(-38, -15)] + curve((-38, -15), (-31, -17.5), (-23, -17.5), (-15, -17.5), 8) + [(-15, -21), (31, -21), (31, -11)]
    body += curve((31, -11), (19, -11), (11, -6), (10, 3)) + curve((10, 3), (10, 10), (15, 13), (24, 14)) + [(24, 21), (9, 21)]
    body += curve((9, 21), (6, 16.5), (-6, 16.5), (-9, 21), 10) + [(-24, 21), (-24, 14)] + curve((-24, 14), (-15, 13), (-10, 10), (-10, 3))
    body += curve((-10, 3), (-12, -6), (-25, -7), (-38, -15))[:-1]
    d.solid(body, at, depth, d.look["front"], PAPER, None, 1.7)

    on_top = lambda x, y: tuple(v + e * 0.22 for v, e in zip(at(x, y), depth))
    d.solid([(-9, -25), (17, -25), (17, -21), (-9, -21)], on_top, (depth[0] * 0.56, depth[1] * 0.56), YELLOW, PALE, AMBER, 1.5)
    if small:
        sparks = [(a, 28 if a != -90 else 31, 3.5) for a in (-150, -90, -30)]
    else:
        sparks = [(-168, 19, 1.5), (-140, 25, 1.9), (-114, 20, 1.6), (-90, 29, 2.1), (-66, 20, 1.6), (-40, 25, 1.9), (-12, 19, 1.5)]
    for degrees, reach, half in sparks:
        spark = [(7, 0), ((7 + reach) / 2, half), (reach, 0), ((7 + reach) / 2, -half)]
        d.fill(ORANGE, [on_top(*p) for p in turned(spark, degrees, 5, -29 if small else -30)])
    return d.shapes


MARKS = {"hearth": hearth, "anvil": anvil}


def svg_shapes(shapes):
    out = []
    number = lambda v: f"{v:.2f}".rstrip("0").rstrip(".")
    for colour, width, closed, points in shapes:
        path = "M" + "L".join(f"{number(x)} {number(y)}" for x, y in points) + ("Z" if closed else "")
        paint = f'fill="{colour}"' if not width else f'fill="none" stroke="{colour}" stroke-width="{number(width)}" stroke-linejoin="round" stroke-linecap="round"'
        if not width and out and out[-1][0] == paint:
            out[-1][1] += path
        else:
            out.append([paint, path])
    return "".join(f'<path {paint} d="{path}"/>' for paint, path in out)


def svg(body, title):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" role="img" aria-label="{title}">{body}</svg>\n'


def switching(mark):
    """A browser tab's icon: paper where the browser is dark, night where it is light, so it always stands out."""
    style = "<style>.d{display:none}@media (prefers-color-scheme:dark){.d{display:inline}.l{display:none}}</style>"
    return style + "".join(f'<g class="{k}">{svg_shapes(MARKS[mark](look, True))}</g>' for k, look in (("l", "night"), ("d", "paper")))


def rust():
    out = ["// Written by docs/brand/make.py: change the marks there.\n", "use crate::Shape;\n"]
    for mark, draw in MARKS.items():
        for look in ("night", "paper"):
            for small in (False, True):
                out.append(f"\n#[rustfmt::skip]\npub const {mark.upper()}_{look.upper()}{'_SMALL' if small else ''}: &[Shape] = &[\n")
                for colour, width, closed, points in draw(look, small):
                    listed = ", ".join(f"({x:.2f}, {y:.2f})" for x, y in points)
                    out.append(f"    Shape {{ color: 0x{colour[1:]}, stroke: {float(width):.2f}, closed: {str(closed).lower()}, points: &[{listed}] }},\n")
                out.append("];\n")
    return "".join(out)


def android():
    """The phone's icon: the same drawing without its tile. Android cuts the icon to a shape of its own, so the
    drawing stays in the middle 66 of 108."""
    body = svg_shapes(hearth("night", False)[2:])
    paths = []
    for paint, path in re.findall(r'<path (.*?) d="(.*?)"/>', body):
        given = dict(re.findall(r'([\w-]+)="(.*?)"', paint))
        if "stroke" in given:
            look = (f'android:strokeColor="{given["stroke"]}" android:strokeWidth="{given["stroke-width"]}" '
                    'android:strokeLineJoin="round" android:strokeLineCap="round"')
        else:
            look = f'android:fillColor="{given["fill"]}"'
        paths.append(f'        <path android:pathData="{path}" {look} />\n')
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n<!-- Written by docs/brand/make.py: change the mark there. -->\n'
        '<vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="108dp" android:height="108dp" '
        'android:viewportWidth="108" android:viewportHeight="108">\n'
        '    <group android:scaleX="0.68" android:scaleY="0.68" android:translateX="19.3" android:translateY="20.3">\n'
        + "".join(paths) + "    </group>\n</vector>\n"
    )


if __name__ == "__main__":
    for mark in MARKS:
        name = mark.capitalize()
        for look in LOOKS:
            file = HERE / (f"{mark}.svg" if look == "night" else f"{mark}-{look}.svg")
            file.write_text(svg(svg_shapes(MARKS[mark](look, False)), name), encoding="utf-8", newline="\n")
        (HERE / f"{mark}-small.svg").write_text(svg(svg_shapes(MARKS[mark]("night", True)), name), encoding="utf-8", newline="\n")
        (HERE / f"{mark}-tab.svg").write_text(svg(switching(mark), name), encoding="utf-8", newline="\n")
    banner = HERE / "hearth-banner.svg"
    before, rest = banner.read_text(encoding="utf-8").split("<!-- mark: written by make.py -->")
    after = rest.split("<!-- /mark -->")[1]
    mark = f'<svg x="84" y="68" width="184" height="184" viewBox="0 0 100 100">{svg_shapes(hearth("night", False))}</svg>'
    banner.write_text(f"{before}<!-- mark: written by make.py -->\n  {mark}\n  <!-- /mark -->{after}", encoding="utf-8", newline="\n")
    RUST.write_text(rust(), encoding="utf-8", newline="\n")
    PHONE.write_text(android(), encoding="utf-8", newline="\n")
