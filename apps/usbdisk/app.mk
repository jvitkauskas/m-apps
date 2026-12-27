# SPDX-License-Identifier: MIT
# The tick that keeps the buttons lit (kit/panel.rs) runs on the exception stack.
usbdisk_EXCEPTION_STACK := 0x800
APP_TESTS += tests/usbdisk_look_test.py
