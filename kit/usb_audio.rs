// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Leo Kuroshita (@kurogedelic), Hügelton Instruments
// Copyright (C) 2026 Charles Vestal
//! A USB speaker on USB0, as a computer or a phone sees it: a class-compliant USB Audio 1.0 output, 16-bit stereo at
//! 44.1 kHz, whose sound comes to the app a packet at a time. Polled, with [`UsbAudio::poll`]: a packet comes every
//! millisecond and the next one takes its place, so call it at 2 kHz or more, from a tick (kit/tick.rs).
//!
//! The controller's start and endpoint 0 are those of m-bootloader's usb_midi (rust/src/usb_midi.rs, MIT), whose
//! comments say what they're from. The isochronous endpoint is felucca-bsp's (chip/usb.c, FELUCCA_UAC_OUT; MPL-2.0).
use crate::Global;
use crate::hw::{Reg, bit, dma_address, sync_cpu};
use crate::platform::{hal_delay_us, settle};
use core::cell::UnsafeCell;

pub const RATE: u32 = 44100;

const CON0: Reg = Reg::at::<0x11800>();
const CON1: Reg = Reg::at::<0x11804>();
const EP0_COUNT: Reg = Reg::at::<0x11808>();
const EP0_ADDRESS: Reg = Reg::at::<0x11818>();
/// Endpoints 1 to 3: eight bytes apart.
const EP1_RX_ADDRESS: Reg = Reg::at::<0x11820>();
const EP4_RX_ADDRESS: Reg = Reg::at::<0x1183c>();
const IO_CON0: Reg = Reg::at::<0x51000>();
const CLOCK_CON1: Reg = Reg::at::<0x10010>();
// The MUSB's registers.
const FADDR: u32 = 0;
const POWER: u32 = 1;
const INT_TX1: u32 = 2;
const INT_USB: u32 = 6;
const INT_TX1_ENABLE: u32 = 7;
const INT_TX2_ENABLE: u32 = 8;
const INT_RX1_ENABLE: u32 = 9;
const INT_RX2_ENABLE: u32 = 10;
const INT_USB_ENABLE: u32 = 11;
const INDEX: u32 = 14;
const CSR0: u32 = 17;
const RX_MAX: u32 = 19;
const RX_CSR1: u32 = 20;
const RX_CSR2: u32 = 21;
const RX_COUNT1: u32 = 22;
const RX_COUNT2: u32 = 23;
const WAIT_LIMIT: u32 = 20000;
const PACKET: usize = 64;

/// The most frames in a packet: 44 or 45 at 44.1 kHz, and room for a host that catches up.
pub const MOST_FRAMES: usize = 49;
const MOST_BYTES: usize = MOST_FRAMES * 4;
const EP_OUT: u8 = 0x04;

/// pid.codes' test IDs, a number of its own: Windows remembers a device by its number.
static DEVICE_DESCRIPTOR: [u8; 18] =
    [18, 1, 0x10, 0x01, 0, 0, 0, PACKET as u8, 0x09, 0x12, 0x08, 0x00, 0x00, 0x01, 1, 2, 0, 1];
const CONFIG_LENGTH: usize = 100;
#[rustfmt::skip]
static CONFIG_DESCRIPTOR: [u8; CONFIG_LENGTH] = [
    9, 2, CONFIG_LENGTH as u8, 0, 2, 1, 0, 0x80, 50,
    9, 4, 0, 0, 0, 1, 1, 0, 0,                               // audio control
    9, 0x24, 1, 0x00, 0x01, 30, 0, 1, 1,                     // its header: one stream, interface 1
    12, 0x24, 2, 1, 0x01, 0x01, 0, 2, 0x03, 0x00, 0, 0,      // terminal 1: from USB, left and right
    9, 0x24, 3, 2, 0x01, 0x03, 0, 1, 0,                      // terminal 2: a speaker, from terminal 1
    9, 4, 1, 0, 0, 1, 2, 0, 0,                               // the stream, setting 0: off
    9, 4, 1, 1, 1, 1, 2, 0, 0,                               // setting 1: on
    7, 0x24, 1, 1, 1, 0x01, 0x00,                            // terminal 1, a delay of 1, PCM
    11, 0x24, 2, 1, 2, 2, 16, 1, 0x44, 0xac, 0x00,           // 2 channels, 16 bits, 44100 Hz
    9, 5, EP_OUT, 0x09, MOST_BYTES as u8, 0, 1, 0, 0,        // endpoint 4, out: isochronous, adaptive, every ms
    7, 0x25, 1, 0x00, 0, 0, 0,                               // no controls
];
static LANGUAGE_STRING: [u8; 4] = [4, 3, 0x09, 0x04];

