# SPDX-License-Identifier: MIT
"""Run apps/slots' logic with a real FAT32 image and a simulated flash chip, with the power cut during saves and loads."""
import os
from pathlib import Path
import random
import shutil
import subprocess
import sys
import tempfile
import zlib
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import build as host_build  # noqa: E402
ROOT = Path(__file__).resolve().parents[1]
ENV = {**os.environ, 'MTOOLS_SKIP_CHECK': '1', 'ASAN_OPTIONS': 'detect_leaks=0'}
TOOLS = [shutil.which(t) or shutil.which(f'/usr/sbin/{t}') or shutil.which(f'/sbin/{t}') for t in ('mkfs.vfat', 'fsck.vfat', 'mcopy', 'mmd')]
if not all(TOOLS):
    print('slots SKIPPED: needs mkfs.vfat, fsck.vfat and mtools')
    raise SystemExit(0)
MKFS, FSCK, MCOPY, MMD = TOOLS
SIZE, FIRST, END, SECTOR = 0x100000, 0x4000, 0xff000, 0x1000
KEEP = (0xc0000, 0xc2000)
UID = bytes(range(1, 9))
FOLDER = 'MBOOT/SLOTS/SMK37'
rng = random.Random(2)


def firmware(tag, settings=0):
    """A whole image: the first sector marks the firmware, settings are further in, and some of it is blank."""
    f = bytearray(rng.randbytes(SIZE))
    f[FIRST:FIRST+SECTOR] = (b'GOOD'+tag.encode()).ljust(SECTOR, b'.')
    f[0x90000:0x91000] = bytes([settings])*SECTOR
    f[0xa0000:0xb8000] = b'\xff'*0x18000
    f[0xe0000:0xe1000] = b'\xff'*SECTOR
    return f


def in_scope(at):
    return FIRST <= at < END and not KEEP[0] <= at < KEEP[1]


def restorable(image):
    return bytes(image[FIRST:KEEP[0]])+bytes(image[KEEP[1]:END])


