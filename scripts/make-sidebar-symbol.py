#!/usr/bin/env python3
"""Writes the "≃" custom SF Symbol that Finder shows next to the domain in its sidebar.

usage: make-sidebar-symbol.py <plain|rounded|circle> <out.svg> [--preview]

Without --preview the output is an SF Symbols template (Ultralight-S, Regular-S, Black-S).
With --preview it is a plain 100x100 SVG of the Regular weight, for design reviews.
The tilde and bar follow MarkGeometry in App/Views/Design/MarkImage.swift (24-point grid).
"""
import math
import sys

CAP_HEIGHT = 70.459
SAMPLES = 40
CAP_SAMPLES = 12
WEIGHTS = {"Ultralight": 0.32, "Regular": 1.0, "Black": 1.9}
COLUMNS = {"Ultralight": 559.0, "Regular": 1391.3, "Black": 2224.0}


def cubic(p0, p1, p2, p3, t):
    u = 1 - t
    return tuple(u**3 * a + 3 * u * u * t * b + 3 * u * t * t * c + t**3 * d for a, b, c, d in zip(p0, p1, p2, p3))


def tilde_points():
    curves = [((4, 10.5), (5.8, 7.5), (8.4, 6.9), (12, 9)), ((12, 9), (15.6, 11.1), (18.2, 10.5), (20, 7.5))]
    points = [cubic(*curves[0], i / SAMPLES) for i in range(SAMPLES)]
    points += [cubic(*curves[1], i / SAMPLES) for i in range(SAMPLES + 1)]
    return points


def bar_points():
    return [(4 + 16 * i / SAMPLES, 17.0) for i in range(SAMPLES + 1)]


def stroke_outline(points, width):
    """A closed outline of a round-capped stroke along an open polyline."""
    half = width / 2

    def normal(i):
        a = points[max(i - 1, 0)]
        b = points[min(i + 1, len(points) - 1)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        length = math.hypot(dx, dy)
        return (-dy / length, dx / length)

    left = [(p[0] + normal(i)[0] * half, p[1] + normal(i)[1] * half) for i, p in enumerate(points)]
    right = [(p[0] - normal(i)[0] * half, p[1] - normal(i)[1] * half) for i, p in enumerate(points)]

    def cap(center, start, sweep_from):
        angle0 = math.atan2(start[1] - center[1], start[0] - center[0])
        return [
            (center[0] + half * math.cos(angle0 + sweep_from * math.pi * k / CAP_SAMPLES),
             center[1] + half * math.sin(angle0 + sweep_from * math.pi * k / CAP_SAMPLES))
            for k in range(1, CAP_SAMPLES)
        ]

    end_cap = cap(points[-1], left[-1], -1)
    start_cap = cap(points[0], right[0], -1)
    return [left + end_cap + right[::-1] + start_cap]


def ring(center, radius_x, radius_y, corner, width):
    """A rounded-rectangle ring as two contours of opposite direction."""

    def contour(rx, ry, r, clockwise):
        cx, cy = center
        corners = [(cx + rx - r, cy - ry + r, -90), (cx + rx - r, cy + ry - r, 0),
                   (cx - rx + r, cy + ry - r, 90), (cx - rx + r, cy - ry + r, 180)]
        points = []
        for x, y, start in corners:
            for k in range(CAP_SAMPLES + 1):
                angle = math.radians(start + 90 * k / CAP_SAMPLES)
                points.append((x + r * math.cos(angle), y + r * math.sin(angle)))
        return points if clockwise else points[::-1]

    half = width / 2
    return [contour(radius_x + half, radius_y + half, corner + half, True),
            contour(radius_x - half, radius_y - half, max(corner - half, 0.01), False)]


def transform(contours, scale, dx, dy):
    return [[(x * scale + dx, y * scale + dy) for x, y in contour] for contour in contours]


def glyph(variant, weight):
    """Contours in symbol units: x from 0, baseline at y 0, up is negative y."""
    factor = WEIGHTS[weight]
    middle = -CAP_HEIGHT / 2
    if variant == "plain":
        scale, stroke = 4.3, 6.8 * factor + 0.6
        side = 3.0
        center_x = 8 * scale + stroke / 2 + side
        contours = []
    else:
        scale, stroke = 2.3, 5.2 * factor + 0.6
        size = 34.0 if variant == "rounded" else 36.0
        corner = 10.0 if variant == "rounded" else size
        side = 6.75
        center_x = size + stroke / 2 + side
        contours = ring((center_x, middle), size, size, corner, stroke)
    mark = stroke_outline(tilde_points(), stroke / scale) + stroke_outline(bar_points(), stroke / scale)
    mark = transform(mark, scale, center_x - 12 * scale, middle - 12.6 * scale)
    contours = contours + mark
    advance = max(x for c in contours for x, _ in c) + side
    return contours, advance


def path_data(contours):
    parts = []
    for contour in contours:
        head, *rest = contour
        parts.append(f"M{head[0]:.3f} {head[1]:.3f}" + "".join(f"L{x:.3f} {y:.3f}" for x, y in rest) + "Z")
    return "".join(parts)


def template(variant):
    guides, symbols = [], []
    for weight, column in COLUMNS.items():
        contours, advance = glyph(variant, weight)
        guides.append(f'<line id="left-margin-{weight}-S" style="fill:none;stroke:#00AEEF;stroke-width:0.5;" x1="{column:.3f}" x2="{column:.3f}" y1="600.785" y2="720.121"/>')
        guides.append(f'<line id="right-margin-{weight}-S" style="fill:none;stroke:#00AEEF;stroke-width:0.5;" x1="{column + advance:.3f}" x2="{column + advance:.3f}" y1="600.785" y2="720.121"/>')
        symbols.append(f'<g id="{weight}-S" transform="matrix(1 0 0 1 {column:.3f} 696)"><path d="{path_data(contours)}"/></g>')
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
    if len(sys.argv) < 3 or sys.argv[1] not in ("plain", "rounded", "circle"):
        sys.exit(__doc__)
    variant, out = sys.argv[1], sys.argv[2]
    text = preview(variant) if "--preview" in sys.argv[3:] else template(variant)
    with open(out, "w") as handle:
        handle.write(text)


if __name__ == "__main__":
    main()
