# M-Deck for FM-1

## 0.3 graphical gallery and knobs

FirmwareHub-inspired charcoal cards, cyan focus borders, pink synth motifs and mint status badges replace the terminal-style list. Three firmware cards per page show title, maker and saved/update/category status. The display is streamed one scanline at a time; no full framebuffer or downloaded artwork is needed.

**Algorithm knob** scrolls. **Preset clockwise** enters/selects; **Preset counterclockwise** goes back. OCT−/+, PLAY and REC still work. Encoder sampling runs while waiting and between display scanlines. Physical detent direction and responsiveness remain to be verified on the FM-1.

## 0.2 discovery and loading

Browse defaults to popularity by Hub installs, highest first. Saved titles do not override this order. A3 switches Popular/A–Z sorting; F3 searches and G3 filters categories. The selected entry shows its Hub install count. Scrolling reuses the filtered index rather than scanning the catalogue from SD at each step; only changed cards are redrawn. Existing caches retain zero counts until the next catalogue refresh; the browser explicitly reports missing counts and labels its A–Z fallback.

Select **Install firmware** on a saved release or **Download and install** on a catalogue entry. From the SD launcher, this opens the exact package's confirmation screen directly, without the Slots list. Release any held buttons, then hold the physical PLAY button for one second to confirm. REC cancels and returns to M-Deck. The installer saves the current firmware, validates the package and restarts into the selected firmware. It uses Slots as an automatically loaded installer component to fit RAM; no flash routines are added to the browser itself. RAM-only USB testing lacks the launcher handoff, so installing requires starting the browser from SD. Install the ZIP's matching browser, LAUNCH.BIN and Slots together.

A standalone WiFi m-app that downloads firmware packages to m-card. It runs from RAM and returns to the existing launcher. Install packages directly from the browser using the included installer; the browser never programs or erases firmware flash.

**Status: development build. The app builds for FM-1 and has host validation, but the complete workflow has not been tested on an FM-1. Do not describe this version as a hardware-validated release.**

## Install and use

This draft proposes M-Deck for the default m-apps starter card. Until merged and
released upstream, build the starter ZIP from this branch; existing upstream
release ZIPs do not yet include M-Deck.

