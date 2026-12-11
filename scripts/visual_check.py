#!/usr/bin/env python3
"""Verificação visual: renderiza os SVGs golden e compara com o raster de
referência, reportando RMSE e tamanho. Uso:

    python3 scripts/visual_check.py

Requer cairosvg, numpy e Pillow (venv em /tmp/vtenv).
"""
import io
import os
import sys

import numpy as np
from PIL import Image
import cairosvg

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GOLDEN = os.path.join(ROOT, "crates", "vector", "tests", "golden")


def make_circle(size, radius, color):
    im = np.zeros((size, size, 4), dtype=np.uint8)
    c = size / 2.0
    for y in range(size):
        for x in range(size):
            dx = x + 0.5 - c
            dy = y + 0.5 - c
            if dx * dx + dy * dy <= radius * radius:
                im[y, x] = color
    return im


def make_ring(size, outer, inner, color):
    im = np.zeros((size, size, 4), dtype=np.uint8)
    c = size / 2.0
    for y in range(size):
        for x in range(size):
            dx = x + 0.5 - c
            dy = y + 0.5 - c
            d = (dx * dx + dy * dy) ** 0.5
            if inner <= d <= outer:
                im[y, x] = color
    return im


def flat(a):
    al = a[..., 3:4] / 255.0
    return a[..., :3] * al + 255.0 * (1 - al)


def rmse(png_arr, svg_path):
    h, w = png_arr.shape[:2]
    rendered = cairosvg.svg2png(
        bytestring=open(svg_path, "rb").read(), output_width=w, output_height=h
    )
    b = np.asarray(Image.open(io.BytesIO(rendered)).convert("RGBA"), dtype=np.float64)
    return float(np.sqrt(((flat(png_arr.astype(np.float64)) - flat(b)) ** 2).mean()))


CASES = [
    ("circle", make_circle(96, 40.0, [220, 40, 40, 255]), 12.0),
    ("donut", make_ring(72, 30.0, 14.0, [30, 60, 220, 255]), 16.0),
    ("nodejs", None, 8.0),
]

ok = True
for name, img, budget in CASES:
    svg_path = os.path.join(GOLDEN, name + ".svg") if name != "nodejs" else os.path.join(ROOT, "docs", name + ".svg")
    png_path = os.path.join(ROOT, "docs", name + ".png")
    if not os.path.exists(svg_path):
        print(f"{name}: SVG ausente")
        ok = False
        continue
    if img is None:
        img = np.asarray(Image.open(png_path).convert("RGBA"))
    r = rmse(img, svg_path)
    size = os.path.getsize(svg_path)
    status = "OK" if r <= budget else "FAIL"
    if r > budget:
        ok = False
    print(f"{name}: rmse={r:.3f} (budget {budget}) size={size}B {status}")

sys.exit(0 if ok else 1)
