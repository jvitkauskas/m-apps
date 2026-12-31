# SPDX-License-Identifier: MIT
"""kit/fat.rs on a second device (tests/fat_blocks_host.rs): a drive image with a folder of WAVs, mounted through its
own fat::Blocks beside the card simulator's image. Checks the listing, a file's bytes, and that the card and the
drive don't mix. Needs dosfstools and mtools; without them, says so and passes."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

missing = [t for t in ('mkfs.fat', 'mcopy', 'mmd') if not shutil.which(t)]
if missing:
    print(f'fat blocks SKIPPED: needs {", ".join(missing)}')
    sys.exit(0)
host = build('fat_blocks_host')
ENV = {**os.environ, 'MTOOLS_SKIP_CHECK': '1', 'LC_ALL': 'C.UTF-8'}


def make(path, mib):
    subprocess.run(['mkfs.fat', '-F', '32', '-s', '8', '-C', str(path), str(mib*1024)], check=True, capture_output=True)


def m(*args):
    subprocess.run(list(args), check=True, capture_output=True, env=ENV)


with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    card, drive, out = tmp/'card', tmp/'drive', tmp/'out'
    make(card, 34)
    make(drive, 64)
    (tmp/'ONCARD.TXT').write_bytes(b'card only')
    m('mcopy', '-i', card, tmp/'ONCARD.TXT', '::/')
    m('mmd', '-i', drive, '::/SAMPLES', '::/SAMPLES/KICKS')
    files = {}
    for i in range(1, 4):
        data = os.urandom(1000 * 97 * i + 13)          # odd sizes: partial last sectors
        p = tmp/f'KICK{i}.WAV'
        p.write_bytes(data)
        files[p.name] = data
        m('mcopy', '-i', drive, p, '::/SAMPLES/KICKS/')
    big = os.urandom(3 * 1024 * 1024 + 7)               # several clusters, a run of sectors
    (tmp/'LONG.WAV').write_bytes(big)
    files['LONG.WAV'] = big
    m('mcopy', '-i', drive, tmp/'LONG.WAV', '::/SAMPLES/KICKS/')

    for name, data in files.items():
        done = subprocess.run([host, card, drive, 'SAMPLES/KICKS', name, out], capture_output=True, text=True, env=ENV)
        if done.returncode:
            sys.exit(f'fat blocks {name}: FAILED\n{done.stdout[-2000:]}{done.stderr[-3000:]}')
        got = out.read_bytes()
        if hashlib.sha256(got).digest() != hashlib.sha256(data).digest():
            sys.exit(f'fat blocks: {name}: bytes differ ({len(got)} vs {len(data)})')
        text = done.stdout
        if 'drive: 4 files' not in text or 'card: 1 files' not in text or 'ONCARD.TXT' not in text:
            sys.exit(f'fat blocks: listing wrong:\n{text}')
        if 'ONCARD' in text.split('card:')[0]:
            sys.exit('fat blocks: the card\'s file showed on the drive')
    print(text.strip().splitlines()[-1])
    print('fat blocks OK')
