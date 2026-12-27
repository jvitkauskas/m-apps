# Firmware Browser validation — 2026-12-15

Development build only. The standalone FM-1 hardware test is still pending; no production release has been made.

## Passed

- pi32v2 build with LLVM `23.1.6-2` and Rust `1.100.0-1`, matching upstream m-apps v0.3.
- Final app: 178,648 bytes including its trailer. Returning-app linker bounds pass, with 8,832 bytes of remaining slot headroom. The low DMA section stays inside the returning app's allowed range.
- Symbol checks: no `core::fmt` or firmware-writing routines are linked into the browser.
- Static direct-call stack estimate: 31,180 bytes, against a 40,960-byte stack. Indirect cryptographic calls and hardware high-water still require measurement; this is not a runtime stack proof.
- Production catalogue normalizer on the cached public feed updated `2026-12-15 17:30 UTC`: 492 entries parsed and indexed on a simulated FAT32 card.
- Host tests for JSON/Unicode bounds, binary record CRCs, HTTP chunks/redirects/framing/truncation, maker asset selection, compatibility, version history and update detection, favourites and SNTP bounds.
- Simulated card tests: failed hashes, full storage, read errors, write errors, preservation of old versions and every-write power interruption. 141 power-cut cases: package publication 16, favourites 7, clock state 6, catalogue replacement 112. Every published package is read back and hashed during recovery inspection.
- 25,000 deterministic parser mutations.
- Coverage-guided libFuzzer run: 7,849,785 inputs in 20 seconds without a crash. Coverage grew from 142 to 577 edges. Used the pi32v2 Rust compiler's host instrumentation with a locally built LLVM 17.0.6 libFuzzer runtime and the Mac linker; the CI harness uses system clang/libFuzzer/lld on Linux.
- Production BearSSL wrapper: live certificate-validated TLS 1.2 handshakes with FirmwareHub, GitHub, GitHub API and GitHub release assets. Untrusted certificates, incorrect server names and expired validation time were rejected. These tests exercised the C engine through host sockets; they do not establish radio/driver operation on an FM-1.
- WiFi apps build for FM-1 and SMK-37; Card Share builds for FM-1 after the additive radio API changes.
- Existing launcher, scene, Card Share UI/SMB/TCP/mDNS, Slots UI, USB Disk UI and WiFi list/screens/join/IP host checks passed.
- ZIP contents verified against the compiled app. Rebuilding the ZIP with unchanged inputs produces identical bytes. It contains only `FWHUB.TXT` and `MBOOT/APPS/FWHUB/{BOOT.APP,META.TXT,NOTICE.TXT}`.

## Existing suite limitations on this Mac

`make test` stops at the unchanged upstream MP3 decoder comparison: `s128_id3`, first sample mismatch at byte 13096. The MP3 decoder and its comparison test were not modified. Remaining relevant checks were run separately.

The upstream external-tool FAT/Slots/Card Share filesystem suites skip here because dosfstools/mtools are unavailable. The new browser tests use self-contained FAT images and did run, including the power-cut cases above.

## Still required on FM-1

SD-launched UI and controls; WPA2/DNS/SNTP/HTTPS over the real radio; download of a real maker package to the physical card; installation and switching through Slots with settings preserved; older-version retention; power/network interruption recovery; hardware RNG quality, stack high-water and restoration of clocks/radio/card state.

