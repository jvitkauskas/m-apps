// SPDX-License-Identifier: MIT
//! The sampler on this computer. See tests/sampler_test.py.
//!
//!   sampler_host logic            the USB requests, the ring, the knobs, the editing
//!   sampler_host card IMAGE       takes recorded through the ring onto a card image, and saved each way
//!   sampler_host screens OUT_DIR  the screens, as PPM: each in strips as the app draws it, checked against it whole
#[path = "../apps/sampler/call.rs"]
#[allow(dead_code)]
mod call;
#[path = "../apps/sampler/engine.rs"]
#[allow(dead_code)]
mod engine;
#[path = "../apps/sampler/fonts.rs"]
mod fonts;
#[path = "../apps/sampler/look.rs"]
#[allow(dead_code)]
mod look;
#[path = "../apps/sampler/store.rs"]
#[allow(dead_code)]
mod store;
#[path = "../apps/sampler/take.rs"]
#[allow(dead_code)]
mod take;

use kit::audio::HALF_WORDS;
use kit::canvas::{N, Piece};
use kit::panel;
use kit::usb_audio::check;
use look::{Look, Model, State, Strip};
use store::{Name, Store};
use take::{COLUMNS, Detail, Edit, Overview, Playing, RATE, View, loud};

/// Frame n of the test's sound: the two sides are different, and neighbours too, so a frame lost, doubled or swapped
/// shows. tests/sampler_test.py has the same.
fn frame(n: u32) -> u32 {
    let l = (n * 7 % 20001) as i32 - 10000;
    let r = (n * 13 % 16001) as i32 - 8000;
    l as u32 & 0xffff | (r as u32) << 16
}

fn usb() {
    let d = check::configuration();
    assert_eq!(usize::from(d[2]) | usize::from(d[3]) << 8, d.len());
    let (mut at, mut interfaces, mut ends) = (0, 0, 0);
    while at < d.len() {
        assert!(d[at] >= 2 && at + usize::from(d[at]) <= d.len(), "a descriptor at {at}");
        interfaces += u32::from(d[at + 1] == 4);
        ends += u32::from(d[at + 1] == 5);
        at += usize::from(d[at]);
    }
    assert_eq!((at, interfaces, ends), (d.len(), 3, 1));
    // The audio control's own length: its header and terminals.
    assert_eq!(usize::from(d[18 + 5]), 9 + 12 + 9);

    let answers = check::requests(&[
        [0x80, 6, 0, 1, 0, 0, 18, 0],     // the device
        [0x01, 11, 1, 0, 1, 0, 0, 0],     // the stream, before it's configured
        [0x00, 9, 1, 0, 0, 0, 0, 0],      // configure
        [0x80, 8, 0, 0, 0, 0, 1, 0],      // which configuration
        [0x01, 11, 1, 0, 1, 0, 0, 0],     // open the stream
        [0x81, 10, 0, 0, 1, 0, 1, 0],     // is it
        [0x01, 11, 0, 0, 0, 0, 0, 0],     // the control interface's only setting
        [0x01, 11, 2, 0, 1, 0, 0, 0],     // a setting there isn't
        [0x01, 11, 0, 0, 1, 0, 0, 0],     // close it
        [0xa1, 0x81, 0, 1, 0, 2, 2, 0],   // a volume there isn't
        [0x01, 11, 1, 0, 1, 0, 0, 0],     // open
        [0x00, 9, 0, 0, 0, 0, 0, 0],      // unconfigure
    ]);
    let open: Vec<bool> = answers.iter().map(|a| a.1).collect();
    let t = true;
    let f = false;
    assert_eq!(open, [f, f, f, f, t, t, t, t, f, f, t, f]);
    let done: Vec<Option<usize>> = answers.iter().map(|a| a.0.as_ref().map(Vec::len)).collect();
    let (s, ok) = (None, Some(0));
    assert_eq!(done, [Some(18), s, ok, Some(1), ok, Some(1), ok, s, ok, s, ok, ok]);
    assert_eq!((answers[3].0.as_deref(), answers[5].0.as_deref()), (Some(&[1][..]), Some(&[1][..])));
}

