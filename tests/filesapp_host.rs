// SPDX-License-Identifier: MIT
//! The Files app on this computer, on a card image made by mkfs.fat. See tests/filesapp_test.py.
//!
//!   filesapp_host text                  the reader's lines: places, paging both ways, Markdown
//!   filesapp_host keys IMAGE OUT WORK   the app by its keys: each kind of thing it does, its screens saved as PPM
//!   filesapp_host cuts IMAGE WORK       the power going at each write of a copy, a move and a delete of a folder
#[path = "../apps/files/browse.rs"]
mod browse;
#[path = "../apps/files/look.rs"]
mod look;
#[path = "../apps/files/store.rs"]
mod store;
#[path = "../apps/files/text.rs"]
mod text;
#[path = "../apps/files/wav.rs"]
mod wav;

use browse::{Browser, Input, ROOM, Sounding, Want};
use kit::canvas::{Canvas, N};
use kit::fat::files::{Fail, Files};
use look::{Look, Model, Page};
use std::process::Command;
use std::sync::Mutex;
use store::{List, Path, Stop};
use text::{MOST_ROWS, Place, Reader, Row, Style};

type Write = (u32, [u8; 512]);
static LOG: Mutex<Vec<Write>> = Mutex::new(Vec::new());
static IMAGE: Mutex<(usize, usize)> = Mutex::new((0, 0));

fn image() -> &'static mut [u8] {
    let (at, n) = *IMAGE.lock().unwrap();
    // Safety: leaked by attach(), and this program has one thread.
    unsafe { std::slice::from_raw_parts_mut(at as *mut u8, n) }
}

fn attach(bytes: Vec<u8>) {
    let b: &'static mut [u8] = bytes.leak();
    *IMAGE.lock().unwrap() = (b.as_mut_ptr() as usize, b.len());
    kit::card::attach(b);
}

fn mounted() -> Box<Files> {
    let mut f = Box::new(Files::new());
    f.mount((image().len() / 512) as u32).unwrap();
    f
}

fn fsck(work: &str, allowed: &[&str]) {
    std::fs::write(work, &*image()).unwrap();
    let out = Command::new("fsck.fat").args(["-n", work]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let wrong: Vec<&str> = text
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty() && !l.contains("Leaving filesystem unchanged") && !l.contains(" files, "))
        .filter(|l| !allowed.iter().any(|a| l.contains(a)))
        .collect();
    assert!(wrong.is_empty(), "fsck: {wrong:#?}");
}

fn path(s: &str) -> Path {
    let mut p = Path::ROOT;
    assert!(s.is_empty() || p.push(s));
    p
}

fn content(f: &mut Files, p: &str) -> Vec<u8> {
    let mut b = vec![0; f.info(p).unwrap().size as usize];
    assert_eq!(f.read(p, 0, &mut b).unwrap(), b.len());
    b
}

/// Every file and folder of a folder, by its path in it.
fn tree(f: &mut Files, folder: &str) -> Vec<(String, Option<Vec<u8>>)> {
    let (mut out, mut i) = (vec![], 0);
    let mut name = [0; 256];
    while let Some((n, info)) = f.list(folder, i, &mut name).unwrap() {
        i += 1;
        let leaf = std::str::from_utf8(&name[..n]).unwrap().to_string();
        let whole = if folder.is_empty() { leaf.clone() } else { format!("{folder}/{leaf}") };
        if info.folder {
            out.push((leaf.clone(), None));
            out.extend(tree(f, &whole).into_iter().map(|(p, c)| (format!("{leaf}/{p}"), c)));
        } else {
            out.push((leaf, Some(content(f, &whole))));
        }
    }
    out.sort();
    out
}

// ---- the reader ----

fn row(r: &Row) -> String {
    String::from_utf8(r.text().to_vec()).unwrap()
}

fn page(r: &Reader<'_>, at: Place) -> (Vec<Row>, bool) {
    let mut rows = [Row::EMPTY; MOST_ROWS];
    let (n, end) = r.page(at, &mut rows);
    (rows[..n].to_vec(), end)
}

