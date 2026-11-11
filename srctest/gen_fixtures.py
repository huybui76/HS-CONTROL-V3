#!/usr/bin/env python3
"""Deterministic SRC fixtures. Written by an independent generator (numpy),
never by the Rust resampler, so the resampler is not verifying itself."""
import numpy as np, wave, struct, sys, os

def write_wav(path, sr, mono_f32):
    pcm = np.clip(np.round(mono_f32 * 32767.0), -32768, 32767).astype('<i2')
    with wave.open(path, 'wb') as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(sr)
        w.writeframes(pcm.tobytes())

def sine(sr, hz, secs, amp=0.5, phase=0.0):
    n = int(round(sr * secs))
    t = np.arange(n, dtype=np.float64) / sr
    # exact integer cycle count is not forced; duration is what matters
    return (amp * np.sin(2*np.pi*hz*t + phase)).astype(np.float32)

if __name__ == '__main__':
    os.makedirs('fixtures', exist_ok=True)
    # canonical acceptance fixture: 1000 Hz, 10 s, amp 0.5, 44.1 kHz, mono
    write_wav('fixtures/sine1000_44100_10s.wav', 44100, sine(44100, 1000.0, 10.0))
    write_wav('fixtures/sine1000_48000_10s.wav', 48000, sine(48000, 1000.0, 10.0))
    write_wav('fixtures/sine1000_96000_10s.wav', 96000, sine(96000, 1000.0, 10.0))
    # frequency sweep fixtures at their native rate
    for hz in (100, 440, 1000, 5000, 10000, 15000, 20000):
        write_wav(f'fixtures/sine{hz}_44100_10s.wav', 44100, sine(44100, float(hz), 10.0))
    print("wrote fixtures")
