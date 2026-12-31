// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Adrien Tibi (Recursive Field Instruments)
// Copyright (C) 2026 Kerem Kilic (Ellic Studio)
// Copyright (C) 2026 Leo Kuroshita (@kurogedelic), Hügelton Instruments
//! USB0 as a host, for one USB drive: a bulk-only mass-storage device (class 8, subclass 6, protocol 0x50) plugged
//! straight into the port or into a hub on it (one hub level; the first drive found). The port gives no power, so
//! the drive needs it from outside: a powered hub, or a powered OTG cable. The port is a device by default
//! ([`crate::usb_audio`]); [`start`] makes it a host and [`stop`] gives it back, so the unit can still be updated.
//!
//! Everything here runs in the main loop and blocks: [`connect`] resets the bus and enumerates the device,
//! [`TRANSPORT`] moves the packets of the class's commands ([`crate::msc`]). Nothing runs from a tick, so the
//! controller is never used from two contexts; a transfer that gets no answer for half a second ends with the
//! session lost ([`lost`]), to be found again by the caller plugging it in again.
//!
//! A port of felucca-bsp's `chip/usb_host.c` (USB MIDI host by Adrien Tibi, integration by Kerem Kilic, from Melodee;
//! the mass-storage class after MDJ's patch; register sequences after the AC79 SDK's host code) and `chip/fm1_usb.h`
//! (Leo Kuroshita), cut to what a drive needs: one hub level, no MIDI, no second device, no name strings. The SIE access
//! and the controller's addresses are those of this kit's `usb_audio.rs`.
use crate::app;
use crate::hw::{Reg, bit, dma_address, sync_cpu};
use crate::msc::Transport;
use crate::platform::{hal_delay_us, settle};
use core::cell::UnsafeCell;

const CON0: Reg = Reg::at::<0x11800>();
const CON1: Reg = Reg::at::<0x11804>();
/// Endpoints 0 to 3: four bytes apart.
const EP0_COUNT: Reg = Reg::at::<0x11808>();
const EP0_ADDRESS: Reg = Reg::at::<0x11818>();
/// Endpoints 1 to 3: eight bytes apart.
const EP1_TX_ADDRESS: Reg = Reg::at::<0x1181c>();
const EP1_RX_ADDRESS: Reg = Reg::at::<0x11820>();
const EP4_RX_ADDRESS: Reg = Reg::at::<0x1183c>();
const IO_CON0: Reg = Reg::at::<0x51000>();
const CLOCK_CON1: Reg = Reg::at::<0x10010>();
// The MUSB's registers, the host's view.
const FADDR: u32 = 0;
const POWER: u32 = 1;
const INT_TX1_ENABLE: u32 = 7;
const INT_TX2_ENABLE: u32 = 8;
const INT_RX1_ENABLE: u32 = 9;
const INT_RX2_ENABLE: u32 = 10;
const INT_USB_ENABLE: u32 = 11;
const FRAME1: u32 = 12;
const FRAME2: u32 = 13;
const INDEX: u32 = 14;
const DEVCTL: u32 = 15;
const TX_MAX: u32 = 16;
const CSR0: u32 = 17;
const TX_CSR1: u32 = 17;
const TX_CSR2: u32 = 18;
const RX_MAX: u32 = 19;
const RX_CSR1: u32 = 20;
const RX_CSR2: u32 = 21;
const COUNT0: u32 = 22;
const RX_COUNT1: u32 = 22;
const RX_COUNT2: u32 = 23;
const TX_TYPE: u32 = 24;
const TX_INTERVAL: u32 = 25;
const RX_TYPE: u32 = 26;
const RX_INTERVAL: u32 = 27;
const WAIT_LIMIT: u32 = 20000;
const PACKET: usize = 64;
/// A transfer's step waits this long for the device: the class says a command's packets come within that.
const STEP_MS: u32 = 500;
/// Errors on one packet before the device counts as gone.
const MOST_ERRORS: u32 = 16;
const FIRST_ADDRESS: u8 = 1;
const ROOT_TRIES: u32 = 5;
const ADDRESS_TRIES: u32 = 3;

/// What the controller's DMA writes or reads: only pointers reach it, never a reference. The DMA writes past a full
/// packet, up to 4 bytes, so every receive buffer has room after it.
#[repr(C, align(4))]
struct Buffer<const L: usize>(UnsafeCell<[u8; L]>);

