// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Leo Kuroshita (@kurogedelic), Hügelton Instruments
// Copyright (C) 2026 Charles Vestal
//! A function called at a steady rate by TIMER5's interrupt, for what can't wait for a card write or a drawing: USB
//! audio has a packet every millisecond, and a card can be busy for a hundred. The timer's and the interrupt
//! controller's registers are felucca-bsp's (chip/fm1_timer.h, chip/fm1_irq.h; MPL-2.0).
//!
//! stop() puts the interrupts back as start() found them, so that an app can return to the card's launcher after it.
//! The function runs on the exception stack, so the app's app.mk gives that room: `<name>_EXCEPTION_STACK := 0x1000`.
//! It must not use what the rest of the app does: hal_delay_us()'s timer, the card, the screen.
use crate::Global;
use crate::hw::{Reg, sync_cpu};

const CON: Reg = Reg::at::<0x10900>();
const COUNT: Reg = Reg::at::<0x10904>();
const PERIOD: Reg = Reg::at::<0x10908>();
/// The crystal over 4.
const CLOCK_HZ: u32 = 6_000_000;
const PENDING: u32 = 0x4000;
const RUN: u32 = 0x4019;
#[cfg(target_arch = "pi32v2")]
const IRQ: usize = 63;
#[cfg(target_arch = "pi32v2")]
const VECTORS: usize = 0x01c7_fe00;
#[cfg(target_arch = "pi32v2")]
const ICFG: usize = 0x01ee_f100;
#[cfg(target_arch = "pi32v2")]
const ICFG_WORDS: usize = 32;
/// The CPU exception's bits in the first word: the guard's (kit/app.rs), which stay.
#[cfg(target_arch = "pi32v2")]
const EXCEPTION: u32 = 0xf0;
#[cfg(target_arch = "pi32v2")]
const PRIORITY: u32 = 4;

static HANDLER: Global<Option<fn()>> = Global::new(None);
static ON: Global<bool> = Global::new(false);
/// What start() changed, for stop(): the interrupt controller's words, the vector and the CPU's icfg.
#[cfg(target_arch = "pi32v2")]
static FOUND: Global<[u32; ICFG_WORDS + 2]> = Global::new([0; ICFG_WORDS + 2]);

#[cfg(target_arch = "pi32v2")]
unsafe extern "C" {
    fn app_tick_entry();
}

#[cfg(target_arch = "pi32v2")]
fn word(a: usize) -> *mut u32 {
    core::ptr::with_exposed_provenance_mut(a)
}

/// Called by kit/start.S.
#[unsafe(no_mangle)]
extern "C" fn app_tick() {
    CON.set(PENDING);
    if let Some(f) = HANDLER.read() {
        f();
    }
}

/// Calls `f` `hz` times a second from now on.
pub fn start(hz: u32, f: fn()) {
    HANDLER.set(Some(f));
    CON.write(PENDING);
    COUNT.write(0);
    PERIOD.write(CLOCK_HZ / hz);
    #[cfg(target_arch = "pi32v2")]
    {
        let mut found = [0; ICFG_WORDS + 2];
        // Safety: the vector table and the interrupt controller. Nothing the ROM or a bootloader left on may come in
        // once interrupts are: their code is gone.
        unsafe {
            for n in 0..ICFG_WORDS {
                let p = word(ICFG + 4 * n);
                found[n] = p.read_volatile();
                p.write_volatile(if n == 0 { p.read_volatile() & EXCEPTION } else { 0 });
            }
            found[ICFG_WORDS] = word(VECTORS + 4 * IRQ).read_volatile();
            core::arch::asm!("{0} = icfg", out(reg) found[ICFG_WORDS + 1]);
            word(VECTORS + 4 * IRQ).write_volatile(app_tick_entry as *const () as usize as u32);
            word(ICFG + 4 * (IRQ / 8)).write_volatile((PRIORITY << 1 | 1) << (IRQ % 8 * 4));
        }
        FOUND.set(found);
    }
    CON.write(RUN);
    ON.set(true);
    sync_cpu();
    #[cfg(target_arch = "pi32v2")]
    // Safety: the one interrupt there is has its vector.
    unsafe {
        let mut on: u32;
        core::arch::asm!("{0} = icfg", out(reg) on);
        on |= 0x100;
        core::arch::asm!("icfg = {0}", "csync", "sti", in(reg) on);
    }
}

/// Does something short that the tick mustn't come in the middle of, such as taking what it counted: the CPU has no
/// instruction to swap a word.
pub fn alone<T>(f: impl FnOnce() -> T) -> T {
    crate::hw::irq_off();
    let r = f();
    #[cfg(target_arch = "pi32v2")]
    if ON.read() {
        // Safety: as start() left it.
        unsafe { core::arch::asm!("csync", "sti") }
    }
    r
}

/// No more ticks, and the interrupts off and as they were.
pub fn stop() {
    let was_on = ON.read();
    ON.set(false);
    crate::hw::irq_off();
    CON.write(PENDING);
    sync_cpu();
    #[cfg(target_arch = "pi32v2")]
    if was_on {
        let found = FOUND.read();
        // Safety: what start() read there, and interrupts are off.
        unsafe {
            for (n, &v) in found[..ICFG_WORDS].iter().enumerate() {
                word(ICFG + 4 * n).write_volatile(v);
            }
            word(VECTORS + 4 * IRQ).write_volatile(found[ICFG_WORDS]);
            core::arch::asm!("icfg = {0}", "csync", in(reg) found[ICFG_WORDS + 1]);
        }
        sync_cpu();
    }
    #[cfg(not(target_arch = "pi32v2"))]
    let _ = was_on;
}
