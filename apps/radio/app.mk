# SPDX-License-Identifier: MPL-2.0
# Radio: stations over WiFi, by http and https. The WiFi is the WiFi app's, TCP is Card Share's, the decoder MP3
# Player's. HTTPS is BearSSL's (third_party/bearssl), which is C, behind c/tls.c.
radio_OPT := z
# The MP3 decoder keeps about 16 KiB on the stack. In all 24,084 bytes are used, by the disassembly and on an FM-1.
radio_STACK := 0x6800
# The tick (out.rs: the sound and the panel) runs on the exception stack.
radio_EXCEPTION_STACK := 0x1000
radio_LICENSES := third_party/bearssl/LICENSE.txt LICENSES/Apache-2.0.txt LICENSES/OFL-1.1-Barlow.txt
# RADIO_TEST=log builds a Radio that leaves how each station did in /RADIO.LOG. What it's built with is remembered, so
# changing it builds the app again.
RADIO_TEST ?=
build/radio-test.txt: FORCE
	@mkdir -p build
	@echo '$(RADIO_TEST)' | cmp -s - $@ || echo '$(RADIO_TEST)' > $@
radio_CFG := $(if $(filter log,$(RADIO_TEST)),--cfg radio_log)
radio_DEPS := build/radio-test.txt $(wildcard apps/wifi/*.rs apps/wifi/bsp/*.rs) apps/share/tcp.rs apps/mp3/minimp3.rs apps/files/text.rs

BEARSSL := third_party/bearssl
RADIO_C := apps/radio/c/tls.c $(shell find $(BEARSSL)/src -name '*.c' | LC_ALL=C sort)
RADIO_H := $(wildcard apps/radio/c/*.h $(BEARSSL)/inc/*.h $(BEARSSL)/src/*.h)
# No clock, no source of randomness and no other CPU's instructions; and multiplies of 16 bits by 16.
BEARSSL_FLAGS := -DBR_USE_UNIX_TIME=0 -DBR_USE_WIN32_TIME=0 -DBR_USE_URANDOM=0 -DBR_USE_GETENTROPY=0 \
	-DBR_USE_WIN32_RAND=0 -DBR_RDRAND=0 -DBR_AES_X86NI=0 -DBR_SSE2=0 -DBR_POWER8=0 -DBR_64=0 -DBR_INT128=0 \
	-DBR_UMUL128=0 -DBR_LOMUL=1 -I$(BEARSSL)/inc -I$(BEARSSL)/src
# One set of objects for all the boards: nothing in them knows which.
RADIO_O := $(patsubst %.c,build/radio-c/%.o,$(RADIO_C))
build/radio-c/%.o: %.c $(RADIO_H) apps/radio/app.mk build/rust/options
	@mkdir -p $(@D)
	$(CLANG) -target pi32v2 -mcpu=r3 $(or $(RADIO_C_OPT),-Oz) -ffreestanding -fno-builtin -ffunction-sections -fdata-sections \
		$(BEARSSL_FLAGS) -Iapps/radio/c -c $< -o $@
build/fm1/radio.elf build/smk37/radio.elf build/any/radio.elf: $(RADIO_O)

# What opens every record of a stream is built for speed.
build/radio-c/$(BEARSSL)/src/hash/ghash_ctmul32.o build/radio-c/$(BEARSSL)/src/symcipher/aes_small_ctr.o \
	build/radio-c/$(BEARSSL)/src/symcipher/aes_small_enc.o: RADIO_C_OPT := -O2

# The same C for this computer, for tests/radio_host.rs.
HOST_CC ?= cc
RADIO_HOST_O := $(patsubst %.c,build/host/radio-c/%.o,$(RADIO_C))
build/host/radio-c/%.o: %.c $(RADIO_H) apps/radio/app.mk
	@mkdir -p $(@D)
	$(HOST_CC) -O2 $(BEARSSL_FLAGS) -c $< -o $@
build/host/radio_host: tests/radio_host.rs build/host/libkit.rlib $(wildcard apps/radio/*.rs) apps/mp3/minimp3.rs apps/share/tcp.rs apps/files/text.rs $(RADIO_HOST_O)
	$(HOST_RUSTC) $(HOST_FLAGS) --extern kit=build/host/libkit.rlib -L build/host $(addprefix -C link-arg=,$(RADIO_HOST_O)) $< -o $@
APP_TESTS += tests/radio_test.py
