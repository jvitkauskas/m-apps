# SPDX-License-Identifier: MIT
"""apps/share/mdns.rs on the computer (tests/share_mdns_host.rs): the questions macOS asks, and bad ones, with overflow
checks and debug assertions."""
from pathlib import Path
import subprocess
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

host = build('share_mdns_host')
result = subprocess.run([host], capture_output=True, text=True, timeout=300)
print(result.stdout, end='')
if result.returncode:
    sys.exit(result.stderr or 'share mdns FAILED')
