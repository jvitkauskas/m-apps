# SPDX-License-Identifier: MPL-2.0
# Copyright (C) 2026 Charles Vestal
"""Draw Card Share's screens on the computer (tests/share_look_host.rs), with overflow checks and debug assertions, for
both boards: in strips as the app does, checked against each drawn whole. With an argument, it keeps the pictures there,
as PPM."""
from pathlib import Path
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build as host_build  # noqa: E402

with tempfile.TemporaryDirectory() as folder:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(folder)
    out.mkdir(parents=True, exist_ok=True)
    result = subprocess.run([host_build('share_look_host'), out], capture_output=True, text=True, timeout=120)
    if result.returncode:
        sys.exit(result.stdout+result.stderr)
    shots = {p.stem: p.read_bytes() for p in out.glob('*.ppm')}
    assert len(shots) == 2*23, len(shots)
    for board in '12':
        mine = [data for name, data in shots.items() if name.startswith(board)]
        assert len(set(mine)) == len(mine), 'two of the screens are the same'
print('share look OK')
