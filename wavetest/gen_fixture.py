#!/usr/bin/env python3
"""Deterministic waveform QA fixture, exactly as specified:
   0-5s   silence
   5-10s  440 Hz, low amplitude  (0.10)
   10-15s 440 Hz, high amplitude (0.50)
   15-20s silence
   20-25s 1000 Hz, high amplitude (0.50)
   25-30s silence
"""
import numpy as np, wave
SR = 44100
AMP_LO, AMP_HI = 0.10, 0.50
segments = [
    (0,  5,  None, 0.0),
    (5,  10, 440.0, AMP_LO),
    (10, 15, 440.0, AMP_HI),
    (15, 20, None, 0.0),
    (20, 25, 1000.0, AMP_HI),
    (25, 30, None, 0.0),
]
n_total = SR * 30
x = np.zeros(n_total, dtype=np.float64)
for a, b, hz, amp in segments:
    if hz is None: continue
    i0, i1 = int(a*SR), int(b*SR)
    t = np.arange(i1-i0)/SR
    x[i0:i1] = amp*np.sin(2*np.pi*hz*t)
pcm = np.clip(np.round(x*32767), -32768, 32767).astype('<i2')
with wave.open('fixture-30s.wav','wb') as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(SR); w.writeframes(pcm.tobytes())
print(f"wrote fixture-30s.wav: {n_total} frames @ {SR} Hz, {n_total/SR:.1f}s")
print("segments: " + ", ".join(f"{a}-{b}s {'silent' if hz is None else f'{hz}Hz@{amp}'}" for a,b,hz,amp in segments))
