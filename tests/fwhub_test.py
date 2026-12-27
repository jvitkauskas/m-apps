# SPDX-License-Identifier: MIT
"""Production code on FAT images: version retention, verification and every-write power loss recovery."""
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile
from host import build
EXE=build('fwhub_host')
subprocess.run([EXE],check=True)
def blank(clusters=8192):
    fat_sectors=(clusters+2+127)//128
    img=bytearray((1+fat_sectors+clusters)*512)
    struct.pack_into('<HBHB',img,11,512,1,1,1)
    struct.pack_into('<IIHHIH',img,32,len(img)//512,fat_sectors,0,0,2,0)
    img[82:90]=b'FAT32   ';img[510:512]=b'\x55\xaa'
    struct.pack_into('<III',img,512,0xffffff8,0xfffffff,0xfffffff)
    return img
def run(image,mode,*args,cut=-1,ok=(0,)):
    r=subprocess.run([EXE,str(image),str(cut),mode,*map(str,args)],capture_output=True,text=True)
    assert r.returncode in ok,(mode,r.returncode,r.stdout,r.stderr)
    return r
with tempfile.TemporaryDirectory(prefix='fwhub-') as d:
    d=Path(d);image=d/'card.img';image.write_bytes(blank())
    run(image,'init');base=image.read_bytes()
    run(image,'bad-hash',ok=(3,));assert 'files 0' in run(image,'inspect').stdout
    image.write_bytes(base);r=run(image,'download','1.0');assert 'files 1' in run(image,'inspect').stdout
    first=image.read_bytes();run(image,'download','2.0');out=run(image,'inspect').stdout
    assert 'files 2' in out and 'package Test Firmware 1.0' in out and 'package Test Firmware 2.0' in out,out
    latest=image.read_bytes()
    for action in ('read-error','write-error'):
        image.write_bytes(latest);run(image,action,ok=(3,));assert 'files 2' in run(image,'inspect').stdout
    image.write_bytes(latest)
    run(image,'favourite');assert 'favourites 1' in run(image,'inspect').stdout
    run(image,'favourite');assert 'favourites 0' in run(image,'inspect').stdout
    run(image,'clock');assert 'clock 1797292842' in run(image,'inspect').stdout
    run(image,'full');assert 'files 2' in run(image,'inspect').stdout
    fw=dict(id='test',name='Zebra',installs=9000,repo='maker/project',version='1',product='FM-1_123',tag='v1',size=1025,sha256='a'*64,devices=['m-vave-fm-1'])
    src=d/'catalog.json';src.write_text(json.dumps(dict(license=dict(license='CC-BY-4.0'),firmwares=[fw,dict(fw,id='second',name='Alpha',installs=1)])));
    run(image,'catalog',src);out=run(image,'inspect').stdout;assert 'catalog 2' in out and 'first Alpha' in out and 'popular Zebra installs 9000' in out,out
    catalog_base=image.read_bytes();src.write_text(json.dumps(dict(license=dict(license='CC-BY-4.0'),firmwares=[fw,fw])));run(image,'catalog',src,ok=(3,));assert 'catalog 2' in run(image,'inspect').stdout
    # A failed catalogue must not replace the old one, including for power cuts at publication.
    src.write_text(json.dumps(dict(license=dict(license='CC-BY-4.0'),firmwares=[dict(fw,name='New')])));
    for mode,args,initial in [('download',['3.0'],latest),('favourite',[],latest),('clock',[],latest),('catalog',[src],catalog_base)]:
        image.write_bytes(initial);r=run(image,mode,*args);writes=int(re.search(r'writes (\d+)',r.stdout)[1]);
        for cut in range(writes):
            image.write_bytes(initial);run(image,mode,*args,cut=cut,ok=(0,42));out=run(image,'inspect').stdout
            # inspect reads and verifies every published package; an old version must survive all cuts.
            assert 'package Test Firmware 1.0' in out and 'package Test Firmware 2.0' in out,(mode,cut,out)
            if mode=='download': assert 'files 2' in out or 'files 3' in out,(cut,out)
            if mode=='catalog': assert 'catalog 1' in out or 'catalog 2' in out,(cut,out)
        print(f'fwhub {mode}: {writes} power cuts OK')
    # Delete one selected version, preserving other versions, favourites and backups.
    image.write_bytes(latest);run(image,'favourite');run(image,'backup','H0000002');delete_base=image.read_bytes()
    r=run(image,'delete','2.0');writes=int(re.search(r'writes (\d+)',r.stdout)[1]);out=run(image,'inspect').stdout
    assert 'files 1' in out and 'package Test Firmware 1.0' in out and 'package Test Firmware 2.0' not in out and 'favourites 1' in out and 'backup intact' in out,out
    for cut in range(writes):
        image.write_bytes(delete_base);run(image,'delete','2.0',cut=cut,ok=(0,42));out=run(image,'inspect').stdout
        assert 'package Test Firmware 1.0' in out and 'favourites 1' in out and 'backup intact' in out,(cut,out)
        assert 'files 1' in out or 'files 2' in out,(cut,out)
    for mode in ['pending','pending-corrupt']:
        image.write_bytes(latest);run(image,mode,'H0000002');run(image,'delete','2.0',ok=(3,));assert 'files 2' in run(image,'inspect').stdout
    image.write_bytes(latest);run(image,'pending','H0000001');run(image,'delete','2.0');assert 'files 1' in run(image,'inspect').stdout
    image.write_bytes(latest);run(image,'no-meta','H0000002');run(image,'delete-alias','H0000002');out=run(image,'inspect').stdout
    assert 'files 1' in out and 'package Test Firmware 1.0' in out,out
    run(image,'delete-alias','H0000099',ok=(3,));assert 'files 1' in run(image,'inspect').stdout
    print(f'fwhub delete: {writes} power cuts, exact local-file selection and pending-install protection OK')
    image.write_bytes(base);run(image,'paged-handoff');print('M-Deck handoff across 60 paged files OK')
print('fwhub host/storage OK')