/// A name as a string descriptor: UTF-16.
const fn string<const L: usize>(text: &[u8]) -> [u8; L] {
    assert!(L == 2 + 2 * text.len());
    let mut d = [0; L];
    d[0] = L as u8;
    d[1] = 3;
    let mut i = 0;
    while i < text.len() {
        d[2 + 2 * i] = text[i];
        i += 1;
    }
    d
}
const MAKER: &[u8] = b"m-apps";
const FM1_NAME: &[u8] = b"FM-1 Sampler";
const SMK37_NAME: &[u8] = b"SMK-37 Sampler";
static MAKER_STRING: [u8; 2 + 2 * MAKER.len()] = string(MAKER);
static FM1_STRING: [u8; 2 + 2 * FM1_NAME.len()] = string(FM1_NAME);
static SMK37_STRING: [u8; 2 + 2 * SMK37_NAME.len()] = string(SMK37_NAME);
static ZERO: [u8; 2] = [0; 2];
static ONE: [u8; 1] = [1];

/// What the controller's DMA writes whenever reception is armed: only pointers reach it, never a reference.
#[repr(C, align(4))]
struct Receive<const L: usize>(UnsafeCell<[u8; L]>);

// Safety: one core; the controller is the only other party.
unsafe impl<const L: usize> Sync for Receive<L> {}

impl<const L: usize> Receive<L> {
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

// The DMA writes past a full packet, so there's room after each.
static EP0: Receive<{ PACKET + 4 }> = Receive(UnsafeCell::new([0; PACKET + 4]));
static EP4: Receive<{ MOST_BYTES + 8 }> = Receive(UnsafeCell::new([0; MOST_BYTES + 8]));

pub struct UsbAudio {
    /// What's left of the answer being sent on endpoint 0.
    ep0_data: Option<&'static [u8]>,
    pending_address: u8,
    configuration: u8,
    address_pending: bool,
    ep0_sending: bool,
    zero_end: bool,
    running: bool,
    smk: bool,
    /// The stream's setting: 1 while the host has it open.
    setting: u8,
    pub packets: u32,
}

static USB: Global<UsbAudio> = Global::new(UsbAudio {
    ep0_data: None,
    pending_address: 0,
    configuration: 0,
    address_pending: false,
    ep0_sending: false,
    zero_end: false,
    running: false,
    smk: false,
    setting: 0,
    packets: 0,
});

/// # Safety
/// Called once: this is the only reference to it.
pub unsafe fn claim() -> &'static mut UsbAudio {
    unsafe { USB.get() }
}