fn check_reader(text: &[u8], markdown: bool) {
    let r = Reader { text, base: 0, markdown };
    let mut rows = [Row::EMPTY; MOST_ROWS];
    // Down a line at a time to the end, then back up through the same places.
    let (mut at, mut places) = (Place::default(), vec![]);
    match page(&r, at) {
        (rows, end) if rows.is_empty() => return assert!(end),
        (rows, _) => at = rows[0].place,
    }
    loop {
        places.push(at);
        let next = r.moved(at, 1, &mut rows);
        if next == at {
            break;
        }
        assert!((next.at, next.line) > (at.at, at.line));
        at = next;
    }
    for p in places.iter().rev().skip(1) {
        at = r.before(at).unwrap();
        assert_eq!(at, *p);
    }
    assert_eq!(r.before(at), None);
    // By pages: every line is on some page, and each is within its width.
    let mut seen = vec![];
    loop {
        let (rows_here, end) = page(&r, at);
        for q in &rows_here {
            let w = kit::canvas::text_w(q.style.face(), q.text(), 8);
            assert!(w <= text::WIDTH - q.style.indent(), "{} is {w} wide", row(q));
            if !seen.contains(&q.place) {
                seen.push(q.place);
            }
        }
        if end {
            break;
        }
        let next = r.paged(at, true, &mut rows);
        assert_ne!(next, at);
        at = next;
    }
    assert!(places.iter().all(|p| seen.contains(p)));
    let mut back = at;
    while r.paged(back, false, &mut rows) != back {
        back = r.paged(back, false, &mut rows);
    }
    assert_eq!(back, places[0]);
}

fn text_tests() {
    let md = "# Live set\nThree songs, **120 BPM**, a `code` word, *soft*, snake_case and 2 * 3.\n\n## Before\n- Copy [the loops](http://x.y/z) over\n  - deeper\n> said\n---\n```\nif a < **b** {\n```\nCaf\u{e9} \u{2013} \u{201c}yes\u{201d} \u{1f600}\n";
    let r = Reader { text: md.as_bytes(), base: 0, markdown: true };
    let (rows, end) = page(&r, Place::default());
    let got: Vec<(Style, String)> = rows.iter().map(|q| (q.style, row(q))).collect();
    let want = [
        (Style::Title, "Live set"),
        (Style::Body, "Three songs, 120 BPM, a code word, soft,"),
        (Style::Body, "snake_case and 2 * 3."),
        (Style::Blank, ""),
        (Style::Heading, "Before"),
        (Style::Bullet, "Copy the loops over"),
        (Style::Bullet, "deeper"),
        (Style::Quote, "said"),
    ];
    assert_eq!(got[..want.len()], want.map(|(s, t)| (s, t.to_string())));
    assert!(end);
    let bold: String = rows[1].text().iter().zip(rows[1].marks).filter(|(_, m)| m & text::BOLD != 0).map(|(&c, _)| c as char).collect();
    assert_eq!(bold, "120 BPM");
    let last = page(&r, rows[7].place).0;
    let last: Vec<_> = last.iter().map(|q| (q.style, row(q))).collect();
    assert_eq!(last[1].0, Style::Rule);
    assert_eq!(last[2], (Style::Code, "if a < **b** {".into()));
    assert_eq!(last[3], (Style::Body, "Cafe - \"yes\" ?".into()));
    let long = "word ".repeat(3000);
    let solid = "=".repeat(5000);
    let readme = std::fs::read("README.md").unwrap();
    let mut noise = vec![0u8; 20000];
    let mut x = 1u32;
    for b in &mut noise {
        x = x.wrapping_mul(1103515245).wrapping_add(12345);
        *b = (x >> 16) as u8;
    }
    for t in [md.as_bytes(), b"", b"\n", b"\n\n\n", b"one", b"```\nx\n```", b"a\r\nb\r\n", &readme[..40000], &std::fs::read("starter/README.TXT").unwrap()] {
        check_reader(t, true);
        check_reader(t, false);
    }
    // These have paragraphs too long to be one, and are cut differently going back: only that nothing goes wrong.
    for t in [long.as_bytes(), solid.as_bytes(), &noise, &readme] {
        for markdown in [false, true] {
            let r = Reader { text: t, base: 0, markdown };
            let mut rows = [Row::EMPTY; MOST_ROWS];
            let mut at = Place::default();
            while !page(&r, at).1 {
                let next = r.paged(at, true, &mut rows);
                assert_ne!(next, at);
                at = next;
            }
            while let Some(p) = r.before(at) {
                assert!((p.at, p.line) < (at.at, at.line));
                at = p;
            }
        }
    }
    println!("reader OK");
}

