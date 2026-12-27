# SPDX-License-Identifier: MIT
# What fills the sound's ring is optimised for speed, with optimize(speed), as in the MP3 player; the rest is built small.
files_OPT := z
# The MP3 decoder keeps about 16 KiB on the stack.
files_STACK := 0x8000
# The tick that keeps the buttons lit (kit/panel.rs) runs on the exception stack.
files_EXCEPTION_STACK := 0x800
files_LICENSES := LICENSES/OFL-1.1-Barlow.txt
APP_TESTS += tests/filesapp_test.py
