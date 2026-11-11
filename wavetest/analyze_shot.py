#!/usr/bin/env python3
"""Numerical waveform verification from a screenshot. No eyeballing."""
import numpy as np
from PIL import Image
import sys, json

path = sys.argv[1] if len(sys.argv)>1 else 'shots/full.png'
im = Image.open(path).convert('RGB')
a = np.asarray(im).astype(np.int16)
H, W, _ = a.shape
print(f"image {W}x{H}")

# The canvas background is #0d1117 and the waveform stroke is rgba(140,220,255,.85).
# Identify "waveform-ish" pixels: strongly blue-dominant and bright enough.
r,g,b = a[:,:,0], a[:,:,1], a[:,:,2]
blue_wave = (b > 150) & (b > r + 40) & (g > 120)
# The clip body is rgba(70,240,176,.14) over the dark bg -> greenish tint
clip_body = (g > r + 15) & (g > 60) & (~blue_wave)
print(f"blue wave pixels: {int(blue_wave.sum())}")
print(f"clip body pixels: {int(clip_body.sum())}")

# Find the timeline area: rows containing clip_body (the A1 lane)
rows = np.where(clip_body.sum(axis=1) > 50)[0]
if len(rows)==0:
    print("RESULT: no clip body found — cannot verify"); sys.exit(3)
lane_top, lane_bot = int(rows.min()), int(rows.max())
print(f"clip lane rows: {lane_top}..{lane_bot} (height {lane_bot-lane_top+1})")

# Columns covered by the clip body
cols = np.where(clip_body[lane_top:lane_bot+1].sum(axis=0) > 2)[0]
clip_x0, clip_x1 = int(cols.min()), int(cols.max())
print(f"clip columns: {clip_x0}..{clip_x1} (width {clip_x1-clip_x0+1})")

# Within the lane, per column, the waveform's vertical extent
sub_blue = blue_wave[lane_top:lane_bot+1, :]
widths = np.zeros(W)
tops = np.full(W, np.nan); bots = np.full(W, np.nan)
for x in range(clip_x0, clip_x1+1):
    ys = np.where(sub_blue[:, x])[0]
    if len(ys):
        tops[x] = ys.min(); bots[x] = ys.max(); widths[x] = ys.max()-ys.min()+1

json.dump({
  'image': [W,H], 'lane': [lane_top,lane_bot], 'clip': [clip_x0,clip_x1],
  'widths': [None if not np.isfinite(v) else float(v) for v in widths],
}, open('shots/analysis.json','w'))
print(f"columns with waveform: {int(np.isfinite(tops).sum())} of {clip_x1-clip_x0+1}")