// ---- the app by its keys ----

struct Screen {
    canvas: Box<Canvas<32>>,
    look: Look,
    fb: Vec<u16>,
    out: String,
}

impl Screen {
    /// Draws what changed, as the unit would, and checks that it's the same as drawing it all.
    fn draw(&mut self, m: &Model) {
        self.look.pieces(&mut self.canvas, m, &mut self.fb);
        let mut fresh = vec![0u16; N * N];
        Look::new().pieces(&mut Canvas::<32>::new(), m, &mut fresh);
        if self.fb != fresh {
            let at = (0..N * N).find(|&i| self.fb[i] != fresh[i]).unwrap();
            self.save("wrong", &self.fb.clone());
            self.save("right", &fresh);
            panic!("the screen has something old at {}, {}", at % N, at / N);
        }
    }

    fn save(&self, name: &str, fb: &[u16]) {
        let mut out = b"P6 240 240 255\n".to_vec();
        for &p in fb {
            out.extend([((p >> 11) << 3 | p >> 13) as u8, ((p >> 5 & 63) << 2 | p >> 9 & 3) as u8, ((p & 31) << 3 | (p & 31) >> 2) as u8]);
        }
        std::fs::write(format!("{}/{name}.ppm", self.out), out).unwrap();
    }
}

struct App {
    b: Browser<'static>,
    m: Box<Model>,
    s: Screen,
    work: String,
    shots: u32,
    /// Work's screens drawn, and at which one HOME stops it.
    worked: u32,
    stop_at: u32,
}

impl App {
    fn new(out: &str, work: &str, board: u32) -> App {
        let files = Box::leak(mounted());
        let list = Box::leak(Box::new(List::new()));
        let mut b = Browser::new(files, list, Box::leak(Box::new([0; ROOM])), Box::leak(Box::new([Row::EMPTY; MOST_ROWS])), board);
        b.start().unwrap();
        let s = Screen { canvas: Box::new(Canvas::new()), look: Look::new(), fb: vec![0; N * N], out: out.into() };
        let mut a = App { b, m: Box::new(Model::new(board)), s, work: work.into(), shots: 0, worked: 0, stop_at: u32::MAX };
        a.settle();
        a
    }

    fn tick(&mut self, i: Input) -> Want {
        let (s, m, worked, stop) = (&mut self.s, &mut self.m, &mut self.worked, self.stop_at);
        let want = self.b.tick(&i, &mut |w| {
            m.page = Page::Work;
            (m.name, m.info, m.percent) = (look::Line::of(w.title), w.line, w.percent);
            s.draw(m);
            *worked += 1;
            *worked < stop
        });
        self.b.model(&mut self.m);
        self.s.draw(&self.m);
        want
    }

    /// Lets what's looked up a tick at a time all come.
    fn settle(&mut self) {
        for _ in 0..20 {
            assert_eq!(self.tick(Input { ms: 10, ..Input::default() }), Want::Nothing);
        }
    }

    fn turn(&mut self, clicks: i32) {
        self.tick(Input { ms: 10, clicks, ..Input::default() });
        self.settle();
    }

    fn back(&mut self) -> Want {
        let w = self.tick(Input { ms: 10, back: true, ..Input::default() });
        self.settle();
        w
    }