/// A computer's packets and the speaker's halves, at clocks a little apart, for some seconds: how many frames were
/// silent after it began, how often a frame was dropped or doubled, and the most that waited.
fn clocks(usb_hz: f64, dac_hz: f64, seconds: f64) -> (u32, u32, u32) {
    engine::listen();
    engine::gain(256);
    let (mut sent, mut usb_at, mut dac_at) = (0u32, 0.0, 0.0);
    let (mut silent, mut jumps, mut most, mut begun, mut last) = (0, 0, 0, false, 0u32);
    let mut half = vec![0i32; HALF_WORDS];
    while usb_at < seconds {
        if usb_at <= dac_at {
            let due = ((usb_at + 0.001) * usb_hz) as u32;
            // Each frame has its number, so that what comes out says which it was; never 0.
            let packet: Vec<u32> = (sent..due).map(|n| (n % 30000 + 1) * 0x10001).collect();
            engine::check::packet(&packet);
            sent = due;
            usb_at += 0.001;
            continue;
        }
        engine::check::half(&mut half);
        dac_at += 1152.0 / dac_hz;
        most = most.max(engine::waiting());
        for f in half.chunks_exact(2) {
            assert_eq!(f[0], f[1]);
            let n = (f[0] / 256) as u32;
            if n == 0 {
                silent += u32::from(begun);
                continue;
            }
            if begun && n != last % 30000 + 1 {
                jumps += 1;
            }
            (begun, last) = (true, n);
        }
    }
    assert!(begun);
    (silent, jumps, most)
}

fn ring() {
    let dac = 24_000_000.0 / 544.0;
    for host in [44100.0, 44100.0 * 1.0005, 44100.0 * 0.9995, 44117.6] {
        let (silent, jumps, most) = clocks(host, dac, 60.0);
        println!("  USB at {host:.1} Hz: {silent} silent, {jumps} jumps, {most} waiting at most, in 60 s");
        // A frame at a time is left out or played twice, as many as the clocks are apart, and it never runs dry.
        assert!(most < 6000 && silent == 0, "{most} {silent}");
        assert!(f64::from(jumps) < 60.0 * (dac - host).abs() + 1200.0, "{jumps}");
    }

    // Recording: a card that's away for 0.7 s loses nothing, and a longer one is counted.
    for (stall_ms, whole) in [(700, true), (900, false)] {
        engine::listen();
        for n in 0..100 {
            engine::check::packet(&[n; 44]);
        }
        engine::record();
        let mut sent = 0;
        for _ in 0..stall_ms {
            let p: Vec<u32> = (sent..sent + 44).map(frame).collect();
            engine::check::packet(&p);
            sent += 44;
        }
        engine::hold();
        engine::check::packet(&[1; 44]);
        let mut got = Vec::new();
        loop {
            let f = engine::recorded(1, 8192);
            if f.is_empty() {
                break;
            }
            got.extend_from_slice(f);
            engine::taken(f.len() as u32);
        }
        assert_eq!(engine::lost() == 0, whole, "{} lost", engine::lost());
        // Up to 127 frames from just before are kept too.
        let first = got.len() - (sent - engine::lost()) as usize;
        assert!(first < 128);
        assert!(got[first..].iter().enumerate().all(|(i, &f)| f == frame(i as u32)));
    }

    // Playing: all of it comes out, once, in order.
    engine::play();
    let (mut n, mut out, mut half) = (0u32, Vec::new(), vec![0i32; HALF_WORDS]);
    while out.len() < 100_000 {
        let p: Vec<u32> = (n..(n + 4096).min(90_000)).map(frame).collect();
        if p.is_empty() {
            engine::end();
        } else if engine::put(&p) {
            n += p.len() as u32;
            continue;
        }
        engine::check::half(&mut half);
        out.extend(half.chunks_exact(2).map(|f| (f[0] / 256) as u32 & 0xffff | ((f[1] / 256) as u32) << 16));
    }
    assert!((0..90_000).all(|i| out[i as usize] == frame(i)) && out[90_000..].iter().all(|&f| f == 0));
    assert_eq!(engine::waiting(), 0);
}

fn knobs() {
    let cycle = [0b11u8, 0b01, 0b00, 0b10];
    let mut both = Vec::new();
    for way in [1usize, 3] {
        let mut k = panel::Knob::new();
        k.step(0b11);
        let (mut at, mut clicks) = (0, 0);
        for _ in 0..40 {
            at = (at + way) % 4;
            clicks += k.step(cycle[at]);
            clicks += k.step(cycle[at]);
        }
        assert_eq!(clicks.abs(), 10);
        // Bouncing between two states isn't a click.
        for i in 0..20 {
            assert_eq!(k.step(cycle[i % 2]), 0);
        }
        both.push(clicks);
    }
    assert_eq!(both[0], -both[1]);
}

