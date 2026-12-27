#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Draw M-Deck's original launcher icon; run tools/icon.py to encode its QOI."""
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[1]
SCALE = 4
COLORS = {'bg': '#151213', 'panel': '#221e1f', 'cyan': '#42f5f5',
          'pink': '#f4c0cb', 'mint': '#5fe3a1', 'border': '#3a3435'}
image = Image.new('RGB', (44 * SCALE, 44 * SCALE), COLORS['bg'])
draw = ImageDraw.Draw(image)

def card(box, color):
    draw.rounded_rectangle(tuple(v * SCALE for v in box), radius=3*SCALE,
                           fill=COLORS['panel'], outline=COLORS[color], width=SCALE)

card((15, 6, 37, 31), 'pink')
card((11, 10, 34, 35), 'border')
card((6, 14, 31, 38), 'cyan')
draw.line([(10*SCALE, 19*SCALE), (17*SCALE, 19*SCALE)], fill=COLORS['pink'], width=SCALE)
wave = [(10,28),(13,28),(15,24),(18,32),(21,25),(23,28),(27,28)]
draw.line([(x*SCALE,y*SCALE) for x,y in wave], fill=COLORS['mint'], width=2*SCALE, joint='curve')
image.save(ROOT / 'apps/fwhub/icon.png')