1. Fit [m-card](https://jvitkauskas.github.io/m-apps/card/) and install
   [m-bootloader](https://github.com/jvitkauskas/m-bootloader) 2.3 or newer.
2. With the toolchains in the root README, run `make starter TOOLCHAIN=/path/to/pi32v2-llvm PI32V2_RUST=/path/to/pi32v2-rust`.
   Extract `build/release/m-apps-sd-card.zip` onto a FAT32 card, preserving any
   existing data and WiFi credentials. This includes the matching M-Deck,
   launcher and Slots installer; do not overwrite them with an older fork ZIP.
3. Set up a network in the WiFi app (open or WPA2-PSK; not WPA3-only).
4. Hold PLAY at power-on, choose SD card, then M-Deck (FM-1 only; hidden on SMK-37).
5. Refresh catalogue once. Browse/search/filter firmware, save favourites,
   download packages to SD and choose Install firmware for the Slots confirmation.

Saved packages and the cached catalogue work offline. The folder stays
`/MBOOT/APPS/FWHUB` to preserve data from earlier M-Deck installations.

Controls: Algorithm scrolls; Preset moves forward/back within the app. Physical REC exits at the root. OCT−/+ also move, PLAY selects, REC backs out or cancels. In lists, **F3** starts search and **G3** cycles categories. Search shows a piano keyboard with each key’s letter, held-key highlighting and live OCT modifier labels; G5 deletes.

**Updates** means that the current catalogue package differs from every version saved for that firmware. It does not identify the installed firmware, compare semantic versions, migrate projects, or install automatically. New versions are separate packages. No old packages, slots, or projects are automatically deleted. Favourites stay visible when their listing leaves the catalogue, with downloading disabled.

Firmware details show a large wrapped title, author/version, plain wrapped description, saved/update status, and four consistent selectable action buttons. Long labels are clipped with an ellipsis inside screen padding. Full descriptions remain available in Source / Info.

**On SD** identifies downloaded versions. Details distinguish a current catalogue version, an older saved version, and an available update. On a saved entry choose **Check / download update** (or **Download available update**). It compares against the cached catalogue; use **Updates → Refresh catalogue online** to check for new releases within the once-per-24-hours limit.

**Updates → View available updates** opens individual current releases. **Download all updates** asks for confirmation, then downloads every compatible available update for firmware already saved on SD. Each package is verified and saved separately, alongside older versions. On cancellation, a full card or a network error, completed packages are kept and the batch stops; retrying skips already-saved updates. Unsupported/incompatible releases are reported and skipped. No batch operation installs firmware.

## Storage and network behaviour

- Final firmware files use long `.fwsc` names under `/MBOOT/SLOTS/FM1/`, including name, version and eight hash characters. Their unique short names end in `FWS`, as Slots expects.
- Catalogue, favourites, clock bounds and package metadata live under `/MBOOT/APPS/FWHUB/`. The `CATALOG.DAT` format is a sequence of 1536-byte records with a CRC32 each. It is separate from firmware/slot formats; no existing files require migration.
- Every package must match the catalogue's exact size and SHA-256, then pass an SD read-back check. Slots performs its own firmware validation at install time. Known old-chip-only packages are blocked on the newer flash chip; unknown compatibility is displayed.
- Writes use named `.TMP` files. A package acquires its installable filename only after verification. Temporary files are reclaimed at startup. Power loss between detaching staging and publishing can leave orphan clusters for a filesystem check to reclaim; it cannot expose a partially written package. Metadata is published first, so interrupted publication can leave harmless orphan metadata.
- M-Deck currently indexes 40 saved packages and conservatively reserves three entries when checking space for downloads/imports. This predates upstream Slots' paged firmware listing; adapting M-Deck to larger collections remains draft work. Existing Slots' larger collections are not removed or truncated.
- Catalogue refresh is limited to one request per 24 hours, with the attempt timestamp persisted before requesting. Failed downloads or invalid catalogues retain the prior cache. Network interruptions restart downloads; there is no range resume.
- Limits: 1024 catalogue source entries, 128 favourites, 8 MiB raw catalogue, 2 MiB firmware, 1 MiB GitHub response, 2047-byte redirect URL and 128 assets in a tagged release. Inputs exceeding bounds fail explicitly.
- Catalogue terms: [The Firmware Hub](https://thefirmwarehub.com/kb/#catalog), CC BY 4.0 compilation. This app filters and normalizes it for FM-1. Maker descriptions remain their makers' work. Firmware bytes come from the maker's GitHub release, never the Hub's package mirror.
- Records with a numeric release asset ID use that immutable maker asset; others require a uniquely matching `.fwsc` of the catalogue's size in the exact tagged release. Ambiguous or unsupported maker installers remain visible without a downloadable package. The final SHA-256 check is always required.
- HTTPS uses a bounded BearSSL TLS 1.2 client with SNI, full chain/hostname checks and bundled CA roots. Redirects must remain HTTPS on supported GitHub/Hub hosts. There is no certificate-bypass mode. Dependencies and public roots are vendored.
- Time is obtained by SNTP each network session because the FM-1 has no RTC. A persisted lower bound rejects rollback. SNTP is unauthenticated; it is not an authenticated time service. If time cannot be established the network operation fails, and offline browsing remains available. The build's supported clock range is December 2026 through December 2031.
- TLS entropy comes from the upstream hardware RNG path, with basic stuck-output checks and distinct seeds per connection. Its physical entropy quality still needs hardware validation. UI, network timing, stack high-water and end-to-end WiFi/SD operation also remain hardware release gates.

## Build

Use the pi32v2 LLVM release `pi32v2-23.1.8-3` and pi32v2 Rust release `pi32v2-1.100.1-2`, plus Cargo, Python 3 and a host Rust compiler. See upstream README for toolchain setup. No computer companion or relay is built or required.

```sh
make fwhub TOOLCHAIN=/path/to/llvm PI32V2_RUST=/path/to/pi32v2-rust
make starter TOOLCHAIN=/path/to/llvm PI32V2_RUST=/path/to/pi32v2-rust
python3 tests/fwhub_test.py
python3 tests/fwhub_tls_test.py             # local untrusted-certificate rejection
python3 tests/fwhub_tls_test.py --live      # public-host handshakes, no catalogue requests
make fuzz FUZZ_CC=/path/to/clang FUZZ_REQUIRE=1
```

The starter ZIP contains the common apps, M-Deck and example WiFi settings. For an upgrade, merge only its MBOOT folder and keep your existing WIFI.TXT and saved data. Host test tools are development tools, not a computer companion. CI also builds the app, runs storage tests, checks TLS rejection, and includes the new parser fuzz target.

Validation results and remaining limits are recorded in [the validation report](FIRMWARE-BROWSER-VALIDATION.md).

## Hardware validation gate

The user must make the FM-1 available and perform power-on/key steps. Use the app as an SD-launched RAM app, with logs read by M-Flasher as upstream AGENTS.md describes.

- Confirm the launcher entry and every navigation/search/info screen on the physical display.
- Join WPA2, cancel during joining, resolve DNS, obtain time and fetch the catalogue. Verify a second refresh uses the rate-limit error and cache.
- Download a supported maker release, verify its file with a computer as an independent observation, then install through Slots. Switch back to a saved firmware and check settings survived. Test cancelling the direct confirmation back to the browser and verify that turning knobs cannot authorize an install.
- Download another version and confirm the previous package is retained. Check favourites, restart persistence, offline use and a local/unknown package copied onto the card.
- Interrupt WiFi and power during a download; restart and confirm partial packages are absent from Slots and saved versions survive.
- Measure stack high-water during RSA/ECDSA handshakes and catalogue parsing; validate the RNG path, radio/clock restoration, watchdog responsiveness and card/display sharing.
- Record board, flash ID, card, access point, bootloader/Slots versions, test results and logs. Only then mark a release hardware-validated.

## Provenance

Based on jvitkauskas/m-apps v0.3 (`03c5da1a56d8051da8f6e98880d6685e56c2bee4`). DNS/TCP/HTTP framing, the Ethernet seam, SHA-256 and dependency-build approach are adapted from the MIT SloppyLoops FM-1 appstore source in the neighbouring `fm1` checkout. WiFi components retain upstream MPL-2.0/Apache-2.0 notices. smoltcp is pinned to 0.14.0 (0BSD); Cargo.lock and vendored package checksums pin its dependency closure. BearSSL 0.6 source is included unchanged; the public CA subset and generated trust-anchor header are under `apps/fwhub/c/`.


## Custom firmware (0.6 unified development)

Choose **Upload firmware** from M-Deck's main menu. Browsing, local WiFi reception
and SD import now run in one M-Deck RAM app and share their radio, network,
display and card resources. The separate MIMPORT helper from 0.5 is obsolete.
The existing Slots component still performs confirmed flash installation.

**Receive over WiFi** serves a local upload page at the plain HTTP IP address shown
on the FM-1 (port 80). The page embeds a per-session upload route internally. Open the address
on the same LAN and upload a raw `.fwsc` body through the page. There is no
external website, relay, SNTP or TLS dependency for this local transfer. REC
stops the receiver. Idle wait is three minutes; stalled uploads time out after
30 seconds. The endpoint runs only while Receive is open and accepts one file
before returning to the receiver menu.

**Import from SD** lists up to 40 `.fwsc` files from `/IMPORT/`. It copies the
selected file into the collection without deleting the original. Both routes
limit files to 2 MiB, stage under GET.TMP, check size, SHA-256 read-back and
FM-1 package structure, then publish a unique `.fwsc` and custom metadata.
An interrupted upload/import cannot publish a partial firmware file. Structural
validation is not an authenticity guarantee; the installer validates region
CRCs and bootability before any flash write.

Imported files show under **Downloaded** with custom/source-unverified labels.
They are separate from Hub favourites/update tracking. Installation selects the
exact file alias, including local packages without metadata, and retains the
usual physical hold-to-confirm. Use the starter from this branch: M-Deck, installer and launcher must match.
WiFi upload and unified mode transitions still need an actual FM-1 test; host checks cannot establish radio behaviour.


## Delete a saved firmware version (0.7 development)

Open **Downloaded**, choose a version, then **Delete from SD**. The same action
is available on a Hub entry when that exact package is already saved. The
confirmation identifies the actual saved file's name and version. Release PLAY,
then hold the physical PLAY button for two seconds; REC or Preset backward
cancels. Knob selection cannot confirm deletion. Releasing early restarts the hold.

Deletion removes only the selected `.fwsc` package and its matching `.MET`
record, refreshes the downloaded list and returns to browsing. It never writes
firmware flash or deletes `.slt` backups, other versions, favourites or original
files in `/IMPORT`. Files referenced by an interrupted install's pending state
are protected; unreadable or damaged Slots state blocks deletion until checked.
The package is removed before metadata; a stopped delete may leave harmless
orphan metadata or clusters, not a partial package or damaged other version.
