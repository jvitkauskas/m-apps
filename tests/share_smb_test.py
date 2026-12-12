# SPDX-License-Identifier: MIT
"""apps/share/smb.rs on the computer (tests/share_smb_host.rs): a guest session over files in memory, with overflow
checks and debug assertions."""
from pathlib import Path
import subprocess
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build  # noqa: E402

host = build('share_smb_host')
result = subprocess.run([host], capture_output=True, text=True, timeout=120)
print(result.stdout, end='')
if result.returncode:
    sys.exit(result.stderr or 'share smb FAILED')
