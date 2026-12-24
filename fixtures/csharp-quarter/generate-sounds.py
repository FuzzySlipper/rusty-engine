#!/usr/bin/env python3
"""Computes the quarter's own sounds into content/: a bang, a fire that burns on and rain. Needs numpy."""
import os, wave
import numpy as np

RATE = 22_050
chance = np.random.default_rng(12502)


def band(seconds, low, high):
    """Noise between two pitches, that can go round and round."""
    n = int(RATE * seconds)
    spectrum = np.fft.rfft(chance.standard_normal(n))
    pitch = np.fft.rfftfreq(n, 1 / RATE)
    spectrum *= 1 / (1 + (low / np.maximum(pitch, 1)) ** 4) / (1 + (pitch / high) ** 4)
    noise = np.fft.irfft(spectrum, n)
    return noise / np.abs(noise).max()


def save(name, sound, loud):
    sound = np.tanh(sound / np.abs(sound).max() * 1.4)
    with wave.open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'content', name + '.wav'), 'wb') as file:
        file.setnchannels(1), file.setsampwidth(2), file.setframerate(RATE)
        file.writeframes((sound / np.abs(sound).max() * loud * 32_767).astype('<i2').tobytes())


def bang():
    t = np.arange(int(RATE * 2.8)) / RATE
    crack = band(2.8, 400, 6_000) * np.exp(-t * 18)
    boom = np.sin(2 * np.pi * np.cumsum(28 + 70 * np.exp(-t * 9)) / RATE) * np.exp(-t * 3.2)
    rumble = band(2.8, 25, 220) * np.exp(-t * 1.7)
    return crack * 0.8 + boom + rumble * 0.9


def fire():
    seconds = 5
    sound = band(seconds, 40, 320) * 0.35 + band(seconds, 700, 4_000) * 0.05
    for _ in range(150):
        # A crackle: a click with a short tail.
        at, long = int(chance.integers(0, RATE * seconds)), int(RATE * chance.uniform(0.002, 0.012))
        click = chance.standard_normal(long) * np.exp(-np.linspace(0, 6, long)) * chance.uniform(0.1, 0.9) ** 2
        np.add.at(sound, (at + np.arange(long)) % len(sound), click)
    return sound


save('bang', bang(), 0.95)
save('fire', fire(), 0.8)
save('rain', band(4, 1_200, 7_000) + band(4, 150, 600) * 0.3, 0.5)
