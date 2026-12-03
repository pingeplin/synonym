#!/usr/bin/env python3
"""Writes the "≃" custom SF Symbol that Finder shows next to the domain in its sidebar.

usage: make-sidebar-symbol.py <plain|rounded|circle> <out.svg> [--preview]

Without --preview the output is an SF Symbols template (Ultralight-S, Regular-S, Black-S).
With --preview it is a square SVG of the Regular weight, for design reviews.
The tilde and bar follow MarkGeometry in App/Views/Design/MarkImage.swift (24-point grid).
"""
import math
import sys
from collections import namedtuple

CAP_HEIGHT = 70.459
CURVE_SAMPLES = 40
ARC_SAMPLES = 12
MARK_CENTER = (12.0, 12.6)
STROKE_BASE = 0.6

# Finder distorts a symbol whose image box is not square. macOS makes the box as tall as the ink
# plus PADDING above and below (measured with NSImage(symbolName:bundle:)), so the side margins
# give the box the same width.
PADDING = 6.75

Weight = namedtuple("Weight", "factor column")
WEIGHTS = {
    "Ultralight": Weight(0.32, 559.0),
    "Regular": Weight(1.0, 1391.3),
    "Black": Weight(1.9, 2224.0),
}

Variant = namedtuple("Variant", "scale stroke ring_size ring_corner")
VARIANTS = {
    "plain": Variant(4.3, 6.8, None, None),
    "rounded": Variant(2.3, 5.2, 34.0, 10.0),
    "circle": Variant(2.3, 5.2, 36.0, 36.0),
}


def cubic(p0, p1, p2, p3, t):
    u = 1 - t
    return tuple(u**3 * a + 3 * u * u * t * b + 3 * u * t * t * c + t**3 * d for a, b, c, d in zip(p0, p1, p2, p3))


def tilde_points():
    curves = [((4, 10.5), (5.8, 7.5), (8.4, 6.9), (12, 9)), ((12, 9), (15.6, 11.1), (18.2, 10.5), (20, 7.5))]
    points = [cubic(*curves[0], i / CURVE_SAMPLES) for i in range(CURVE_SAMPLES)]
    return points + [cubic(*curves[1], i / CURVE_SAMPLES) for i in range(CURVE_SAMPLES + 1)]


BAR_POINTS = [(4.0, 17.0), (20.0, 17.0)]


