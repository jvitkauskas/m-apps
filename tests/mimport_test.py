# SPDX-License-Identifier: MIT
"""Custom-file parser, SD import and every-write publication recovery."""
from pathlib import Path
import os,subprocess,tempfile,struct,re,sys
from host import build
ROOT=Path(__file__).resolve().parents[1]
exe=ROOT/'build/host/mimport_request_host';exe.parent.mkdir(parents=True,exist_ok=True)
subprocess.run([os.environ.get('HOST_RUSTC','rustc'),'--edition','2024',str(ROOT/'tests/mimport_request_host.rs'),'-o',str(exe)],check=True)
subprocess.run([exe],check=True)
from types import SimpleNamespace
host=build('fwhub_host')
def blank(clusters=8192):
 fat_sectors=(clusters+2+127)//128
 img=bytearray((1+fat_sectors+clusters)*512)
 struct.pack_into('<HBHB',img,11,512,1,1,1)
 struct.pack_into('<IIHHIH',img,32,len(img)//512,fat_sectors,0,0,2,0)
 img[82:90]=b'FAT32   ';img[510:512]=b'\x55\xaa'
 struct.pack_into('<III',img,512,0xffffff8,0xfffffff,0xfffffff)
 return img
def run(image,mode,*args,cut=-1,ok=(0,)):
 r=subprocess.run([host,str(image),str(cut),mode,*map(str,args)],capture_output=True,text=True)
 assert r.returncode in ok,(mode,r.returncode,r.stdout,r.stderr)
 return r
base=SimpleNamespace(blank=blank,run=run)

def crc16(data):
 r=0
 for b in data:
  r^=b<<8
  for _ in range(8):r=(r<<1^(0x1021 if r&0x8000 else 0))&0xffff
 return r

def enc(data):
 state=0xffff;out=bytearray(data)
 for i in range(len(out)):
  out[i]^=state&255;state=(state<<1^(0x1021 if state&0x8000 else 0))&0xffff
 return bytes(out)

def package(identity):
 # Same FM-1 .fwsc envelope as the production Slots tests. Flash payload is
 # intentionally synthetic; importing it cannot flash it, and the installer
 # would still require a valid bootable firmware image.
 data=bytes(range(256))*80
 image=bytearray(0x400+len(data));image[0x400:]=data
 entry=bytearray(80);struct.pack_into('<H',entry,4,crc16(data));struct.pack_into('<II',entry,8,0x400,len(data));entry[64:74]=b'flash.bin\0'
 entries=enc(entry);image[64:144]=entries
 head=bytearray(64);struct.pack_into('<HIH',head,2,crc16(entries),len(image),1);struct.pack_into('<H',head,0,crc16(head[2:]));image[:64]=enc(head)
 markers=[(b+i+1)&255 for i,b in enumerate(identity.encode())]+[0x7d]*(36-len(identity))
 return b''.join(bytes(image[i*47:(i+1)*47])+bytes([v]) for i,v in enumerate(markers))+bytes(image[36*47:])

with tempfile.TemporaryDirectory(prefix='mdeck-custom-') as directory:
 d=Path(directory);image=d/'card.img';image.write_bytes(base.blank());base.run(image,'init');clean=image.read_bytes()
 fw=d/'custom.fwsc';fw.write_bytes(package('FM-1_015'))
 r=base.run(image,'custom',fw);out=base.run(image,'inspect').stdout
 assert 'files 1' in out and 'package My custom firmware custom' in out,out
 published=image.read_bytes();writes=int(re.search(r'writes (\d+)',r.stdout)[1])
 base.run(image,'custom',fw);out=base.run(image,'inspect').stdout;assert 'files 2' in out,out
 image.write_bytes(clean);base.run(image,'custom-copy',fw);assert 'package Copied file custom' in base.run(image,'inspect').stdout
 for chunk in [1,37,512,2048,65536]:
  image.write_bytes(clean);base.run(image,'custom-stream',fw,chunk);assert 'package Streamed custom' in base.run(image,'inspect').stdout
 image.write_bytes(clean);base.run(image,'custom-stream-short',fw);assert 'files 0' in base.run(image,'inspect').stdout
 image.write_bytes(clean);base.run(image,'custom-short',ok=(3,));assert 'files 0' in base.run(image,'inspect').stdout
 for contents in [b'not firmware',package('SMK-37 Pro_016')]:
  image.write_bytes(clean);bad=d/'bad.fwsc';bad.write_bytes(contents);base.run(image,'custom',bad,ok=(3,));assert 'files 0' in base.run(image,'inspect').stdout
 image.write_bytes(clean);base.run(image,'download','existing');prior=image.read_bytes()
 r=base.run(image,'custom',fw);writes=int(re.search(r'writes (\d+)',r.stdout)[1])
 for cut in range(writes):
  image.write_bytes(prior);base.run(image,'custom',fw,cut=cut,ok=(0,42));out=base.run(image,'inspect').stdout
  assert 'package Test Firmware existing' in out and ('files 1' in out or 'files 2' in out),(cut,out)
 print(f'Custom SD copy, duplicate retention, wrong-model/truncated rejection and {writes} publication power cuts OK')