// Safety: one core; the controller is the only other party.
unsafe impl<const L: usize> Sync for Buffer<L> {}

impl<const L: usize> Buffer<L> {
    fn address(&self) -> u32 {
        dma_address(self.0.get().cast())
    }

    fn byte(&self, i: usize) -> u8 {
        assert!(i < L);
        unsafe { self.0.get().cast::<u8>().add(i).read_volatile() }
    }

    fn put(&self, i: usize, v: u8) {
        assert!(i < L);
        unsafe { self.0.get().cast::<u8>().add(i).write_volatile(v) }
    }
}

static EP0: Buffer<{ PACKET + 4 }> = Buffer(UnsafeCell::new([0; PACKET + 4]));
static EP1_RX: Buffer<{ PACKET + 4 }> = Buffer(UnsafeCell::new([0; PACKET + 4]));
static EP1_TX: Buffer<PACKET> = Buffer(UnsafeCell::new([0; PACKET]));
/// The last configuration descriptor read, for the log when it is refused.
static CONFIG: crate::Global<([u8; MOST_CONFIG], usize)> = crate::Global::new(([0; MOST_CONFIG], 0));

/// The last device's configuration descriptor, as read.
pub fn last_config() -> &'static [u8] {
    // Safety: the main loop alone.
    let c = unsafe { CONFIG.get() };
    &c.0[..c.1]
}
/// A configuration descriptor, cut short if longer.
const MOST_CONFIG: usize = 320;

/// The device found by [`connect`].
#[derive(Clone, Copy, Default, Debug)]
pub struct Drive {
    pub address: u8,
    /// Endpoint 0's packet size.
    pub mps0: u8,
    pub in_ep: u8,
    pub out_ep: u8,
    pub interface: u8,
    pub vendor: u16,
    pub product: u16,
}

/// Why [`connect`] found no drive.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fail {
    /// The line is quiet: nothing plugged in.
    Nothing,
    /// A low-speed device: not a drive.
    LowSpeed,
    /// The device answered nothing, after the resets.
    Silent,
    /// It answered, then a request failed; `step` says which.
    Failed { step: u8, code: i32 },
    /// It has no bulk-only mass-storage interface with two 64-byte bulk endpoints.
    NotMassStorage,
    /// A hub, with nothing on any of its ports.
    HubEmpty,
}

struct Host {
    on: bool,
    drive: Option<Drive>,
    /// The session ended on an error or a timeout; a new connect() is needed.
    lost: bool,
    errors: u32,
}

static HOST: crate::Global<Host> = crate::Global::new(Host { on: false, drive: None, lost: false, errors: 0 });

fn host() -> &'static mut Host {
    // Safety: the main loop alone, one function at a time.
    unsafe { HOST.get() }
}

/// Accesses a few cycles apart make the controller babble on the bus, so they're kept apart.
#[inline(never)]
fn sie_start(command: u32) {
    settle(40);
    CON1.write(command);
    sync_cpu();
}

fn sie_write(r: u32, v: u32) {
    if CON0.read() & 4 == 0 {
        return;
    }
    sie_start(r << 8 & 0xff_ff00 | v & 0xff);
    let mut n = WAIT_LIMIT;
    while n != 0 && CON1.read() & 0x8000 == 0 {
        n -= 1;
    }
}

fn sie_read(r: u32) -> u32 {
    if CON0.read() & 4 == 0 {
        return 0;
    }
    sie_start(r << 8 & 0xff_bf00 | 0x4000);
    for _ in 0..WAIT_LIMIT {
        if CON1.read() & 0x8000 != 0 {
            return CON1.read() & 0xff;
        }
    }
    0
}

fn memory_sync() {
    #[cfg(target_arch = "pi32v2")]
    unsafe {
        core::arch::asm!("ssync", options(nostack, preserves_flags))
    }
}

/// Waits, feeding the guard.
pub fn wait_ms(ms: u32) {
    for _ in 0..ms {
        hal_delay_us(1000);
        app::feed();
    }
}

/// Polls `f` until it says Some, at most `ms` milliseconds (in steps of about 50 µs plus the poll).
fn until<T>(ms: u32, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    for i in 0..ms * 20 {
        if let Some(v) = f() {
            return Some(v);
        }
        hal_delay_us(50);
        if i % 400 == 0 {
            app::feed();
        }
    }
    None
}

