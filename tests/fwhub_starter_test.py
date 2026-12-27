# SPDX-License-Identifier: MIT
"""Validate the real mixed-board starter ZIP after make starter/release."""
from pathlib import Path
import sys,zipfile
root=Path(__file__).resolve().parents[1]
package=Path(sys.argv[1]) if len(sys.argv)>1 else root/'build/release/m-apps-sd-card.zip'
with zipfile.ZipFile(package) as archive:
    assert archive.testzip() is None
    folder='MBOOT/APPS/FWHUB/'
    for name in ['BOOT.APP','META.TXT','ICON.QOI','NOTICE.TXT']:
        assert folder+name in archive.namelist(),name
    app=archive.read(folder+'BOOT.APP')
    assert app[-8:-4]==b'APP1' and app[-2:]==bytes([1,1]),'M-Deck must retain its FM-1 trailer'
    for app_name in ['MP3','SLOTS','UNBRICK','USBDISK','WIFI','SHARE']:
        data=archive.read('MBOOT/APPS/'+app_name+'/BOOT.APP')
        assert data[-8:-4]==b'APP1' and data[-2:]==bytes([0,1]),app_name
    assert b'name=M-Deck' in archive.read(folder+'META.TXT')
    notice=archive.read(folder+'NOTICE.TXT')
    assert b'BearSSL' in notice and b'Mozilla Public License' in notice
    assert b'0BSD' in notice or b'Zero-Clause BSD' in notice
    assert archive.read('WIFI.TXT')==(root/'starter/WIFI.TXT').read_bytes()
    assert b'M-Deck (FM-1 only)' in archive.read('README.TXT')
    assert not any(name.endswith(('.log','.MET')) or '/SLOTS/FM1/' in name for name in archive.namelist())
print('Starter ZIP: FM-1 M-Deck, universal common apps, notices, icon, and example-only WiFi OK')
