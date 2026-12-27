// SPDX-License-Identifier: MIT
//! Run the production parsers/storage on a simulated card, with write-by-write power cuts.
#![allow(dead_code)]
#[path = "../apps/fwhub/catalog.rs"]
mod catalog;
#[path = "../apps/fwhub/http.rs"]
mod http;
#[path = "../apps/fwhub/json.rs"]
mod json;
#[path = "../apps/fwhub/library.rs"]
mod library;
#[path = "../apps/fwhub/model.rs"]
mod model;
#[path = "../apps/fwhub/sha256.rs"]
mod sha256;
#[path = "../apps/fwhub/storage.rs"]
mod storage;
#[path = "../apps/fwhub/time.rs"]
mod time;
#[path="../apps/fwhub/confirm.rs"]mod confirm;
#[path="../apps/fwhub/custom_request.rs"]mod request;
#[path="../apps/fwhub/custom_receiver.rs"]mod receiver;
#[path="../apps/fwhub/custom_import.rs"]mod import;
#[path="../apps/slots/slotfile.rs"]mod slotfile;
use std::sync::atomic::{AtomicI64, Ordering};
static WRITES: AtomicI64 = AtomicI64::new(0);
static CUT: AtomicI64 = AtomicI64::new(-1);
static IMAGE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static LENGTH: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static PATH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
fn save() {
    if let Some(p) = IMAGE.get() {
        let b = unsafe { std::slice::from_raw_parts(*p as *const u8, *LENGTH.get().unwrap()) };
        std::fs::write(PATH.get().unwrap(), b).unwrap();
    }
}
fn hook(_: u32) -> bool {
    if WRITES.fetch_add(1, Ordering::Relaxed) == CUT.load(Ordering::Relaxed) {
        save();
        std::process::exit(42)
    }
    true
}
struct Bytes<'a>(&'a [u8]);
impl json::Input for Bytes<'_> {
    fn byte(&mut self) -> json::Result<Option<u8>> {
        if let Some((&b, rest)) = self.0.split_first() {
            self.0 = rest;
            Ok(Some(b))
        } else {
            Ok(None)
        }
    }
}
fn entry() -> model::Entry {
    let mut e = model::Entry::new();
    model::set(&mut e.id, b"test");
    model::set(&mut e.name, b"Test Firmware");
    model::set(&mut e.version, b"1.0");
    model::set(&mut e.repo, b"maker/project");
    model::set(&mut e.identity, b"FM-1_123");
    model::set(&mut e.tag, b"v1");
    e.size = 1025;
    e.sha = sha256::sha256(&vec![b'x'; 1025]);
    e
}
fn core() {
    assert_eq!(
        sha256::sha256(b"abc"),
        hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    let e = entry();
    assert!(e.downloadable());
    let mut b = e.encode();
    assert_eq!(model::Entry::decode(&b).unwrap().id, e.id);
    b[2] ^= 1;
    assert!(model::Entry::decode(&b).is_err());
    let mut e = e;
    e.chip = 1;
    assert!(!e.compatible(0xb36014));
    assert!(e.compatible(0x856014));
    assert!(e.matches(b"firmware"));
    assert!(!e.matches(b"missing"));
    let source=br#"{"id":"synth","name":"Synth \u00e9 \ud83c\udfb9","what":"Music","size":123,"devices":["m-vave-fm-1"],"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","extra":{"deep":[1,true,null]}}"#;
    let mut j = json::Json::new(Bytes(source));
    let (e, fm) = model::parse_entry(&mut j).unwrap();
    j.end().unwrap();
    assert!(fm);
    assert_eq!(model::text(&e.name), "Synth é 🎹".as_bytes());
    for data in [
        b"{\"id\":\"a\",\"name\":\"b\",\"size\":4294967296}" as &[u8],
        b"{\"id\":\"a\",\"name\":\"\\ud800\"}",
        b"{\"id\":\"../bad\",\"name\":\"b\"}",
    ] {
        assert!(model::parse_entry(&mut json::Json::new(Bytes(data))).is_err());
    }
    let mut r = http::Response::new();
    let mut body = Vec::<u8>::new();
    for b in b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n" {
        r.feed(&[*b], &mut |b| {
            body.extend(b);
            true
        })
        .unwrap();
    }
    assert!(r.done());
    assert_eq!(body, b"abc");
    for b in [
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n" as &[u8],
        b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\n",
        b"HTTP/1.1 403 Forbidden\r\n\r\n",
    ] {
        assert!(http::Response::new().feed(b, &mut |_| true).is_err());
    }
    let mut r = http::Response::new();
    r.feed(
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx",
        &mut |_| true,
    )
    .unwrap();
    assert!(r.closed().is_err());
    let mut r = http::Response::new();
    r.feed(
        b"HTTP/1.1 302 Found\r\nLocation: https://github.com/test\r\n\r\nignored",
        &mut |_| panic!("redirect body"),
    )
    .unwrap();
    assert!(r.done());
    assert_eq!(model::text(&r.location), b"https://github.com/test");
    assert!(http::parse_url(b"http://github.com/a").is_none());
    assert!(http::parse_url(b"https://user@github.com/a").is_none());
    assert!(http::parse_url(b"https://github.com/a\r\nx").is_none());
    let mut e = entry();
    model::set(&mut e.asset, b"12345 2026-12-01");
    let mut url = [0; 1024];
    let n = catalog::lookup_url(&e, &mut url).unwrap();
    assert_eq!(
        &url[..n],
        b"https://api.github.com/repos/maker/project/releases/assets/12345"
    );
    let asset=br#"{"name":"synth.fwsc","size":1025,"browser_download_url":"https://github.com/maker/project/releases/download/v1/synth.fwsc"}"#;
    catalog::resolve(&mut json::Json::new(Bytes(asset)), &e, &mut url).unwrap();
    assert!(model::text(&url).ends_with(b"synth.fwsc"));
    let bad=br#"{"name":"synth.fwsc","size":1025,"browser_download_url":"https://github.com/attacker/project/releases/download/v1/synth.fwsc"}"#;
    assert!(catalog::resolve(&mut json::Json::new(Bytes(bad)), &e, &mut url).is_err());
    e.asset.fill(0);
    let ambiguous=br#"{"tag_name":"v1","assets":[{"name":"one.fwsc","size":1025,"browser_download_url":"https://github.com/maker/project/releases/download/v1/one.fwsc"},{"name":"two.fwsc","size":1025,"browser_download_url":"https://github.com/maker/project/releases/download/v1/two.fwsc"}]}"#;
    assert!(catalog::resolve(&mut json::Json::new(Bytes(ambiguous)), &e, &mut url).is_err());
    let nonce = [5; 8];
    let mut p = [0; 48];
    p[0] = 0x24;
    p[1] = 2;
    p[24..32].copy_from_slice(&nonce);
    p[40..44].copy_from_slice(&(2208988800u32 + time::BUILD_FLOOR + 10).to_be_bytes());
    assert_eq!(
        time::reply(&p, nonce, time::BUILD_FLOOR),
        Some(time::BUILD_FLOOR + 10)
    );
    assert!(time::reply(&p, [6; 8], time::BUILD_FLOOR).is_none());
    assert!(time::reply(&p, nonce, time::BUILD_FLOOR + 100).is_none());
    let mut versions = library::Library::new();
    let base = entry();
    versions.count = 1;
    versions.versions[0] = library::Download {
        id: base.id,
        sha: base.sha,
    };
    assert!(versions.saved(&base));
    assert!(!versions.update(&base));
    let mut changed = base;
    changed.sha[0] ^= 1;
    assert!(versions.update(&changed));
    assert!(!versions.saved(&changed));
    versions.count = 2;
    versions.versions[1] = library::Download {
        id: changed.id,
        sha: changed.sha,
    };
    assert!(versions.saved(&base) && versions.saved(&changed));
    assert!(!versions.update(&changed));
    let request = kit::fwrequest::encode(*b"H0000001");
    assert_eq!(kit::fwrequest::decode(&request), Some(*b"H0000001"));
    let mut bad = request;
    bad[8] ^= 1;
    assert!(kit::fwrequest::decode(&bad).is_none());
    let mut popular = entry();
    popular.installs = 12345;
    assert_eq!(
        model::Entry::decode(&popular.encode()).unwrap().installs,
        12345
    );
    let mut retained=core::mem::MaybeUninit::<library::Favourites>::uninit();
    unsafe { core::ptr::write_bytes(retained.as_mut_ptr(),0xa5,1); }
    let reset=library::Favourites::init(&mut retained);
    assert_eq!(reset.count,0);
    assert!(reset.items.iter().all(|f|f.id.iter().chain(f.name.iter()).all(|b|*b==0)));
    reset.count=128;
    assert_eq!(library::Favourites::init(&mut retained).count,0);
    let mut index=catalog::Catalog::new();
    index.count=3;
    index.entries[0].installs=2;
    index.entries[1].installs=900;
    index.entries[2].installs=900;
    let mut order=[0u16,2,1];
    index.sort_indices(&mut order,true);
    assert_eq!(order,[1,2,0]);
    index.sort_indices(&mut order,false);
    assert_eq!(order,[0,1,2]);
    assert!(index.has_popularity());
    for entry in &mut index.entries[..3] { entry.installs=0; }
    assert!(!index.has_popularity());
    let mut order=[2u16,1,0];index.sort_indices(&mut order,true);assert_eq!(order,[0,1,2]);
    let counts=br#"{"id":"popular","name":"Z","installs":22023,"devices":["m-vave-fm-1"]}"#;
    let (parsed,_) = model::parse_entry(&mut json::Json::new(Bytes(counts))).unwrap();
    assert_eq!(parsed.installs,22023);
    assert_eq!(model::Entry::decode(&parsed.encode()).unwrap().installs,22023);
    use confirm::Decision::{Waiting,Confirmed,Cancelled};
    let mut hold=confirm::Hold::new(2000);
    assert!(hold.poll(0,true,false)==Waiting);assert!(hold.poll(9000,true,false)==Waiting);
    assert!(hold.poll(9100,false,false)==Waiting);assert!(hold.poll(9200,true,false)==Waiting);
    assert!(hold.poll(11199,true,false)==Waiting);assert!(hold.poll(11200,true,false)==Confirmed);
    let mut hold=confirm::Hold::new(2000);hold.poll(0,false,false);hold.poll(100,true,false);hold.poll(1000,false,false);
    assert!(hold.poll(2000,true,false)==Waiting);assert!(hold.poll(3999,true,false)==Waiting);
    assert!(hold.poll(4000,true,false)==Confirmed);
    let mut hold=confirm::Hold::new(2000);hold.poll(u32::MAX-1000,false,false);hold.poll(u32::MAX-900,true,false);
    assert!(hold.poll(1000,true,false)==Waiting);assert!(hold.poll(1100,true,false)==Confirmed);
    assert!(confirm::Hold::new(2000).poll(0,true,true)==Cancelled);
    println!("core and physical delete-hold checks OK");
}
fn hex(s: &str) -> [u8; 32] {
    let mut out = [0; 32];
    model::unhex(s.as_bytes(), &mut out).unwrap();
    out
}
fn mutations() {
    let seeds: [&[u8]; 5] = [
        br#"{"id":"test","name":"Firmware","size":12,"devices":["m-vave-fm-1"]}"#,
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
        br#"{"nested":[1,2.5,-3e2,null,true,"\\ud800"]}"#,
        &[0; 48],
        br#"{"id":"test","name":"X","devices":[]}"#,
    ];
    let mut rng = 0x12345678u32;
    for i in 0..25000 {
        let mut b = seeds[i % seeds.len()].to_vec();
        for _ in 0..(i % 8 + 1) {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            if !b.is_empty() {
                let at = rng as usize % b.len();
                match rng % 3 {
                    0 => b[at] = (rng >> 8) as u8,
                    1 => {
                        b.remove(at);
                    }
                    _ => b.insert(at, (rng >> 16) as u8),
                }
            }
        }
        let _ = json::Json::new(Bytes(&b)).skip();
        let _ = model::parse_entry(&mut json::Json::new(Bytes(&b)));
        let mut r = http::Response::new();
        for chunk in b.chunks(3) {
            if r.feed(chunk, &mut |_| true).is_err() {
                break;
            }
        }
        let _ = r.closed();
        let _ = time::reply(&b, [0; 8], time::BUILD_FLOOR);
    }
    println!("25000 parser mutations OK");
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 1 {
        core();
        mutations();
        return;
    }
    let image = std::fs::read(&args[1]).unwrap().leak();
    IMAGE.set(image.as_ptr() as usize).unwrap();
    LENGTH.set(image.len()).unwrap();
    PATH.set(args[1].clone()).unwrap();
    let sectors = (image.len() / 512) as u32;
    kit::card::attach(image);
    CUT.store(args[2].parse().unwrap(), Ordering::Relaxed);
    kit::card::hooks(None, Some(hook));
    let mut s = storage::Store::new();
    s.open(sectors).unwrap();
    let action = args[3].as_str();
    let r = (|| -> json::Result<()> {
        match action {
            "init" => {}
            "download" | "bad-hash" => {
                let mut e = entry();
                model::set(
                    &mut e.version,
                    args.get(4).map(String::as_bytes).unwrap_or(b"1.0"),
                );
                let mut st = s.stage(storage::GET_NAME, 1025)?;
                for b in vec![b'x'; 1025].chunks(37) {
                    st.push(&mut s.volume, b)?;
                }
                s.finish(&mut st)?;
                if action == "bad-hash" {
                    e.sha[0] ^= 1;
                }
                s.verify(&st, Some(&e.sha))?;
                let alias = s.available_alias()?;
                s.publish_package(&st, &e, &alias)?;
            }
            "delete" | "delete-alias" => {
                let mut library=library::Library::new();library.load(&mut s)?;
                let alias=if action=="delete-alias" {
                    let bytes=args[4].as_bytes();let mut alias=[0u8;8];alias.copy_from_slice(bytes);alias
                } else {
                    let mut found=None;
                    for i in 0..library.count {if model::text(&library.entry(&mut s,i)?.version)==args[4].as_bytes(){found=Some(library.files[i].file.name);break;}}
                    found.ok_or("VERSION NOT FOUND")?
                };
                library.delete(&mut s,alias)?;
                assert!(s.metadata(&alias)?.is_none());
                assert!(s.volume.find(s.slots,&storage::full(&alias,b"FWS"))?.is_none());
            }
            "no-meta" => {
                let mut alias=[0u8;8];alias.copy_from_slice(args[4].as_bytes());
                s.volume.remove(s.folder,&storage::full(&alias,b"MET"))?;
            }
            "pending" | "pending-corrupt" | "backup" => {
                let mut block=[0u8;512];let mut alias=[0u8;8];alias.copy_from_slice(args[4].as_bytes());
                let name=if action=="backup" {block.fill(0x5a);storage::full(&alias,b"SLT")} else {
                    block[..4].copy_from_slice(b"MSLT");block[4]=2;block[16..24].copy_from_slice(&alias);
                    let crc=kit::mboot::formats::crc16(0,&block[..26]);block[26..28].copy_from_slice(&crc.to_le_bytes());
                    if action=="pending-corrupt"{block[26]^=1;}
                    *b"UNIT0001DAT"
                };
                let start=s.volume.reserve(512)?;assert!(s.volume.write(start,0,&block));
                s.volume.add(s.slots,&name,kit::fat::ATTR_ARCHIVE,start,512)?;
            }
            "paged-handoff" => {
                for i in 0..60 {
                    let mut e=entry();model::set(&mut e.name,format!("Package {i:03}").as_bytes());
                    let mut stage=s.stage(storage::GET_NAME,1025)?;
                    stage.push(&mut s.volume,&vec![b'x';1025])?;s.finish(&mut stage)?;
                    let alias=s.available_alias()?;s.publish_package(&stage,&e,&alias)?;
                }
                s.volume.commit()?;
                let mut slots=Box::new(slotfile::Slots::new());slots.open(sectors,&[0;8],0x856014,1)?;
                for alias in [*b"H0000060",*b"H0000001",*b"H0000041"] {
                    let index=slots.find_package(&alias)?.ok_or("HANDOFF PACKAGE MISSING")?;
                    assert_eq!(slots.list[index].id,alias);assert!(slots.list[index].package);
                }
                assert!(slots.find_package(b"H9999999")?.is_none());
            }
            "custom" => {
                let raw=std::fs::read(&args[4]).unwrap();
                let mut stage=import::begin(&mut s,raw.len()as u32)?;
                for chunk in raw.chunks(173) {stage.push(&mut s.volume,chunk)?;}
                import::finish(&mut s,&mut stage,b"My custom firmware.fwsc")?;
            }
            "custom-stream" | "custom-stream-short" => {
                let raw=std::fs::read(&args[4]).unwrap();
                let token=b"0123456789012345";
                let header=format!("POST /0123456789012345 HTTP/1.1\r\nContent-Length: {}\r\nX-Filename: Streamed.fwsc\r\n\r\n",raw.len());
                let mut wire=header.into_bytes();wire.extend_from_slice(&raw);
                if action=="custom-stream-short" {wire.truncate(wire.len()-1);}
                let chunk:usize=args.get(5).map(|v|v.parse().unwrap()).unwrap_or(173);
                let mut stream=receiver::Connection::new();let mut saved=0;
                for bytes in wire.chunks(chunk) {if matches!(stream.feed(&mut s,bytes,token)?,receiver::Event::Saved){saved+=1;}}
                assert_eq!(saved,usize::from(action=="custom-stream"));
            }
            "custom-short" => {
                let mut stage=import::begin(&mut s,4096)?;
                stage.push(&mut s.volume,b"partial")?;
                import::finish(&mut s,&mut stage,b"partial.fwsc")?;
            }
            "custom-copy" => {
                let raw=std::fs::read(&args[4]).unwrap();
                let mut stage=s.stage(storage::RAW_NAME,raw.len()as u32)?;
                stage.push(&mut s.volume,&raw)?;let source=s.finish(&mut stage)?;
                import::copy(&mut s,&source,b"Copied file.fwsc",|_,_|true)?;
                let mut check=vec![0u8;raw.len()];assert!(s.volume.read(&source,0,&mut check));assert_eq!(check,raw);
            }
            "catalog" => {
                let raw = std::fs::read(&args[4]).unwrap();
                let mut st = s.stage(storage::RAW_NAME, raw.len() as u32)?;
                st.push(&mut s.volume, &raw)?;
                let file = s.finish(&mut st)?;
                catalog::normalize(&mut s, file)?;
            }
            "favourite" => {
                let mut f = library::Favourites::new();
                f.load(&mut s)?;
                f.toggle(&mut s, &entry())?;
            }
            "read-error" => {
                let e = entry();
                let mut stage = s.stage(storage::GET_NAME, e.size)?;
                stage.push(&mut s.volume, &vec![b'x'; e.size as usize])?;
                s.finish(&mut stage)?;
                kit::card::hooks(Some(|_| false), Some(hook));
                s.verify(&stage, Some(&e.sha))?;
                panic!("read error was accepted");
            }
            "write-error" => {
                kit::card::hooks(None, Some(|_| false));
                let mut stage = s.stage(storage::GET_NAME, 1025)?;
                stage.push(&mut s.volume, &vec![b'x'; 1025])?;
                panic!("write error was accepted");
            }
            "clock" => s.save_clock(time::BUILD_FLOOR + 42, time::BUILD_FLOOR + 42)?,
            "full" => {
                assert!(s.stage(storage::GET_NAME, 32 * 1024 * 1024).is_err());
            }
            "inspect" => {
                let mut c = catalog::Catalog::new();
                c.load(&mut s)?;
                let mut f = library::Favourites::new();
                f.load(&mut s)?;
                let mut l = library::Library::new();
                l.load(&mut s)?;
                println!(
                    "files {} catalog {} favourites {} clock {}",
                    l.count, c.count, f.count, s.clock
                );
                for i in 0..l.count {
                    let e = l.entry(&mut s, i)?;
                    let file = l.files[i].file;
                    let mut raw = vec![0; file.size as usize];
                    assert!(s.volume.read(&file, 0, &mut raw));
                    assert_eq!(sha256::sha256(&raw), e.sha);
                    println!(
                        "package {} {}",
                        String::from_utf8_lossy(model::text(&e.name)),
                        String::from_utf8_lossy(model::text(&e.version))
                    );
                }
                if let Some(backup)=s.volume.find(s.slots,b"H0000002SLT")? {
                    let mut bytes=[0;512];assert!(s.volume.read(&backup,0,&mut bytes));assert_eq!(bytes,[0x5a;512]);println!("backup intact");
                }
                if c.count > 0 {
                    let e = c.entry(&mut s, 0)?;
                    println!("first {}", String::from_utf8_lossy(model::text(&e.name)));
                    let mut list: Vec<u16> = (0..c.count as u16).collect();
                    c.sort_indices(&mut list, true);
                    let popular=c.entry(&mut s,list[0] as usize)?;
                    println!("popular {} installs {}",String::from_utf8_lossy(model::text(&popular.name)),popular.installs);
                }
            }
            _ => panic!("unknown action"),
        };
        s.volume.commit()?;
        Ok(())
    })();
    save();
    match r {
        Ok(()) => println!("writes {}", WRITES.load(Ordering::Relaxed)),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(3)
        }
    }
}