/// The port as a host with nothing attached yet: the controller reset, the host PHY on (D+ and D- as inputs with
/// their pull-downs, no pull-up), interrupts off, every endpoint enabled, a session requested. 50 ms.
pub fn start() {
    CON0.write(0);
    CON1.write(0);
    IO_CON0.write(0x0c);
    wait_ms(25);
    // USB clock: PLL 48 MHz
    CLOCK_CON1.clear(3);
    EP0_ADDRESS.write(EP0.address());
    for n in 0..3 {
        EP1_RX_ADDRESS.add(8 * n).write(EP0.address());
    }
    EP4_RX_ADDRESS.write(EP0.address());
    CON0.write(0);
    CON1.write(0);
    IO_CON0.write(0);
    IO_CON0.set(bit(10) | bit(9) | bit(5) | bit(4));
    IO_CON0.clear(bit(11) | bit(8));
    // PHY on, SIE out of reset, VBUS valid
    CON0.set(0x25);
    wait_ms(25);
    sie_write(INT_USB_ENABLE, 0);
    sie_write(INT_TX1_ENABLE, 0);
    sie_write(INT_TX2_ENABLE, 0);
    sie_write(INT_RX1_ENABLE, 0);
    sie_write(INT_RX2_ENABLE, 0);
    CON0.clear(0x1f << 19);
    sie_write(FADDR, 0);
    // session + host request
    sie_write(DEVCTL, 0x03);
    let h = host();
    h.on = true;
    h.drive = None;
    h.lost = false;
}

/// The port off: the controller stopped, the pads inputs. The caller starts the device side again if it wants it.
pub fn stop() {
    CON0.write(0);
    IO_CON0.write(0x0c);
    let h = host();
    h.on = false;
    h.drive = None;
}

/// Whether something pulls D+ or D- up: a device on the line.
pub fn line() -> bool {
    CON0.read() >> 16 & 3 != 0
}

/// The drive of the session, if one is up.
pub fn drive() -> Option<Drive> {
    let h = host();
    if h.lost { None } else { h.drive }
}

/// Whether the session ended on an error or a timeout since connect().
pub fn lost() -> bool {
    host().lost
}

/// CSR0 (host) once `set` bits are all set and `clear` bits all clear: Ok(CSR0), or Err: -1 no answer (Error),
/// -2 a stall, -3 a timeout.
fn csr0(set: u32, clear: u32) -> Result<u32, i32> {
    until(STEP_MS, || {
        let v = sie_read(CSR0);
        if v & 0x04 != 0 {
            sie_write(CSR0, 0);
            return Some(Err(-2));
        }
        if v & 0x10 != 0 {
            sie_write(CSR0, 0);
            return Some(Err(-1));
        }
        if v & set == set && v & clear == 0 { Some(Ok(v)) } else { None }
    })
    .unwrap_or(Err(-3))
}

/// One control transfer to `address`: SETUP, the IN data stage if `out` is some, the status stage. Ok(bytes read).
/// Only requests without an OUT data stage, which is every one used here.
fn control(address: u8, rt: u8, rq: u8, value: u16, index: u16, out: Option<&mut [u8]>, mps: u8) -> Result<usize, i32> {
    let len = out.as_ref().map_or(0, |o| o.len());
    sie_write(FADDR, u32::from(address));
    sie_write(INDEX, 0);
    let setup = [rt, rq, value as u8, (value >> 8) as u8, index as u8, (index >> 8) as u8, len as u8, (len >> 8) as u8];
    for (i, &b) in setup.iter().enumerate() {
        EP0.put(i, b);
    }
    sync_cpu();
    EP0_ADDRESS.write(EP0.address());
    EP0_COUNT.write(8);
    // SetupPkt | TxPktRdy
    sie_write(CSR0, 0x0a);
    csr0(0, 0x02)?;
    let mut got = 0;
    if let Some(out) = out
        && rt & 0x80 != 0
    {
        while got < len {
            // ReqPkt
            sie_write(CSR0, 0x20);
            csr0(0x01, 0)?;
            let n = (sie_read(COUNT0) as usize).min(PACKET);
            memory_sync();
            for i in 0..n.min(len - got) {
                out[got + i] = EP0.byte(i);
            }
            // RxPktRdy done
            sie_write(CSR0, 0);
            got += n;
            if n < usize::from(mps) {
                break;
            }
        }
        got = got.min(len);
        // status: StatusPkt | TxPktRdy (a zero-length OUT)
        sie_write(CSR0, 0x42);
        csr0(0, 0x02)?;
    } else {
        // status: StatusPkt | ReqPkt (a zero-length IN)
        sie_write(CSR0, 0x60);
        csr0(0x01, 0)?;
        sie_write(CSR0, 0);
    }
    Ok(got)
}