def parse(data):
    """A slot file as the flash it describes: what it doesn't hold is blank."""
    assert data[:4] == b'SLOT' and data[4] == 1 and data[5] == 2, data[:8]
    assert int.from_bytes(data[508:512], 'little') == zlib.crc32(data[:508])
    stored = int.from_bytes(data[16:48], 'little')
    count = int.from_bytes(data[8:12], 'little')
    assert len(data) == 512+count*SECTOR and bin(stored).count('1') == count
    assert int.from_bytes(data[112:116], 'little') == zlib.crc32(data[512:])
    image = bytearray(b'\xff'*SIZE)
    i = 0
    for n in range(SIZE//SECTOR):
        if stored >> n & 1:
            assert in_scope(n*SECTOR), hex(n*SECTOR)
            image[n*SECTOR:(n+1)*SECTOR] = data[512+i*SECTOR:512+(i+1)*SECTOR]
            i += 1
    return image, count


def crc16(data, r=0):
    for b in data:
        r ^= b << 8
        for _ in range(8):
            r = (r << 1 ^ (0x1021 if r & 0x8000 else 0)) & 0xffff
    return r


def enc(data, state=0xffff):
    out = bytearray(data)
    for i in range(len(out)):
        out[i] ^= state & 255
        state = (state << 1 ^ (0x1021 if state & 0x8000 else 0)) & 0xffff
    return bytes(out)


def package(identity, members, prefix=36):
    """A firmware package (.fwsc) as M-VAVE's and fm1-base's: members are (type, name, data, flash address or None)."""
    BLOCK, KEEP = 48, 47
    files, at = [], 0x400
    for kind, name, data, address in members:
        files.append((kind, name, data, address, at))
        at = (at + len(data) + 31) & ~31
    image = bytearray(at)
    entries = b''
    for kind, name, data, address, off in files:
        image[off:off+len(data)] = data
        e = bytearray(80)
        e[0:2] = kind.to_bytes(2, 'little')
        e[4:6] = crc16(data).to_bytes(2, 'little')
        e[8:12] = off.to_bytes(4, 'little')
        e[12:16] = len(data).to_bytes(4, 'little')
        if address is not None:
            e[0x14:0x18] = address.to_bytes(4, 'little')
        e[64:64+len(name)] = name.encode()
        entries += enc(e)
    image[64:64+len(entries)] = entries
    head = bytearray(64)
    head[2:4] = crc16(entries).to_bytes(2, 'little')
    head[4:8] = len(image).to_bytes(4, 'little')
    head[8:10] = len(files).to_bytes(2, 'little')
    head[0:2] = crc16(head[2:]).to_bytes(2, 'little')
    image[0:64] = enc(head)
    name = identity.encode()
    markers = [(c+i+1) & 255 for i, c in enumerate(name)] + [0x7d]*(prefix-len(name))
    return b''.join(bytes(image[i*KEEP:(i+1)*KEEP])+bytes([m]) for i, m in enumerate(markers))+bytes(image[prefix*KEEP:])


with tempfile.TemporaryDirectory() as folder:
    folder = Path(folder)
    host = host_build('slots_host')
    card, flash = folder/'card', folder/'flash'

    def blank(mib=64):
        card.unlink(missing_ok=True)
        subprocess.run([MKFS, '-F', '32', '-s', '8', '-n', 'TEST', '-C', card, str(mib*1024)], check=True, capture_output=True, env=ENV)

    def run(*args, cut=-1, expect=0, board=2):
        env = {**ENV, 'SLOTS_BOARD': str(board)}
        done = subprocess.run([host, card, flash, str(cut), *args], capture_output=True, text=True, timeout=120, env=env)
        assert done.returncode == expect, (args, cut, done.returncode, done.stdout, done.stderr[:400])
        return done.stdout.strip()

    def facts(line):
        return dict(p.split('=', 1) for p in line.split('\t')[1:])

    def raw(path):
        out = folder/'out'
        out.unlink(missing_ok=True)
        done = subprocess.run([MCOPY, '-n', '-i', card, f'::/{path}', out], capture_output=True, env=ENV)
        return out.read_bytes() if done.returncode == 0 else None

    def slot(name):
        data = raw(f'{FOLDER}/{name}.slt')
        return None if data is None else parse(data)[0]

    def fsck(after_cut=False):
        done = subprocess.run([FSCK, '-n', card], capture_output=True, text=True, env=ENV)
        lines = [l for l in done.stdout.splitlines()[1:] if l.strip() and 'Leaving filesystem unchanged' not in l and ' files, ' not in l]
        if after_cut:
            lines = [l for l in lines if not any(t in l for t in ('Reclaimed', 'unused clusters', 'Free cluster summary', 'Auto-correcting', 'FATs differ', 'Using first FAT'))]
        assert not lines, lines

    def set_flash(image):
        flash.write_bytes(bytes(image))

    def get_flash():
        return flash.read_bytes()

    # Nothing's made on the card until there's something to save.
    blank()
    start = firmware('A')
    set_flash(start)
    before = card.read_bytes()
    line = run('list')
    assert facts(line) == {'here': '-', 'pending': '-', 'active': '-', 'slots': ''}, line
    assert card.read_bytes() == before

    # A slot is the firmware's part of the flash, without its blank sectors, under the name it was given.
    line = run('save', 'Felucca 1.8')
    fsck()
    assert facts(line)['slots'] == 'Felucca 1.8|' and facts(line)['here'] == 'Felucca 1.8', line
    image, count = parse(raw(f'{FOLDER}/Felucca 1.8.slt'))
    assert restorable(image) == restorable(start)
    assert count == len([a for a in range(FIRST, END, SECTOR) if in_scope(a) and start[a:a+SECTOR] != b'\xff'*SECTOR]), count
    assert image[:FIRST] == b'\xff'*FIRST and image[END:] == b'\xff'*(SIZE-END) and image[KEEP[0]:KEEP[1]] == b'\xff'*0x2000, \
        'no unit data in a slot'
    assert raw(f'{FOLDER}/SLOT0001.SLT') is not None
    assert get_flash() == bytes(start), 'saving writes nothing to flash'
    # Names: refused when a computer couldn't have them, numbered when taken.
    for bad in ('a/b', 'a:b', 'ends in a dot.', ' starts with a space', 'x'*41, '', '._a'):
        assert run('save', bad, expect=3).startswith('error NAME NOT ALLOWED'), bad
    line = run('save', 'felucca 1.8')
    assert facts(line)['slots'] == 'Felucca 1.8|felucca 1.8 2|', line
    run('delete', 'felucca 1.8 2')
    fsck()

    # A second firmware, then back: only what a load writes changes.
    other = firmware('B')
    other[:FIRST] = start[:FIRST]
    other[END:] = start[END:]
    other[KEEP[0]:KEEP[1]] = start[KEEP[0]:KEEP[1]]
    set_flash(other)
    assert facts(run('save', 'Other'))['slots'] == 'Felucca 1.8|Other|'
    mine = bytearray(other)
    mine[100] ^= 1              # the boot area
    mine[KEEP[0]+5] ^= 1        # calibration
    mine[0xff800] ^= 1          # the key area
    set_flash(mine)
    line = run('load', 'Felucca 1.8')
    fsck()
    now = get_flash()
    assert restorable(now) == restorable(start)
    assert now[:FIRST] == bytes(mine[:FIRST]) and now[KEEP[0]:KEEP[1]] == bytes(mine[KEEP[0]:KEEP[1]]) and now[END:] == bytes(mine[END:]), 'what a load leaves alone'
    assert facts(line)['here'] == 'Felucca 1.8' and facts(line)['active'] == 'Felucca 1.8' and facts(line)['slots'] == 'Felucca 1.8|Other|', line
    # Loading what's already there writes nothing to flash.
    same = get_flash()
    run('load', 'Felucca 1.8')
    assert get_flash() == same
    # A sector the slot doesn't hold is erased.
    dirty = bytearray(get_flash())
    dirty[0xa5000:0xa6000] = b'\x12'*SECTOR
    dirty[0xe0000] = 0
    set_flash(dirty)
    run('load', 'Other')
    assert restorable(get_flash()) == restorable(other), 'sectors the slot leaves blank are erased'
    # What was on the unit went over its slot first, as changed settings do.
    run('load', 'Felucca 1.8')
    assert restorable(get_flash()) == restorable(dirty)

    # Changed settings go over the slot they came from, which keeps its name.
    changed = bytearray(get_flash())
    changed[0x90000:0x91000] = b'\x77'*SECTOR
    set_flash(changed)
    line = run('load', 'Other')
    assert facts(line)['slots'] == 'Felucca 1.8|Other|', line
    assert restorable(slot('Felucca 1.8')) == restorable(changed)
    assert restorable(get_flash()) == restorable(other)
    fsck()

    # Other firmware gets its own slot, and doesn't go over the active one.
    third = bytearray(get_flash())
    third[FIRST:FIRST+SECTOR] = b'GOODC'.ljust(SECTOR, b'.')
    set_flash(third)
    line = run('load', 'Felucca 1.8')
    assert facts(line)['slots'] == 'Felucca 1.8|Other|Saved|', line
    assert restorable(slot('Saved')) == restorable(third)
    assert restorable(slot('Other')) == restorable(other)
    assert restorable(get_flash()) == restorable(changed)

    # Reloading the active slot with changes keeps the changes in a slot of their own, rather than losing the saved one.
    revert = bytearray(get_flash())
    revert[0x90000:0x91000] = b'\x55'*SECTOR
    set_flash(revert)
    line = run('load', 'Felucca 1.8')
    assert facts(line)['slots'] == 'Felucca 1.8|Other|Saved|Saved 2|', line
    assert restorable(slot('Saved 2')) == restorable(revert)
    assert restorable(get_flash()) == restorable(changed), 'it goes back to what was saved'
    run('delete', 'Saved 2')
    fsck()

    # What isn't valid firmware is never saved.
    broken = bytearray(get_flash())
    broken[FIRST:FIRST+SECTOR] = b'\xff'*SECTOR
    set_flash(broken)
    line = run('load', 'Other')
    assert facts(line)['slots'] == 'Felucca 1.8|Other|Saved|', line
    assert restorable(slot('Felucca 1.8')) == restorable(changed), 'the slot keeps the good copy'
    assert restorable(get_flash()) == restorable(other)

    # A damaged slot is refused before anything changes: a byte of its data, its header, or cut short.
    good = raw(f'{FOLDER}/Other.slt')
    for label, data in (('data', good[:9000]+bytes([good[9000] ^ 1])+good[9001:]), ('header', good[:20]+bytes([good[20] ^ 1])+good[21:]),
                        ('short', good[:len(good)-SECTOR])):
        (folder/'bad').write_bytes(data)
        subprocess.run([MCOPY, '-o', '-i', card, folder/'bad', f'::/{FOLDER}/Bad {label}.slt'], check=True, capture_output=True, env=ENV)
    keep_flash, keep_card = get_flash(), card.read_bytes()
    for label in ('data', 'header', 'short'):
        assert run('load', f'Bad {label}', expect=3).startswith('error SLOT IS DAMAGED'), label
        assert get_flash() == keep_flash and card.read_bytes() == keep_card, label
    for label in ('data', 'header', 'short'):
        run('delete', f'Bad {label}')
    fsck()

    # No room for what's on the unit: refused, with the flash untouched.
    blank(mib=34)
    set_flash(start)
    run('save', 'First')
    filler = folder/'filler'
    free = 0
    for line in subprocess.run([FSCK, '-n', '-v', card], capture_output=True, text=True, env=ENV).stdout.splitlines():
        if ' files, ' in line:
            used, total = line.split(' files, ')[1].split()[0].split('/')
            free = (int(total)-int(used))*8*512
    filler.write_bytes(bytes(free-4096*2))
    subprocess.run([MCOPY, '-i', card, filler, '::/FILLER.BIN'], check=True, capture_output=True, env=ENV)
    set_flash(other)
    keep_flash = get_flash()
    assert run('load', 'First', expect=3).startswith('error CARD IS FULL')
    assert get_flash() == keep_flash
    fsck(after_cut=True)

    # The power goes during a load that saves first. Whatever's there afterwards, trying again finishes it, with nothing lost.
    blank()
    set_flash(start)
    run('save', 'One')
    settings = bytearray(start)
    settings[0x90000:0x91000] = b'\x33'*SECTOR
    set_flash(other)
    run('save', 'Two')
    run('load', 'One')
    set_flash(settings)
    base_card, base_flash = card.read_bytes(), get_flash()
    target = restorable(other)
    saved_old = restorable(slot('One'))
    total = int(run('load', 'Two').split('\t')[0].split()[1])
    assert total > 300, total
    # Every change near the swap of the slot and the start and end of the flash writing would be hours, so a spread of them.
    cuts = sorted({*range(0, 12), *range(total-40, total), *rng.sample(range(total), 170)})
    print(f'  {total} changes in a load, cutting at {len(cuts)}')
    for cut in cuts:
        card.write_bytes(base_card)
        flash.write_bytes(base_flash)
        run('load', 'Two', cut=cut, expect=42)
        fsck(after_cut=True)
        # Every slot is whole, whatever it holds.
        first = slot('One')
        assert first is not None and restorable(first) in (saved_old, restorable(settings)), cut
        assert restorable(slot('Two')) == target, cut
        run('list')
        # Trying again finishes it, and what was on the unit is saved.
        line = run('load', 'Two')
        assert restorable(get_flash()) == target, cut
        assert facts(line)['pending'] == '-' and facts(line)['here'] == 'Two', (cut, line)
        assert restorable(slot('One')) == restorable(settings), f'what was on the unit is lost, cut at {cut}'
        assert facts(line)['slots'] == 'One|Two|', (cut, line)
        fsck(after_cut=True)

    # Firmware packages (.fwsc) on the card. Installing one is a clean install (flash.bin from the firmware's first
    # sector, the regions at their addresses, the rest of the firmware's part erased, what's outside it kept), after
    # saving what's on the unit, and it then becomes a slot of its own, named after it, which the unit belongs to.
    blank()
    unit = firmware('A', settings=0x44)
    set_flash(unit)
    new = bytearray(rng.randbytes(0x93000))
    new[FIRST:FIRST+SECTOR] = b'GOODPKG'.ljust(SECTOR, b'.')
    res = rng.randbytes(0x2800)
    good = package('SMK-37 Pro_016', [(0, 'flash.bin', bytes(new), None), (100, 'ota.bin', rng.randbytes(0x3000), None),
                                      (101, 'res.bin', res, 0xd0000)])
    subprocess.run([MMD, '-i', card, '::/MBOOT', '::/MBOOT/SLOTS', f'::/{FOLDER}'], check=True, capture_output=True, env=ENV)

    def put(name, data, into=FOLDER):
        (folder/'pkg').write_bytes(data)
        subprocess.run([MCOPY, '-o', '-i', card, folder/'pkg', f'::/{into}/{name}'], check=True, capture_output=True, env=ENV)

    put('New firmware 1.0.fwsc', good)
    put('Other model.fwsc', package('FM-1_015', [(0, 'flash.bin', bytes(new), None)], prefix=20))
    line = run('list')
    assert facts(line)['slots'] == 'New firmware 1.0|Other model|' and facts(line)['here'] == '-', line
    assert run('install', 'Other model', expect=3).startswith('error FIRMWARE FILE IS DAMAGED')
    bad = bytearray(good)
    bad[0x30000] ^= 1
    put('Bad.fwsc', bytes(bad))
    keep_flash = get_flash()
    assert run('install', 'Bad', expect=3).startswith('error FIRMWARE FILE IS DAMAGED')
    assert get_flash() == keep_flash
    run('delete-file', 'Bad')
    run('delete-file', 'Other model')
    line = run('install', 'New firmware 1.0')
    fsck()
    expect = bytearray(unit)
    for at in range(FIRST, END, SECTOR):
        if in_scope(at):
            expect[at:at+SECTOR] = b'\xff'*SECTOR
    expect[FIRST:0x93000] = new[FIRST:]
    expect[0xd0000:0xd0000+len(res)] = res
    assert get_flash() == bytes(expect), 'flash.bin and the regions written, the rest of the scope erased, the rest kept'
    # What was on the unit, in no slot, was saved first; the install is a slot now, and the unit's.
    assert facts(line)['slots'] == 'New firmware 1.0|Saved|New firmware 1.0|', line
    assert facts(line)['here'] == 'New firmware 1.0' and facts(line)['active'] == 'New firmware 1.0', line
    assert restorable(slot('Saved')) == restorable(unit)
    assert restorable(slot('New firmware 1.0')) == restorable(expect)
    # Changes go to its slot when another is loaded.
    changed = bytearray(get_flash())
    changed[0xe0000:0xe1000] = b'\x21'*SECTOR
    set_flash(changed)
    line = run('load', 'Saved')
    assert facts(line)['slots'] == 'New firmware 1.0|Saved|New firmware 1.0|', line
    assert restorable(slot('New firmware 1.0')) == restorable(changed), 'the changes went to its slot'
    assert restorable(get_flash()) == restorable(unit)
    # Installing it again: what's on the unit goes to its slot first, then a fresh slot of its own.
    line = run('install', 'New firmware 1.0')
    assert facts(line)['slots'] == 'New firmware 1.0|New firmware 1.0 2|Saved|New firmware 1.0|', line
    assert facts(line)['active'] == 'New firmware 1.0 2', line
    assert restorable(slot('New firmware 1.0')) == restorable(changed) and restorable(slot('New firmware 1.0 2')) == restorable(expect)
    # When its slot wasn't made (the power went just after the install), the next save is named after it all the same.
    run('delete', 'New firmware 1.0 2')
    run('load-file', 'New firmware 1.0')
    changed2 = bytearray(get_flash())
    changed2[0xe0000:0xe1000] = b'\x22'*SECTOR
    set_flash(changed2)
    line = run('load', 'Saved')
    assert facts(line)['slots'] == 'New firmware 1.0|New firmware 1.0 2|Saved|New firmware 1.0|', line
    assert restorable(slot('New firmware 1.0 2')) == restorable(changed2)
    run('delete', 'New firmware 1.0 2')
    # The power goes during an install: trying again finishes it.
    run('load', 'Saved')
    base_card, base_flash = card.read_bytes(), get_flash()
    total = int(run('install', 'New firmware 1.0').split('\t')[0].split()[1])
    for cut in sorted({*range(0, 6), *range(total-10, total), *rng.sample(range(total), 30)}):
        card.write_bytes(base_card)
        flash.write_bytes(base_flash)
        run('install', 'New firmware 1.0', cut=cut, expect=42)
        fsck(after_cut=True)
        line = run('install', 'New firmware 1.0')
        assert facts(line)['pending'] == '-' and get_flash() == bytes(expect), (cut, line)
        assert facts(line)['active'].startswith('New firmware 1.0'), (cut, line)
        assert restorable(slot('Saved')) == restorable(unit), cut
    fsck(after_cut=True)

    # How many blocks the identity is woven into comes from the image's size, not from the bytes there: an identity can
    # go on past the twentieth block, and the image's own byte after the last can be 0x7d, as the bytes that fill up.
    blank()
    set_flash(unit)
    subprocess.run([MMD, '-i', card, '::/MBOOT', '::/MBOOT/SLOTS', f'::/{FOLDER}', '::/MBOOT/SLOTS/FM1'], check=True, capture_output=True, env=ENV)

    def package_is(members, identity='SMK-37 Pro_016', prefix=36, tail=b'', board=2):
        put('P.fwsc', package(identity, members, prefix)+tail, FOLDER if board == 2 else 'MBOOT/SLOTS/FM1')
        state, shown = run('package', 'P', board=board).splitlines()
        if not state.startswith('damaged'):
            assert shown == f'{identity[:31]}\t{prefix}', shown
        return state

    flash_bin = (0, 'flash.bin', bytes(new), None)
    alike = (0, 'flash.bin', b'\x7d'*0x5000, None)
    whole = 'sound 0+93000'
    assert package_is([flash_bin], 'SMK-37 Elite_49010004') == f'{whole} all'
    assert package_is([alike], 'SMK-37 Pro_016', 22) == 'sound 0+5000 all'
    assert package_is([flash_bin], prefix=20) == f'{whole} all'
    assert package_is([flash_bin], prefix=19).startswith('damaged')
    # More blocks than are read to find the list, and an identity longer than is kept, with no sentinel after it.
    assert package_is([flash_bin], prefix=100) == f'{whole} all'
    assert package_is([flash_bin], 'SMK-37 '+'x'*33, prefix=40) == f'{whole} all'
    # Bytes after the image would count as more blocks: it shows as damaged, not only when it's loaded.
    for extra in (1, 10, 47, 48, 1000):
        assert package_is([flash_bin], tail=bytes(extra)).startswith('damaged'), extra
    put('Long.fwsc', package('SMK-37 Elite_49010004', [flash_bin]))
    run('install', 'Long')
    assert get_flash()[FIRST:0x93000] == bytes(new[FIRST:])
    put('Cut.fwsc', package('SMK-37 Pro_016', [flash_bin])[:-32])
    assert run('package', 'Cut').startswith('damaged')
    # Firmware goes only where a load writes: on the SMK-37 not over its kept sectors, on either board not past them.
    reach = lambda end: (0, 'flash.bin', bytes(new)+b'\x5a'*(end-len(new)), None)
    assert package_is([reach(0xc0000)]) == 'sound 0+c0000 all'
    assert package_is([reach(0xc0800)]).startswith('damaged')
    assert package_is([reach(0xc3000)]).startswith('damaged')
    assert package_is([reach(0xff000)]).startswith('damaged')

    # Resources go where they say, if it's the firmware's part of the flash and nothing else of the package is there.
    # The others are left out, and the app says so; they never stand in for the firmware, whatever the list's order.
    two = rng.randbytes(0x2000)

    def res_at(address, kind=101, data=two):
        return (kind, 'res.bin', data, address)

    assert package_is([flash_bin, res_at(0x93000), res_at(0x95000, 102)]) == f'{whole} 93000+2000 95000+2000 all'
    assert package_is([res_at(0xea000), flash_bin]) == f'{whole} ea000+2000 all'
    assert package_is([flash_bin, res_at(None)]) == f'{whole} left-out'
    # An extra with no address isn't meant for the flash (Shrub's crcs.bin), and an empty one is nothing to write.
    assert package_is([flash_bin, res_at(0xea000), (102, 'crcs.bin', b'123', None)]) == f'{whole} ea000+2000 all'
    assert package_is([flash_bin, res_at(None, data=b'')]) == f'{whole} all'
    for address in (0x1000, 0x50000, 0x92000, 0x94800, 0xbf000, 0xc1000, 0xfe000, 0xff000, 0x100000, 0xfffff000):
        for members in ([flash_bin, res_at(address)], [res_at(address), flash_bin]):
            assert package_is(members) == f'{whole} left-out', hex(address)
    assert package_is([flash_bin, res_at(0xa1000, 102), res_at(0x50000, 102)]) == f'{whole} a1000+2000 left-out'
    assert package_is([flash_bin, res_at(0xbe000, data=rng.randbytes(0x2001))]) == f'{whole} left-out'
    assert package_is([flash_bin, res_at(0xfd000, data=rng.randbytes(0x2001))]) == f'{whole} left-out'
    assert package_is([flash_bin, (101, 'flash.bin', two, 0xa0000), (101, 'flash.bin', two, None)]) == f'{whole} a0000+2000 left-out'
    # The FM-1 has no kept sectors in the middle.
    fm1 = lambda members: package_is(members, 'FM-1_015', prefix=20, board=1)
    assert fm1([reach(0xc3000)]) == 'sound 0+c3000 all'
    assert fm1([flash_bin, res_at(0xc0000)]) == f'{whole} c0000+2000 all'
    assert fm1([reach(0xff000)]) == 'sound 0+ff000 all'
    assert fm1([reach(0xff800)]).startswith('damaged')
    assert package_is([flash_bin, res_at(0xa0000), res_at(0xa1000), res_at(0xa2000)]) == f'{whole} a0000+2000 a2000+2000 left-out'
    eight = [res_at(0xa0000+i*0x2000) for i in range(8)]
    assert package_is([flash_bin, *eight]) == f'{whole} '+' '.join(f'{0xa0000+i*0x2000:x}+2000' for i in range(5))+' left-out'
    assert package_is([res_at(0xea000)]).startswith('damaged'), 'no firmware in it'
    put('P.fwsc', package('SMK-37 Pro_016', [res_at(None), res_at(0x50000), flash_bin, res_at(0xea000)]))
    run('install', 'P')
    expect = bytearray(unit)
    for at in range(FIRST, END, SECTOR):
        if in_scope(at):
            expect[at:at+SECTOR] = b'\xff'*SECTOR
    expect[FIRST:0x93000] = new[FIRST:]
    expect[0xea000:0xec000] = two
    assert get_flash() == bytes(expect), 'the firmware whole, and the one resource with a place'

    # macOS's "._" files, beside a slot and a firmware file, aren't listed as damaged ones.
    blank()
    set_flash(firmware('A', settings=0x46))
    run('save', 'Mine')
    put('New.fwsc', good)
    for name in ('._Mine.slt', '._New.fwsc'):
        put(name, b'\x00\x05\x16\x07'+bytes(4092))
    line = run('list')
    assert facts(line)['slots'] == 'Mine|New|', line
    assert run('files') == 'files 1\tNew\tNew'
    fsck()

    # More firmware files than the list holds at once (40): the window on them moves down the list and back, every
    # file shows, they don't count against the slots, and a stopped install is found wherever its file is.
    blank()
    set_flash(firmware('A', settings=0x45))
    subprocess.run([MMD, '-i', card, '::/MBOOT', '::/MBOOT/SLOTS', f'::/{FOLDER}'], check=True, capture_output=True, env=ENV)
    small = package('SMK-37 Pro_016', [(0, 'flash.bin', bytes(new[:0x6000]), None)])
    names = [f'{"file" if i % 3 else "File"} {i:03}' for i in range(95)]
    many = folder/'many'
    many.mkdir()
    for n in rng.sample(names, len(names)):
        (many/f'{n}.fwsc').write_bytes(good if n == 'File 081' else small)
    subprocess.run([MCOPY, '-i', card, *sorted(many.iterdir()), f'::/{FOLDER}/'], check=True, capture_output=True, env=ENV)
    total, down, up = run('files').split('\t')
    assert total == 'files 95', total
    assert down.split('|') == names and up.split('|') == names[::-1], (down, up)
    line = run('save', 'Mine')
    assert facts(line)['slots'].startswith('Mine|File 000|'), line
    base_card, base_flash = card.read_bytes(), get_flash()
    ops = int(run('load-file', 'File 081').split('\t')[0].split()[1])
    card.write_bytes(base_card)
    flash.write_bytes(base_flash)
    run('load-file', 'File 081', cut=ops-3, expect=42)
    line = run('list')
    assert facts(line)['pending'] == 'File 081', line
print('slots OK')
