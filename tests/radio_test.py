# SPDX-License-Identifier: MIT
"""Radio on the computer (tests/radio_host.rs): its DNS, HTTP and lists; connections opened over a network that loses
segments; and the app by its keys on a FAT32 image made by mkfs.fat, with fsck.fat after what changes the card. Needs
dosfstools for the last. With an argument, it keeps the pictures of the screens there, as PPM.
`build/host/radio_host play URL SECONDS [OUT.WAV]` plays a real station, which this doesn't, as it needs one."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

host = build('radio_host')


def run(*args):
    done = subprocess.run([host, *map(str, args)], capture_output=True, text=True, timeout=120)
    if done.returncode:
        sys.exit(f'radio {args[0]}: FAILED\n{done.stdout[-2000:]}{done.stderr[-3000:]}')
    return done.stdout


ways = [(1, 0), (40, 0), (150, 0), (300, 0), (5, 3), (60, 3), (150, 10)]
missing = [t for t in ('mkfs.fat', 'fsck.fat') if not shutil.which(t)]
with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor() as pool:
    tmp = Path(tmp)
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else tmp/'out'
    out.mkdir(parents=True, exist_ok=True)
    jobs = [pool.submit(run, 'check')]+[pool.submit(run, 'tcp', *w) for w in ways]
    if not missing:
        subprocess.run(['mkfs.fat', '-F', '32', '-s', '1', '-C', str(tmp/'card'), str(34*1024)], check=True, capture_output=True)
        jobs.append(pool.submit(run, 'app', tmp/'card', out, tmp/'work'))
    for job in jobs:
        print(job.result(), end='')
print(f'radio: the card SKIPPED: needs {", ".join(missing)}' if missing else 'radio OK')