/// Frames sent in 3 ms (3: SOFs go out). After a session's first root reset none went out on the FM-1, and a device
/// with no SOF for 3 ms suspends: it answers its first request, then not the next.
fn frames() -> u32 {
    let f0 = sie_read(FRAME1) | (sie_read(FRAME2) & 7) << 8;
    wait_ms(3);
    let f1 = sie_read(FRAME1) | (sie_read(FRAME2) & 7) << 8;
    f1.wrapping_sub(f0) & 0x7ff
}

fn bus_reset() {
    sie_write(POWER, 0x08);
    wait_ms(50);
    sie_write(POWER, 0);
}

/// A configuration descriptor: its bulk-only mass-storage interface (class 8, subclass 6, protocol 0x50, setting 0)
/// and that interface's two 64-byte bulk endpoints. (cfg, interface, in, out)
fn parse_msc(d: &[u8]) -> Option<(u8, u8, u8, u8)> {
    let (mut i, mut cfg, mut msc, mut iface, mut in_ep, mut out_ep) = (0, 0, false, 0, 0, 0);
    while i + 2 <= d.len() {
        let l = usize::from(d[i]);
        if l < 2 || i + l > d.len() {
            break;
        }
        match d[i + 1] {
            2 if l >= 9 => cfg = d[i + 5],
            4 if l >= 9 => {
                if in_ep != 0 && out_ep != 0 {
                    break; // never combine interfaces
                }
                iface = d[i + 2];
                in_ep = 0;
                out_ep = 0;
                msc = d[i + 3] == 0 && d[i + 5] == 8 && d[i + 6] == 6 && d[i + 7] == 0x50;
            }
            5 if l >= 7 && msc => {
                let (ea, kind, mut mps) = (d[i + 2], d[i + 3] & 3, u16::from(d[i + 4]) | u16::from(d[i + 5]) << 8);
                // A bulk endpoint declaring its high-speed size (128..512) on a full-speed bus: 64, the most a
                // full-speed bulk packet holds, and what the device sends here. Most drives of today do this.
                if kind == 2 && matches!(mps, 128 | 256 | 512) {
                    mps = 64;
                }
                if ea & 15 != 0 && ea & 0x70 == 0 && kind == 2 && mps == 64 {
                    if ea & 0x80 != 0 && in_ep == 0 {
                        in_ep = ea & 0x0f;
                    } else if ea & 0x80 == 0 && out_ep == 0 {
                        out_ep = ea & 0x0f;
                    }
                }
            }
            _ => {}
        }
        i += l;
    }
    (in_ep != 0 && out_ep != 0).then_some((cfg, iface, in_ep, out_ep))
}