    /// PLAY, held this long.
    fn play(&mut self, ms: u32) -> Want {
        let mut wants = vec![self.tick(Input { ms: 10, play: true, play_ms: 1, ..Input::default() })];
        for at in (10..ms).step_by(10) {
            wants.push(self.tick(Input { ms: 10, play_ms: at, ..Input::default() }));
        }
        wants.push(self.tick(Input { ms: 10, play_up: true, ..Input::default() }));
        wants.retain(|&w| w != Want::Nothing);
        assert!(wants.len() <= 1, "{wants:?}");
        self.settle();
        wants.pop().unwrap_or(Want::Nothing)
    }

    fn type_name(&mut self, name: &str) {
        for _ in 0..70 {
            self.tick(Input { ms: 10, pressed: 1 << 26, ..Input::default() });
        }
        for c in name.bytes() {
            let (layer, k) = (0..3).flat_map(|l| (0..26).map(move |k| (l, k))).find(|&(l, k)| kit::textentry::char_for(k, l) == c).unwrap();
            self.tick(Input { ms: 10, pressed: 1 << k, held: 1 << k, layer, ..Input::default() });
        }
    }

    fn shown(&self) -> Vec<String> {
        self.m.rows.iter().flatten().map(|r| String::from_utf8(r.name.text().to_vec()).unwrap()).collect()
    }

    fn note(&self) -> String {
        String::from_utf8(self.m.bar.text().to_vec()).unwrap()
    }

    /// Marks a row by its name.
    fn find(&mut self, name: &str) {
        self.turn(-1000);
        for _ in 0..900 {
            if self.m.rows[self.m.marked].as_ref().is_some_and(|r| r.name.text() == name.as_bytes()) {
                return;
            }
            self.tick(Input { ms: 1, clicks: 1, ..Input::default() });
        }
        panic!("{name} isn't there: {:?}", self.shown());
    }

    fn press(&mut self, button: &str) -> Want {
        self.turn(-10);
        let at = self.m.buttons.iter().position(|b| *b == button).unwrap_or_else(|| panic!("no {button}: {:?}", self.m.buttons));
        self.turn(at as i32);
        self.play(if button == "Delete" { 2100 } else { 50 })
    }

    fn options(&mut self, name: &str) {
        self.find(name);
        self.play(600);
        assert!(self.m.page == Page::File);
    }

    fn shot(&mut self, name: &str) {
        self.shots += 1;
        self.s.save(&format!("{:02}-{name}", self.shots), &self.s.fb);
    }

    fn sound(&self) {
        fsck(&self.work, &[]);
    }
}

