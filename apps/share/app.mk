# SPDX-License-Identifier: MPL-2.0
# Card Share: the card as a network drive over WiFi (SMB2). Its hot paths (TCP's checksum and receive, the radio's
# receive loop) are optimize(speed); the rest is built small.
share_OPT := $(RUST_OPT)
# smb.rs keeps a few paths (256 B) and a challenge on the stack.
share_STACK := 0x8000
# SHARE_TEST=leave builds a Share that leaves, as HOME does, when a computer makes a file named LEAVE at the share's
# top, so a test can end it with no one at the keys. Never on a card: anyone on the network could end it. What it's
# built with is remembered, so changing it builds the app again.
SHARE_TEST ?=
build/share-test.txt: FORCE
	@mkdir -p build
	@echo '$(SHARE_TEST)' | cmp -s - $@ || echo '$(SHARE_TEST)' > $@
# net_state_low: the network's state goes outside the slot, which is nearly full (apps/wifi/net.rs).
share_CFG := --cfg net_state_low $(if $(filter leave,$(SHARE_TEST)),--cfg share_leave)
share_DEPS := build/share-test.txt
# The tick that keeps the buttons lit (kit/panel.rs) runs on the exception stack.
share_EXCEPTION_STACK := 0x800
APP_TESTS += tests/share_look_test.py tests/share_smb_test.py tests/share_tcp_test.py tests/share_mdns_test.py tests/share_card_test.py
