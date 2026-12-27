# SPDX-License-Identifier: MIT
"""Fuzzes the parsers that read what comes from a card or the radio, with libFuzzer, for a few seconds each
(FUZZ_SECONDS). Each harness is tests/fuzz/<name>_fuzz.rs, built with the pi32v2 Rust compiler (PI32V2_RUST, as the
build has it: a nightly that has x86_64's std too) with coverage (LLVM's sancov) and overflow checks and debug
assertions on, and linked by the computer's clang (FUZZ_CC), whose -fsanitize=fuzzer gives libFuzzer's main. A panic
aborts, which libFuzzer counts as a crash. Without either, says so and passes; FUZZ_REQUIRE=1 makes that a failure (CI).
A crash leaves its input in build/fuzz/<name>/, and the run fails. tests/fuzz/found/<name>/ keeps the inputs that found
a bug, which every run starts from.

  fuzz_test.py [SECONDS] [NAME...]"""
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT/'build'/'fuzz'
LIB = OUT/'lib'
CC = os.environ.get('FUZZ_CC', 'clang')
RUSTC = ROOT/os.environ.get('PI32V2_RUST', 'pi32v2-rust')/'bin'/'rustc'
# -O1, as the C fuzzers were built. libFuzzer's coverage: edges (level 3, and 4 for indirect calls), as 8-bit counters
# inline, a table of where each is (-print_pcs, -print_coverage), and comparisons, so it can find the bytes a parser
# compares with. No AddressSanitizer: the code fuzzed is safe Rust, bounds-checked, but for kit/card_sim.rs's pointer
# into the image, which it checks against the card's size first (README). One codegen unit, as the apps have: with more,
# pi32v2-rust 1.100.0-1's rustc crashes (SIGSEGV) running sancov on them.
RUST_FLAGS = ['--edition', '2024', '-Copt-level=1', '-Ccodegen-units=1', '-Cdebuginfo=1', '-Cdebug-assertions=on', '-Coverflow-checks=on',
              '-Cpanic=abort', '-Cpasses=sancov-module', '-Cllvm-args=-sanitizer-coverage-level=4',
              '-Cllvm-args=-sanitizer-coverage-inline-8bit-counters', '-Cllvm-args=-sanitizer-coverage-pc-table',
              '-Cllvm-args=-sanitizer-coverage-trace-compares']
# Linked by lld (clang's -fuse-ld=lld), as the computer's rustc links the tests with its own (rust-lld), which this one
# hasn't: rustc has the linker keep every #[no_mangle] function of the kit and the drivers (symbols.o), and GNU ld then
# wants the symbols that their start-up for the unit (app_start, installer_main) takes from the linker script, where lld
# drops those functions as unused. (LTO would drop them too, but loses the kit's coverage.)
LINK_FLAGS = [f'-Clinker={shutil.which(CC) or CC}', '-Clink-arg=-fsanitize=fuzzer', '-Clink-arg=-fuse-ld=lld']
MB = ROOT/'m-bootloader/rust/src'

def jpeg_seeds(folder):
    """The sample pictures in apps/jpeg/images.rs."""
    text = (ROOT/'apps/jpeg/images.rs').read_text()
    for i, m in enumerate(re.finditer(r'Aligned\(\[([0-9,\s]+)\]\)', text)):
        data = bytes(int(x) for x in m.group(1).split(',') if x.strip())
        if data[:2] == b'\xff\xd8':
            (folder/f'image{i}.jpg').write_bytes(data)

def wifi_seeds(folder):
    (folder/'plain.txt').write_text('# mine\nuse=Home\n\nssid=Home\npassword=correct horse\n\nssid=Cafe\npassword=\n')
    (folder/'crlf.txt').write_bytes(b'\xef\xbb\xbf# x\r\nssid=A\r\n# its password\r\npassword=aaaaaaaa\r\nband=5\r\nuse=A')

