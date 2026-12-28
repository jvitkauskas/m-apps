// SPDX-License-Identifier: MIT
//! Radio on the computer: `check` tries dns.rs, http.rs, list.rs and tcp.rs; `app IMAGE OUT WORK` works the app by its
//! keys on a card image, and keeps the pictures of its screens in OUT; `list FILE` reads an answer of
//! radio-browser.info's; `play URL SECONDS [OUT.WAV]` plays a station over this computer's network, through the app's own
//! http, https and decoder, and says what came.
#![allow(dead_code)]
#[path = "../apps/radio/browse.rs"]
mod browse;
#[path = "../apps/radio/dns.rs"]
mod dns;
#[path = "../apps/radio/favorites.rs"]
mod favorites;
#[path = "../apps/radio/fetch.rs"]
mod fetch;
#[path = "../apps/radio/http.rs"]
mod http;
#[path = "../apps/radio/list.rs"]
mod list;
#[path = "../apps/radio/look.rs"]
mod look;
#[path = "../apps/mp3/minimp3.rs"]
mod minimp3;
#[path = "../apps/radio/out.rs"]
mod out;
#[path = "../apps/radio/play.rs"]
mod play;
#[path = "../apps/radio/record.rs"]
mod record;
#[path = "../apps/share/tcp.rs"]
mod tcp;
#[path = "../apps/files/text.rs"]
mod text;
#[path = "../apps/radio/tls.rs"]
mod tls;
#[path = "../apps/radio/words.rs"]
mod words;

use browse::{Browser, Input, Status, Want};
use favorites::Favorites;
use kit::canvas::{Canvas, N};
use kit::fat::files::Files;
use list::{Got, List, Reader, Reads};
use look::{Look, Model};
use std::process::Command;
use std::sync::Mutex;
use fetch::{Fetch, Phase, Pipe};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

struct Socket {
    s: TcpStream,
    over: bool,
}

impl Pipe for Socket {
    fn read(&mut self, to: &mut [u8]) -> usize {
        match self.s.read(to) {
            Ok(0) if !to.is_empty() => {
                self.over = true;
                0
            }
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::WouldBlock => 0,
            Err(_) => {
                self.over = true;
                0
            }
        }
    }
    fn write(&mut self, from: &[u8]) -> usize {
        self.s.write(from).unwrap_or(0)
    }
    fn ended(&self) -> bool {
        self.over
    }
}

fn boxed<T>(v: T) -> &'static mut T {
    Box::leak(Box::new(v))
}

