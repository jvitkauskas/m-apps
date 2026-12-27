// SPDX-License-Identifier: MIT
//! Sole owner of the C TLS singleton during a request. Every exit clears TLS state.
use crate::{
    http,
    model::text,
    netstack::{Link, Net},
};
unsafe extern "C" {
    fn fh_tls_start(host: *const u8, time: u32, entropy: *const u8) -> i32;
    fn fh_tls_state() -> u32;
    fn fh_tls_error() -> i32;
    fn fh_tls_buf(which: u32, n: *mut usize) -> *mut u8;
    fn fh_tls_ack(which: u32, n: usize);
    fn fh_tls_clear();
}
struct Buffers {
    current: [u8; 2048],
    next: [u8; 2048],
    request: [u8; 2560],
    response: http::Response,
}
static BUFFERS: kit::Global<Buffers> = kit::Global::new(Buffers {
    current: [0; 2048],
    next: [0; 2048],
    request: [0; 2560],
    response: http::Response::new(),
});
static HANDSHAKE: kit::Global<u32> = kit::Global::new(0);
struct Clear;
impl Drop for Clear {
    fn drop(&mut self) {
        unsafe { fh_tls_clear() }
    }
}
pub fn allowed(host: &[u8]) -> bool {
    [
        b"thefirmwarehub.com" as &[u8],
        b"api.github.com",
        b"github.com",
        b"release-assets.githubusercontent.com",
        b"objects.githubusercontent.com",
    ]
    .contains(&host)
}
#[inline(never)]
pub fn get<L: Link>(
    net: &mut Net<'_>,
    link: &mut L,
    url: &[u8],
    time: u32,
    entropy: &[u8; 32],
    sink: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<u32, &'static str> {
    // Safety: get() is synchronous and non-reentrant; the app has one polled operation at a time.
    let Buffers {
        current,
        next,
        request: req,
        response,
    } = unsafe { BUFFERS.get() };
    current.fill(0);
    if url.len() >= current.len() {
        return Err("URL TOO LONG");
    }
    current[..url.len()].copy_from_slice(url);
    let result = (|| {
        for _ in 0..6 {
            let u = http::parse_url(text(current)).ok_or("HTTPS URL REQUIRED")?;
            if !allowed(u.host) || u.port != 443 {
                return Err("UNSUPPORTED DOWNLOAD HOST");
            }
            let mut host = [0; 64];
            host[..u.host.len()].copy_from_slice(u.host);
            req.fill(0);
            let req_n = http::request(&u, req, false).ok_or("REQUEST TOO LONG")?;
            net.connect(link, u.host, u.port)
                .map_err(|_| "CONNECTION FAILED")?;
            let _clear = Clear;
            // Distinct DRBG seed for every connection, including redirects and release lookups.
            let counter = HANDSHAKE.read().wrapping_add(1);
            HANDSHAKE.set(counter);
            let mut hash = crate::sha256::Sha256::new();
            hash.update(entropy);
            hash.update(&counter.to_le_bytes());
            hash.update(text(current));
            let seed = hash.finish();
            if unsafe { fh_tls_start(host.as_ptr(), time, seed.as_ptr()) } == 0 {
                return Err("TLS START FAILED");
            }
            *response = http::Response::new();
            let mut sent = 0;
            let mut last = link.now_us();
            let started = last;
            loop {
                net.service(link);
                if link.cancelled() {
                    return Err("CANCELLED");
                }
                let state = unsafe { fh_tls_state() };
                if state & 1 != 0 {
                    let code = unsafe { fh_tls_error() };
                    if code == 0 {
                        response.closed().map_err(|_| "TRUNCATED HTTPS RESPONSE")?;
                        break;
                    }
                    kit::log!("TLS error ", code as u32);
                    return Err("TLS CERT OR HANDSHAKE");
                }
                let mut moved = false;
                for which in [2, 4, 8, 16] {
                    if state & which == 0 {
                        continue;
                    }
                    let mut n = 0;
                    let ptr = unsafe { fh_tls_buf(which, &mut n) };
                    if ptr.is_null() || n == 0 {
                        continue;
                    }
                    // BearSSL owns this buffer until its corresponding acknowledgement. Never retain a slice across ack.
                    let b = unsafe { core::slice::from_raw_parts_mut(ptr, n) };
                    let used = match which {
                        2 => net.write(b).map_err(|_| "NETWORK WRITE")?,
                        4 => net.read(b).map_err(|_| "NETWORK READ")?,
                        8 => {
                            let k = n.min(req_n - sent);
                            b[..k].copy_from_slice(&req[sent..sent + k]);
                            sent += k;
                            k
                        }
                        16 => {
                            response.feed(b, sink).map_err(|e| match e {
                                http::Error::Status(403 | 429) => "SERVER RATE LIMIT",
                                http::Error::Stopped => "DOWNLOAD STOPPED",
                                _ => "BAD HTTP RESPONSE",
                            })?;
                            n
                        }
                        _ => 0,
                    };
                    if used > 0 {
                        unsafe { fh_tls_ack(which, used) }
                        moved = true;
                    }
                }
                if response.done() {
                    break;
                }
                // A TCP FIN can accompany the final record. Drain plaintext made ready by
                // recvrec_ack above before deciding whether the HTTPS response was truncated.
                if net.ended() && unsafe { fh_tls_state() } & (16 | 1) == 0 {
                    return Err("TRUNCATED HTTPS RESPONSE");
                }
                let now = link.now_us();
                if moved {
                    last = now;
                }
                if now - last > 20_000_000 || now - started > 300_000_000 {
                    return Err("DOWNLOAD TIMED OUT");
                }
                link.idle();
            }
            net.abort(link);
            if response.status == 200 {
                return Ok(response.received);
            }
            let loc = text(&response.location);
            next.fill(0);
            if loc.starts_with(b"/") && !loc.starts_with(b"//") {
                let prefix = b"https://";
                let total = prefix.len() + u.host.len() + loc.len();
                if total >= next.len() {
                    return Err("REDIRECT TOO LONG");
                }
                next[..8].copy_from_slice(prefix);
                next[8..8 + u.host.len()].copy_from_slice(u.host);
                next[8 + u.host.len()..total].copy_from_slice(loc);
            } else {
                if loc.len() >= next.len() {
                    return Err("REDIRECT TOO LONG");
                }
                next[..loc.len()].copy_from_slice(loc);
            }
            current.copy_from_slice(next);
        }
        Err("TOO MANY REDIRECTS")
    })();
    net.abort(link);
    result
}