/// The device at address 0, just reset: `address`, its descriptors, SET_CONFIGURATION on its mass-storage interface.
/// A hub on the root port gets configured and powered instead, and each of its ports with a device is reset and
/// probed the same way (`behind_hub`: no bus reset for an unanswered SET_ADDRESS, and no second hub).
/// Err(None): it answered nothing.
fn probe(config: &mut [u8; MOST_CONFIG], address: u8, behind_hub: bool) -> Result<Drive, Option<Fail>> {
    let mut d8 = [0u8; 8];
    if control(0, 0x80, 6, 0x0100, 0, Some(&mut d8), 8).unwrap_or(0) < 8 {
        return Err(None);
    }
    let mps = if matches!(d8[7], 16 | 32 | 64) { d8[7] } else { 8 };
    let class = d8[4];
    // SET_ADDRESS, again after a bus reset if it goes unanswered, as Windows and Linux reset before it
    let mut t = 0;
    loop {
        match control(0, 0x00, 5, u16::from(address), 0, None, mps) {
            Ok(_) => break,
            Err(code) => {
                if t == ADDRESS_TRIES {
                    return Err(Some(Fail::Failed { step: 1, code }));
                }
                if behind_hub {
                    wait_ms(40 << t);
                } else {
                    bus_reset();
                    wait_ms(40 << t);
                }
                t += 1;
            }
        }
    }
    // the device settles to its new address
    wait_ms(10);
    let mut d18 = [0u8; 18];
    let n = control(address, 0x80, 6, 0x0100, 0, Some(&mut d18), mps).map_err(|code| Some(Fail::Failed { step: 2, code }))?;
    let (vendor, product) = if n >= 12 {
        (u16::from(d18[8]) | u16::from(d18[9]) << 8, u16::from(d18[10]) | u16::from(d18[11]) << 8)
    } else {
        (0, 0)
    };
    let n = control(address, 0x80, 6, 0x0200, 0, Some(&mut config[..9]), mps).map_err(|code| Some(Fail::Failed { step: 3, code }))?;
    if n < 9 {
        return Err(Some(Fail::Failed { step: 3, code: n as i32 }));
    }
    let mut total = (usize::from(config[2]) | usize::from(config[3]) << 8).min(MOST_CONFIG);
    if total > 9 {
        total = control(address, 0x80, 6, 0x0200, 0, Some(&mut config[..total]), mps)
            .map_err(|code| Some(Fail::Failed { step: 4, code }))?;
        if total < 9 {
            return Err(Some(Fail::Failed { step: 4, code: total as i32 }));
        }
    }
    {
        // Safety: the main loop alone.
        let c = unsafe { CONFIG.get() };
        c.0[..total].copy_from_slice(&config[..total]);
        c.1 = total;
    }
    if class == 9 || (total >= 18 && config[9 + 1] == 4 && config[9 + 5] == 9) {
        // a hub: its ports instead, once
        return if behind_hub { Err(Some(Fail::NotMassStorage)) } else { hub(address, mps, config[5], config) };
    }
    let (cfg, interface, in_ep, out_ep) = parse_msc(&config[..total]).ok_or(Some(Fail::NotMassStorage))?;
    control(address, 0x00, 9, u16::from(cfg), 0, None, mps).map_err(|code| Some(Fail::Failed { step: 5, code }))?;
    Ok(Drive { address, mps0: mps, in_ep, out_ep, interface, vendor, product })
}

/// Hub port `p`: SET_FEATURE(PORT_RESET), C_PORT_RESET awaited (500 ms), acknowledged; whether the port is enabled.
fn hub_port_reset(hub: u8, mps: u8, p: u16) -> bool {
    if control(hub, 0x23, 3, 4, p, None, mps).is_err() {
        return false;
    }
    let mut st = [0u8; 4];
    let reset_done = until(500, || {
        (control(hub, 0xa3, 0, 0, p, Some(&mut st), mps) == Ok(4) && st[2] & 0x10 != 0).then_some(())
    });
    if reset_done.is_none() {
        return false;
    }
    let _ = control(hub, 0x23, 1, 20, p, None, mps);
    control(hub, 0xa3, 0, 0, p, Some(&mut st), mps) == Ok(4) && st[0] & 0x02 != 0
}

/// Port status (4 bytes: status, change), the connection change acknowledged.
fn hub_port_status(hub: u8, mps: u8, p: u16) -> Option<[u8; 4]> {
    let mut st = [0u8; 4];
    if control(hub, 0xa3, 0, 0, p, Some(&mut st), mps) != Ok(4) {
        return None;
    }
    if st[2] & 1 != 0 && control(hub, 0x23, 1, 16, p, None, mps).is_err() {
        return None;
    }
    Some(st)
}