fn play(url: &str, seconds: f32, out: Option<&str>) -> Result<String, String> {
    let f = boxed(Fetch::new());
    // Safety: once.
    let mut tls = unsafe { tls::Tls::claim(boxed([0; tls::BUFFER])) };
    let mut player = play::Player::new(boxed(minimp3::Mp3Dec::new()), boxed([0; minimp3::MAX_SAMPLES_PER_FRAME]),
        boxed([0; play::INPUT]));
    player.clear();
    let began = Instant::now();
    let limit = Duration::from_secs_f32(seconds + 12.0);
    f.url.set(url.as_bytes());
    let mut pcm: Vec<i16> = Vec::new();
    for hop in 0..6 {
        let u = http::split(f.url.bytes()).ok_or("not a web address")?;
        let host = std::str::from_utf8(u.host).unwrap().to_string();
        let to = (host.as_str(), u.port).to_socket_addrs().map_err(|e| e.to_string())?.find(|a| a.is_ipv4()).ok_or("no IPv4")?;
        let s = TcpStream::connect_timeout(&to, Duration::from_secs(5)).map_err(|e| e.to_string())?;
        s.set_nonblocking(true).unwrap();
        let mut pipe = Socket { s, over: false };
        f.start(&mut tls, &[hop + 1; 32]);
        loop {
            f.turn(&mut pipe, &mut tls);
            match f.phase {
                Phase::Failed(why) => return Err(format!("{why} (status {}, TLS {})", f.head.status(), f.tls_error)),
                Phase::Elsewhere => break,
                Phase::Playing => {
                    let more = player.turn(&mut |b| f.sound(&mut pipe, &mut tls, b));
                    out::heard(&mut pcm);
                    if pcm.len() as f32 >= seconds * 88200.0 || !more && f.ended(&pipe, &tls) {
                        if let Some(out) = out {
                            let n = (pcm.len() * 2) as u32;
                            let mut w = b"RIFF".to_vec();
                            w.extend((n + 36).to_le_bytes());
                            w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
                            w.extend(44100u32.to_le_bytes());
                            w.extend(176400u32.to_le_bytes());
                            w.extend(b"\x04\0\x10\0data");
                            w.extend(n.to_le_bytes());
                            pcm.iter().for_each(|s| w.extend(s.to_le_bytes()));
                            std::fs::write(out, w).unwrap();
                        }
                        let peak = pcm.iter().map(|s| i32::from(*s).abs()).max().unwrap_or(0);
                        return Ok(format!(
                            "{} frames at {} Hz, {} kbps, peak {peak}, {} bytes skipped, {hop} redirects, name {:?}, title {:?}",
                            player.done, player.hz(), player.kbps, player.skipped,
                            String::from_utf8_lossy(f.head.name.bytes()), String::from_utf8_lossy(f.titles.title.bytes())));
                    }
                    if !more {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                _ => std::thread::sleep(Duration::from_millis(1)),
            }
            if began.elapsed() > limit {
                return Err(format!("too slow, at {:?}, {} frames", f.phase, player.done));
            }
        }
    }
    Err("too many redirects".into())
}

fn head(text: &str) -> (http::Answer, http::Head) {
    let mut h = http::Head::new();
    let mut last = http::Answer::More;
    for &c in text.as_bytes() {
        last = h.feed(c);
        if last != http::Answer::More {
            break;
        }
    }
    (last, h)
}

fn check() {
    // DNS: a question, and an answer through a CNAME with pointers.
    let mut b = [0u8; 300];
    let n = dns::ask(0x1234, b"a.example.org", &mut b).unwrap();
    assert_eq!(&b[..n], b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x01a\x07example\x03org\0\0\x01\0\x01");
    assert!(dns::ask(1, b"", &mut b).is_none() && dns::ask(1, b"a..b", &mut b).is_none());
    assert!(dns::ask(1, &[b'x'; 64], &mut b).is_none());
    let mut a = b"\x12\x34\x81\x80\0\x01\0\x02\0\0\0\0\x01a\x07example\x03org\0\0\x01\0\x01".to_vec();
    a.extend(b"\xc0\x0c\0\x05\0\x01\0\0\0\x3c\0\x04\x01b\xc0\x0e\x01b\xc0\x0e\0\x01\0\x01\0\0\0\x3c\0\x04\x0a\x01\x02\x03");
    assert_eq!(dns::answer(0x1234, &a), Some(Some(0x0a010203)));
    assert_eq!(dns::answer(0x1235, &a), None);
    for cut in 0..a.len() {
        assert_ne!(dns::answer(0x1234, &a[..cut]), Some(Some(0x0a010203)));
    }
    assert_eq!(dns::answer(0x1234, b"\x12\x34\x81\x83\0\0\0\0\0\0\0\0"), Some(None));
    assert_eq!(dns::literal(b"37.247.98.8"), Some(0x25f76208));
    assert!(dns::literal(b"37.247.98").is_none() && dns::literal(b"37.247.98.256").is_none());

    // Addresses.
    let u = http::split(b"http://h.org:8000/a?b#c").unwrap();
    assert!(!u.secure && u.host == b"h.org" && u.port == 8000 && u.path == b"/a?b");
    let u = http::split(b"HTTPS://h.org").unwrap();
    assert!(u.secure && u.port == 443 && u.path.is_empty());
    for bad in [&b"ftp://h/"[..], b"http://", b"http://h:0/", b"http://h:99999/", b"http://h/a b", b"http://h/\r\nX: y"] {
        assert!(http::split(bad).is_none());
    }
    let mut t = http::Text::new();
    let u = http::split(b"https://h.org:8443/live/one?x=/y").unwrap();
    for (to, want) in [("http://o/x", "http://o/x"), ("//o/x", "https://o/x"), ("/x", "https://h.org:8443/x"),
        ("two", "https://h.org:8443/live/two")]
    {
        assert!(http::redirect(&u, to.as_bytes(), &mut t) && t.bytes() == want.as_bytes(), "{to}");
    }

    // Heads.
    let (a, h) = head("ICY 200 OK\r\nicy-name: My Station \r\nICY-METAINT:16000\r\ncontent-type: audio/mpeg\r\n\r\n");
    assert!(a == http::Answer::Sound && h.name.bytes() == b"My Station" && h.every == 16000);
    let (a, h) = head("HTTP/1.1 302 Found\r\nLocation: http://a/b\r\n\r\n");
    assert!(a == http::Answer::Elsewhere && h.location() == b"http://a/b");
    assert_eq!(head("HTTP/1.0 404 Not Found\r\n\r\n").0, http::Answer::Failed("Station offline"));
    assert_eq!(head("HTTP/1.0 200 OK\r\nContent-Type: audio/aacp\r\n\r\n").0, http::Answer::Failed("Can't play its format"));
    assert_eq!(head("SSH-2.0-x\r\n").0, http::Answer::Failed("Not a station"));

    // Titles, however the pieces fall.
    let mut stream = Vec::new();
    let mut want: Vec<u8> = Vec::new();
    for (i, title) in ["StreamTitle='It's One - Song';StreamUrl='';", "", "StreamTitle='Two';"].iter().enumerate() {
        let part: Vec<u8> = (0..100).map(|k| (i * 100 + k) as u8).collect();
        want.extend(&part);
        stream.extend(&part);
        let n = title.len().div_ceil(16);
        stream.push(n as u8);
        stream.extend(title.as_bytes());
        stream.resize(stream.len() + n * 16 - title.len(), 0);
    }
    for piece in [1, 2, 7, 99, 100, 101, 1000] {
        let mut t = http::Titles::new();
        t.start(100);
        let mut got: Vec<u8> = Vec::new();
        let mut titles: Vec<String> = Vec::new();
        for p in stream.chunks(piece) {
            let mut p = p.to_vec();
            let n = t.sound(&mut p);
            got.extend(&p[..n]);
            titles.push(String::from_utf8(t.title.bytes().to_vec()).unwrap());
        }
        titles.dedup();
        assert_eq!(got, want);
        assert_eq!(titles.last().unwrap(), "Two");
        assert!(piece > 101 || titles.contains(&"It's One - Song".to_string()));
    }
    println!("dns, http OK");
}

/// What's sent, by either end, on its way.
struct Air {
    room: [u8; 1480],
    sent: Vec<Vec<u8>>,
}

impl tcp::Wire for Air {
    fn segment(&mut self, _dst: u32) -> Option<&mut [u8]> {
        Some(&mut self.room)
    }
    fn send(&mut self, _dst: u32, len: usize) {
        self.sent.push(self.room[..len].to_vec());
    }
}

/// Radio's end of TCP opening a connection to Card Share's, `way` ms away, `lose` in 100 segments lost: a request out,
/// 300 KB back, whole, then the end.
fn connects(way: u32, lose: u32) {
    const HERE: u32 = 0x0a000002;
    const THERE: u32 = 0x0a000001;
    let mut seed = 77 + way + lose;
    let mut random = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 16
    };
    let mut a: Box<tcp::Tcp<1, [u8; 32768], [u8; 2048]>> = Box::new(tcp::Tcp::new());
    let mut b: Box<tcp::Tcp> = Box::new(tcp::Tcp::new());
    a.listen(0, 1460, 1460);
    b.listen(80, 1460, 1460);
    (a.ip, b.ip) = (HERE, THERE);
    let mut air = Air { room: [0; 1480], sent: Vec::new() };
    let mut flying: Vec<(u32, bool, Vec<u8>)> = Vec::new();
    let body: Vec<u8> = (0..300_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
    let (mut got, mut put, mut asked, mut heard) = (Vec::<u8>::new(), 0, false, Vec::<u8>::new());
    a.connect(&mut air, 0, 50_000, THERE, 80, 0);
    let mut ended = None;
    for ms in 0..600_000u32 {
        let mut leave = |air: &mut Air, to_b: bool, flying: &mut Vec<_>| {
            for seg in air.sent.drain(..) {
                if random() % 100 >= lose {
                    flying.push((ms + way, to_b, seg));
                }
            }
        };
        leave(&mut air, true, &mut flying);
        let due: Vec<_> = flying.extract_if(.., |f| f.0 <= ms).collect();
        for (_, to_b, seg) in due {
            if to_b {
                b.rx(&mut air, ms, HERE, THERE, &seg);
                leave(&mut air, false, &mut flying);
            } else {
                a.rx(&mut air, ms, THERE, HERE, &seg);
                leave(&mut air, true, &mut flying);
            }
        }
        if a.conn(0) != 0 && !asked {
            asked = a.write(0, b"please") == 6;
        }
        let mut t = [0u8; 700];
        let n = a.peek(0, 0, &mut t);
        a.take(0, n);
        got.extend(&t[..n]);
        a.poll(&mut air, ms);
        leave(&mut air, true, &mut flying);
        if b.conn(0) != 0 {
            let n = b.peek(0, 0, &mut t);
            b.take(0, n);
            heard.extend(&t[..n]);
            if heard == b"please" && put < body.len() {
                put += b.write(0, &body[put..]);
                if put == body.len() {
                    b.close(&mut air, 0);
                }
            }
        }
        b.poll(&mut air, ms);
        leave(&mut air, false, &mut flying);
        if a.eof(0) {
            ended = Some(ms);
            break;
        }
    }
    assert!(ended.is_some() && got == body, "{way} ms, {lose} % lost: {} of {}", got.len(), body.len());
    if lose == 0 {
        assert_eq!(a.st.retransmits + a.st.timeouts, 0, "{way} ms: sent again with nothing lost");
    }
    println!("tcp, {way} ms each way, {lose} % lost: OK in {} ms", ended.unwrap());
}

/// Refused, and never answered.
fn refused() {
    let mut air = Air { room: [0; 1480], sent: Vec::new() };
    let mut a: Box<tcp::Tcp<1, [u8; 32768], [u8; 2048]>> = Box::new(tcp::Tcp::new());
    let mut b: Box<tcp::Tcp> = Box::new(tcp::Tcp::new());
    a.listen(0, 1460, 1460);
    b.listen(81, 1460, 1460);
    (a.ip, b.ip) = (1, 2);
    a.connect(&mut air, 0, 50_000, 2, 80, 0);
    let syn = air.sent.pop().unwrap();
    b.rx(&mut air, 1, 1, 2, &syn);
    let reset = air.sent.pop().unwrap();
    assert!(!a.closed(0));
    a.rx(&mut air, 2, 2, 1, &reset);
    assert!(a.closed(0) && air.sent.is_empty());
    a.connect(&mut air, 0, 50_001, 2, 80, 10);
    let gave_up = (10..60_000).find(|&ms| {
        a.poll(&mut air, ms);
        a.closed(0)
    });
    assert!(gave_up.is_some() && air.sent.len() == 6, "{gave_up:?} {}", air.sent.len());
    // A connection from outside isn't taken.
    b.connect(&mut air, 0, 80, 1, 50_000, 0);
    air.sent.clear();
    a.listen(0, 1460, 1460);
    a.connect(&mut air, 0, 80, 9, 9, 0);
    air.sent.clear();
    a.rx(&mut air, 1, 1, 1, &syn);
    println!("tcp refused, unanswered: OK");
}

// ---- the lists ----

/// Reads an answer in pieces of a size.
fn read(answer: &[u8], reads: Reads, from: u32, list: &mut List) -> Got {
    let mut r = Reader::new();
    r.start(reads, from, list);
    for &c in answer {
        match r.feed(c, list) {
            Got::More => {}
            got => return got,
        }
    }
    Got::More
}

fn names(list: &List) -> Vec<String> {
    (0..list.count).map(|i| String::from_utf8(list.get(i).unwrap().name.to_vec()).unwrap()).collect()
}

const HEAD: &str = "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n";

fn station(name: &str, url: &str, country: (&str, &str), kbps: u32, more: &str) -> String {
    format!("{{\"changeuuid\":\"x\",\"serveruuid\":null,\"name\":\"{name}\",\"url\":\"http://no/\",\"url_resolved\":\"{url}\",\
        \"tags\":\"a,b\",\"country\":\"{}\",\"countrycode\":\"{}\",\"codec\":\"MP3\",\"bitrate\":{kbps},\"hls\":0,\"geo_lat\":-1.5e3{more},\
        \"has_extended_info\":true}}", country.0, country.1)
}

const US: (&str, &str) = ("The United States Of America", "US");
const FR: (&str, &str) = ("France", "FR");

fn stations() -> String {
    let all = [
        station("Classic Vinyl HD", "https://icecast.walmradio.com:8443/classic", US, 320, ""),
        station("\\t__101 SMOOTH  JAZZ__", "http://jazz.example/a?b=1&c=2", US, 192, ""),
        station("101 again", "http://jazz.example/a?b=1&c=2", US, 192, ""),
        station("Radio \\\"\\u00c9t\\u00e9\\\" \\/ Été", "http://ete.example/live", FR, 128000, ""),
        station("Ραδιόφωνο", "http://greek.example:8000/x", ("Greece", "GR"), 128, ""),
        station("A stream in pieces", "http://hls.example/x", FR, 64, ",\"hls\":1"),
        station("Too long", &format!("http://long.example/{}", "x".repeat(260)), FR, 64, ""),
        station("No address", "", FR, 64, ""),
        station("SWR3", "https://swr.example/swr3/mp3/128", ("Germany", "DE"), 0, ""),
    ];
    format!("{HEAD}[{}]", all.join(","))
}

fn lists() {
    let mut l = Box::new(List::new());
    assert_eq!(read(stations().as_bytes(), Reads::Stations, 0, &mut l), Got::Done);
    assert_eq!(names(&l), ["Classic Vinyl HD", "101 SMOOTH JAZZ", "Radio \"Ete\" / Ete", "greek.example", "SWR3"]);
    let i = l.get(0).unwrap();
    assert!(i.url == b"https://icecast.walmradio.com:8443/classic" && i.place == b"United States" && i.kbps == 320);
    let i = l.get(2).unwrap();
    assert!(i.kbps == 128 && i.place == b"France" && l.get(5).is_none() && l.more.is_none());

    // More than there's room for, and as many as were asked for.
    let long = "y".repeat(180);
    let all: Vec<String> = (0..60).map(|i| station(&format!("Station {i}"), &format!("http://h{i}/{long}"), FR, 128, "")).collect();
    assert_eq!(read(format!("{HEAD}[{}]", all.join(",")).as_bytes(), Reads::Stations, 120, &mut l), Got::Done);
    assert!(l.count > 20 && l.count < 40 && l.more == Some(120 + l.count as u32), "{} {:?}", l.count, l.more);
    let all: Vec<String> = (0..60).map(|i| station(&format!("Station {i}"), &format!("http://h{i}/"), FR, 128, "")).collect();
    let text = format!("{HEAD}[{}]", all.join(","));
    assert_eq!(read(text.as_bytes(), Reads::Stations, 60, &mut l), Got::Done);
    assert!(l.count == 60 && l.more == Some(120));
    for cut in (0..text.len()).step_by(97) {
        assert_eq!(read(&text.as_bytes()[..cut], Reads::Stations, 0, &mut l), Got::More);
    }

    let c = |name: &str, code: &str| format!("{{\"name\":\"{name}\",\"iso_3166_1\":\"{code}\",\"stationcount\":6}}");
    let all = [c("Andorra", "AD"), c("The United Arab Emirates", "AE"), c("Afghanistan", "AF"), c("", ""),
        c("The United Kingdom Of Great Britain And Northern Ireland", "GB"), c("C\\u00f4te Divoire", "CI")];
    assert_eq!(read(format!("{HEAD}[{}]", all.join(",")).as_bytes(), Reads::Countries, 0, &mut l), Got::Done);
    assert_eq!(names(&l), ["Afghanistan", "Andorra", "Cote Divoire", "United Arab Emirates", "United Kingdom"]);
    assert_eq!(l.get(4).unwrap().url, b"GB");

    assert_eq!(read(format!("{HEAD}[]").as_bytes(), Reads::Stations, 0, &mut l), Got::Done);
    assert_eq!(l.count, 0);
    for bad in ["HTTP/1.1 502 Bad Gateway\r\n\r\n[]", "SSH-2.0\r\n\r\n", &format!("{HEAD}<html>")] {
        assert!(matches!(read(bad.as_bytes(), Reads::Stations, 0, &mut l), Got::Failed(_)), "{bad}");
    }
    // Nothing in what a server sends may crash it.
    let mut x = 99u32;
    for _ in 0..400 {
        let mut t = stations().into_bytes();
        for _ in 0..6 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let at = (x >> 8) as usize % t.len();
            t[at] = b"\"\\{}[],:u\xff0"[(x >> 4) as usize % 11];
        }
        let _ = read(&t, Reads::Stations, 0, &mut l);
        (0..l.count).for_each(|i| assert!(l.get(i).is_some()));
    }
    println!("lists OK");
}

// ---- the app, on a card ----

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

fn fsck(work: &str) {
    std::fs::write(work, &*image()).unwrap();
    let out = Command::new("fsck.fat").args(["-n", work]).output().unwrap();
    assert!(out.status.success(), "fsck: {}", String::from_utf8_lossy(&out.stdout));
}

fn whole(files: &mut Files, path: &str) -> Vec<u8> {
    let mut b = vec![0; files.info(path).unwrap().size as usize];
    assert_eq!(files.read(path, 0, &mut b).unwrap(), b.len());
    b
}

struct Screen {
    canvas: Box<Canvas<16>>,
    look: Look,
    fb: Vec<u16>,
    out: String,
    shots: u32,
}

impl Screen {
    /// Draws what changed, as the unit would, and checks that it's the same as drawing it all.
    fn draw(&mut self, m: &Model) {
        self.look.pieces(&mut self.canvas, m, &mut self.fb);
        let mut fresh = vec![0u16; N * N];
        Look::new().pieces(&mut Canvas::<16>::new(), m, &mut fresh);
        if self.fb != fresh {
            let at = (0..N * N).find(|&i| self.fb[i] != fresh[i]).unwrap();
            self.save("wrong", &self.fb);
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

/// The app with main.rs's part played: what it's asked to do is done at once.
struct App {
    b: Browser<'static>,
    files: Box<Files>,
    s: Screen,
    m: Box<Model>,
    st: Status<'static>,
    /// What an Ask gets, and the last one's path.
    answer: String,
    asked: String,
    hold: bool,
    heard: u32,
    work: String,
}

impl App {
    fn tick(&mut self, i: Input) -> Want {
        let i = Input { ms: 12, ..i };
        let mut want = self.b.tick(&i, &self.st);
        let first = want;
        loop {
            match want {
                Want::Ask(reads) => {
                    let mut t = http::Text::new();
                    self.b.request(&mut t);
                    self.asked = String::from_utf8(t.bytes().to_vec()).unwrap();
                    if !self.hold {
                        self.give(reads);
                    }
                }
                Want::Favorites => {
                    let r = self.b.favorites.read(&mut self.files, Some(self.b.list)).map_err(|_| "The card failed");
                    self.b.loaded(r);
                }
                Want::Recent => {
                    let r = favorites::recent(&mut self.files, self.b.list).map_err(|_| "The card failed");
                    self.b.loaded(r);
                }
                Want::Heard => {
                    self.heard += 1;
                    self.b.was_heard(&mut self.files).unwrap();
                }
                Want::Favorite(add) => {
                    let r = self.b.favorite_on(&mut self.files, add).map_err(|_| "The card failed");
                    want = self.b.faved(add, r);
                    continue;
                }
                Want::Listen => (self.st.on, self.st.playing, self.st.words) = (true, true, "Playing"),
                Want::Stop => (self.st.on, self.st.playing, self.st.words) = (false, false, "Stopped"),
                _ => {}
            }
            break;
        }
        self.b.model(&mut self.m, &self.st);
        self.s.draw(&self.m);
        first
    }

    fn give(&mut self, reads: Reads) {
        let from = self.b.from();
        let r = match read(self.answer.as_bytes(), reads, from, self.b.list) {
            Got::Done => Ok(()),
            Got::Failed(e) => Err(e),
            Got::More => Err("The list broke off"),
        };
        self.b.loaded(r);
    }

    fn play(&mut self) -> Want {
        let a = self.tick(Input { play: true, play_ms: 1, ..Input::default() });
        let b = self.tick(Input { play_up: true, ..Input::default() });
        if a == Want::Nothing { b } else { a }
    }

    fn hold(&mut self) -> Want {
        self.tick(Input { play: true, play_ms: 1, ..Input::default() });
        let w = self.tick(Input { play_ms: 700, ..Input::default() });
        assert_eq!(self.tick(Input { play_ms: 1200, ..Input::default() }), Want::Nothing);
        assert_eq!(self.tick(Input { play_up: true, ..Input::default() }), Want::Nothing);
        w
    }

    fn turn(&mut self, clicks: i32) -> Want {
        self.tick(Input { clicks, ..Input::default() })
    }

    fn back(&mut self) -> Want {
        self.tick(Input { back: true, ..Input::default() })
    }

    fn shot(&mut self, name: &str) {
        self.s.shots += 1;
        self.s.save(&format!("{:02}-{name}", self.s.shots), &self.s.fb);
    }

    fn title(&self) -> &str {
        self.m.title.as_str()
    }

    fn rows(&self) -> Vec<&str> {
        self.m.rows.iter().flatten().map(|r| r.name.as_str()).collect()
    }
}

fn app(card: &str, out: &str, work: &str) {
    attach(std::fs::read(card).unwrap());
    let mut files = Box::new(Files::new());
    files.mount((image().len() / 512) as u32).unwrap();
    let fav = boxed(Favorites::new());
    fav.read(&mut files, None).unwrap();
    assert_eq!(fav.count, 0);
    let mut a = App {
        b: Browser::new(boxed(List::new()), fav, false),
        files,
        s: Screen { canvas: Box::new(Canvas::new()), look: Look::new(), fb: vec![0; N * N], out: out.into(), shots: 0 },
        m: Box::new(Model::new()),
        st: Status { on: false, playing: false, words: "Stopped", bad: false, title: b"", kbps: 0, recording: None },
        answer: stations(),
        asked: String::new(),
        hold: false,
        heard: 0,
        work: work.into(),
    };
    a.tick(Input::default());
    assert_eq!(a.rows(), ["Favorites", "Recent", "Popular", "Countries", "Genres"]);
    a.shot("home");
    a.play();
    assert!(a.title() == "Favorites" && a.rows().is_empty());
    a.shot("no-favorites");
    a.back();

    a.turn(1);
    a.play();
    assert!(a.title() == "Recent" && a.rows().is_empty());
    a.shot("nothing-heard");
    a.back();

    // Popular, waited for, failing, and there.
    a.turn(1);
    a.hold = true;
    a.play();
    assert_eq!(a.asked, "/json/stations/search?codec=MP3&hidebroken=true&order=clickcount&reverse=true&limit=60&offset=0");
    assert!(a.b.loading());
    a.shot("waiting");
    a.back();
    assert!(!a.b.loading() && a.title() == "Radio");
    a.hold = false;
    let good = std::mem::replace(&mut a.answer, "HTTP/1.0 500 No\r\n\r\n".into());
    a.play();
    assert!(a.rows().is_empty());
    a.shot("failed");
    a.answer = good;
    a.play();
    assert_eq!(a.rows(), ["Classic Vinyl HD", "101 SMOOTH JAZZ", "Radio \"Ete\" / Ete", "greek.example", "SWR3"]);

    // A favorite, by holding PLAY; then two more.
    assert_eq!(a.hold(), Want::Favorite(true));
    a.turn(1);
    a.hold();
    a.shot("popular");
    let text = String::from_utf8(whole(&mut a.files, "/RADIO.TXT")).unwrap();
    assert!(text.ends_with("https://icecast.walmradio.com:8443/classic Classic Vinyl HD\r\nhttp://jazz.example/a?b=1&c=2 101 SMOOTH JAZZ\r\n"), "{text}");
    fsck(&a.work);

    // Listening, the song, the next station, and back in the list.
    (a.st.title, a.st.kbps) = (b"Miles Davis - So What", 192);
    assert_eq!(a.play(), Want::Listen);
    assert_eq!(a.b.now.as_ref().unwrap().url.bytes(), b"http://jazz.example/a?b=1&c=2");
    a.tick(Input::default());
    assert!(a.m.song.as_str() == "So What" && a.m.artist.as_str() == "Miles Davis" && a.m.favorite);
    a.shot("playing");
    a.st.recording = Some(12);
    for i in [Input { clicks: 1, ..Input::default() }, Input { play: true, ..Input::default() }, Input { play_up: true, ..Input::default() }] {
        assert_eq!(a.tick(i), Want::Nothing);
    }
    a.shot("recording");
    assert_eq!(a.back(), Want::Keep);
    a.st.recording = None;
    a.b.say(words::Line::of("Saved RAD001.WAV"));
    a.tick(Input::default());
    a.shot("saved");
    assert_eq!(a.tick(Input { record: true, ..Input::default() }), Want::Record);
    a.st.title = "Édith Piaf - La vie en rose, a long one that goes on".as_bytes();
    assert_eq!(a.tick(Input { next: true, ..Input::default() }), Want::Listen);
    assert_eq!(a.b.now.as_ref().unwrap().url.bytes(), b"http://ete.example/live");
    for _ in 0..340 {
        a.tick(Input::default());
    }
    a.shot("next");
    assert_eq!(a.play(), Want::Stop);
    a.shot("stopped");
    assert_eq!(a.play(), Want::Listen);
    a.back();
    assert!(a.title() == "Popular" && a.m.marked == 2);
    a.back();
    a.turn(-9);
    assert_eq!(a.rows()[0], "Radio \"Ete\" / Ete");
    a.turn(3);
    a.shot("home-playing");

    // Those heard: the first for too short a time to be one, the last twice.
    a.turn(-1);
    a.play();
    assert_eq!((a.title(), a.rows()), ("Recent", vec![]));
    a.back();
    for _ in 0..1000 {
        a.tick(Input::default());
    }
    assert_eq!(a.heard, 1);
    a.play();
    assert_eq!(a.rows(), ["Radio \"Ete\" / Ete"]);
    a.play();
    for _ in 0..1000 {
        a.tick(Input::default());
    }
    assert_eq!(a.heard, 2);
    a.back();
    assert_eq!(a.rows().len(), 1);
    a.back();

    // The favorites: one taken out while it's on.
    a.turn(-1);
    a.play();
    assert_eq!(a.rows(), ["Classic Vinyl HD", "101 SMOOTH JAZZ"]);
    a.play();
    assert_eq!(a.hold(), Want::Favorite(false));
    assert!(!a.m.favorite);
    a.back();
    a.tick(Input::default());
    assert_eq!(a.title(), "Radio");
    let text = String::from_utf8(whole(&mut a.files, "/RADIO.TXT")).unwrap();
    assert!(text.starts_with("# Radio's favorites") && !text.contains("walmradio") && text.contains("jazz.example"), "{text}");
    fsck(&a.work);

    // Countries, one of them, and back to it.
    let c = |name: &str, code: &str| format!("{{\"name\":\"{name}\",\"iso_3166_1\":\"{code}\",\"stationcount\":6}}");
    let countries: Vec<String> = (0..230).map(|i| c(&format!("Country {i:03}"), &format!("{}{}", (b'A' + i / 26) as char, (b'A' + i % 26) as char))).collect();
    let countries = format!("{HEAD}[{}]", countries.join(","));
    let good = std::mem::replace(&mut a.answer, countries.clone());
    a.turn(-9);
    a.turn(4);
    a.play();
    assert_eq!((a.title(), a.asked.as_str()), ("Countries", "/json/countries?hidebroken=true"));
    a.turn(100);
    a.shot("countries");
    assert_eq!(a.m.right.as_str(), "101 of 230");
    a.answer = good.clone();
    a.play();
    // (CD, before it, is DR Congo, which comes after them all)
    assert!(a.asked.ends_with("&offset=0&countrycode=DX") && a.title() == "United States", "{} {}", a.asked, a.title());
    a.answer = countries;
    a.back();
    assert_eq!(a.m.right.as_str(), "101 of 230");
    a.back();

    // A genre.
    a.answer = good;
    a.turn(1);
    a.play();
    a.turn(14);
    a.shot("genres");
    a.play();
    assert!(a.asked.ends_with("&tag=Drum%20and%20bass") && a.title() == "Drum and bass", "{}", a.asked);
    a.back();
    assert_eq!(a.m.right.as_str(), "15 of 36");
    a.back();

    // Looking for a name, and more stations than fit.
    a.turn(1);
    a.play();
    for k in [9, 0, 25, 25] {
        a.tick(Input { pressed: 1 << k, held: 1 << k, ..Input::default() });
    }
    a.shot("search");
    let all: Vec<String> = (0..60).map(|i| station(&format!("Jazz {i}"), &format!("http://h{i}/"), FR, 128, "")).collect();
    a.answer = format!("{HEAD}[{}]", all.join(","));
    a.play();
    assert!(a.asked.ends_with("&name=jazz") && a.title() == "jazz");
    a.turn(500);
    assert_eq!(a.rows()[4], "More stations");
    a.shot("more");
    a.play();
    assert!(a.asked.contains("&offset=60&name=jazz") && a.m.right.as_str() == "61");
    a.back();
    assert_eq!(a.title(), "Search");
    a.back();
    assert_eq!(a.back(), Want::Leave);
    hand_made(&mut a);
    history(&mut a);
    records(&mut a);
    smk(&mut a);
    println!("the app OK");
}

/// The SMK-37's names for its buttons, in every place.
fn smk(a: &mut App) {
    a.b = Browser::new(boxed(List::new()), boxed(Favorites::new()), true);
    let mut seen = Vec::new();
    let mut look = |a: &mut App, name: &str| {
        a.shot(name);
        // (a list has no hint)
        let hint = if a.m.page == look::Page::List { "" } else { a.m.hint.as_str() };
        seen.push([a.m.bar.as_str(), a.m.keys.as_str(), hint].join(" | "));
    };
    a.tick(Input::default());
    look(a, "smk-home");
    a.turn(5);
    a.play();
    look(a, "smk-search");
    a.back();
    a.turn(-3);
    a.play();
    look(a, "smk-popular");
    a.play();
    look(a, "smk-playing");
    for s in &seen {
        assert!(!["OCT", "HOME", "REC SAMPLE"].iter().any(|w| s.replace("SEQ REC", "").contains(w)), "{s}");
    }
}

/// Those heard: the last first, each once, and only so many.
fn history(a: &mut App) {
    a.files.truncate(favorites::RECENT, 0).unwrap();
    a.files.write(favorites::RECENT, 0, b"# mine\nhttp://x/ X\nno station").unwrap();
    let long = "z".repeat(230);
    for i in (0..30).chain([25, 29]) {
        favorites::heard(&mut a.files, format!("http://h{i}/{long}").as_bytes(), format!("H{i}").as_bytes()).unwrap();
        if i == 1 {
            favorites::recent(&mut a.files, a.b.list).unwrap();
            assert_eq!(names(a.b.list), ["H1", "H0", "X"]);
        }
    }
    favorites::recent(&mut a.files, a.b.list).unwrap();
    let want: Vec<String> = [29, 25, 28, 27, 26].into_iter().chain((10..25).rev()).map(|i| format!("H{i}")).collect();
    assert_eq!(names(a.b.list), want);
    fsck(&a.work);
}

/// A file from a computer.
fn hand_made(a: &mut App) {
    let text = "# mine\nhttp://a.example/x  Mine\n\nnot one\nhttps://b.example/y\nhttp://c.example/z \u{c9}t\u{e9}";
    a.files.truncate("/RADIO.TXT", 0).unwrap();
    a.files.write("/RADIO.TXT", 0, text.as_bytes()).unwrap();
    a.b.favorites.read(&mut a.files, Some(a.b.list)).unwrap();
    assert_eq!(names(a.b.list), ["Mine", "b.example", "Ete"]);
    a.b.favorites.add(&mut a.files, b"http://d/", b"D").unwrap();
    a.b.favorites.remove(&mut a.files, b"https://b.example/y").unwrap();
    assert_eq!(whole(&mut a.files, "/RADIO.TXT"), format!("{}\r\nhttp://d/ D\r\n", text.replace("https://b.example/y\n", "")).into_bytes());
    // The power went before the new file had its name.
    a.files.rename("/RADIO.TXT", "/RADIO.TMP").unwrap();
    a.b.favorites.read(&mut a.files, Some(a.b.list)).unwrap();
    assert_eq!(names(a.b.list), ["Mine", "Ete", "D"]);
    for i in a.b.favorites.count..favorites::MOST {
        a.b.favorites.add(&mut a.files, format!("http://e{i}/").as_bytes(), b"E").unwrap();
    }
    assert!(a.b.favorites.add(&mut a.files, b"http://f/", b"F").is_err());
    fsck(&a.work);
}

/// How many pieces a file in the image is in, by the FAT.
fn pieces(short: &[u8; 11]) -> usize {
    let b = image();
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

/// Files that are gone leave gaps from the card's start on, and it's used again from there.
fn gaps(a: &mut App) {
    a.files.create("/gaps", true).unwrap();
    for i in 0..200 {
        let p = format!("/gaps/{i}");
        a.files.create(&p, false).unwrap();
        a.files.write(&p, 0, &[7; 1500]).unwrap();
    }
    for i in (0..200).step_by(2) {
        a.files.remove(&format!("/gaps/{i}")).unwrap();
    }
}

/// What's put in the ring is what's in the WAV.
fn records(a: &mut App) {
    gaps(a);
    let mut r = record::Recorder::new();
    let mut heard = Vec::new();
    let mut n = 0i32;
    let mut put = |want: &mut Vec<i16>, frames: u32| {
        for _ in 0..frames.min(out::room()) {
            let (l, r) = ((n * 7) as i16, (n * 13 + 5) as i16);
            out::put(l as i32, r as i32);
            want.extend([l, r]);
            n += 1;
        }
    };
    for (take, turns) in [(1, 90), (2, 3)] {
        // Some heard before: a take starts at a sector of the ring, up to 3 ms before.
        let mut want = Vec::new();
        put(&mut want, 1000 + take);
        let before = want.len();
        r.start(&mut a.files).unwrap();
        for t in 0..turns {
            put(&mut want, 700 + 97 * (t % 9));
            out::heard(&mut heard);
            while r.waiting() {
                assert!(r.turn(&mut a.files, 1024).unwrap());
            }
        }
        let name = r.stop(&mut a.files).unwrap();
        assert_eq!(name.as_str(), format!("RAD00{take}.WAV"));
        let w = whole(&mut a.files, &format!("/samples/{}", name.as_str()));
        let sound: Vec<i16> = w[512..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert!(want.ends_with(&sound) && sound.len() >= want.len() - before && sound.len() < want.len() - before + 256);
        assert!(w[504..508] == *b"data" && w[508..512] == (w.len() as u32 - 512).to_le_bytes() && w[4..8] == (w.len() as u32 - 8).to_le_bytes());
        std::fs::write(format!("{}/take{take}.wav", a.s.out), &w).unwrap();
        out::heard(&mut heard);
        a.files.flush().unwrap();
        let n = pieces(if take == 1 { b"RAD001  WAV" } else { b"RAD002  WAV" });
        println!("take {take}: {} KB in {n} pieces", w.len() / 1024);
        assert!(n <= 2);
    }
    fsck(&a.work);
}

fn main() {
    // DARK=1 draws it all in Dark.
    kit::canvas::set_dark(std::env::var_os("DARK").is_some());
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["play", url, seconds, ref out @ ..] => match play(url, seconds.parse().unwrap(), out.first().copied()) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                println!("FAILED: {e}");
                std::process::exit(1);
            }
        },
        ["list", file, what] => {
            let mut l = Box::new(List::new());
            let mut b = HEAD.as_bytes().to_vec();
            b.extend(std::fs::read(file).unwrap());
            let got = read(&b, if what == "countries" { Reads::Countries } else { Reads::Stations }, 0, &mut l);
            println!("{got:?} {} more {:?}\n{}", l.count, l.more, names(&l).join(" | "));
        }
        ["app", image, out, work] => app(image, out, work),
        ["check"] => {
            check();
            lists();
            refused();
        }
        ["tcp", way, lose] => connects(way.parse().unwrap(), lose.parse().unwrap()),
        _ => std::process::exit(2),
    }
}
