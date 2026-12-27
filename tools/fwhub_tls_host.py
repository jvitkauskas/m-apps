#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Build the production BearSSL wrapper as a host library for socket-based verification tests."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import sys
out=Path('build/host/fwhub-tls');out.mkdir(parents=True,exist_ok=True)
root=Path('third_party/bearssl-0.6')
flags=['-O2','-fPIC','-DBR_USE_UNIX_TIME=0','-DBR_RDRAND=0','-DBR_USE_URANDOM=0','-DBR_LOMUL=1','-I'+str(root/'inc'),'-I'+str(root/'src')]
def build(src):
    obj=out/('_'.join(src.parts)+'.o')
    newest=max(src.stat().st_mtime,Path('apps/fwhub/c/roots.h').stat().st_mtime,Path(__file__).stat().st_mtime)
    if not obj.exists() or obj.stat().st_mtime<newest:
        subprocess.run(['cc',*flags,'-c',str(src),'-o',str(obj)],check=True)
    return obj
with ThreadPoolExecutor(max_workers=6)as pool:objs=list(pool.map(build,[*sorted((root/'src').rglob('*.c')),Path('apps/fwhub/c/tls.c')]))
lib=out/('tls.dylib' if sys.platform=='darwin' else 'tls.so')
subprocess.run(['cc','-dynamiclib' if sys.platform=='darwin' else '-shared',*map(str,objs),'-o',str(lib)],check=True)
print(lib)
