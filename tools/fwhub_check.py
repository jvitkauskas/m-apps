#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Enforce returning-app memory bounds and absence of firmware-writing symbols."""
import argparse
from pathlib import Path
import re
import subprocess
p=argparse.ArgumentParser();p.add_argument('--nm',required=True);p.add_argument('--readelf',required=True);p.add_argument('elf',type=Path)
a=p.parse_args()
symbols=subprocess.run([a.nm,'-C',str(a.elf)],capture_output=True,text=True,check=True).stdout
assert 'core::fmt' not in symbols,'core::fmt linked into RAM app'
assert not re.search(r'platform::flash::(?:wren|unprotect|erase|program)',symbols),'Firmware-writing code linked into downloader'
values={m[2]:int(m[1],16)for m in re.finditer(r'^([0-9a-f]+) \w (__\w+)$',symbols,re.M)}
assert values['__main_stack_top']<=0x1c7f000,'Stack exceeds returning-app RAM'
assert values['__payload_end']<=0x1c7eff8,'Payload exceeds RAM app file limit'
sections=subprocess.run([a.readelf,'-S','--wide',str(a.elf)],capture_output=True,text=True,check=True).stdout
m=re.search(r'\.dma\s+NOBITS\s+([0-9a-fA-F]+)\s+[0-9a-fA-F]+\s+([0-9a-fA-F]+)',sections)
if m:
    start,size=(int(v,16)for v in m.groups());assert start>=0x1c16800 and start+size<=0x1c20000,'DMA outside returning-app RAM'
print(f'Firmware Browser: memory bounds OK; {0x1c7f000-values["__main_stack_top"]} bytes slot headroom; no flash-writing symbols')
