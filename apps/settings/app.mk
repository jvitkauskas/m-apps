# SPDX-License-Identifier: MIT
# The tick that keeps the buttons lit (kit/panel.rs) runs on the exception stack.
settings_EXCEPTION_STACK := 0x800
settings_LICENSES := LICENSES/OFL-1.1-Barlow.txt
APP_TESTS += tests/settings_test.py
