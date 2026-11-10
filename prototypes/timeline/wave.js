// Prototype B (render half) — waveform drawn from a prebuilt pyramid.
// 200 simultaneous audio clips at 4 zoom levels; measures per-frame cost.
const wcv = document.getElementById('cv');
const wctx = wcv.getContext('2d', { alpha: false });
const P2 = { clips: [], pxPerFrame: 2, scrollFrames: 0, rowH: 26, headerW: 120, playhead: 0 };

function makeWaveClips(n, binsPerClip) {
  const rnd = mulberry32(999);
  const out = [];
  for (let i = 0; i < n; i++) {
    const bins = new Float32Array(binsPerClip * 2);
    for (let b = 0; b < binsPerClip; b++) {
      const env = Math.sin((b / binsPerClip) * Math.PI);
      bins[b * 2] = -env * (0.3 + rnd() * 0.7);
      bins[b * 2 + 1] = env * (0.3 + rnd() * 0.7);
    }
    out.push({ id: i, start: i * 40, len: 300 + Math.floor(rnd() * 900), track: 1 + (i % 3), bins, binsCount: binsPerClip });
  }
  return out;
}
window.__wave = {
  init(nClips, bins = 4096) {
    P2.clips = makeWaveClips(nClips, bins);
    return P2.clips.length;
  },
  setZoom(px) { P2.pxPerFrame = px; },
  scrollTo(f) { P2.scrollFrames = f; },
  drawOnce() { drawWave(); },
  redraw(n = 30) {
    const t0 = performance.now();
    for (let i = 0; i < n; i++) { P2.scrollFrames += 1; drawWave(); }
    return { avgMs: (performance.now() - t0) / n };
  },
  async raf(seconds = 2) {
    return new Promise(res => {
      const times = []; let last = performance.now(); const t0 = last;
      const tick = () => {
        const now = performance.now(); times.push(now - last); last = now;
        P2.scrollFrames += 3; drawWave();
        if (now - t0 < seconds * 1000) requestAnimationFrame(tick);
        else { times.sort((a, b) => a - b); const n = times.length;
          res({ fps: 1000 / ((now - t0) / n), p95: times[Math.floor(n * .95)], p99: times[Math.floor(n * .99)], max: times[n - 1] }); }
      };
      requestAnimationFrame(tick);
    });
  }
};

function drawWave() {
  const W = P2.w || (P2.w = wcv.getBoundingClientRect().width);
  const Rh = P2.h || (P2.h = wcv.getBoundingClientRect().height);
  wctx.fillStyle = '#0d1117'; wctx.fillRect(0, 0, W, Rh);
  const f0 = P2.scrollFrames, f1 = f0 + (W - P2.headerW) / P2.pxPerFrame;
  let drawn = 0;
  for (const c of P2.clips) {
    if (c.start > f1) break;
    const y = c.track * P2.rowH;
    if (y > Rh) continue;
    const x0 = P2.headerW + (c.start - f0) * P2.pxPerFrame;
    const w = c.len * P2.pxPerFrame;
    if (x0 + w < P2.headerW || x0 > W) continue;
    // per-pixel column from pyramid bins (nearest-bin sampling, exactly what a real UI does)
    const px = Math.max(1, Math.min(w, W - x0));
    wctx.strokeStyle = 'rgba(120,200,255,.85)';
    wctx.beginPath();
    const half = (P2.rowH - 8) / 2, cy = y + P2.rowH / 2;
    for (let i = 0; i < px; i++) {
      const b = Math.floor((i / px) * c.binsCount) * 2;
      const lo = c.bins[b], hi = c.bins[b + 1];
      const x = x0 + i;
      wctx.moveTo(x + .5, cy - hi * half);
      wctx.lineTo(x + .5, cy - lo * half);
    }
    wctx.stroke();
    drawn++;
  }
  // playhead + headers
  wctx.fillStyle = '#161b22'; wctx.fillRect(0, 0, P2.headerW, Rh);
  const pxh = P2.headerW + (P2.playhead - f0) * P2.pxPerFrame;
  if (pxh > P2.headerW && pxh < W) { wctx.strokeStyle = '#f85149'; wctx.beginPath(); wctx.moveTo(pxh + .5, 0); wctx.lineTo(pxh + .5, Rh); wctx.stroke(); }
  P2.drawn = drawn;
  return drawn;
}
drawWave();