/// The hub at `address`, configured and its ports powered; then every port with a full-speed device on it is reset
/// and probed, until one is a drive: the hub's port number is added to its address, so a drive keeps its address
/// across replugs.
fn hub(address: u8, mps: u8, cfg: u8, config: &mut [u8; MOST_CONFIG]) -> Result<Drive, Option<Fail>> {
    control(address, 0x00, 9, u16::from(cfg), 0, None, mps).map_err(|code| Some(Fail::Failed { step: 6, code }))?;
    let mut d = [0u8; 9];
    if control(address, 0xa0, 6, 0x2900, 0, Some(&mut d), mps).unwrap_or(0) < 7 {
        return Err(Some(Fail::Failed { step: 7, code: 0 }));
    }
    let ports = u16::from(d[2].min(7));
    let good = u32::from(d[5]) * 2;
    for p in 1..=ports {
        let _ = control(address, 0x23, 3, 8, p, None, mps);
    }
    // power good, then the devices announce themselves
    wait_ms(good.max(100) + 100);
    let mut fail = Fail::HubEmpty;
    for p in 1..=ports {
        let Some(st) = hub_port_status(address, mps, p) else { return Err(Some(Fail::Failed { step: 8, code: i32::from(p) })) };
        if st[0] & 1 == 0 {
            continue; // nothing there
        }
        if st[1] & 2 != 0 {
            fail = Fail::LowSpeed;
            continue;
        }
        if matches!(fail, Fail::HubEmpty) {
            fail = Fail::NotMassStorage;
        }
        // reset, let it recover (20, 100, 200, 400 ms), enumerate; one that answered and failed is not reset again
        for t in 0..4 {
            if !hub_port_reset(address, mps, p) {
                break;
            }
            wait_ms(if t == 0 { 20 } else { 50 << t });
            match probe(config, FIRST_ADDRESS + p as u8, true) {
                Ok(s) => return Ok(s),
                Err(None) => continue,
                Err(Some(f)) => {
                    fail = f;
                    break;
                }
            }
        }
    }
    Err(Some(fail))
}

/// Host endpoint 1 on the drive's two bulk endpoints: its RX half the drive's IN, its TX half the drive's OUT.
fn open_endpoints(s: &Drive) {
    sie_write(FADDR, u32::from(s.address));
    sie_write(INDEX, 1);
    EP1_RX_ADDRESS.write(EP1_RX.address());
    sie_write(RX_MAX, 0xff);
    // clear the data toggle, flush
    sie_write(RX_CSR1, 0x90);
    sie_write(RX_CSR2, 0);
    // bulk
    sie_write(RX_TYPE, 2 << 4 | u32::from(s.in_ep));
    // no NAK limit: an IN request waits for the device
    sie_write(RX_INTERVAL, 0);
    EP1_TX_ADDRESS.write(EP1_TX.address());
    sie_write(TX_MAX, 0xff);
    // ClrDataTog | FlushFIFO
    sie_write(TX_CSR1, 0x48);
    // MODE: the TX half of a bidirectional endpoint
    sie_write(TX_CSR2, 0x20);
    sie_write(TX_TYPE, 2 << 4 | u32::from(s.out_ep));
    sie_write(TX_INTERVAL, 0);
    CON0.clear(1 << 1 << 19);
}

/// A device is on the line (the caller saw [`line`] steady for a while, 500 ms for a drive): resets the bus,
/// enumerates it, opens its bulk endpoints. Blocks for up to a few seconds. The caller's `log` gets a line per
/// step: `log!(..)` is a macro, so it takes a function.
pub fn connect(log: fn(&str, u32)) -> Result<Drive, Fail> {
    let h = host();
    h.drive = None;
    h.lost = false;
    if !line() {
        return Err(Fail::Nothing);
    }
    // FSDev is bit 6, LSDev bit 5
    if sie_read(DEVCTL) & 0x20 != 0 {
        return Err(Fail::LowSpeed);
    }
    // A root reset of 50 ms (USB 2.0 TDRSTR), then the device's recovery, longer each time a device answers nothing
    // (100, 200, 400, 800, 1600 ms), as some need.
    let mut config = [0u8; MOST_CONFIG];
    let mut fail = Fail::Silent;
    for t in 0..ROOT_TRIES {
        bus_reset();
        wait_ms(100 << t);
        let f = frames();
        log("frames in 3 ms after reset", f);
        if f == 0 && t + 1 < ROOT_TRIES {
            continue; // no frames going out: the device asleep, reset again
        }
        match probe(&mut config, FIRST_ADDRESS, false) {
            Ok(s) => {
                open_endpoints(&s);
                h.drive = Some(s);
                h.errors = 0;
                return Ok(s);
            }
            Err(None) => log("no answer, try", t + 1),
            Err(Some(f)) => {
                fail = f;
                break;
            }
        }
    }
    Err(fail)
}

/// The session is over: the caller finds the device again with connect().
fn gone() {
    host().lost = true;
}

fn ready() -> Option<Drive> {
    let h = host();
    if h.on && !h.lost { h.drive } else { None }
}

