# SPDX-License-Identifier: MIT
"""kit/msc.rs on this computer (tests/msc_host.rs): the Bulk-Only Transport protocol against a fake drive, then FAT
images read through it. The images come from mkfs.fat and mtools, the way fm1-usb-stick makes its (tests/mkimage.sh):
a /TRACKS folder with a long-named 70 000-byte file and a short 1 000-byte one, byte i = (i*7 + (i>>8)) & 0xFF, on a
plain FAT32 volume and on one behind an MBR partition. Needs dosfstools and mtools; without them, says so and passes."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

missing = [t for t in ('mkfs.fat', 'mcopy', 'mmd', 'sfdisk') if not shutil.which(t)]
if missing:
    print(f'msc SKIPPED: needs {", ".join(missing)}')
    sys.exit(0)
host = build('msc_host')
ENV = {**os.environ, 'MTOOLS_SKIP_CHECK': '1', 'LC_ALL': 'C.UTF-8'}


def run(*args):
    done = subprocess.run([host, *map(str, args)], capture_output=True, text=True, timeout=600, env=ENV)
    if done.returncode:
        sys.exit(f'msc {args}: FAILED\n{done.stdout[-2000:]}{done.stderr[-3000:]}')
    return done.stdout


print(run('proto').strip())
pattern = lambda n: bytes((i * 7 + (i >> 8)) & 0xFF for i in range(n))
with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    (tmp/'long.bin').write_bytes(pattern(70000))
    (tmp/'short.bin').write_bytes(pattern(1000))
    (tmp/'big.bin').write_bytes(pattern(600000))

    def fill(img, offset=0):
        at = f'{img}@@{offset}' if offset else str(img)
        subprocess.run(['mkfs.fat', '-F', '32', '-n', 'DRIVE32', '--offset', str(offset // 512), str(img)] if offset
                       else ['mkfs.fat', '-F', '32', '-n', 'DRIVE32', str(img)], check=True, capture_output=True)
        subprocess.run(['mmd', '-i', at, '::/TRACKS'], check=True, capture_output=True, env=ENV)
        subprocess.run(['mcopy', '-i', at, tmp/'long.bin', '::/TRACKS/Track One 130bpm.wav'], check=True, capture_output=True, env=ENV)
        subprocess.run(['mcopy', '-i', at, tmp/'short.bin', '::/TRACKS/TRACK002.WAV'], check=True, capture_output=True, env=ENV)
        subprocess.run(['mcopy', '-i', at, tmp/'big.bin', '::/TRACKS/BIG.WAV'], check=True, capture_output=True, env=ENV)

    # a plain volume, and one behind an MBR with the partition at 1 MiB
    plain, mbr = tmp/'f32.img', tmp/'mbr.img'
    subprocess.run(['truncate', '-s', '64M', plain], check=True)
    fill(plain)
    subprocess.run(['truncate', '-s', '66M', mbr], check=True)
    subprocess.run(['sfdisk', '-q', str(mbr)], input='label: dos\nstart=2048, type=c\n', text=True, check=True, capture_output=True)
    fill(mbr, 2048 * 512)

    out = tmp/'out'
    for img in (plain, mbr):
        for name, data in (('TRACK002.WAV', pattern(1000)), ('TRACKO~1.WAV', pattern(70000)), ('BIG.WAV', pattern(600000))):
            text = run('fat', img, 'TRACKS', name, out)
            if out.read_bytes() != data:
                sys.exit(f'msc: {img.name} {name}: bytes differ')
            if 'drive: 3 files' not in text or 'Track One 130bpm.wav 70000' not in text:
                sys.exit(f'msc: {img.name}: listing wrong:\n{text}')
            if 'failed 0 recovered 0' not in text:
                sys.exit(f'msc: {img.name} {name}: errors on the wire:\n{text}')
        print(f'{img.name}: {text.strip().splitlines()[-1]}')
print('msc OK')
