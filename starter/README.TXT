m-apps: a first SD card for the M-VAVE FM-1 and SMK-37
=======================================================

Programs that run from the SD card, without changing the firmware on the unit.
Use this card on either unit; apps built for the other board are hidden.

You need
- A unit with an m-card board (https://jvitkauskas.github.io/m-apps/card/),
  or a card slot wired by hand.
- m-bootloader 2.3 or newer on it:
  https://github.com/jvitkauskas/m-bootloader
- An SD card formatted FAT32.

Setting up the card
1. Copy the MBOOT folder and WIFI.TXT to the root of the card. This
   README.TXT can go too, or not.
2. For WiFi, open WIFI.TXT in a text editor and put in your network's name
   and password. You can also add networks later with the WiFi app.
3. Put the card in the unit.

Starting it
Hold PLAY (FM-1) or SEQ PLAY (SMK-37) while switching the unit on. In
m-bootloader's menu, SD CARD is at the top: choose it, and the launcher shows
the apps.

The apps
- M-Deck (FM-1 only): browse firmware over WiFi, keep favourites and versions
  offline, download updates, and import custom .fwsc files from SD or a local
  browser. Install firmware opens Slots confirmation; saved versions can be
  deleted by holding physical PLAY for two seconds. WiFi uses WIFI.TXT.
  Development build: full workflow still needs hardware validation.
- Card Share lets a computer open the card over WiFi. Choose a network in
  the WiFi app, start Card Share and connect as a guest at the address
  shown on the screen. Press REC to stop sharing.
  Use only on a trusted network. Anyone on it can read and write the card,
  including WIFI.TXT, while Card Share is running.
- MP3 Player: plays the MP3 files in the card's root.
- Slots: keeps firmware and its settings on the card, and swaps between them.
- Unbricker: repairs a broken FM-1 or SMK-37 with this unit and a USB-C cable.
- USB Disk: shows the card to a computer as a USB drive, to copy files.
- WiFi: keeps the networks in WIFI.TXT, and tests them.

Source, licences and news: https://github.com/jvitkauskas/m-apps
Each app's licences are in the NOTICE.TXT in its folder, the launcher's in
MBOOT/NOTICE.TXT.