fn keys(out: &str, work: &str) {
    let mut a = App::new(out, work, 1);
    let before = tree(a.b.files(), "");
    a.shot("card");
    assert_eq!(a.shown(), ["MBOOT", "samples", "ideas.md", "README.TXT", "song.mp3"]);
    // It stops at the end with SELECT, and goes round with the keys. The last row makes a folder.
    a.turn(100);
    assert_eq!(a.shown().last().unwrap(), "New folder");
    a.tick(Input { ms: 10, next: true, ..Input::default() });
    assert_eq!(a.m.marked, 0);
    a.find("samples");
    a.play(50);
    a.shot("samples");
    assert_eq!(a.shown(), ["kits", "Kick from the radio.wav", "loop.wav", "not a wav.wav", "SMP2.WAV"]);
    // A sound plays when opened, and its page follows it.
    a.find("loop.wav");
    assert_eq!(a.play(50), Want::Start);
    a.b.sounding = Sounding { on: true, seconds: 1, total: 2, played: 26, ..Sounding::default() };
    a.settle();
    a.shot("sound");
    assert_eq!(a.m.buttons[0], "Pause");
    assert_eq!(a.press("Pause"), Want::Toggle);
    a.b.sounding.paused = true;
    a.settle();
    assert_eq!(a.m.buttons[0], "Play");
    a.b.sounding = Sounding::default();
    assert_eq!(a.back(), Want::Stop);
    // Its samples, 16-bit whatever they are in the file, after a chunk of another program's.
    for (name, channels, bits, rate) in [("loop.wav", 2, 16, 44100), ("SMP2.WAV", 1, 24, 48000), ("SMP10.WAV", 1, 16, 22050)] {
        let p = format!("samples/{name}");
        let w = wav::Wave::read(a.b.files(), &p).unwrap().unwrap();
        assert_eq!((w.channels, w.bits, w.rate), (channels, bits, rate));
        let sound = content(a.b.files(), &p);
        let frames: Vec<_> = sound[w.at as usize..][..w.bytes as usize].chunks_exact(w.frame() as usize).map(|f| w.both(f)).collect();
        assert_eq!(frames.len() as u32, w.frames());
        assert!((frames[0].0 + 30000).abs() <= 1 && (frames[50].0 - 30000).abs() < 400, "{name}: {:?} {:?}", frames[0], frames[50]);
        assert!(frames.iter().all(|(l, r)| l == r));
    }
    a.find("not a wav.wav");
    assert_eq!(a.play(50), Want::Nothing);
    assert_eq!(a.m.buttons[0], "Rename");
    a.shot("not-a-wav");
    a.back();
    // Renaming: the ending stays, and a name that's taken or can't be isn't used.
    a.options("loop.wav");
    a.shot("options");
    assert_eq!(a.press("Rename"), Want::Stop);
    assert_eq!(a.m.name.text(), b"loop");
    a.type_name("kick from the radio");
    a.play(50);
    assert_eq!(a.note(), "That name is taken");
    a.type_name("dusty ");
    a.play(50);
    assert_eq!(a.note(), "Not a name a card can have");
    a.type_name("dusty loop");
    a.shot("rename");
    a.play(50);
    assert_eq!(a.note(), "Renamed");
    assert!(a.shown().contains(&"dusty loop.wav".into()));
    a.shot("renamed");
    // A new folder, and the sound moved into it.
    a.find("New folder");
    a.play(50);
    a.type_name("Set 1");
    a.play(50);
    assert_eq!(a.note(), "Made");
    a.options("dusty loop.wav");
    a.press("Move");
    a.shot("move");
    a.find("Move here");
    a.play(50);
    assert_eq!(a.note(), "That name is taken");
    a.find("Set 1");
    a.play(50);
    a.find("Move here");
    a.play(50);
    assert_eq!(a.note(), "Moved");
    assert_eq!(a.shown(), ["dusty loop.wav", "New folder"]);
    a.sound();
    // Copied beside itself, it has a number.
    a.options("dusty loop.wav");
    a.press("Copy");
    a.play(50);
    assert_eq!(a.note(), "Copied");
    assert_eq!(a.shown(), ["dusty loop.wav", "dusty loop 2.wav", "New folder"]);
    let there = tree(a.b.files(), "samples/Set 1");
    assert_eq!(there[0].1, there[1].1);
    assert_eq!(Some(&there[0].1), before.iter().find(|(p, _)| p == "samples/loop.wav").map(|(_, c)| c));
    // A whole folder, copied to the root, and stopped partway: nothing's left of it.
    a.back();
    assert_eq!(a.m.rows[a.m.marked].as_ref().unwrap().name.text(), b"Set 1");
    a.options("kits");
    a.shot("folder");
    a.press("Copy");
    a.find("kits");
    a.play(50);
    a.find("Copy here");
    a.play(50);
    assert_eq!(a.note(), "Not into itself");
    a.back();
    a.back();
    a.find("Copy here");
    (a.worked, a.stop_at) = (0, 4);
    a.play(50);
    assert_eq!(a.note(), "Stopped");
    assert!(!a.shown().contains(&"~copying.tmp".into()));
    a.sound();
    a.stop_at = u32::MAX;
    a.find("Copy here");
    a.play(50);
    assert_eq!(a.note(), "Copied");
    assert_eq!(tree(a.b.files(), "kits"), tree(a.b.files(), "samples/kits"));
    a.sound();
    // Deleting: let go too soon, nothing happens.
    a.options("kits");
    let at = a.m.buttons.iter().position(|b| *b == "Delete").unwrap();
    a.turn(at as i32);
    a.play(1500);
    assert!(a.m.page == Page::File);
    a.tick(Input { ms: 10, play: true, play_ms: 1, ..Input::default() });
    a.tick(Input { ms: 10, play_ms: 1200, ..Input::default() });
    a.shot("delete");
    a.tick(Input { ms: 10, play_up: true, ..Input::default() });
    a.settle();
    assert_eq!(a.press("Delete"), Want::Stop);
    assert_eq!(a.note(), "Deleted");
    assert!(!a.shown().contains(&"kits".into()));
    // Cancelled from the root, what was to be moved is marked where it is.
    a.options("ideas.md");
    a.press("Move");
    a.back();
    assert_eq!(a.m.rows[a.m.marked].as_ref().unwrap().name.text(), b"ideas.md");
    // Reading.
    a.play(50);
    assert!(a.m.page == Page::Reader);
    a.shot("markdown");
    a.play(50);
    assert!(a.m.page == Page::File);
    a.back();
    a.find("README.TXT");
    a.play(50);
    a.shot("text");
    let first = a.m.text[0];
    a.tick(Input { ms: 10, next: true, ..Input::default() });
    a.tick(Input { ms: 10, prev: true, ..Input::default() });
    assert!(a.m.text[0] == first);
    // To its end, through a file longer than what's in memory, and back.
    for _ in 0..400 {
        a.tick(Input { ms: 10, next: true, ..Input::default() });
    }
    assert_eq!(a.m.percent, 100);
    assert_eq!(row(&a.m.text[a.m.lines - 1]), "The very last line.");
    for _ in 0..400 {
        a.tick(Input { ms: 10, prev: true, ..Input::default() });
    }
    assert!(a.m.text[0] == first);
    a.back();
    // A song's page, with the sound's state.
    a.find("song.mp3");
    assert_eq!(a.play(50), Want::Start);
    a.b.sounding = Sounding { on: true, seconds: 83, total: 201, played: 26, kbps: 192, ..Sounding::default() };
    a.settle();
    a.shot("song");
    a.b.sounding = Sounding::default();
    a.back();
    // MBOOT is only looked at, and copied from.
    a.options("MBOOT");
    assert_eq!(a.m.buttons, ["Open", "Copy", "Back", "", "", ""]);
    a.press("Open");
    assert_eq!(a.shown(), ["LAUNCH.BIN"]);
    a.shot("mboot");
    a.options("LAUNCH.BIN");
    assert_eq!(a.m.buttons, ["Copy", "Back", "", "", "", ""]);
    assert_eq!(a.m.why.text(), b"Changes are not allowed in /MBOOT");
    a.shot("mboot-file");
    a.press("Copy");
    assert_eq!(a.shown()[0], "Copy here");
    a.find("MBOOT");
    a.play(50);
    assert_eq!(a.shown(), [""; 0]);
    a.shot("nowhere");
    a.back();
    a.back();
    assert_eq!(a.shown(), ["LAUNCH.BIN"]);
    a.back();
    // The rest of the card is as it was, and can be changed.
    a.find("samples");
    a.play(50);
    a.options("Set 1");
    assert_eq!(a.m.why.text(), b"");
    a.press("Delete");
    a.back();
    let mut want = before;
    want.retain(|(p, _)| p != "samples/loop.wav");
    assert_eq!(tree(a.b.files(), ""), want);
    a.sound();
    assert_eq!(a.back(), Want::Leave);
    let mut a = App::new(out, work, 2);
    a.shots = 50;
    a.shot("smk37-card");
    a.find("ideas.md");
    a.play(600);
    a.press("Rename");
    a.shot("smk37-rename");
    println!("keys OK: {} screens", a.shots - 50 + 17);
}

