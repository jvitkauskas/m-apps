# SPDX-License-Identifier: MIT
"""The Files app on the computer (tests/filesapp_host.rs), on FAT32 images made by mkfs.fat: the reader, the app driven by
its keys with fsck.fat after what changes the card, and the power cut during a copy, a move and a delete. Needs
dosfstools and mtools for the last two. With an argument, it keeps the pictures of the screens there, as PPM."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import ROOT, build  # noqa: E402


def wav(seconds, rate=44100, channels=2, bits=16, extra=b''):
    n = int(rate*seconds)
    data = bytearray()
    for i in range(n):
        envelope = max(0.0, 1-(i % (rate//4))/(rate//5))
        v = int(30000*envelope*(1 if i//50 % 2 else -1))
        data += (struct.pack('<h', v) if bits == 16 else struct.pack('<i', v << 8)[:3])*channels
    frame = channels*bits//8
    fmt = b'fmt '+struct.pack('<IHHIIHH', 16, 1, channels, rate, rate*frame, frame, bits)
    body = b'WAVE'+fmt+extra+b'data'+struct.pack('<I', len(data))+bytes(data)
    return b'RIFF'+struct.pack('<I', len(body))+body


def make(folder, image):
    top = folder/'top'
    kits = top/'samples'/'kits'
    (kits/'808 kit'/'deep').mkdir(parents=True)
    (kits/'empty').mkdir()
    (top/'MBOOT').mkdir()
    (top/'MBOOT'/'LAUNCH.BIN').write_bytes(bytes(range(256))*100)
    (top/'README.TXT').write_text((ROOT/'starter'/'README.TXT').read_text()*25+'\nThe very last line.\n')
    (top/'ideas.md').write_text('# Live set\nThree songs, **120 BPM**, no gaps.\n\n## Before the show\n'
                                '- Copy the new loops to `samples`\n- Save a slot\n\n## MIDI\n```\nch 1  drums\nch 2  bass\n```\n')
    (top/'song.mp3').write_bytes(b'\xff\xfb\x90\x00'*1000)
    (top/'.hidden').write_text('x')
    samples = top/'samples'
    (samples/'loop.wav').write_bytes(wav(2))
    (samples/'SMP2.WAV').write_bytes(wav(.5, 48000, 1, 24, b'LIST'+struct.pack('<I', 5)+b'abcde\0'))
    (samples/'SMP10.WAV').write_bytes(wav(.2, 22050, 1))
    (samples/'Kick from the radio.wav').write_bytes(wav(.7))
    (samples/'not a wav.wav').write_text('no')
    for i in range(12):
        (kits/'808 kit'/f'a long name for a sound {i}.wav').write_bytes(bytes([i])*(700*i))
    (kits/'808 kit'/'deep'/'in.txt').write_text('deep')
    subprocess.run(['mkfs.fat', '-F', '32', '-s', '1', '-C', str(image), str(34*1024)], check=True, capture_output=True)
    env = {**os.environ, 'MTOOLS_SKIP_CHECK': '1', 'LC_ALL': 'C.UTF-8'}
    subprocess.run(['mcopy', '-s', '-i', image, *sorted(top.iterdir()), '::/'], check=True, env=env)


host = build('filesapp_host')


def run(*args):
    done = subprocess.run([host, *map(str, args)], capture_output=True, text=True, timeout=600, cwd=ROOT)
    if done.returncode:
        sys.exit(f'files app {args[0]}: FAILED\n{done.stdout[-2000:]}{done.stderr[-3000:]}')
    return done.stdout


missing = [t for t in ('mkfs.fat', 'fsck.fat', 'mcopy') if not shutil.which(t)]
with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor() as pool:
    tmp = Path(tmp)
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else tmp/'out'
    out.mkdir(parents=True, exist_ok=True)
    jobs = [pool.submit(run, 'text')]
    if not missing:
        make(tmp, tmp/'card')
        jobs += [pool.submit(run, 'keys', tmp/'card', out, tmp/'a'), pool.submit(run, 'cuts', tmp/'card', tmp/'b')]
    for job in jobs:
        print(job.result(), end='')
print(f'files app: the card SKIPPED: needs {", ".join(missing)}' if missing else 'files app OK')
