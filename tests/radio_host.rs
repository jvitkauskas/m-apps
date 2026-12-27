// SPDX-License-Identifier: MIT
//! Radio on the computer: `check` tries dns.rs and http.rs; `play URL SECONDS [OUT.WAV]` plays a station over this
//! computer's network, through the app's own http, https and decoder, and says what came.
#![allow(dead_code)]
#[path = "../apps/radio/dns.rs"]
mod dns;
#[path = "../apps/radio/fetch.rs"]
mod fetch;
#[path = "../apps/radio/http.rs"]
mod http;
#[path = "../apps/mp3/minimp3.rs"]
mod minimp3;
#[path = "../apps/radio/play.rs"]
mod play;
#[path = "../apps/mp3/sound.rs"]
mod sound;
#[path = "../apps/share/tcp.rs"]
mod tcp;
#[path = "../apps/radio/tls.rs"]
mod tls;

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
    let sound = sound::Sound {
        audio: None, ring: boxed([[0; 2]; sound::RING as usize]), head: 0, tail: 0, muted: false, primed: false,
        short_halves: 0, gain: None,
    };
    let mut player = play::Player::new(sound, boxed(minimp3::Mp3Dec::new()), boxed([0; minimp3::MAX_SAMPLES_PER_FRAME]),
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
                    let more = player.turn(&mut |b, _| f.sound(&mut pipe, &mut tls, b, &mut || {}));
                    while player.sound.level() != 0 {
                        pcm.extend(player.sound.ring[(player.sound.tail % sound::RING) as usize]);
                        player.sound.tail = player.sound.tail.wrapping_add(1);
                    }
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
    let mut a: Box<tcp::Tcp<1, 32768, 2048>> = Box::new(tcp::Tcp::new());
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
    let mut a: Box<tcp::Tcp<1, 32768, 2048>> = Box::new(tcp::Tcp::new());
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

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.get(1).map(String::as_str) == Some("play") {
        match play(&a[2], a[3].parse().unwrap(), a.get(4).map(String::as_str)) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                println!("FAILED: {e}");
                std::process::exit(1);
            }
        }
    } else {
        check();
        refused();
        for (way, lose) in [(1, 0), (40, 0), (150, 0), (300, 0), (5, 3), (60, 3), (150, 10)] {
            connects(way, lose);
        }
    }
}