fn memory_sync() {
    #[cfg(target_arch = "pi32v2")]
    unsafe {
        core::arch::asm!("ssync", options(nostack, preserves_flags))
    }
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

/// What a request on endpoint 0 is answered with.
#[derive(Debug, PartialEq)]
enum Answer {
    Done,
    Stall,
    Data(&'static [u8]),
}

impl UsbAudio {
    fn descriptor(&self, value: u32) -> Option<&'static [u8]> {
        match (value >> 8, value & 255) {
            (1, _) => Some(&DEVICE_DESCRIPTOR),
            (2, _) => Some(&CONFIG_DESCRIPTOR),
            (3, 0) => Some(&LANGUAGE_STRING),
            (3, 1) => Some(&MAKER_STRING),
            (3, 2) if self.smk => Some(&SMK37_STRING),
            (3, 2) => Some(&FM1_STRING),
            _ => None,
        }
    }

    /// Takes a request, and says what to answer. The endpoint's registers are the caller's.
    fn request(&mut self, s: &[u8; 8]) -> Answer {
        let value = u32::from(s[2]) | u32::from(s[3]) << 8;
        match (s[0], s[1]) {
            // set address
            (0x00, 5) => {
                self.pending_address = s[2] & 0x7f;
                self.address_pending = true;
                Answer::Done
            }
            (0x80, 6) => self.descriptor(value).map_or(Answer::Stall, Answer::Data),
            // set configuration
            (0x00, 9) if value <= 1 => {
                self.configuration = value as u8;
                self.setting = 0;
                Answer::Done
            }
            (0x80, 8) => Answer::Data(if self.configuration != 0 { &ONE } else { &ZERO[..1] }),
            (0x80..=0x82, 0) => Answer::Data(&ZERO),
            // set interface
            (0x01, 11) if self.configuration != 0 && (s[4] == 0 && value == 0 || s[4] == 1 && value <= 1) => {
                if s[4] == 1 {
                    self.setting = value as u8;
                }
                Answer::Done
            }
            (0x81, 10) => Answer::Data(if s[4] == 1 && self.setting == 1 { &ONE } else { &ZERO[..1] }),
            // clear or set a feature: an isochronous endpoint has no halt
            (0x02, 1 | 3) => Answer::Done,
            _ => Answer::Stall,
        }
    }

    fn ep0_chunk(&mut self) {
        let data = self.ep0_data.unwrap_or(&[]);
        let n = data.len().min(PACKET);
        let (now, rest) = data.split_at(n);
        for (i, &b) in now.iter().enumerate() {
            EP0.put(i, b);
        }
        sync_cpu();
        EP0_ADDRESS.write(EP0.address());
        EP0_COUNT.write(n as u32);
        self.ep0_data = Some(rest);
        let last = rest.is_empty() && !(n == PACKET && self.zero_end);
        if rest.is_empty() && n == PACKET {
            self.zero_end = false;
        }
        sie_write(INDEX, 0);
        sie_write(CSR0, if last { 0x0a } else { 0x02 });
        self.ep0_sending = !last;
    }

    fn ep0_service(&mut self) {
        if self.address_pending {
            sie_write(FADDR, u32::from(self.pending_address));
            self.address_pending = false;
        }
        sie_write(INDEX, 0);
        let csr = sie_read(CSR0);
        // we sent a stall
        if csr & 0x04 != 0 {
            sie_write(CSR0, 0);
            self.ep0_sending = false;
            return;
        }
        // the host abandoned the transfer
        if csr & 0x10 != 0 {
            sie_write(CSR0, 0x80);
            self.ep0_sending = false;
        }
        if self.ep0_sending {
            if csr & 0x02 == 0 {
                self.ep0_chunk();
            }
            return;
        }
        if csr & 0x01 == 0 {
            return;
        }
        memory_sync();
        let s: [u8; 8] = core::array::from_fn(|i| EP0.byte(i));
        let answer = self.request(&s);
        // A new configuration or setting starts the stream's endpoint afresh.
        if answer == Answer::Done && matches!((s[0], s[1]), (0x00, 9) | (0x01, 11)) {
            stream_reset();
        }
        sie_write(INDEX, 0);
        match answer {
            Answer::Data(data) => {
                let asked = usize::from(s[6]) | usize::from(s[7]) << 8;
                let size = data.len().min(asked);
                if asked == 0 {
                    sie_write(CSR0, 0x48);
                    return;
                }
                self.ep0_data = Some(&data[..size]);
                self.zero_end = size < asked && size % PACKET == 0;
                sie_write(CSR0, 0x40);
                self.ep0_chunk();
            }
            Answer::Done => sie_write(CSR0, 0x48),
            Answer::Stall => sie_write(CSR0, 0x60),
        }
    }

    /// The controller's work since the last call. `sound` gets each packet's frames as they came: left in the low 16
    /// bits, right in the high.
    pub fn poll(&mut self, sound: &mut impl FnMut(&[u32])) {
        if !self.running {
            return;
        }
        // a frame's start is pending: acknowledge it
        if CON0.read() & bit(13) != 0 {
            CON0.set(bit(12));
        }
        // The stream first: it's what's in a hurry.
        if self.setting == 1 {
            self.receive(sound);
        }
        let (bus, tx) = (sie_read(INT_USB), sie_read(INT_TX1));
        // bus reset
        if bus & 0x04 != 0 {
            sie_write(FADDR, 0);
            self.configuration = 0;
            self.setting = 0;
            self.ep0_sending = false;
            self.address_pending = false;
            EP0_ADDRESS.write(EP0.address());
            sie_write(INT_USB_ENABLE, 0x07);
            sie_write(INT_TX1_ENABLE, 0x01);
            sie_write(INT_RX1_ENABLE, 0);
        }
        if tx & 0x01 != 0 {
            self.ep0_service();
        }
    }

    fn receive(&mut self, sound: &mut impl FnMut(&[u32])) {
        sie_write(INDEX, 4);
        let csr = sie_read(RX_CSR1);
        if csr & 1 == 0 {
            return;
        }
        let csr = csr | sie_read(RX_CSR2) << 8;
        let frames = ((sie_read(RX_COUNT1) | sie_read(RX_COUNT2) << 8) as usize / 4).min(MOST_FRAMES);
        memory_sync();
        let mut words = [0u32; MOST_FRAMES];
        let from = EP4.0.get().cast::<u32>();
        for (i, w) in words[..frames].iter_mut().enumerate() {
            // Safety: inside EP4, which is aligned for it.
            *w = unsafe { from.add(i).read_volatile() };
        }
        let csr = csr & !0x164 | 0x10;
        sie_write(RX_CSR1, csr & 0xff);
        sie_write(RX_CSR2, csr >> 8);
        self.packets = self.packets.wrapping_add(1);
        sound(&words[..frames]);
    }

    /// Goes on the bus. Takes 25 ms, and uses hal_delay_us(), so before the tick that polls it.
    pub fn start(&mut self, smk: bool) {
        CON0.write(0);
        CON1.write(0);
        IO_CON0.write(0x0c);
        hal_delay_us(25000);
        self.smk = smk;
        // USB clock: PLL 48 MHz
        CLOCK_CON1.clear(3);
        EP0_ADDRESS.write(EP0.address());
        for n in 0..3 {
            EP1_RX_ADDRESS.add(8 * n).write(EP0.address());
        }
        EP4_RX_ADDRESS.write(EP4.address());
        IO_CON0.set(bit(10) | bit(9));
        IO_CON0.clear(bit(11));
        IO_CON0.set(bit(12));
        CON0.clear(0x4035);
        CON1.write(0);
        CON0.set(1);
        IO_CON0.clear(0xf0);
        // D+ pull-up: on the bus
        IO_CON0.set(0x40);
        CON0.set(0x3c);
        sie_write(POWER, 0x60);
        sie_write(INT_USB_ENABLE, 0x07);
        sie_write(INT_TX1_ENABLE, 0x01);
        sie_write(INT_TX2_ENABLE, 0);
        sie_write(INT_RX1_ENABLE, 0);
        sie_write(INT_RX2_ENABLE, 0);
        CON0.clear(0x1f << 19);
        self.running = true;
        self.configuration = 0;
        self.setting = 0;
    }

    /// Whether a host has set it up.
    pub fn configured(&self) -> bool {
        self.configuration != 0
    }

    /// Whether the host has the stream open. Some keep it open with nothing playing.
    pub fn streaming(&self) -> bool {
        self.setting == 1
    }

    pub fn stop(&mut self) {
        self.running = false;
        CON0.write(0);
        IO_CON0.write(0x0c);
    }
}

/// Endpoint 4 out: isochronous, with nothing waiting.
fn stream_reset() {
    EP4_RX_ADDRESS.write(EP4.address());
    sie_write(INDEX, 4);
    sie_write(RX_MAX, 0xff);
    sie_write(RX_CSR1, 0x90);
    sie_write(RX_CSR2, 0x40);
}

#[cfg(not(target_arch = "pi32v2"))]
pub mod check {
    //! For the tests on this computer: the descriptors, and the answers to a host's requests.
    extern crate std;
    use super::*;
    use self::std::vec::Vec;

    pub fn configuration() -> &'static [u8] {
        &CONFIG_DESCRIPTOR
    }

    /// The answer to each request in turn, from a new device: its data, empty for done, None for a stall. And whether
    /// the stream is open after it.
    pub fn requests(all: &[[u8; 8]]) -> Vec<(Option<Vec<u8>>, bool)> {
        let mut u = UsbAudio {
            ep0_data: None, pending_address: 0, configuration: 0, address_pending: false, ep0_sending: false,
            zero_end: false, running: true, smk: false, setting: 0, packets: 0,
        };
        all.iter()
            .map(|s| {
                let a = match u.request(s) {
                    Answer::Done => Some(Vec::new()),
                    Answer::Stall => None,
                    Answer::Data(d) => Some(d.to_vec()),
                };
                (a, u.streaming())
            })
            .collect()
    }
}