/// Each button's light is at its own place, and no other's.
fn lights() {
    let all =
        [panel::SEL, panel::HOME, panel::SAVE, panel::PLAY, panel::REC, panel::SEQ, panel::low_key(), panel::high_key()];
    let at = |set: u64| -> Vec<(usize, u32)> { (0..11).map(|c| (c, panel::rows(set, c))).filter(|p| p.1 != 0).collect() };
    // From felucca-bsp's FM1_KEYMAP: the column, and the row's bit (PA5 is bit 1, PA6 bit 2, PA8 bit 4).
    // PLAY's is its green light, where there is no button.
    let want = [(4, 2), (7, 2), (5, 2), (8, 2), (7, 4), (1, 2), (3, 16), (5, 4)];
    for (button, place) in all.into_iter().zip(want) {
        assert_eq!(at(button), [place]);
    }
    assert_eq!(at(0), []);
    // The piano has a light a key.
    assert_eq!(at(panel::PIANO_KEYS).iter().map(|p| p.1.count_ones()).sum::<u32>(), 27);
    assert_eq!((panel::piano(panel::low_key()), panel::piano(panel::high_key())), (1, 1 << 26));
}

/// The SMK-37's words, rows and keys, against felucca-bsp's boards/smk37/fm1_input.h (pull request 30).
fn smk37() {
    use panel::{smk_down, smk_rows, smk_word};
    // Its columns are kit::keys', and nothing is lit.
    assert_eq!([0, 7, 8, 15].map(|c| smk_word(c, 0, 0)), [0xfeff_ffff, 0x7fff_ffff, 0xfffe_ffff, 0xff7f_ffff]);
    // The words m-bootloader lights PLAY and > with, in group 1, and < in group 0.
    assert_eq!(smk_word(0, 1, panel::PLAY | panel::SAVE | panel::HOME) & 0xffff, !0x1001 & 0xffff);
    assert_eq!(smk_word(0, 0, panel::PLAY | panel::SAVE | panel::HOME) & 0xffff, !1 & 0xffff);
    // No light touches the converter's address or a column.
    for group in 0..2 {
        assert_eq!(smk_word(3, group, u64::MAX) | 0xffc7, smk_word(3, group, 0) | 0xffc7);
    }
    let pins = [(0, 2), (0, 5), (0, 6), (0, 7), (0, 9), (7, 6), (7, 8), (7, 9)];
    assert_eq!(pins, kit::keys::SMK_ROWS);
    for (row, (port, pin)) in pins.into_iter().enumerate() {
        let low = |p: u32| if p == port { !(1u32 << pin) } else { u32::MAX };
        assert_eq!(smk_rows(low(0), low(7)), 1 << row);
    }
    panel::board(true);
    let at = |cell: u8| {
        let mut raw = [0; 16];
        raw[usize::from(cell >> 4)] = 1 << (cell & 15);
        smk_down(&raw)
    };
    let want = [
        (0x66, panel::OCT_DOWN), (0x36, panel::OCT_UP), (0x85, panel::SEL), (0x96, panel::HOME), (0x56, panel::SAVE),
        (0x35, panel::SEQ), (0x16, panel::PLAY), (0x46, panel::REC), (0x52, panel::low_key()), (0xe4, panel::high_key()),
    ];
    for (cell, button) in want {
        assert_eq!(at(cell), button);
    }
    assert_eq!(panel::piano(at(0xf2)), 1);
    assert_eq!(panel::piano(at(0x34)), 1 << 26);
    // Every other cell is nothing: 27 keys, the ends and eight buttons in all.
    let all = (0..=255u8).filter(|c| c & 15 < 8).map(at).filter(|&m| m != 0);
    let (count, sum) = all.fold((0, 0), |(n, s), m| (n + 1, s | m));
    assert_eq!((count, sum.count_ones()), (37, 37));
    // kit::board's keys: < and > here, and OCT- and OCT+ on the FM-1.
    use kit::board::{KEY_NEXT, KEY_PREV, KEY_RECOVERY, KEY_SELECT};
    assert_eq!(panel::buttons(KEY_PREV | KEY_NEXT), panel::HOME | panel::SAVE);
    assert_eq!(panel::buttons(KEY_RECOVERY), panel::REC);
    panel::board(false);
    assert_eq!(panel::buttons(KEY_PREV | KEY_NEXT), panel::OCT_DOWN | panel::OCT_UP);
    assert_eq!(panel::buttons(KEY_SELECT | KEY_RECOVERY), panel::PLAY | panel::HOME);
    assert_eq!(panel::buttons(0), 0);
    use kit::{keys, textentry};
    // SELECT moves a list's cursor, and stops at its ends.
    panel::turn(panel::SELECT, 2);
    assert_eq!((panel::scrolled(3, 9), panel::scrolled(3, 9)), (5, 3));
    panel::turn(panel::SELECT, -7);
    assert_eq!(panel::scrolled(3, 9), 0);
    panel::turn(panel::SELECT, 7);
    assert_eq!(panel::scrolled(3, 9), 9);
    // Or a click at a time, with no more than two kept for later.
    panel::turn(panel::SELECT, -20);
    let clicks: [i32; 4] = std::array::from_fn(|_| panel::turned_once(panel::SELECT));
    assert_eq!(clicks, [-1, -1, -1, 0]);
    assert_eq!(panel::as_keys(panel::OCT_UP | panel::low_key()), (1, keys::NEXT | keys::OCT_UP));
    assert_eq!(panel::as_keys(panel::high_key() | panel::PLAY), (1 << 26, keys::PLAY));
    assert_eq!(panel::as_keys(panel::HOME | panel::SAVE), (0, keys::BACK));
    // What types something in a layer, with OCT- and OCT+: 26 letters and delete.
    assert_eq!(textentry::typing(textentry::LOWER), panel::PIANO_KEYS | panel::OCT_DOWN | panel::OCT_UP);
    assert_eq!(textentry::typing(textentry::MORE).count_ones(), 17 + 1 + 2);
}

