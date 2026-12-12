# SPDX-License-Identifier: MIT
"""apps/share/tcp.rs on the computer (tests/share_tcp_host.rs): data echoed over a network that loses and reorders
segments, and the edges, with overflow checks and debug assertions."""
from pathlib import Path
import subprocess
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

host = build('share_tcp_host')
result = subprocess.run([host], capture_output=True, text=True, timeout=300)
print(result.stdout, end='')
if result.returncode:
    sys.exit(result.stderr or 'share tcp FAILED')