// ---- the power going ----

fn cuts(work: &str) {
    let clean = image().to_vec();
    let mut room = vec![0u8; ROOM];
    let before = tree(&mut mounted(), "");
    let kits: Vec<_> = tree(&mut mounted(), "samples/kits");
    type Change = fn(&mut Files, &mut [u8]) -> Result<(), Stop>;
    let changes: [(&str, Change); 4] = [
        ("copy", |f, room| store::copy(f, &path("samples/kits"), &path(""), room, &mut |_| true).map(|_| ())),
        ("copy over what a cut left", |f, room| {
            f.create(store::PARTIAL, true)?;
            f.create(&format!("{}/x", store::PARTIAL), false)?;
            store::copy(f, &path("samples/kits"), &path(""), room, &mut |_| true).map(|_| ())
        }),
        ("move", |f, _| store::move_to(f, &path("samples/kits"), &path("kits"))),
        ("delete", |f, _| store::delete(f, &path("samples/kits"), &mut || true)),
    ];
    for (what, change) in changes {
        image().copy_from_slice(&clean);
        LOG.lock().unwrap().clear();
        kit::card::write_log(Some(|at, data| LOG.lock().unwrap().push((at, *data))));
        change(&mut mounted(), &mut room).unwrap();
        kit::card::write_log(None);
        fsck(work, &[]);
        let writes = std::mem::take(&mut *LOG.lock().unwrap());
        image().copy_from_slice(&clean);
        let every = (writes.len() / 150).max(1);
        for (n, (at, data)) in writes.iter().enumerate() {
            image()[*at as usize * 512..][..512].copy_from_slice(data);
            if n % every != 0 && n + 40 < writes.len() {
                continue;
            }
            let mut f = mounted();
            // What isn't being changed is there, whole.
            let now = tree(&mut f, "");
            for (p, c) in &before {
                let moving = p.starts_with("samples/kits") && !what.starts_with("copy");
                let there = now.iter().find(|(q, _)| q == p).map(|(_, d)| d);
                assert!(there == Some(c) || moving, "{what}, cut after {n}: {p}");
                if what == "move" && moving {
                    let moved = p.trim_start_matches("samples/");
                    assert!(there == Some(c) || now.iter().any(|(q, d)| q == moved && d == c), "{what}, cut after {n}: {p} is lost");
                }
            }
            // A copy with its real name is a whole one.
            if what.starts_with("copy") && now.iter().any(|(p, _)| p == "kits") {
                assert_eq!(tree(&mut f, "kits"), kits, "{what}, cut after {n}");
            }
        }
        println!("  {what}: {} writes", writes.len());
    }
    // A full card: it says so, and takes away what it copied.
    image().copy_from_slice(&clean);
    let mut f = mounted();
    let (_, free) = f.space().unwrap();
    f.create("big", false).unwrap();
    f.truncate("big", (free - 40) * 1024).unwrap();
    let full = tree(&mut f, "samples");
    assert_eq!(store::copy(&mut f, &path("samples/kits"), &path(""), &mut room, &mut |_| true).map(|_| ()), Err(Stop::Fail(Fail::Full)));
    assert_eq!(tree(&mut f, "samples"), full);
    assert_eq!(f.info("kits").unwrap_err(), Fail::NotFound);
    assert_eq!(f.info(store::PARTIAL).unwrap_err(), Fail::NotFound);
    drop(f);
    fsck(work, &[]);
    println!("cuts OK");
}

fn main() {
    // DARK=1 draws it all in Dark.
    kit::canvas::set_dark(std::env::var_os("DARK").is_some());
    let args: Vec<String> = std::env::args().collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[1..] {
        ["text"] => text_tests(),
        ["keys", image, out, work] => {
            attach(std::fs::read(image).unwrap());
            keys(out, work);
        }
        ["cuts", image, work] => {
            attach(std::fs::read(image).unwrap());
            cuts(work);
        }
        _ => std::process::exit(2),
    }
}
