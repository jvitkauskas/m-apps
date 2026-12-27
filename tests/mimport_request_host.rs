// SPDX-License-Identifier: MIT
#![allow(dead_code)]
#[path="../apps/fwhub/custom_request.rs"]mod request;
const TOKEN:&[u8;16]=b"0123456789012345";
fn parse(b:&[u8])->Result<request::Request,&'static str>{let mut h=request::Header::new();let mut complete=false;for &c in b{complete=h.push(c)?;}if !complete{return Err("INCOMPLETE");}h.parse(TOKEN)}
fn main(){
 let good=b"POST /0123456789012345 HTTP/1.1\r\nHost: device\r\nContent-Length: 4096\r\nX-Filename: My%20Firmware.fwsc\r\nContent-Type: application/octet-stream\r\n\r\n";
 match parse(good).unwrap(){request::Request::Upload{size,name}=>{assert_eq!(size,4096);assert_eq!(&name[..16],b"My Firmware.fwsc");},_=>panic!()}
 for chunk in 1..good.len(){let mut h=request::Header::new();let mut count=0;for bytes in good.chunks(chunk){for &b in bytes{if h.push(b).unwrap(){count+=1;}}}assert_eq!(count,1);assert!(matches!(h.parse(TOKEN),Ok(request::Request::Upload{..})));}
 assert!(matches!(parse(b"GET / HTTP/1.1\r\nHost: device\r\n\r\n"),Ok(request::Request::Page)));
 assert!(matches!(parse(b"GET /favicon.ico HTTP/1.1\r\n\r\n"),Ok(request::Request::Favicon)));
 for (headers,filename) in [
 ("Content-Length: 4096\r\nContent-Length: 4096","a.fwsc"),
 ("Content-Length: 4096\r\nTransfer-Encoding: chunked","a.fwsc"),
 ("Content-Length: 4096\r\nExpect: 100-continue","a.fwsc"),
 ("Content-Length: 0","a.fwsc"),("Content-Length: 2097153","a.fwsc"),
 ("Content-Length: 42949672960","a.fwsc"),("Content-Length: -1","a.fwsc"),
 ("Content-Length: 1","../a.fwsc"),("Content-Length: 1","a%2fb.fwsc"),
 ("Content-Length: 1","a%00.fwsc"),("Content-Length: 1","a%0d%0a.fwsc"),
 ("Content-Length: 1","a.bin"),("Content-Length: 1","a%ZZ.fwsc"),
 ("Content-Length: 1","a%ff.fwsc")]{let b=format!("POST /0123456789012345 HTTP/1.1\r\n{headers}\r\nX-Filename: {filename}\r\n\r\n");assert!(parse(b.as_bytes()).is_err(),"{headers} {filename}");}
 assert!(parse(b"POST /wrong HTTP/1.1\r\nContent-Length: 1\r\nX-Filename: a.fwsc\r\n\r\n").is_err());
 assert!(parse(&good[..good.len()-1]).is_err());
 let mut h=request::Header::new();for _ in 0..2048{assert!(!h.push(b'A').unwrap());}assert!(h.push(b'A').is_err());
 let mut page=vec![0;request::PAGE.len()];assert_eq!(request::page(&mut page,TOKEN),Some(page.len()));
 assert!(page.windows(17).any(|w|w==b"/0123456789012345"));
 assert!(!page.windows(16).any(|w|w==b"0000000000000000"));
 assert!(request::page(&mut [0;10],TOKEN).is_none());
 assert!(parse(b"POST / HTTP/1.1\r\nContent-Length: 1\r\nX-Filename: a.fwsc\r\n\r\n").is_err());
 println!("Custom HTTP framing, fragmented headers, names, sizes and receive address OK");
}
