# SPDX-License-Identifier: MIT
"""apps/sampler/fonts.rs: the two sizes of Barlow the kit doesn't have, made by fm1-base's
tools/gen_font.py and tools/c_tables.py: sampler_fonts.py FM1_BASE_DIR"""
from pathlib import Path
import os
import re
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
out = root/'apps/sampler/fonts.rs'
with tempfile.TemporaryDirectory() as folder:
    header = Path(folder)/'font.h'
    subprocess.run([sys.executable, Path(sys.argv[1])/'tools/gen_font.py', header], check=True,
                   env={**os.environ, 'FM1_FONT_TRIM': '1', 'FM1_FONT_FULL': 'L'})
    text = header.read_text()
    sizes = ['S', 'L']
    names = [f'FONT_{s}_{t}' for s in sizes for t in ('DATA', 'OFF', 'ADV', 'BW')]
    subprocess.run([sys.executable, root/'tools/c_tables.py', header, out, '--names', *names, '--licence', 'OFL-1.1',
                    '--note', 'Barlow Semi Condensed (SIL Open Font License 1.1, the Barlow Project Authors), in two sizes '
                    'the kit doesn\'t have.\nMade by tools/sampler_fonts.py.'], check=True)
    faces = 'use kit::font::Font;\n\n'
    for s in sizes:
        h, pad, first, last = re.search(rf'felucca_font_t FONT_{s} = \{{ (\d+), (\d+), (\d+), (\d+),', text).groups()
        faces += (f'pub static FONT_{s}: Font = Font {{\n    h: {h}, pad: {pad}, first: {first}, last: {last},\n'
                  f'    adv: &FONT_{s}_ADV, bw: &FONT_{s}_BW, off: &FONT_{s}_OFF, data: &FONT_{s}_DATA,\n}};\n')
    made = out.read_text()
    at = made.index('pub static')
    out.write_text(made[:at]+faces+'\n'+made[at:].replace('pub static', 'static'))