Follow the procedure in [Firmware Browser](FIRMWARE-BROWSER.md#hardware-validation-gate). Do not mark the build hardware-validated until these results are recorded with the board, flash chip, card, access point and bootloader versions.

## 0.3 UI and controls checks

The graphical gallery and navigation changes compile for FM-1 with 1,056 bytes of slot headroom. The streamed raster test verifies screen bounds and produces `build/host/fwhub-ui.png`; the quadrature test checks one detent in each direction and consumption of queued steps. Browser storage, power-cut, launcher and WiFi list/screen host checks pass. The physical Algorithm/Preset controls and new gallery still need on-device verification. Earlier binary-size and memory figures above describe 0.1, not 0.3.


Direct browser install flow (development): browser requests now open only the chosen
package's hold-to-confirm screen, without the Slots list or delete action.
A fresh physical PLAY press held for one second is required; REC returns through
the updated launcher to Firmware Browser. Installer validation, current-firmware
backup and pending-write recovery are unchanged. Built for FM-1; direct install,
cancellation and reboot have not yet been exercised on hardware.


## 0.4 UI, saved-state and update checks

The renderer now gives prose, headings and buttons explicit roles; clips long
labels with ellipses; wraps detail titles and descriptions; and renders gallery
titles across scanline strip boundaries. Search draws all 27 piano keys from
the production typing map, highlights held keys, and redraws modifier layers.

Host raster checks verify the complete 14-pixel gallery title, unchanged-page
suppression, complete-card selection redraw, menu padding, plain detail prose,
action bounds and keyboard redraw. The generated gallery/detail/search previews
were visually inspected in `build/host/fwhub-layout-review.png`.

Sorting tests cover descending counts, alphabetical ties, all-zero legacy-cache
fallback, parsing/persisting counts, and catalogue normalization followed by
SD reload (Zebra with 9000 installs ranks ahead of Alpha with 1). Existing
version/hash update tests and older-version retention/power-cut tests pass.
Launcher and Slots screen host checks pass. External-tool Slots filesystem
checks remain unavailable on this Mac; no new physical flash test was performed.

Details expose individual update downloads. Updates offers catalogue refresh,
individual releases and confirmed batch downloads for already-saved firmware.
Batch errors stop further downloads and retain completed packages and older
versions. Unsupported/incompatible update packages are skipped and reported.
The batch network flow and on-device search/layout still require FM-1 testing.

The 0.4 FM-1 build passes returning-RAM bounds and excludes core::fmt and flash
write symbols from the browser. Preliminary direct-call stack estimate before
the final keyboard-layer label change: 33,688 bytes from run, within the 40,960
byte stack; this excludes indirect calls and is not a runtime high-water proof.


## 0.5 custom upload/import checks

Built M-Deck and its separate FM-1 custom-file receiver with returning-RAM
bounds checks; both exclude core::fmt and flash-writing symbols. Host tests
exercise fragmented HTTP headers, request sizes/framing, duplicate lengths,
receive-code matching, unsafe filename rejection, production HTTP-to-SD streaming
in 1/37/512/2048/65536-byte fragments and a truncated body, SD copies that preserve the
source, unique names for repeated imports, wrong-model and truncated packages,
and 56 every-write power cuts while retaining an older saved file. Existing
browser parsing/storage (141 power cuts), gallery, launcher and Slots screen
checks pass. The local HTTP page, radio/TCP upload, cancellation and helper
handoff have not yet been tested on an FM-1. No flash was written during testing.


## 0.6 unified-app investigation

The browser, local WiFi receiver and SD importer now build as one M-Deck RAM
app. The 0.6 ZIP omits the obsolete MIMPORT component. The existing Slots
installer is still used for confirmed flash writes.

| FM-1 memory | 0.5 browser | 0.6 unified |
| --- | ---: | ---: |
| Loaded payload (without trailer) | 191,956 bytes | 205,076 bytes |
| Main-region BSS | 89,332 bytes | 70,892 bytes |
| Main-region free space after stacks | 312 bytes | 5,632 bytes |
| Permitted lower-RAM usage | 3,328 bytes | 21,760 bytes |

The 18,432-byte favourites array plus its 4-byte count now use the allowed
`0x01C16800`–`0x01C20000` region. Linker alignment accounts for the small size
rounding above. This is a nonloaded region; a MaybeUninit-backed allocation is
explicitly zeroed before borrowing it on every app entry. A host test poisons
the retained bytes and verifies an empty, fully cleared favourites state.
Normal favourites loading and persistence tests continue to pass.

UI, SD Store, TCP storage and the concrete radio/link type are shared between
modes. The importer borrows the library's file-index buffer; the library is
reloaded when returning. No catalogue or favourites limits were reduced.

An initial trial fit in RAM but the compiler inlined upload locals into the
browser's permanent frame, producing a 43,192-byte direct-call stack estimate.
Explicit function boundaries avoid that: the final direct-call estimate is
31,512 bytes from run, versus 40,960 bytes allocated. The custom-mode path is
about 21,200 bytes plus its caller. This analysis excludes indirect calls and
is not a runtime high-water measurement.

FM-1 build/link bounds, no-core::fmt/no-flash-write audit, favourites reset,
existing browser storage/parser/power-cut tests (141 cuts), custom HTTP/SD
streaming/import tests (56 cuts), UI raster, launcher and Slots screen checks
pass. Still required on the device: repeated browse/upload/import transitions,
WiFi transfer on a LAN, favourites after returning/relaunching, SD and run-ram
clock routes, and runtime stack high-water. No 0.6 build has been installed or
run on the FM-1 during this investigation.


## 0.6.1 upload-address usability

The upload page now opens at the plain IPv4 HTTP address on port 80. GET `/`
serves the page with a per-session POST route embedded in its JavaScript; no
receive ID or port suffix needs typing. POST `/` and stale/wrong session routes
remain rejected. The main action is now labelled Upload firmware. HTTP framing,
page-token substitution, streaming/import and power-cut host checks pass; actual
browser transfer at the new address still requires an FM-1 test. No mDNS hostname
is advertised by this patch.


## 0.7 saved-version deletion

Delete from SD appears only for a saved package and targets its exact short
alias, including custom files without metadata. Confirmation uses the saved
file's own metadata and displays its full stored name/version. A fresh two-second
physical PLAY hold is required after release; knobs only select/cancel.

Host tests cover held-on-entry suppression, uninterrupted hold, early release,
cancel and timer wrap; selected-version deletion; metadata cleanup; preservation
of favourites, another version and a same-alias `.slt` backup; metadata-less
selection; unknown aliases; valid pending-install and damaged-state protection;
and every one of the four SD writes during deletion interrupted in turn. The
existing 141 browser and 56 custom-import publication/recovery cases pass.
Raster tests include the bottom Delete action. The FM-1 build passes RAM bounds
and contains no firmware-writing symbols. Actual deletion/confirmation on the
FM-1 has not yet been tested; no card data was deleted during development tests.


## Upstream starter-card draft (based on 875469b)

The upstream contribution preserves the m-apps root README and adds M-Deck as an
FM-1-specific starter app. The same ZIP keeps universal common-app binaries;
the launcher uses the existing APP1 board trailer to omit recognized other-board
apps. Malformed/unreadable entries retain the loader's existing error behaviour.
Loader board enforcement is unchanged.

Validation on this branch:
- `make -j2 all` passes for both boards and universal apps, using checksum-verified
  LLVM 23.1.8-3 / Rust 1.100.1-2. M-Deck's memory/symbol audit passes with 2,784
  bytes of main-region headroom.
- `make starter` and the real ZIP integration check pass: M-Deck/metadata/icon/
  all dependency notices, six universal common apps, board-specific trailers,
  and the unchanged example WiFi file are present.
- Host tests pass for board-filtered picker lists (FM-1, SMK-37 and unknown),
  M-Deck parsing/storage/deletion/import (201 simulated power cuts), exact
  installer handoff across 60 paged firmware files, TLS untrusted-certificate
  rejection, UI raster,
  Slots screens, WiFi lists/screens and memory copying.
- `make test` reaches the unchanged upstream MP3 decoder mismatch on this Mac:
  s128_id3, first differing byte 13096. The M-Deck tests before it pass; remaining
  relevant checks were run separately. External-tool filesystem tests skip
  without dosfstools/mtools. This is not reported as a full-suite pass.

No device was run for this draft. Before merge: physical knob/piano behaviour,
WPA2/DNS/SNTP/HTTPS, local browser upload, interrupted download/delete/import,
confirmed installation/restore, mode transitions, lower-RAM retention and stack
high-water need FM-1 validation; the shared starter's SMK-37 route also needs
hardware checking. The app still has a 40-package index/conservative count limit
that predates upstream Slots' paged file list and needs follow-up review.