def stroke_outline(points, width):
    """A closed outline of a round-capped stroke along an open polyline."""
    half = width / 2

    def normal(i):
        a, b = points[max(i - 1, 0)], points[min(i + 1, len(points) - 1)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        length = math.hypot(dx, dy)
        return -dy / length, dx / length

    normals = [normal(i) for i in range(len(points))]
    left = [(x + nx * half, y + ny * half) for (x, y), (nx, ny) in zip(points, normals)]
    right = [(x - nx * half, y - ny * half) for (x, y), (nx, ny) in zip(points, normals)]

    def cap(center, start):
        angle0 = math.atan2(start[1] - center[1], start[0] - center[0])
        return [(center[0] + half * math.cos(angle0 - math.pi * k / ARC_SAMPLES),
                 center[1] + half * math.sin(angle0 - math.pi * k / ARC_SAMPLES))
                for k in range(1, ARC_SAMPLES)]

    return [left + cap(points[-1], left[-1]) + right[::-1] + cap(points[0], right[0])]


def ring(center, size, corner, width):
    """A rounded-square ring as two contours of opposite direction."""

    def contour(r_box, r_corner, clockwise):
        cx, cy = center
        inset = r_box - r_corner
        corners = [(cx + inset, cy - inset, -90), (cx + inset, cy + inset, 0),
                   (cx - inset, cy + inset, 90), (cx - inset, cy - inset, 180)]
        points = [(x + r_corner * math.cos(math.radians(start + 90 * k / ARC_SAMPLES)),
                   y + r_corner * math.sin(math.radians(start + 90 * k / ARC_SAMPLES)))
                  for x, y, start in corners for k in range(ARC_SAMPLES + 1)]
        return points if clockwise else points[::-1]

    half = width / 2
    return [contour(size + half, corner + half, True), contour(size - half, corner - half, False)]


def transform(contours, scale, dx, dy):
    return [[(x * scale + dx, y * scale + dy) for x, y in contour] for contour in contours]


def glyph(variant, weight):
    """Contours in symbol units, centred in the image box: baseline at y 0, up is negative y."""
    shape, metrics = VARIANTS[variant], WEIGHTS[weight]
    stroke = shape.stroke * metrics.factor + STROKE_BASE
    center = (0.0, -CAP_HEIGHT / 2)
    contours = ring(center, shape.ring_size, shape.ring_corner, stroke) if shape.ring_size else []
    mark = stroke_outline(tilde_points(), stroke / shape.scale) + stroke_outline(BAR_POINTS, stroke / shape.scale)
    dx, dy = center[0] - MARK_CENTER[0] * shape.scale, center[1] - MARK_CENTER[1] * shape.scale
    contours += transform(mark, shape.scale, dx, dy)
    xs = [x for contour in contours for x, _ in contour]
    ys = [y for contour in contours for _, y in contour]
    advance = max(max(xs) - min(xs), max(ys) - min(ys)) + 2 * PADDING
    return transform(contours, 1, advance / 2 - (max(xs) + min(xs)) / 2, 0), advance


def path_data(contours):
    return "".join(
        f"M{x0:.3f} {y0:.3f}" + "".join(f"L{x:.3f} {y:.3f}" for x, y in rest) + "Z"
        for (x0, y0), *rest in contours
    )


def margin(side, weight, x):
    return f'<line id="{side}-margin-{weight}-S" style="fill:none;stroke:#00AEEF;stroke-width:0.5;" x1="{x:.3f}" x2="{x:.3f}" y1="600.785" y2="720.121"/>'


def template(variant):
    guides, symbols = [], []
    for weight, metrics in WEIGHTS.items():
        contours, advance = glyph(variant, weight)
        guides += [margin("left", weight, metrics.column), margin("right", weight, metrics.column + advance)]
        symbols.append(f'<g id="{weight}-S" transform="matrix(1 0 0 1 {metrics.column:.3f} 696)"><path d="{path_data(contours)}"/></g>')
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
<svg version="1.1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="3300" height="2200">
<g id="Notes">
<text id="template-version" style="stroke:none;fill:black;font-family:sans-serif;font-size:13;" transform="matrix(1 0 0 1 3036 1933)">Template v.3.0</text>
<text id="descriptive-name" style="stroke:none;fill:black;font-family:sans-serif;font-size:13;" transform="matrix(1 0 0 1 3036 1950)">synonym.mark.{variant}</text>
</g>
<g id="Guides">
<line id="Baseline-S" style="fill:none;stroke:#27AAE1;stroke-width:0.5;" x1="263" x2="3036" y1="696" y2="696"/>
<line id="Capline-S" style="fill:none;stroke:#27AAE1;stroke-width:0.5;" x1="263" x2="3036" y1="625.541" y2="625.541"/>
<line id="Baseline-M" style="fill:none;stroke:#27AAE1;stroke-width:0.5;" x1="263" x2="3036" y1="1126" y2="1126"/>
<line id="Capline-M" style="fill:none;stroke:#27AAE1;stroke-width:0.5;" x1="263" x2="3036" y1="1055.54" y2="1055.54"/>
<line id="Baseline-L" style="fill:none;stroke:#27AAE1;stroke-width:0.5;" x1="263" x2="3036" y1="1556" y2="1556"/>
<line id="Capline-L" style="fill:none;stroke:#27AAE1;stroke-width:0.5;" x1="263" x2="3036" y1="1485.54" y2="1485.54"/>
{chr(10).join(guides)}
</g>
<g id="Symbols">
{chr(10).join(symbols)}
</g>
</svg>
"""


def preview(variant):
    contours, advance = glyph(variant, "Regular")
    top = -CAP_HEIGHT / 2 - advance / 2
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 {top:.3f} {advance:.3f} {advance:.3f}">'
            f'<path fill="currentColor" fill-rule="nonzero" d="{path_data(contours)}"/></svg>\n')


def main():
    if len(sys.argv) < 3 or sys.argv[1] not in VARIANTS:
        sys.exit(__doc__)
    variant, out = sys.argv[1], sys.argv[2]
    text = preview(variant) if "--preview" in sys.argv[3:] else template(variant)
    with open(out, "w") as handle:
        handle.write(text)


if __name__ == "__main__":
    main()
