// SPDX-License-Identifier: MIT
//! Fuzz production JSON, catalogue fields, HTTP framing, SNTP and on-card records.
#![no_main]
#![allow(dead_code)]
#[macro_use]
#[path = "target.rs"]
mod target;
#[path = "../../apps/fwhub/http.rs"]
mod http;
#[path = "../../apps/fwhub/json.rs"]
mod json;
#[path = "../../apps/fwhub/model.rs"]
mod model;
#[path = "../../apps/fwhub/time.rs"]
mod time;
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
fuzz!(|data| {
    let Some((&mode, b)) = data.split_first() else {
        return;
    };
    match mode % 5 {
        0 => {
            let mut j = json::Json::new(Bytes(b));
            let _ = j.skip();
        }
        1 => {
            let _ = model::parse_entry(&mut json::Json::new(Bytes(b)));
        }
        2 => {
            let mut r = http::Response::new();
            let mut size = 0usize;
            for part in b.chunks(7) {
                if r.feed(part, &mut |b| {
                    size += b.len();
                    size <= 65536
                })
                .is_err()
                {
                    break;
                }
            }
            let _ = r.closed();
            assert!(size <= b.len());
        }
        3 => {
            let _ = time::reply(b, [0; 8], time::BUILD_FLOOR);
        }
        _ => {
            if b.len() == model::RECORD {
                let record: &[u8; model::RECORD] = b.try_into().unwrap();
                let _ = model::Entry::decode(record);
            }
        }
    }
});
