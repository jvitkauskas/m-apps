# SPDX-License-Identifier: MIT
"""The sampler on the computer (tests/sampler_host.rs), with overflow checks and debug assertions: its USB answers, its
ring and editing; takes recorded onto a FAT32 image, whose WAVs are read here; and its screens. With an argument, it
keeps the pictures there, as PPM."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build as host_build  # noqa: E402


def frame(n):
    return n*7 % 20001-10000, n*13 % 16001-8000


def wav(data):
    """The chunks, checked: (channels, samples)."""
    assert data[:4] == b'RIFF' and data[8:12] == b'WAVE'
    assert struct.unpack_from('<I', data, 4)[0] == len(data)-8
    chunks, at = {}, 12
    while at < len(data):
        size = struct.unpack_from('<I', data, at+4)[0]
        chunks[data[at:at+4]] = data[at+8:at+8+size]
        assert at+8+size <= len(data)
        at += 8+size+(size & 1)
    kind, channels, rate, per_second, align, bits = struct.unpack('<HHIIHH', chunks[b'fmt '])
    assert (kind, rate, per_second, align, bits) == (1, 44100, 44100*channels*2, channels*2, 16)
    sound = chunks[b'data']
    samples = struct.unpack(f'<{len(sound)//2}h', sound)
    return channels, samples


def card(host, tmp):
    image = tmp/'card'
    with open(image, 'wb') as f:
        f.truncate(80 << 20)
    subprocess.run(['mformat', '-F', '-c', '1', '-i', image, '::'], check=True, capture_output=True)
    run(host, 'card', image)
    out = tmp/'got'
    out.mkdir()
    subprocess.run(['mcopy', '-s', '-n', '-i', image, '::/samples', out], check=True, capture_output=True)
    files = {p.name.upper(): p.read_bytes() for p in (out/'samples').iterdir()}
    assert sorted(files) == ['LONG HI-HAT, LOUD.WAV']+[f'SMP{i:03}.WAV' for i in range(1, 6)], sorted(files)
    files['SMP006.WAV'] = files['LONG HI-HAT, LOUD.WAV']
    n = 100_003
    clip = lambda v: max(-32768, min(32767, v))
    # start, end, mono, normalize: as in sampler_host.rs
    for i, (start, end, mono, normalize) in enumerate([
            (0, n, 0, 0), (12_345, 77_778, 0, 0), (0, n, 1, 0), (1, 50_000, 1, 1), (0, n, 0, 1), (0, n, 0, 0)]):
        channels, samples = wav(files[f'SMP{i+1:03}.WAV'])
        gain = 32000*4096//10000 if normalize else 4096
        want = []
        for k in range(start, end):
            left, right = frame(k)
            want += [clip((left+right >> 1)*gain >> 12)] if mono else [clip(left*gain >> 12), clip(right*gain >> 12)]
        assert channels == (1 if mono else 2)
        assert list(samples) == want, f'SMP{i+1:03}: the sound is not what was recorded'


def screens(host, out):
    out.mkdir(parents=True, exist_ok=True)
    run(host, 'screens', out)
    shots = {p.stem: p.read_bytes() for p in out.glob('*.ppm')}
    assert len(shots) == 25 and len(set(shots.values())) == 25, sorted(shots)


def run(host, *args):
    done = subprocess.run([host, *map(str, args)], capture_output=True, text=True, timeout=120)
    if done.returncode:
        sys.exit(f'sampler {args[0]}: FAILED\n{done.stdout[-2000:]}{done.stderr[-3000:]}')
    print(done.stdout.removesuffix('OK\n'), end='')


with tempfile.TemporaryDirectory() as folder, ThreadPoolExecutor() as pool:
    folder = Path(folder)
    program = host_build('sampler_host')
    parts = [pool.submit(run, program, 'logic'),
             pool.submit(screens, program, Path(sys.argv[1]) if len(sys.argv) > 1 else folder/'screens')]
    if shutil.which('mformat') and shutil.which('mcopy'):
        parts.append(pool.submit(card, program, folder))
    else:
        print('sampler card SKIPPED: needs mtools')
    for part in parts:
        part.result()
print('sampler OK')
