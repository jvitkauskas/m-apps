# SPDX-License-Identifier: MPL-2.0
# Copyright (C) 2026 Charles Vestal
"""art.rs: Card Share's pictures, and icon.png, drawn with Pillow. `python3 apps/share/art.py`. The SD card, the laptop
and its signs are USB Disk's (apps/usbdisk/art.py). They're kept as runs of one colour, about a tenth of their size, as
this app has little room."""
from pathlib import Path
import importlib.util
import math
from PIL import Image, ImageDraw

HERE = Path(__file__).parent
spec = importlib.util.spec_from_file_location('usbdisk_art', HERE.parent/'usbdisk'/'art.py')
usb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(usb)
S = usb.S
ARC_W, ARC_H = 32, 46


def arc(i):
    """Part i of the waves, opening to the right: the dot, then three arcs. All are the same size, to lie over each other."""
    im = usb.canvas(ARC_W, ARC_H)
    d = ImageDraw.Draw(im)
    cx, cy = 3*S, ARC_H*S//2
    if i == 0:
        d.ellipse((cx-3*S, cy-3*S, cx+3*S-1, cy+3*S-1), fill=usb.WHITE)
    else:
        r = (2+9*i)*S
        d.arc((cx-r, cy-r, cx+r, cy+r), -43, 43, fill=usb.WHITE, width=3*S)
    return im


SPRITES = [(name, make) for name, make in usb.SPRITES if name != 'check']
SPRITES += [(f'wave_{i}', lambda i=i: arc(i)) for i in range(4)]


def emit(name, im):
    im = usb.small(im)
    w, h = im.size
    colours, runs, rows = [], [], []
    px = im.load()
    for y in range(h):
        rows.append(len(runs)//2)
        last = None
        for x in range(w):
            r, g, b, a = px[x, y]
            c = ((r >> 3) << 11 | (g >> 2) << 5 | b >> 3, (a+8)//17)
            if c[1] == 0:
                c = (0, 0)
            if c not in colours:
                colours.append(c)
            if c == last:
                runs[-2] += 1
            else:
                runs += [1, colours.index(c)]
                last = c
    rows.append(len(runs)//2)
    assert len(colours) <= 256, (name, len(colours))

    def lines(vals, n, fmt):
        return ',\n        '.join(', '.join(fmt.format(v) for v in vals[i:i+n]) for i in range(0, len(vals), n))
    pairs = [f'(0x{c:04x}, {a})' for c, a in colours]
    return [f'pub static {name.upper()}: Runs = Runs {{', f'    w: {w},', f'    h: {h},',
            f'    rows: &[\n        {lines(rows, 20, "{}")},\n    ],',
            f'    runs: &[\n        {lines(runs, 24, "{}")},\n    ],',
            f'    colours: &[\n        {lines(pairs, 8, "{}")},\n    ],', '};']


def icon():
    """The SD card with waves coming from it, white on USB Disk's and WiFi's kind of background, in violet."""
    s, n = 4, 176
    top, bottom = (150, 122, 232), (88, 66, 178)
    im = Image.new('RGBA', (n*s, n*s))
    d = ImageDraw.Draw(im)
    for y in range(n*s):
        t = y/(n*s)
        d.line((0, y, n*s, y), fill=tuple(int(a+(b-a)*t) for a, b in zip(top, bottom))+(255,))

    def q(*v):
        return [x*s for x in v]
    white = (255, 255, 255, 255)
    d.rounded_rectangle(q(26, 40, 98, 136), radius=9*s, fill=white)
    cut = int(top[0]+(bottom[0]-top[0])*.27), int(top[1]+(bottom[1]-top[1])*.27), int(top[2]+(bottom[2]-top[2])*.27), 255
    d.polygon([(76*s, 39*s), (99*s, 39*s), (99*s, 62*s)], fill=cut)
    for i in range(4):
        x = 36+i*11
        d.rounded_rectangle(q(x, 50, x+5, 68), radius=2*s, fill=(112, 88, 202, 255))
    cx, cy = 92, 88
    for r in (30, 49, 68):
        d.arc(q(cx-r, cy-r, cx+r, cy+r), -42, 42, fill=white, width=11*s)
        for sign in (-1, 1):
            a = math.radians(42*sign)
            ex, ey = cx+(r-5.5)*math.cos(a), cy+(r-5.5)*math.sin(a)
            d.ellipse(q(ex-5.5, ey-5.5, ex+5.5, ey+5.5), fill=white)
    return im.resize((n, n), Image.LANCZOS)


def main():
    out = ['// SPDX-License-Identifier: MPL-2.0', '//! Made by art.py.', 'use super::Runs;', '']
    for name, make in SPRITES:
        out += emit(name, make())
    (HERE/'art.rs').write_text('\n'.join(out)+'\n')
    icon().save(HERE/'icon.png')


if __name__ == '__main__':
    main()
