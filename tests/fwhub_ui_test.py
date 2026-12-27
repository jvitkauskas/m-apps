# SPDX-License-Identifier: MIT
"""Graphical bounds and production quadrature decoder; no hardware required."""
import os
from pathlib import Path
import subprocess
root=Path(__file__).resolve().parents[1]
out=root/'build/host/fwhub_ui_host'
out.parent.mkdir(parents=True,exist_ok=True)
subprocess.run([os.environ.get('HOST_RUSTC','rustc'),'--edition','2024','-A','dead_code',str(root/'tests/fwhub_ui_host.rs'),'-o',str(out)],check=True)
subprocess.run([out],cwd=root,check=True)
