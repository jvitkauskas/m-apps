# SPDX-License-Identifier: MIT
"""Joining a WiFi network over a weak signal (tests/wifi_join_host.rs), with overflow checks and debug assertions."""
from pathlib import Path
import subprocess
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build as host_build  # noqa: E402

result = subprocess.run([host_build('wifi_join_host')], capture_output=True, text=True, timeout=60)
if result.returncode or result.stdout != 'OK\n':
    sys.exit(result.stdout+result.stderr)
print('wifi join OK')
