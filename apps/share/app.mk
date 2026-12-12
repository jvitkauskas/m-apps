# SPDX-License-Identifier: MPL-2.0
# Card Share: the card as a network drive over WiFi (SMB2). FatFs (c/fatfs, ChaN's) and the card's files by path
# (c/share_fs.c) are C, built with the toolchain's clang and linked in beside the Rust. Its hot paths (TCP's checksum
# and receive, the radio's receive loop) are optimize(speed); the rest is built small.
share_OPT := $(RUST_OPT)
# smb.rs keeps a few paths (256 B) and a challenge on the stack, FatFs its own work.
share_STACK := 0x8000
SHARE_CFLAGS := -target pi32v2 -mcpu=r3 -Os -ffreestanding -fno-builtin -ffunction-sections -fdata-sections -Iapps/share/c/fatfs
define SHARE_C_template
build/$(1)/share/c-$(2).o: apps/share/c/$(3) $$(wildcard apps/share/c/*.h apps/share/c/fatfs/*.h) apps/share/app.mk
	@mkdir -p $$(@D)
	$$(CLANG) $(SHARE_CFLAGS) -c $$< -o $$@
build/$(1)/share.elf: build/$(1)/share/c-$(2).o
endef
$(foreach b,fm1 smk37 any,$(eval $(call SHARE_C_template,$(b),ff,fatfs/ff.c)))
$(foreach b,fm1 smk37 any,$(eval $(call SHARE_C_template,$(b),ffunicode,fatfs/ffunicode.c)))
$(foreach b,fm1 smk37 any,$(eval $(call SHARE_C_template,$(b),share_fs,share_fs.c)))
# tests/share_card_host: cardfs.rs over the same C on this computer, on an image file (c/disk_file.c), built by the
# computer's C compiler.
HOST_CC ?= cc
SHARE_HOST_C := apps/share/c/fatfs/ff.c apps/share/c/fatfs/ffunicode.c apps/share/c/share_fs.c apps/share/c/disk_file.c
SHARE_HOST_O := $(patsubst apps/share/c/%.c,build/host/share/%.o,$(SHARE_HOST_C))
build/host/share/%.o: apps/share/c/%.c $(wildcard apps/share/c/*.h apps/share/c/fatfs/*.h) apps/share/app.mk
	@mkdir -p $(@D)
	$(HOST_CC) -O1 -DPLAT_HOST -Iapps/share/c/fatfs -c $< -o $@
build/host/share_card_host: tests/share_card_host.rs build/host/libkit.rlib $(SHARE_HOST_O) $(wildcard apps/share/*.rs) Makefile
	$(HOST_RUSTC) $(HOST_FLAGS) --extern kit=build/host/libkit.rlib -L build/host $< -o $@ $(foreach o,$(SHARE_HOST_O),-C link-arg=$(o))
APP_TESTS += tests/share_look_test.py tests/share_smb_test.py tests/share_tcp_test.py tests/share_mdns_test.py tests/share_card_test.py
