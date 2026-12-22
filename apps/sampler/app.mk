# SPDX-License-Identifier: MIT
# The tick (engine.rs) runs on the exception stack.
sampler_EXCEPTION_STACK := 0x1000
sampler_LICENSES := LICENSES/OFL-1.1-Barlow.txt
APP_TESTS += tests/sampler_test.py
# SAMPLER_TEST=1 builds a silent sampler that works its own keys on a test signal (selftest.rs). Never on a card.
# What it's built with is remembered, so changing it builds the app again.
SAMPLER_TEST ?=
build/sampler-test.txt: FORCE
	@mkdir -p build
	@echo '$(SAMPLER_TEST)' | cmp -s - $@ || echo '$(SAMPLER_TEST)' > $@
sampler_CFG := $(if $(SAMPLER_TEST),--cfg sampler_test)
sampler_DEPS := build/sampler-test.txt
