m-apps: a first SD card for the M-VAVE FM-1 and SMK-37
=======================================================

Programs that run from the SD card, without changing the firmware on the unit.
The same files work on an FM-1 and on an SMK-37.

You need
- A unit with an m-card board (https://jvitkauskas.github.io/m-apps/card/),
  or a card slot wired by hand.
- m-bootloader 2.3 or newer on it:
  https://github.com/tidelands/m-bootloader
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
- Card Share lets a computer open the card over WiFi. Choose a network in
  the WiFi app, start Card Share and connect as a guest at the address
  shown on the screen. Press HOME (SEQ REC on the SMK-37) to stop
  sharing.
  Use only on a trusted network. Anyone on it can read and write the card,
  including WIFI.TXT, while Card Share is running.
- Files: plays sounds, reads text and Markdown, and makes, renames, moves,
  copies and deletes files and folders. Hold PLAY (SEQ PLAY) on one for more.
- MP3 Player: plays the MP3 files in the card's root.
- Radio: plays internet radio over WiFi. Browse stations by country or genre,
  or search by name. Hold PLAY on a station to keep it in Favorites. REC
  records what you hear to a WAV in the card's samples folder. Choose a
  network in the WiFi app first. It hasn't been tried on an SMK-37 yet.
- Sampler: records a computer or phone over USB, and saves it as a WAV in the
  card's samples folder. It hasn't been tried on an SMK-37 yet.
- Settings: shows the menu as a list, icons or tiles, in light or dark.
- Slots: keeps firmware and its settings on the card, and swaps between them.
- Unbricker: repairs a broken FM-1 or SMK-37 with this unit and a USB-C cable.
- USB Disk: shows the card to a computer as a USB drive, to copy files.
- WiFi: keeps the networks in WIFI.TXT, and tests them.

Source, licences and news: https://github.com/tidelands/m-apps
Each app's licences are in the NOTICE.TXT in its folder, the launcher's in
MBOOT/NOTICE.TXT.