def fat_seeds(folder):
    """A small FAT32 volume: one reserved sector, one FAT of two sectors, clusters of a sector; /WIFI.TXT, a long-named
    file of its own, a file whose clusters' FAT entries are in the second FAT sector, and an app in /MBOOT/APPS/HELLO
    with BOOT.APP, META.TXT and ICON.QOI."""
    clusters, sector, fat_sectors = 140, 512, 2
    image = bytearray((1+fat_sectors+clusters)*sector)
    boot = image
    boot[0:3] = b'\xeb\x58\x90'
    struct.pack_into('<HBHB', boot, 11, sector, 1, 1, 1)
    struct.pack_into('<IIHHIH', boot, 32, len(image)//sector, fat_sectors, 0, 0, 2, 0)
    boot[82:90] = b'FAT32   '
    boot[510:512] = b'\x55\xaa'
    fat = [0x0ffffff8, 0x0fffffff] + [0]*(fat_sectors*sector//4-2)
    def at(c):
        return (1+fat_sectors+c-2)*sector
    def entry(name, attr, start, size):
        return name.encode() + bytes([attr, 0, 0]) + bytes(6) + struct.pack('<H', start >> 16) + bytes(4) + \
            struct.pack('<HI', start & 0xffff, size)
    def lfn(long_name, short):
        s = 0
        for ch in short.encode():
            s = ((s >> 1) | ((s & 1) << 7)) + ch & 0xff
        units = [ord(c) for c in long_name] + [0]
        units += [0xffff]*(-len(units) % 13)
        pieces = [units[i:i+13] for i in range(0, len(units), 13)]
        out = b''
        for i in reversed(range(len(pieces))):
            u = pieces[i]
            e = bytearray(32)
            e[0] = (i+1) | (0x40 if i == len(pieces)-1 else 0)
            for k, place in enumerate([1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]):
                struct.pack_into('<H', e, place, u[k])
            e[11], e[13] = 0x0f, s
            out += bytes(e)
        return out
    def put(c, data, chain=1):
        for k in range(chain):
            fat[c+k] = c+k+1 if k < chain-1 else 0x0fffffff
            image[at(c+k):at(c+k)+sector] = data[k*sector:(k+1)*sector].ljust(sector, b'\0')
    wifi = b'use=Home\n\nssid=Home\npassword=correct horse\n'
    notes = b'Notes kept on the card.\n'*60
    put(2, entry('MBOOT      ', 0x10, 3, 0) + entry('WIFI    TXT', 0x20, 4, len(wifi)) +
        lfn('A long name.txt', 'ALONGN~1TXT') + entry('ALONGN~1TXT', 0x20, 11, len(wifi)) +
        entry('NOTES   TXT', 0x20, 130, len(notes)))
    put(11, wifi)
    put(130, notes, 3)
    put(3, entry('.          ', 0x10, 3, 0) + entry('..         ', 0x10, 0, 0) + entry('APPS       ', 0x10, 5, 0))
    put(4, wifi)
    put(5, entry('.          ', 0x10, 5, 0) + entry('..         ', 0x10, 3, 0) + entry('HELLO      ', 0x10, 6, 0))
    meta = b'name=Hello\nabout=Says hello\nversion=1.0\n'
    icon = b'qoif' + struct.pack('>II', 2, 2) + bytes([4, 0]) + bytes([0xfe, 255, 0, 0, 0xc2]) + bytes(7) + b'\x01'
    app = b'\x00'*600
    put(6, entry('.          ', 0x10, 6, 0) + entry('..         ', 0x10, 5, 0) + entry('BOOT    APP', 0x20, 7, len(app)) +
        entry('META    TXT', 0x20, 9, len(meta)) + entry('ICON    QOI', 0x20, 10, len(icon)))
    put(7, app, 2)
    put(9, meta)
    put(10, icon)
    image[sector:(1+fat_sectors)*sector] = struct.pack(f'<{fat_sectors*sector//4}I', *fat)
    (folder/'card.img').write_bytes(bytes(image))

def qoi_seeds(folder):
    for path in sorted(ROOT.glob('apps/*/ICON.QOI')):
        (folder/f'{path.parent.name}.qoi').write_bytes(path.read_bytes())

def meta_seeds(folder):
    for path in sorted(ROOT.glob('apps/*/META.TXT')):
        (folder/f'{path.parent.name}.txt').write_bytes(path.read_bytes())

def frames_seeds(folder):
    """A beacon with a name, a channel and an RSN element; a DHCP offer; a UDP datagram to 5353; a TCP segment to us (TCP
    and mDNS on); an ARP request; an EAPOL key message."""
    rsn = bytes([48, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0])
    beacon = bytes([0x80, 0]) + bytes(14) + bytes([0x10, 0x20, 0x30, 0x40, 0x50, 0x60]) + bytes(12) + bytes([0x11, 0]) + \
        bytes([0, 4]) + b'Home' + bytes([3, 1, 6]) + rsn
    (folder/'beacon').write_bytes(b'\x00' + beacon)
    hdr = bytes([0x08, 0x02, 0, 0, 2, 0x11, 0x22, 0x33, 0x44, 0x55, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60]) + bytes(8)
    llc = bytes([0xaa, 0xaa, 3, 0, 0, 0])
    dhcp = bytearray(240+12)
    dhcp[0], dhcp[1], dhcp[2] = 2, 1, 6
    dhcp[4:8] = bytes.fromhex('12345678')
    dhcp[16:20] = bytes([192, 168, 1, 5])
    dhcp[236:240] = bytes([0x63, 0x82, 0x53, 0x63])
    dhcp[240:252] = bytes([53, 1, 2, 54, 4, 192, 168, 1, 1, 255, 0, 0])
    udp = struct.pack('>HHHH', 67, 68, 8+len(dhcp), 0) + bytes(dhcp)
    ipv4 = bytearray(struct.pack('>BBHHHBBH4s4s', 0x45, 0, 20+len(udp), 0, 0, 64, 17, 0, bytes([192, 168, 1, 1]),
                                 bytes([255, 255, 255, 255]))) + udp
    (folder/'dhcp').write_bytes(b'\x01' + hdr + llc + b'\x08\x00' + bytes(ipv4))
    dns = struct.pack('>HHHH', 53, 5353, 8+12, 0) + bytes(12)
    ipv4 = struct.pack('>BBHHHBBH4s4s', 0x45, 0, 20+len(dns), 0, 0, 64, 17, 0, bytes([192, 168, 1, 1]),
                       bytes([192, 168, 1, 5])) + dns
    (folder/'udp').write_bytes(b'\x08' + hdr + llc + b'\x08\x00' + ipv4)
    tcp = struct.pack('>HHIIBBHHH', 51000, 445, 1, 0, 0x50, 0x02, 65535, 0, 0) + b'SMB'
    ipv4 = struct.pack('>BBHHHBBH4s4s', 0x45, 0, 20+len(tcp), 0, 0, 64, 6, 0, bytes([192, 168, 1, 9]),
                       bytes([192, 168, 1, 5])) + tcp
    (folder/'tcp').write_bytes(b'\x0c' + hdr + llc + b'\x08\x00' + ipv4)
    arp = struct.pack('>HHBBH', 1, 0x800, 6, 4, 1) + bytes([0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 192, 168, 1, 1]) + \
        bytes(6) + bytes([192, 168, 1, 5])
    (folder/'arp').write_bytes(b'\x08' + hdr + llc + b'\x08\x06' + arp)
    mgmt = lambda fc: bytes([fc, 0]) + bytes(2) + bytes([2, 0x11, 0x22, 0x33, 0x44, 0x55]) + \
        bytes([0x10, 0x20, 0x30, 0x40, 0x50, 0x60])*2 + bytes(2)
    (folder/'auth').write_bytes(bytes([0x00]) + mgmt(0xb0) + struct.pack('<HHH', 0, 2, 0))
    (folder/'assoc').write_bytes(bytes([0x10]) + mgmt(0x10) + struct.pack('<HHH', 0x11, 0, 0xc001) +
                                 bytes([1, 4, 0x82, 0x84, 0x8b, 0x96]))
    key = bytes([2, 3, 0, 95, 2, 0x00, 0x8a, 0, 16]) + bytes(8) + bytes(range(32)) + bytes(16+8+8+16+2)
    (folder/'eapol').write_bytes(b'\x00' + hdr + llc + b'\x88\x8e' + key)

def share_smb_seeds(folder):
    """Whole sessions as tests/fuzz/share_smb_fuzz.rs reads them: a flags byte, then messages after 2-byte lengths.
    Signing in and the card's files; srvsvc's shares list on IPC$; folders, renames and a compound chain; SMB1's
    upgrade."""
    def u16s(s):
        return s.encode('utf-16-le')
    def hdr(cmd, mid, tree=1, session=0, flags=0, nxt=0):
        return b'\xfeSMB' + struct.pack('<HHIHHIIQIIQ16s', 64, 0, 0, cmd, 1, flags, nxt, mid, 0, tree, session, bytes(16))
    def body(size, fixed, buf=b''):
        b = bytearray(fixed)
        struct.pack_into('<H', b, 0, size)
        return b, buf
    def msg(cmd, mid, b, buf=b'', **kw):
        return hdr(cmd, mid, **kw) + bytes(b) + buf
    def negotiate():
        b, _ = body(36, 36)
        struct.pack_into('<H', b, 2, 2)
        return msg(0, 0, b, struct.pack('<HH', 0x0202, 0x0210), tree=0)
    def setup(kind, mid, session):
        tok = b'NTLMSSP\0' + struct.pack('<I', kind) + bytes(60)
        if kind == 3:
            tok = tok[:40] + struct.pack('<I', 72) + tok[44:]
        blob = (b'\x60\x48' if kind == 1 else b'\xa1\x50') + tok
        b, _ = body(25, 24)
        struct.pack_into('<HH', b, 12, 88, len(blob))
        return msg(1, mid, b, blob, tree=0, session=session)
    def tree_connect(share, mid, session):
        p = u16s('\\\\fm-1.local\\' + share)
        b, _ = body(9, 8)
        struct.pack_into('<HH', b, 4, 72, len(p))
        return msg(3, mid, b, p, tree=0, session=session)
    def create(name, disp, opts, mid, tree, session, **kw):
        n = u16s(name)
        b, _ = body(57, 56)
        struct.pack_into('<IIIIIHH', b, 24, 0x12019f, 0, 7, disp, opts, 120, len(n))
        return msg(5, mid, b, n or b'\0', tree=tree, session=session, **kw)
    def fid_body(size, fixed, at, fid=b'\xff' * 16):
        b, _ = body(size, fixed)
        b[at:at + 16] = fid
        return b
    def write(data, mid, tree, session, fid=b'\xff' * 16, **kw):
        b = fid_body(49, 48, 16, fid)
        struct.pack_into('<HIQ', b, 2, 112, len(data), 0)
        return msg(9, mid, b, data, tree=tree, session=session, **kw)
    def read(n, mid, tree, session, fid=b'\xff' * 16, **kw):
        b = fid_body(49, 48, 16, fid)
        struct.pack_into('<IQ', b, 4, n, 0)
        return msg(8, mid, b, b'\0', tree=tree, session=session, **kw)
    def close(mid, tree, session, fid=b'\xff' * 16, **kw):
        b = fid_body(24, 24, 8, fid)
        b[2] = 1
        return msg(6, mid, b, tree=tree, session=session, **kw)
    def qdir(pattern, mid, tree, session, fid=b'\xff' * 16, **kw):
        p = u16s(pattern)
        b = fid_body(33, 32, 8, fid)
        b[2], b[3] = 37, 1
        struct.pack_into('<HHI', b, 24, 96, len(p), 4096)
        return msg(14, mid, b, p, tree=tree, session=session, **kw)
    def set_rename(to, mid, tree, session, fid=b'\xff' * 16, **kw):
        n = u16s(to)
        data = bytes([1]) + bytes(15) + struct.pack('<I', len(n)) + n
        b = fid_body(33, 32, 16, fid)
        b[2], b[3] = 1, 10
        struct.pack_into('<IH', b, 4, len(data), 96)
        return msg(17, mid, b, data, tree=tree, session=session, **kw)
    def ioctl(code, data, mid, tree, session, fid=b'\xff' * 16, **kw):
        b = fid_body(57, 56, 8, fid)
        struct.pack_into('<I', b, 4, code)
        struct.pack_into('<II', b, 24, 120, len(data))
        struct.pack_into('<II', b, 44, 4280, 1)
        return msg(11, mid, b, data, tree=tree, session=session, **kw)
    def compound(parts):
        out = b''
        for k, m in enumerate(parts):
            if k + 1 < len(parts):
                m = m + bytes(-len(m) % 8)
                m = m[:20] + struct.pack('<I', len(m)) + m[24:]
            out += m
        return out
    def framed(flags, msgs):
        return bytes([flags]) + b''.join(struct.pack('<H', len(m)) + m for m in msgs)
    session = 0x0000_0400_0000_0002
    bind = bytearray(b'\x05\x00\x0b\x03\x10\x00\x00\x00' + bytes(4) + struct.pack('<IHHI', 2, 4280, 4280, 0) +
                     bytes([1, 0, 0, 0, 0, 0, 1, 0]) + bytes.fromhex('c84f324b7016d30112785a47bf6ee188') + b'\x03\0\0\0' +
                     bytes.fromhex('045d888aeb1cc9119fe808002b104860') + b'\x02\0\0\0')
    struct.pack_into('<H', bind, 8, len(bind))
    name = u16s('\\\\fm-1.local\0')
    call = bytearray(b'\x05\x00\x00\x03\x10\x00\x00\x00' + bytes(4) + struct.pack('<IIHH', 3, 0, 0, 15) +
                     struct.pack('<IIII', 0x20000, len(name) // 2, 0, len(name) // 2) + name)
    call += bytes(-len(call) % 4) + struct.pack('<7I', 1, 1, 0x20004, 0, 0, 0xffffffff, 0)
    struct.pack_into('<H', call, 8, len(call))
    signin = [negotiate(), setup(1, 1, 0), setup(3, 2, session), tree_connect('CARD', 3, session)]
    (folder/'files').write_bytes(framed(0, signin + [
        create('samples\\new.wav', 2, 0x40, 4, 1, session), write(b'RIFF' + bytes(60), 5, 1, session, flags=4),
        close(6, 1, session), create('samples\\new.wav', 1, 0, 7, 1, session), read(4096, 8, 1, session, flags=4)]))
    (folder/'shares').write_bytes(framed(7, [create('srvsvc', 1, 0, 4, 2, session), write(bytes(bind), 5, 2, session, flags=4),
        read(1024, 6, 2, session, flags=4), ioctl(0x0011C017, bytes(call), 7, 2, session, flags=4)]))
    (folder/'folders').write_bytes(framed(5, [create('samples', 1, 1, 4, 1, session), qdir('*', 5, 1, session, flags=4),
        qdir('*.WAV', 6, 1, session, flags=4), close(7, 1, session, flags=4),
        create('notes.txt', 1, 0, 8, 1, session), set_rename('samples\\notes2.txt', 9, 1, session, flags=4),
        compound([create('samples\\kick.wav', 1, 0, 10, 1, session), read(200, 11, 1, session, flags=4),
                  close(12, 1, session, flags=4)])]))
    smb1 = b'\xffSMB\x72' + bytes(27) + b'\x02NT LM 0.12\0\x02SMB 2.002\0\x02SMB 2.???\0'
    (folder/'smb1').write_bytes(framed(0, [smb1, negotiate()]))

def share_tcp_seeds(folder):
    """A peer connecting (SYN with MSS, SACK and timestamps), its ACK, data, the app reading and writing, time
    passing, a FIN; and the same with a second peer and a closed port."""
    def seg(sport, dport, seq, ack, flags, opts=b'', data=b''):
        opts += b'\x01' * (-len(opts) % 4)
        return struct.pack('>HHIIBBHHH', sport, dport, seq, ack, (20+len(opts)) // 4 << 4, flags, 65535, 0, 0) + opts + data
    def step(op, s):
        return bytes([op, len(s) & 0xff]) + s
    syn = seg(50000, 445, 1000, 0, 0x02, bytes([2, 4, 5, 0xb4, 4, 2, 8, 10]) + bytes(8))
    ack = seg(50000, 445, 1001, 0x12345679, 0x10)
    data = seg(50000, 445, 1001, 0x12345679, 0x18, data=b'hello there')
    fin = seg(50000, 445, 1012, 0x12345679, 0x11)
    (folder/'session').write_bytes(step(0, syn) + step(0, ack) + step(0, data) + bytes([4, 5 | 0x30 << 1, 3, 10]) +
                                   step(0, fin) + bytes([3, 100, 6 | 8, 3 | 8, 200]))
    other = seg(50001, 445, 7, 0, 0x02)
    (folder/'two').write_bytes(step(0, syn) + step(0x80, other) + bytes([3, 250]) + step(0, ack) + bytes([3 | 8, 1]))
    (folder/'closed').write_bytes(step(0x40, seg(50002, 80, 1, 0, 0x02)))

def share_mdns_seeds(folder):
    """macOS's questions: fm-1.local's address, the SMB service, the share's SRV and TXT, the service types."""
    def name(n):
        return b''.join(bytes([len(l)]) + l.encode() for l in n.split('.')) + b'\0'
    for i, (n, kind) in enumerate([('fm-1.local', 1), ('_smb._tcp.local', 12), ('FM-1._smb._tcp.local', 33),
                                   ('_services._dns-sd._udp.local', 12), ('fm-1._smb._tcp.local', 255)]):
        q = struct.pack('>HHHHHH', 0, 0, 1, 0, 0, 0) + name(n) + struct.pack('>HH', kind, 0x8001)
        (folder/f'q{i}').write_bytes(bytes([250, 1]) + q)

def files_seeds(folder):
    """The cards of fat_seeds, each with a few things to do after it."""
    fat_seeds(folder)
    for card in list(folder.iterdir()):
        data = card.read_bytes()
        for i in range(4):
            acts = b''.join(bytes([(k*(i+1)+i) % 12, k*37+i & 255, 3+k*i & 255, (k+i) % 12 | (k & 3) << 5]) for k in range(16))
            (folder/f'{card.name}-{i}').write_bytes(data+acts)

# name: its seeds, and the longest input (16 KiB if not given)
def fwhub_seeds(folder):
    (folder/'entry.json').write_bytes(b'\x01{"id":"test","name":"Test","devices":["m-vave-fm-1"]}')
    (folder/'nested.json').write_bytes(b'\x00{"unknown":[true,null,12.5,{"nested":"\\ud83c\\udfb9"}]}')
    (folder/'chunked.http').write_bytes(b'\x02HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n')
    (folder/'redirect.http').write_bytes(b'\x02HTTP/1.1 302 Found\r\nLocation: https://github.com/maker/project\r\n\r\n')
    (folder/'time').write_bytes(b'\x03'+bytes(48))
    (folder/'record').write_bytes(b'\x04'+bytes(1536))

FUZZERS = {
    'fwhub': (fwhub_seeds,),
    'jpeg': (jpeg_seeds,),
    'wifi_list': (wifi_seeds,),
    'frames': (frames_seeds,),
    'qoi': (qoi_seeds,),
    'meta': (meta_seeds,),
    'fat': (fat_seeds, 96*1024),
    'files': (files_seeds, 96*1024),
    'share_smb': (share_smb_seeds, 64*1024),
    'share_tcp': (share_tcp_seeds,),
    'share_mdns': (share_mdns_seeds, 1502),
}


def rustc(*args):
    return subprocess.run([RUSTC, *RUST_FLAGS, *args], cwd=ROOT, capture_output=True, text=True)


def libraries():
    """The drivers and the kit, as tests/host.py's are (the FM-1's, a card in memory), with coverage too; again only
    when a source has changed."""
    sources = [*MB.rglob('*.rs'), *(ROOT/'kit').glob('*.rs'), RUSTC, Path(__file__)]
    newest = max(p.stat().st_mtime for p in sources)
    LIB.mkdir(parents=True, exist_ok=True)
    for name, args in [('mboot', ['--cfg', 'panel_test', MB/'lib.rs']),
                       ('kit', ['--cfg', 'board="fm1"', '--extern', f'mboot={LIB}/libmboot.rlib', ROOT/'kit/lib.rs'])]:
        rlib = LIB/f'lib{name}.rlib'
        if rlib.exists() and rlib.stat().st_mtime >= newest:
            continue
        built = rustc('--crate-name', name, '--crate-type', 'rlib', '-L', LIB, *args, '-o', rlib)
        if built.returncode:
            sys.exit(f'fuzz: {name} failed to build\n{built.stderr}')
        newest = max(newest, rlib.stat().st_mtime)


def tools():
    """What's missing to fuzz, and why, or None: a Rust harness built with coverage, linked with libFuzzer, and run
    once."""
    if not RUSTC.exists():
        return f'the pi32v2 Rust compiler not found at {RUSTC} (PI32V2_RUST names it)', ''
    if not shutil.which(CC):
        return f'{CC} not found (FUZZ_CC names another clang)', ''
    probe = OUT/'probe'
    (OUT/'probe.rs').write_text('#![no_main]\n#[unsafe(no_mangle)]\n'
                                'pub extern "C" fn LLVMFuzzerTestOneInput(_: *const u8, _: usize) -> i32 {\n    0\n}\n')
    built = rustc(*LINK_FLAGS, OUT/'probe.rs', '-o', probe)
    if built.returncode:
        return f'{RUSTC} and {CC} with libFuzzer and lld could not build a fuzzer (FUZZ_CC names another clang)', \
            built.stderr
    ran = subprocess.run([probe, '-runs=1'], capture_output=True, text=True)
    if ran.returncode:
        return f'a fuzzer built with {CC} did not run', ran.stderr
    return None, ''


def main():
    args = sys.argv[1:]
    seconds = int(args.pop(0)) if args and args[0].isdigit() else int(os.environ.get('FUZZ_SECONDS', '10'))
    names = args or list(FUZZERS)
    OUT.mkdir(parents=True, exist_ok=True)
    missing, why = tools()
    if missing:
        print(f'fuzz: skipped, {missing}')
        if why:
            print(why[-2000:])
        # FUZZ_REQUIRE=1 (CI): no fuzzing is a failure, not a pass.
        if os.environ.get('FUZZ_REQUIRE') == '1':
            sys.exit(1)
        return
    libraries()
    failed = []
    for name in names:
        seeds, *most = FUZZERS[name]
        folder = OUT/name
        corpus = folder/'corpus'
        corpus.mkdir(parents=True, exist_ok=True)
        seeds(corpus)
        # Inputs that found a bug once: run first, every time.
        for found in sorted((ROOT/'tests/fuzz/found'/name).glob('*')):
            shutil.copy(found, corpus/found.name)
        binary = folder/name
        built = rustc('--crate-name', f'{name}_fuzz', '--crate-type', 'bin', '--extern', f'kit={LIB}/libkit.rlib',
                      '-L', LIB, *LINK_FLAGS, f'tests/fuzz/{name}_fuzz.rs', '-o', binary)
        if built.returncode:
            sys.exit(f'fuzz {name}: failed to build\n{built.stderr}')
        if built.stderr:
            print(built.stderr)
        run = subprocess.run([binary, corpus, f'-max_total_time={seconds}', f'-max_len={most[0] if most else 16384}',
                              '-timeout=10', f'-artifact_prefix={folder}/', '-print_final_stats=1'],
                             capture_output=True, text=True)
        stats = [l for l in run.stderr.splitlines() if l.startswith('stat::number_of_executed_units')]
        runs = stats[-1].split(':')[-1].strip() if stats else '?'
        # Coverage when the corpus had been run, and at the end: what this run added.
        progress = [m for m in re.finditer(r'^#\d+\s+(\w+)\s+cov: (\d+) ft: (\d+)', run.stderr, re.M)]
        start = next((m for m in progress if m.group(1) == 'INITED'), None)
        cov = f', cov {start.group(2)} ft {start.group(3)} -> cov {progress[-1].group(2)} ft {progress[-1].group(3)}' \
            if start else ''
        if run.returncode:
            failed.append(name)
            print(f'fuzz {name}: FAILED after {runs} runs; the input is in {folder}/')
            lines = run.stderr.splitlines()
            # The panic's place and what it said, libFuzzer's verdict, the stack, and where the input went.
            said = {i+1 for i, l in enumerate(lines) if ' panicked at ' in l}
            print('\n'.join(l for i, l in enumerate(lines) if i in said or 'panicked' in l or 'ERROR' in l or
                            'SUMMARY' in l or ' #' in l[:6] or 'in ' in l[:40] or 'Test unit written' in l)[:3000])
        else:
            print(f'fuzz {name}: OK, {runs} runs in {seconds} s{cov}')
    if failed:
        sys.exit(1)


if __name__ == '__main__':
    main()