fn editing() {
    // The overview against the frames themselves, through several halvings.
    let mut o = Overview::new();
    o.clear();
    let mut all = Vec::new();
    let mut n = 0u32;
    for size in [1u32, 63, 700, 8192, 44, 8192, 100_000, 77, 400_000].into_iter().cycle().take(18) {
        let part: Vec<u32> = (n..n + size).map(|i| if i % 50_000 < 200 { frame(i) } else { 0 }).collect();
        o.add(&part);
        all.extend_from_slice(&part);
        n += size;
    }
    assert_eq!(o.frames, n);
    let truth = |a: u32, b: u32| all[a as usize..b as usize].iter().map(|&f| loud(f)).max().unwrap_or(0);
    assert_eq!(o.peak(0, n), truth(0, n));
    for i in 0..50 {
        let (a, b) = (n / 50 * i, n / 50 * (i + 1));
        assert!(o.peak(a, b) >= truth(a, b), "a peak missed in {a}..{b}");
    }

    for (a, b, c) in [(1u32 << 29, 63, 64), (123_456_789, 199, 200), (5, 1, 3), (0, 1, 2)] {
        assert_eq!(u64::from(take::share(a, b, c)), u64::from(a) * u64::from(b) / u64::from(c));
    }
    assert_eq!([0, 2048, 8192, 32768, 40000].map(take::height), [0, 8192, 16384, 32768, 32768]);
    assert_eq!([(1, 500), (-1, 40), (1, 20), (-2, 20)].map(|(n, ms)| take::quicker(n, ms)), [1, -2, 4, -12]);
    // The loudest there is, and the quietest, go to just under full or 64 times.
    for (peak, want) in [(32768, 4000), (500, 262_144), (3, 262_144), (0, 4096)] {
        let gain = Edit { normalize: true, ..Edit::whole(1) }.gain(peak);
        assert_eq!(gain, want);
        assert!((peak as i32).checked_mul(gain).is_some());
    }
    // However it's turned, there's always something left, inside the take.
    for frames in [1u32, 100, 5000, 44100, 300_000_000] {
        let mut e = Edit::whole(frames);
        let mut v = View::whole(frames);
        let mut seed = 1u32;
        for _ in 0..20_000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let (end, clicks) = (seed >> 16 & 1 != 0, (seed >> 20 & 63) as i32 - 32);
            if seed >> 27 == 0 {
                v.zoom(clicks / 8, &e, frames);
            } else {
                e.trim(end, clicks, &v, frames);
                v.follow(end, &e, frames);
            }
            assert!(e.start < e.end && e.end <= frames, "{e:?} of {frames}");
            assert!(v.frames >= frames.min(COLUMNS as u32) && v.from + v.frames <= frames, "{v:?} of {frames}");
            // What was moved is in sight.
            let c = v.column(if end { e.end } else { e.start });
            assert!(seed >> 27 == 0 || (0..=COLUMNS as i32).contains(&c), "{c}: {e:?} {v:?}");
        }
        // As close as it goes, a click is a frame.
        if frames >= 5000 {
            e = Edit::whole(frames);
            v.zoom(40, &e, frames);
            assert!(v.frames < 2 * COLUMNS as u32, "{v:?}");
            e.trim(false, 1, &v, frames);
            assert_eq!(e.start, 1);
            v.zoom(-40, &e, frames);
            assert_eq!((v.from, v.frames, v.times()), (0, frames, 1));
        }
    }
    // Where it's heard, a ring behind: a loop of 1000 frames, and its first time round from 600.
    let e = Edit { start: 100, end: 1100, ..Edit::whole(5000) };
    let first = Playing { at: 1100, from: 600, round: false };
    assert_eq!([0, 500, 900].map(|w| first.heard(&e, w)), [1100, 600, 600]);
    let later = Playing { at: 300, from: 100, round: true };
    assert_eq!([0, 200, 201, 1200, 1201].map(|w| later.heard(&e, w)), [300, 100, 1099, 1100, 1099]);
    // Close up, the columns are the take's own loudest.
    let mut d = Detail::new();
    let mut e = Edit::whole(n);
    e.start = 123_456;
    let mut v = View::whole(n);
    assert_eq!(d.wants(&v, &o), None);
    for zoom in [6, 3, 2] {
        v.zoom(zoom, &e, n);
        let mut reads = 0;
        while let Some((at, most)) = d.wants(&v, &o) {
            assert!(d.columns(&v).is_none());
            d.add(&all[at as usize..(at + most.min(4096)) as usize]);
            reads += 1;
        }
        let Some(c) = d.columns(&v) else {
            assert_eq!(reads, 0);
            continue;
        };
        for i in 0..COLUMNS {
            assert_eq!(u32::from(c[i]), truth(v.at(i), v.at(i + 1)), "column {i} of {v:?}");
        }
        println!("  {}x: {} frames shown, {reads} reads", v.times(), v.frames);
    }
    assert!(d.columns(&v).is_some());
    let e = Edit { mono: true, normalize: true, ..Edit::whole(4) };
    let mut f = [100 | 300 << 16, 0xffff | 0xffff << 16, 0x7fff | 0x7fff << 16, 0x8000 | 0x8000 << 16];
    assert_eq!(e.convert(&mut f, 8192), 8);
    assert_eq!(f[..2], [400 | 0xfffe << 16, 0x7fff | 0x8000 << 16]);
    assert_eq!((e.gain(16000), e.gain(1), e.gain(0)), (8192, 262_144, 4096));
}

