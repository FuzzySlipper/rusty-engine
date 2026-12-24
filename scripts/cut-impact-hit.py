#!/usr/bin/env python3
"""Cuts one hit out of a recording for the impact sounds (rust/crates/svc-impact/recordings).

usage: cut-impact-hit.py RECORDING START_SECONDS LENGTH_SECONDS OUT.wav

Writes 48 kHz, one channel, 16 bits, from the hit's own start and faded at its end, and
prints the line for src/recordings.rs. Needs ffmpeg and numpy.
"""
import pathlib
import subprocess
import sys
import wave

import numpy as np

RATE = 48000

if len(sys.argv) != 5:
    sys.exit(__doc__)
recording, start, length, out = sys.argv[1], float(sys.argv[2]), float(sys.argv[3]), pathlib.Path(sys.argv[4])
read = subprocess.run(
    ["ffmpeg", "-v", "error", "-ss", str(start), "-i", recording, "-t", str(length + 0.1),
     "-af", "highpass=f=45", "-ac", "1", "-ar", str(RATE), "-f", "f32le", "-"],
    capture_output=True, check=True)
hit = np.frombuffer(read.stdout, np.float32).astype(float)
# From a millisecond before it is a quarter as loud as it gets.
hit = hit[max(0, int(np.argmax(np.abs(hit) > 0.25 * np.abs(hit).max())) - RATE // 1000):][:int(length * RATE)]
hit[:24] *= np.linspace(0, 1, 24)
hit *= np.minimum(1, np.linspace(4, 0, len(hit))) ** 1.5
power = np.cumsum(np.abs(np.fft.rfft(hit[:RATE // 4])) ** 2)
hertz = np.fft.rfftfreq(len(hit[:RATE // 4]), 1 / RATE)[np.searchsorted(power, power[-1] / 2)]
out.parent.mkdir(parents=True, exist_ok=True)
with wave.open(str(out), "wb") as file:
    file.setnchannels(1)
    file.setsampwidth(2)
    file.setframerate(RATE)
    file.writeframes((hit / np.abs(hit).max() * 32000).astype("<i2").tobytes())
print(f'        {hertz:.0f}.0 "{out.stem}"')
