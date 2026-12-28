/* SPDX-License-Identifier: MIT */
/* An app's slot: m-bootloader's docs/SPEC.md §11.8, without its top 0xd80 bytes, which hold the log (kit/log.h). */
ENTRY(app_entry)
MEMORY {
    slot (rwx) : ORIGIN = APP_ORIGIN, LENGTH = APP_LENGTH
    /* Below the slots, for buffers an app keeps out of its own (.dma). Not loaded. An app that returns has from
     * 0x01C16800 (SPEC §11.8); the card's stage 2 has from 0x01C0A800 (§11.5). */
    low (rw) : ORIGIN = APP_LOW, LENGTH = 0x01C20000 - APP_LOW
}
SECTIONS {
    .text ORIGIN(slot) : {
        KEEP(*(.entry))
        *(.text .text.*) *(.ram_text .ram_text.*) *(.rodata .rodata.*)
        *(.data .data.*)
        . = ALIGN(4);
    } > slot
    __payload_end = .;
    .bss (NOLOAD) : {
        __bss_start = .;
        *(.bss .bss.*) *(COMMON) *(.noinit .noinit.*)
        . = ALIGN(8); __bss_end = .;
    } > slot
    .stacks (NOLOAD) : {
#ifndef APP_EXCEPTION_LOW
        __exception_stack_bottom = .; . += APP_EXCEPTION_STACK; __exception_stack_top = .;
#endif
        __main_stack_bottom = .; . += APP_STACK; __main_stack_top = .;
    } > slot
    __ram_end = .;
    .dma (NOLOAD) : {
#ifdef APP_EXCEPTION_LOW
        /* An app's that starts others: nothing is on this stack while one runs, so it can be where they write. */
        . = ALIGN(8);
        __exception_stack_bottom = .; . += APP_EXCEPTION_STACK; __exception_stack_top = .;
#endif
        *(.dma .dma.*)
    } > low
    /DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) *(.llvm_addrsig) }
    ASSERT(__payload_end - ORIGIN(slot) + 8 <= LENGTH(slot), "the file, with its trailer, doesn't fit the slot")
}