/// How many pieces a file in a card's image is in, by its FAT.
fn pieces(b: &[u8], short: &[u8; 11]) -> usize {
    let le = |at: usize, n: usize| (0..n).fold(0, |v, i| v | (b[at + i] as usize) << (8 * i));
    let entry = (0..b.len()).step_by(32).find(|&i| b[i..i + 11] == *short).unwrap();
    let (fat, mut c) = (le(14, 2) * 512, le(entry + 26, 2) | le(entry + 20, 2) << 16);
    let mut n = 1;
    loop {
        let next = le(fat + 4 * c, 4) & 0xfff_ffff;
        if next >= 0xfff_fff8 {
            return n;
        }
        n += usize::from(next != c + 1);
        c = next;
    }
}

/// Records frames 0 to n through the ring, as the app does.
fn record(s: &mut Store, o: &mut Overview, n: u32) {
    o.clear();
    s.ready().unwrap();
    s.begin().unwrap();
    engine::listen();
    // From a whole sector, so nothing from before is in it.
    while engine::check::written() % 128 != 0 {
        engine::check::packet(&[0]);
    }
    engine::record();
    let mut sent = 0;
    loop {
        while sent < n && engine::check::kept() < 12_000 {
            let p: Vec<u32> = (sent..(sent + 45).min(n)).map(frame).collect();
            sent += p.len() as u32;
            engine::check::packet(&p);
        }
        let last = sent == n;
        let f = engine::recorded(if last { 1 } else { 2048 }, 8192);
        let k = if last { f.len() } else { f.len() & !127 };
        if k == 0 {
            break;
        }
        s.append(o.frames, &f[..k]).unwrap();
        o.add(&f[..k]);
        engine::taken(k as u32);
    }
    assert_eq!((o.frames, engine::lost()), (n, 0));
    s.recorded().unwrap();
}