/// Bulk OUT: `data` in packets of 64 (the last may be shorter), each waited for its ACK.
fn bulk_out(data: &[u8]) -> bool {
    let Some(s) = ready() else { return false };
    sie_write(FADDR, u32::from(s.address));
    sie_write(INDEX, 1);
    for packet in data.chunks(PACKET) {
        for (i, &b) in packet.iter().enumerate() {
            EP1_TX.put(i, b);
        }
        sync_cpu();
        EP1_TX_ADDRESS.write(EP1_TX.address());
        EP0_COUNT.add(4).write(packet.len() as u32);
        // TxPktRdy
        sie_write(TX_CSR1, 0x01);
        let mut errors = 0;
        let acked = until(STEP_MS, || {
            let csr = sie_read(TX_CSR1);
            if csr & 0x20 != 0 {
                // RxStall: the endpoint halted
                sie_write(TX_CSR1, 0);
                return Some(false);
            }
            if csr & 0x84 != 0 {
                // Error / NAK timeout: the same packet again
                if csr & 0x04 != 0 {
                    errors += 1;
                    if errors >= MOST_ERRORS {
                        return Some(false);
                    }
                }
                sie_write(TX_CSR1, 0x01);
                return None;
            }
            // TxPktRdy and FIFONotEmpty clear: ACKed
            (csr & 0x03 == 0).then_some(true)
        });
        match acked {
            Some(true) => {}
            Some(false) => return false,
            None => {
                gone();
                return false;
            }
        }
    }
    true
}

/// Bulk IN: packets of 64 into `data` until it is full or a short packet ends the transfer. How many bytes came, or
/// None on a stall, too many errors or no answer in time (then the session is lost).
fn bulk_in(data: &mut [u8]) -> Option<usize> {
    let s = ready()?;
    sie_write(FADDR, u32::from(s.address));
    sie_write(INDEX, 1);
    let mut got = 0;
    while got < data.len() {
        EP1_RX_ADDRESS.write(EP1_RX.address());
        // ReqPkt: the controller asks until the device answers
        sie_write(RX_CSR1, 0x20);
        let mut errors = 0;
        let n = until(STEP_MS, || {
            let csr = sie_read(RX_CSR1);
            if csr & 0x40 != 0 {
                // RxStall
                sie_write(RX_CSR1, 0);
                return Some(None);
            }
            if csr & 0x0c != 0 {
                // Error / DataError: asked again, the toggle kept
                errors += 1;
                if errors >= MOST_ERRORS {
                    return Some(None);
                }
                sie_write(RX_CSR1, 0x20);
                return None;
            }
            if csr & 0x01 == 0 {
                return None;
            }
            let n = ((sie_read(RX_COUNT1) | sie_read(RX_COUNT2) << 8) as usize).min(PACKET);
            memory_sync();
            Some(Some(n))
        });
        let n = match n {
            Some(Some(n)) => n,
            Some(None) => return None,
            None => {
                gone();
                return None;
            }
        };
        let take = n.min(data.len() - got);
        for i in 0..take {
            data[got + i] = EP1_RX.byte(i);
        }
        // the packet released
        sie_write(RX_CSR1, 0x10);
        got += take;
        if n < PACKET {
            break;
        }
    }
    Some(got)
}

/// CLEAR_FEATURE(ENDPOINT_HALT) on the bulk IN or OUT endpoint, its data toggle started over.
fn clear_halt(s: &Drive, in_ep: bool) -> bool {
    let ep = if in_ep { 0x80 | u16::from(s.in_ep) } else { u16::from(s.out_ep) };
    let r = control(s.address, 0x02, 1, 0, ep, None, s.mps0);
    sie_write(FADDR, u32::from(s.address));
    sie_write(INDEX, 1);
    if in_ep {
        sie_write(RX_CSR1, 0x90);
    } else {
        sie_write(TX_CSR1, 0x48);
    }
    r.is_ok()
}

/// Bulk-only transport's reset recovery (BOT 1.0 5.3.4): the class reset, then both endpoints' halts cleared.
fn reset_recovery() {
    let Some(s) = ready() else { return };
    let _ = control(s.address, 0x21, 0xff, 0, u16::from(s.interface), None, s.mps0);
    clear_halt(&s, true);
    clear_halt(&s, false);
}

/// The drive's pipes for the class's commands: `msc::probe(&usb_host::TRANSPORT, 0)` after [`connect`].
pub static TRANSPORT: Transport = Transport { bulk_out, bulk_in, reset_recovery };
