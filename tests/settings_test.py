# SPDX-License-Identifier: MIT
"""The Settings app on the computer (tests/settings_host.rs), with overflow checks: its screen on both boards, and its
file written and read on a small FAT32 volume. With an argument, it keeps the pictures there, as PPM."""
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402


def blank(clusters=4000, reserved=32, fat_sectors=64):
    """A FAT32 volume with nothing in it, a sector to a cluster."""
    total = reserved+2*fat_sectors+clusters
    image = bytearray(total*512)
    image[:11] = b'\xeb\x58\x90MSDOS5.0'
    struct.pack_into('<HBHBHHBHHHII', image, 11, 512, 1, reserved, 2, 0, 0, 0xf8, 0, 63, 255, 0, total)
    struct.pack_into('<IHHIHH', image, 36, fat_sectors, 0, 0, 2, 1, 6)
    image[82:90] = b'FAT32   '
    image[510:512] = b'\x55\xaa'
    image[512:516], image[512+484:512+488] = b'RRaA', b'rrAa'
    struct.pack_into('<II', image, 512+488, clusters-1, 3)
    image[512+510:1024] = b'\x55\xaa'
    for fat in range(2):
        struct.pack_into('<III', image, (reserved+fat*fat_sectors)*512, 0x0ffffff8, 0x0fffffff, 0x0fffffff)
    return image


with tempfile.TemporaryDirectory() as folder:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(folder)
    out.mkdir(parents=True, exist_ok=True)
    host = build('settings_host')
    card = Path(folder)/'card'
    card.write_bytes(blank())
    for args in (['look', out], ['card', card]):
        done = subprocess.run([host, *args], capture_output=True, text=True, timeout=60)
        if done.returncode:
            sys.exit(f'settings {args[0]}: FAILED\n{done.stdout}{done.stderr}')
print('settings OK')