fn card(path: &str) {
    let image: &'static mut [u8] = std::fs::read(path).unwrap().leak();
    let (at, len) = (image.as_ptr(), image.len());
    kit::card::attach(image);
    let mut s = Box::new(Store::new());
    let mut o = Box::new(Overview::new());
    s.files.mount((len / 512) as u32).unwrap();
    let n = 100_003;
    let whole = Edit::whole(n);
    let edits = [
        whole,
        Edit { start: 12_345, end: 77_778, ..whole },
        Edit { mono: true, ..whole },
        Edit { start: 1, end: 50_000, mono: true, normalize: true },
        Edit { normalize: true, ..whole },
    ];
    for (i, e) in edits.into_iter().enumerate() {
        record(&mut s, &mut o, n);
        // Reading any part back gives the same frames.
        for at in [0, 1, 127, 128, 4095, 99_000] {
            let got = s.read(at, 5000).unwrap();
            assert!(got.len() as u32 == 4096.min(n - at));
            assert!(got.iter().enumerate().all(|(i, &f)| f == frame(at + i as u32)), "from {at}");
        }
        let mut last = 0;
        let name = s.next().unwrap();
        s.save(&name, &e, &o, &mut |p| last = p).unwrap();
        assert_eq!(name.bytes(), format!("SMP{:03}.WAV", i + 1).as_bytes());
        assert!(last == 0 || last >= 100, "{last} %");
    }
    // A firmware's call is read and answered once, from the folder the app was started from and no other.
    for (i, folder) in ["/MBOOT/APPS/SAMPLER", "/FM1/FM-1_16/SAMPLER"].into_iter().enumerate() {
        for (k, _) in folder.match_indices('/').skip(1).chain([(folder.len(), "")]) {
            s.files.create(&folder[..k], true).unwrap();
        }
        let back = "loom8://sample?track=7&sound=0&knob=1&engine=7";
        let note = format!("back={back}\nfrom=LOOM-8 SD\ntag=T7\npage=EDIT\nfor=slice\nlook=0\n");
        let at = |name: &str| format!("{folder}/{name}");
        s.files.create(&at("CALL.TXT"), false).unwrap();
        s.files.write(&at("CALL.TXT"), 0, note.as_bytes()).unwrap();
        assert!(call::Call::read(&mut s.files).is_none(), "one for another folder");
        let cluster = s.files.cluster(folder).unwrap();
        s.files.set_home(cluster);
        let c = call::Call::read(&mut s.files).unwrap();
        assert_eq!([c.from(), c.tag(), c.page(), c.purpose(), c.look()], [&b"LOOM-8 SD"[..], b"T7", b"EDIT", b"slice", b"0"]);
        let (result, file) = [("nothing", ""), ("saved", "/samples/SMP005.WAV")][i];
        c.answer(&mut s.files, result, file.as_bytes()).unwrap();
        let mut got = [0; 512];
        let n = s.files.read(&at("REPLY.TXT"), 0, &mut got).unwrap();
        assert_eq!(std::str::from_utf8(&got[..n]).unwrap(), format!("back={back}\nresult={result}\nfile={file}\n"));
        assert!(call::Call::read(&mut s.files).is_none());
    }
    s.files.set_home(0);
    // A card too full for a second copy: it says so, leaves nothing half made, and the take can still be saved whole.
    record(&mut s, &mut o, n);
    let (_, free) = s.files.space().unwrap();
    s.files.create("/FILL", false).unwrap();
    s.files.truncate("/FILL", (free - 100) * 1024).unwrap();
    let name = s.next().unwrap();
    assert!(s.save(&name, &Edit { mono: true, ..whole }, &o, &mut |_| ()).is_err());
    assert!(s.files.info("/samples/SMP006.WAV").is_err());
    // A name that's taken, in capitals or not, leaves both as they were.
    let taken = Name::typed(b"smp001").unwrap();
    assert_eq!(s.save(&taken, &whole, &o, &mut |_| ()), Err(kit::fat::files::Fail::Exists));
    // Names as they're typed.
    let of = |t: &[u8]| Name::typed(t).map(|n| String::from_utf8(n.bytes().to_vec()).unwrap());
    assert_eq!([&b""[..], b"  ", b" .. ", b"123456789012345678901"].map(of), [None, None, None, None]);
    assert_eq!(of(b" My kick 2. ").unwrap(), "My kick 2.WAV");
    assert_eq!(of(b"12345678901234567890").unwrap(), "12345678901234567890.WAV");
    let mine = Name::typed(b"Long hi-hat, loud").unwrap();
    assert!(s.save(&mine, &whole, &o, &mut |_| ()).is_ok());
    // A take left by the power going is cleared.
    s.files.remove("/FILL").unwrap();
    record(&mut s, &mut o, 5000);
    s.ready().unwrap();
    assert!(s.files.info("/samples/TAKE.TMP").is_err());
    // On a card with gaps where files were, a take is in one piece: a reader may take only so many (LOOM-8: 12).
    s.files.create("/gaps", true).unwrap();
    for i in 0..200 {
        let p = format!("/gaps/{i}");
        s.files.create(&p, false).unwrap();
        s.files.write(&p, 0, &[7; 1500]).unwrap();
    }
    for i in (0..200).step_by(2) {
        s.files.remove(&format!("/gaps/{i}")).unwrap();
    }
    record(&mut s, &mut o, 60_000);
    s.files.flush().unwrap();
    // Safety: leaked, and this program has one thread.
    let n = pieces(unsafe { std::slice::from_raw_parts(at, len) }, b"TAKE    TMP");
    println!("  a take of 60000 frames on a card with 100 gaps: {n} pieces");
    assert!(n <= 2);
    s.ready().unwrap();
    s.files.flush().unwrap();
    // Safety: leaked, and this program has one thread.
    std::fs::write(path, unsafe { std::slice::from_raw_parts(at, len) }).unwrap();
}

