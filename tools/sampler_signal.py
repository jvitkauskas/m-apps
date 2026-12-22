#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""sampler_signal.py OUT.wav SECONDS: sound whose frames are numbered, for the sampler's test build (SAMPLER_TEST=1,
apps/sampler/selftest.rs). It's loud noise to listen to: only for a unit whose speaker the test build keeps silent."""
import struct
import sys
import wave

with wave.open(sys.argv[1], 'wb') as w:
    w.setnchannels(2)
    w.setsampwidth(2)
    w.setframerate(44100)
    block = b''.join(struct.pack('<HH', n, n ^ 0x5555) for n in range(1 << 16))
    frames = int(float(sys.argv[2])*44100)
    w.writeframes((block*(frames//(1 << 16)+1))[:4*frames])
