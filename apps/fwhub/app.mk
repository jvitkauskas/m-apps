# SPDX-License-Identifier: MIT
# FM-1 only: a returning RAM app. C and Rust use the same LLVM toolchain.
FWHUB_DEPS := build/fwhub-deps/pi32v2
fwhub_STACK := 0xa000
fwhub_CFG := --extern smoltcp=$(FWHUB_DEPS)/libsmoltcp.rlib -L dependency=$(FWHUB_DEPS)
fwhub_DEPS := $(FWHUB_DEPS)/stamp $(wildcard apps/wifi/*.rs apps/wifi/bsp/*.rs)
$(FWHUB_DEPS)/stamp: apps/fwhub/deps/Cargo.toml apps/fwhub/deps/Cargo.lock tools/fwhub_deps.sh build/rust/sysroot.stamp
	tools/fwhub_deps.sh pi32v2 $(FWHUB_DEPS) $(abspath $(RUSTC)) build/rust/sysroot $(abspath $(AR))
	touch $@
build/fm1/fwhub.elf: $(FWHUB_DEPS)/deps.o build/fwhub-tls.a build/fm1/fwhub/tls.o
$(FWHUB_DEPS)/deps.o: $(FWHUB_DEPS)/stamp
BEARSSL := third_party/bearssl-0.6
FWHUB_CFLAGS := -target pi32v2 -mcpu=r3 -Os -ffreestanding -fno-builtin -ffunction-sections -fdata-sections -DBR_USE_UNIX_TIME=0 -DBR_USE_WIN32_TIME=0 -DBR_RDRAND=0 -DBR_USE_URANDOM=0 -DBR_LOMUL=1 -I$(BEARSSL)/inc -I$(BEARSSL)/src -Iapps/fwhub/c
build/fwhub-tls.a: $(wildcard $(BEARSSL)/src/*/*.c $(BEARSSL)/src/*/*/*.c) tools/fwhub_tls_build.py apps/fwhub/app.mk $(wildcard $(BEARSSL)/inc/*.h $(BEARSSL)/src/*.h) apps/fwhub/c/string.h build/rust/options
	python3 tools/fwhub_tls_build.py --cc $(CLANG) --ar $(AR) --out build/fwhub-tls $(FWHUB_CFLAGS)
build/fm1/fwhub/%.o: apps/fwhub/c/%.c apps/fwhub/c/roots.h apps/fwhub/app.mk
	@mkdir -p $(@D)
	$(CLANG) $(FWHUB_CFLAGS) -c $< -o $@
# An archive must follow referring objects. The APP template filters only .o prerequisites.
build/fm1/fwhub/tls-archive.o: build/fwhub-tls.a
	@mkdir -p $(@D)
	cp $< $@
build/fm1/fwhub.elf: build/fm1/fwhub/tls-archive.o
FWHUB_HOST_DEPS := build/fwhub-deps/host
$(FWHUB_HOST_DEPS)/stamp: apps/fwhub/deps/Cargo.toml apps/fwhub/deps/Cargo.lock tools/fwhub_deps.sh
	tools/fwhub_deps.sh host $(FWHUB_HOST_DEPS)
	touch $@
build/host/fwhub_host: tests/fwhub_host.rs $(wildcard apps/fwhub/*.rs) apps/slots/slotfile.rs build/host/libkit.rlib $(FWHUB_HOST_DEPS)/stamp
	$(HOST_RUSTC) $(HOST_FLAGS) --extern kit=build/host/libkit.rlib -L build/host --extern smoltcp=$(FWHUB_HOST_DEPS)/libsmoltcp.rlib -L dependency=$(FWHUB_HOST_DEPS) $< -o $@
APP_TESTS += tests/fwhub_test.py tests/fwhub_ui_test.py tests/mimport_test.py
fwhub_LICENSES := LICENSE LICENSES/Apache-2.0.txt LICENSES/MPL-2.0.txt third_party/bearssl-0.6/LICENSE.txt $(sort $(wildcard apps/fwhub/deps/vendor/*/LICENSE*))
.PHONY: fwhub
fwhub: build/fm1/fwhub.app
	python3 tools/fwhub_check.py --nm $(TOOLCHAIN)/bin/llvm-nm --readelf $(TOOLCHAIN)/bin/llvm-readelf build/fm1/fwhub.elf

all: fwhub

# Validate the FM-1 component even when only the mixed-board starter is requested.
starter: fwhub