type Picture = Vec<[u8; 2]>;

fn put(to: &mut Picture, p: Piece<'_>) {
    for (i, px) in p.pixels.chunks_exact(2).enumerate() {
        to[(p.y as usize + i / p.w as usize) * N + p.x as usize + i % p.w as usize] = [px[0], px[1]];
    }
}

/// A firmware's colours are taken on, and what isn't nine of them is left.
fn themes(m: &Model) {
    // A firmware's turn Dark off, which the rest of the pictures are in.
    let dark = kit::canvas::dark();
    let first = |look: &[u8]| {
        let (mut strip, mut l) = (Box::new(Strip::new()), Look::new());
        l.dress(look);
        let mut at = None;
        l.pieces(&mut strip, m, &mut |p| _ = at.get_or_insert([p.pixels[0], p.pixels[1]]));
        at.unwrap()
    };
    assert_eq!(first(b"118d 19f0 2ab3 3335 5c79 ae1d f7bf fb6b fe4a"), [0x11, 0x8d]);
    for bad in [&b""[..], b"118d", b"118d 19f0 2ab3 3335 5c79 ae1d f7bf fb6b", b"118d 19f0 2ab3 3335 5c79 ae1d f7bf fb6b fe4a 1", b"118d 19f0 2ab3 3335 5c79 ae1d f7bf fb6b zzzz"] {
        assert_eq!(first(bad), first(b""));
    }
    kit::canvas::set_dark(dark);
}

