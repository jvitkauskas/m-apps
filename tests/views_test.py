# SPDX-License-Identifier: MIT
"""Draw the launcher's three views on the computer (tests/views_host.rs), with overflow checks, and read and write its
settings. With an argument, it keeps the pictures there, as PPM."""
from pathlib import Path
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import ROOT, build  # noqa: E402

with tempfile.TemporaryDirectory() as folder:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(folder)
    out.mkdir(parents=True, exist_ok=True)
    done = subprocess.run([build('views_host'), out, ROOT/'apps'], capture_output=True, text=True, timeout=120)
    if done.returncode:
        sys.exit(done.stdout+done.stderr)
print('views OK')
