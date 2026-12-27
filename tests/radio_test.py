# SPDX-License-Identifier: MIT
"""Radio on the computer (tests/radio_host.rs): its DNS and HTTP, and connections opened over a network that loses
segments. `build/host/radio_host play URL SECONDS [OUT.WAV]` plays a real station, which this doesn't, as it needs one."""
from pathlib import Path
import subprocess
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

result = subprocess.run([build('radio_host')], capture_output=True, text=True, timeout=120)
print(result.stdout, end='')
if result.returncode:
    sys.exit(result.stderr or 'radio FAILED')
