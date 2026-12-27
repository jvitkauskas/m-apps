# SPDX-License-Identifier: MIT
# The tick that keeps the buttons lit (kit/panel.rs) runs on the exception stack.
slots_EXCEPTION_STACK := 0x800
APP_TESTS += tests/slots_test.py tests/slots_screens_test.py