fn screens(dir: &str) {
    let (mut strip, mut look) = (Box::new(Strip::new()), Look::new());
    // SAMPLER_LOOK: colours for the pictures, as a firmware gives them.
    let theme = std::env::var("SAMPLER_LOOK").unwrap_or_default();
    look.themed();
    look.dress(theme.as_bytes());
    let mut screen: Picture = vec![[0; 2]; N * N];
    let mut show = |m: &Model, name: &str| {
        look.pieces(&mut strip, m, &mut |p| put(&mut screen, p));
        // Safety: the only use of the canvas at a time.
        let full = unsafe { kit::canvas::claim() };
        let mut whole = vec![[0u8; 2]; N * N];
        let mut again = Look::new();
        again.themed();
        again.dress(theme.as_bytes());
        again.pieces(full, m, &mut |p| put(&mut whole, p));
        if let Some(i) = (0..N * N).find(|&i| whole[i] != screen[i]) {
            panic!("{name}: ({}, {}) wasn't drawn again", i % N, i / N);
        }
        if name.is_empty() {
            return;
        }
        let mut out = b"P6 240 240 255\n".to_vec();
        for &px in &screen {
            let c = u16::from_be_bytes(px);
            out.extend([(c >> 11 << 3 | c >> 13) as u8, ((c >> 5 & 63) << 2 | c >> 9 & 3) as u8, ((c & 31) << 3 | (c & 31) >> 2) as u8]);
        }
        std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
    };
    let mut o = Overview::new();
    o.clear();
    let empty = Overview::new();
    let none = Detail::new();
    let mut m = Model {
        smk: false, state: State::Starting, connected: false, streaming: false, level: 0, overview: &empty, edit: Edit::whole(0),
        view: View::whole(0), detail: &none, playing: None, looping: false, percent: 0, room: 7000 * RATE, saved: b"", called: false, tag: b"", page: b"", purpose: b"", name: b"", given: true, piano: (0, 0),
        warning: "",
    };
    show(&m, "0-starting");
    m.state = State::Ready;
    show(&m, "1-no-computer");
    m.connected = true;
    show(&m, "2-not-chosen");
    m.streaming = true;
    show(&m, "3-ready");
    for level in [100, 9000, 32768, 0, 14000] {
        m.level = level;
        show(&m, "");
    }
    show(&m, "4-level");
    (m.called, m.tag, m.page, m.purpose) = (true, b"T7", b"EDIT", b"slice");
    themes(&m);
    show(&m, "4a-called");
    (m.called, m.tag, m.page, m.purpose) = (false, b"", b"", b"");
    show(&m, "");
    // Drum hits that die away, two a second.
    let sound: Vec<u32> = (0..6 * RATE + 4000)
        .map(|i| {
            let (hit, t) = (i / 22050, i % 22050);
            let most = [30000, 11000, 24000, 9000][hit as usize % 4] * (22050 - t) / 22050 * (22050 - t) / 22050;
            if t / 40 % 2 == 0 { most } else { 0u32.wrapping_sub(most) & 0xffff }
        })
        .collect();
    o.add(&sound[..2 * RATE as usize]);
    let half = take::check::copy(&o);
    o.add(&sound[2 * RATE as usize..]);
    let mut m = Model { state: State::Recording, overview: &half, ..m };
    show(&m, "5-recording");
    m.overview = &o;
    m.state = State::Edit;
    (m.edit, m.view) = (Edit::whole(o.frames), View::whole(o.frames));
    show(&m, "6-edit");
    m.edit.trim(false, 5, &m.view, o.frames);
    m.edit.trim(true, -7, &m.view, o.frames);
    m.edit.mono = true;
    show(&m, "7-trimmed");
    // Turned as by hand, playing or not, only what's new is drawn, and it's all of it.
    let before = (m.edit, m.view);
    for (i, clicks) in [1, 3, -2, 40, -6, 12, -90, 1, 1, -5].into_iter().enumerate() {
        m.playing = (i % 3 == 1).then_some(9000 * i as u32);
        m.edit.trim(i % 2 == 1, clicks, &m.view, o.frames);
        m.view.follow(i % 2 == 1, &m.edit, o.frames);
        show(&m, "");
        if i == 5 {
            m.view.zoom(2, &m.edit, o.frames);
            show(&m, "");
        }
    }
    (m.edit, m.view, m.playing) = (before.0, before.1, None);
    m.edit.normalize = true;
    show(&m, "7a-normalized");
    m.edit.normalize = false;
    show(&m, "");
    for at in [22050, 60_000, 60_100, 120_000] {
        m.playing = Some(at);
        show(&m, "");
    }
    m.looping = true;
    show(&m, "8-playing");
    m.looping = false;
    m.playing = None;
    let mut detail = Detail::new();
    for (clicks, name) in [(3, "8a-zoom"), (4, "8b-closer")] {
        m.view.zoom(clicks, &m.edit, o.frames);
        while let Some((at, most)) = detail.wants(&m.view, &o) {
            detail.add(&sound[at as usize..(at + most) as usize]);
        }
        let m = Model { detail: &detail, ..m };
        show(&m, name);
    }
    m.view.follow(true, &m.edit, o.frames);
    show(&m, "8c-the-end");
    m.playing = None;
    m.warning = "The card is full";
    show(&m, "9-full");
    m.warning = "";
    m.view = View::whole(o.frames);
    m.state = State::Naming;
    m.name = b"SMP004";
    show(&m, "9a-name");
    (m.name, m.given, m.piano) = (b"Kick", false, (0, 1 << 10));
    show(&m, "9b-typed");
    for (name, piano) in [(&b"Kick 2"[..], (2, 0)), (b"Kick 22222222222222W", (1, 3)), (b"", (0, 0))] {
        (m.name, m.piano) = (name, piano);
        show(&m, "");
    }
    // The SMK-37's words for the same.
    (m.smk, m.name, m.piano) = (true, b"Kick", (0, 1 << 10));
    show(&m, "9c-smk37-typed");
    m.state = State::Edit;
    show(&m, "9d-smk37-edit");
    (m.state, m.streaming) = (State::Ready, false);
    show(&m, "9e-smk37-not-chosen");
    (m.smk, m.state, m.streaming, m.name, m.piano) = (false, State::Naming, true, b"", (0, 0));
    show(&m, "");
    m.warning = "That name is taken";
    show(&m, "");
    m.warning = "";
    m.state = State::Saving;
    m.percent = 40;
    show(&m, "a-saving");
    m.state = State::Ready;
    m.saved = b"SMP001.WAV";
    show(&m, "b-saved");
    (m.saved, m.purpose) = (b"WWWWWWWWWWWWWWWWWWWW.WAV", b"Track 7, a sound with a very long name");
    show(&m, "b1-saved-long");
    (m.saved, m.purpose) = (b"SMP001.WAV", b"");
    m.state = State::Failed("No card found");
    show(&m, "c-no-card");
    // The longest there can be.
    let mut long = take::check::copy(&o);
    take::check::stretch(&mut long, 500_000_000);
    let m = Model { state: State::Edit, overview: &long, edit: Edit::whole(500_000_000), view: View::whole(500_000_000), saved: b"", ..m };
    show(&m, "d-longest");
}

fn main() {
    // DARK=1 draws it all in Dark.
    kit::canvas::set_dark(std::env::var_os("DARK").is_some());
    let args: Vec<String> = std::env::args().collect();
    let args: Vec<&str> = args[1..].iter().map(String::as_str).collect();
    match args[..] {
        ["logic"] => {
            usb();
            ring();
            knobs();
            lights();
            smk37();
            editing();
        }
        ["card", image] => card(image),
        ["screens", dir] => screens(dir),
        _ => std::process::exit(2),
    }
    println!("OK");
}
