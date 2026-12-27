#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Build the vendored TLS library with the same freestanding compiler as m-apps."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser()
parser.add_argument('--cc', required=True)
parser.add_argument('--ar', required=True)
parser.add_argument('--out', required=True)
args, flags = parser.parse_known_args()
out = Path(args.out)
out.mkdir(parents=True, exist_ok=True)
root = Path('third_party/bearssl-0.6')
options = json.dumps([str(Path(args.cc).resolve()), flags])
option_file = out / 'options.json'
rebuild = not option_file.exists() or option_file.read_text() != options
header_time = max(path.stat().st_mtime for path in [
    *root.rglob('*.h'), Path('apps/fwhub/c/string.h'), Path(__file__)
])

def build(source):
    obj = out / ('_'.join(source.parts[3:]) + '.o')
    if rebuild or not obj.exists() or obj.stat().st_mtime < max(source.stat().st_mtime, header_time):
        subprocess.run([args.cc, *flags, '-c', str(source), '-o', str(obj)], check=True)
    return str(obj)

with ThreadPoolExecutor(max_workers=6) as pool:
    objects = list(pool.map(build, sorted((root / 'src').rglob('*.c'))))
subprocess.run([args.ar, 'rcs', str(out) + '.a', *objects], check=True)
option_file.write_text(options)
