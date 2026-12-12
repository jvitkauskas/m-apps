# SPDX-License-Identifier: MIT
"""apps/share's card (cardfs.rs over c/share_fs.c and FatFs) on the computer (tests/share_card_host.rs), on images made
by mkfs.fat, which fsck.fat checks after; mtools reads a file back. Needs dosfstools, mtools and a C compiler (the
host's cc); without them, says so and passes."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

missing = [t for t in ('mkfs.fat', 'fsck.fat', 'mtype', 'cc') if not shutil.which(t)]
if missing:
    print(f'share card SKIPPED: needs {", ".join(missing)}')
    sys.exit(0)
host = build('share_card_host')
with tempfile.TemporaryDirectory() as tmp:
    card, full = Path(tmp)/'card.img', Path(tmp)/'full.img'
    # FAT32 with clusters of 1 KiB (FatFs takes a volume as FAT32 from 65526 clusters), and a 2 MiB FAT12 to fill.
    for image, mb, args in ((card, 80, ['-F', '32', '-s', '2']), (full, 2, ['-F', '12'])):
        with open(image, 'wb') as f:
            f.truncate(mb << 20)
        subprocess.run(['mkfs.fat', *args, str(image)], check=True, capture_output=True)
    result = subprocess.run([host, card, full], capture_output=True, text=True, timeout=120)
    print(result.stdout, end='')
    if result.returncode:
        sys.exit(result.stderr or 'share card FAILED')
    for image in (card, full):
        fsck = subprocess.run(['fsck.fat', '-n', str(image)], capture_output=True, text=True)
        if fsck.returncode:
            sys.exit(f'share card: fsck.fat found problems in {image.name}\n{fsck.stdout}{fsck.stderr}')
    got = subprocess.run(['mtype', '-i', str(full), '::small.txt'], capture_output=True)
    if got.stdout != b'hello':
        sys.exit(f'share card: mtools read {got.stdout!r} from small.txt')
    print('  fsck.fat: both images clean; mtools reads them')
