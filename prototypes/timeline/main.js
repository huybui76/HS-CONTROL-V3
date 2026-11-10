// Prototype A — canvas timeline. Measures the render cost that decides whether a
// web UI can hold 60/120 fps at 100..10000 cues.
const cv = document.getElementById('cv');
const ctx = cv.getContext('2d', { alpha: false });
const H = id => document.getElementById(id);

const P = {
  cues: [], n: Number(new URLSearchParams(location.search).get('cues') || 1000),
  pxPerFrame: 4, scrollFrames: 0, scrollY: 0,
  rowH: 26, tracks: 4, headerW: 120,
  selected: new Set(), drag: null, box: null,
  fps: 30, playhead: 0,
  lastDraw: 0, drawCount: 0, fpsWindow: [], pendingZoom: 0,
};

function makeCues(n) {
  const rnd = mulberry32(12345);
  const arr = [];
  for (let i = 0; i < n; i++) {
    const start = Math.floor(rnd() * 90000);
    arr.push({ id: i, start, len: 6 + Math.floor(rnd() * 120), track: i % P.tracks,
               color: `hsl(${Math.floor(rnd()*360)} 70% 55%)` });
  }
  arr.sort((a,b) => a.start - b.start);
  return arr;
}
function mulberry32(a){return function(){a|=0;a=a+0x6D2B79F5|0;let t=Math.imul(a^a>>>15,1|a);t=t+Math.imul(t^t>>>7,61|t)^t;return((t^t>>>14)>>>0)/4294967296}}

P.cues = makeCues(P.n);
H('h_cues').textContent = P.cues.length;

function resize() {
  const r = cv.getBoundingClientRect();
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  cv.width = Math.max(1, Math.floor(r.width * dpr));
  cv.height = Math.max(1, Math.floor(r.height * dpr));
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  P.w = r.width; P.h = r.height;
  draw();
}
window.addEventListener('resize', resize);

const xOf = f => P.headerW + (f - P.scrollFrames) * P.pxPerFrame;
const fOf = x => (x - P.headerW) / P.pxPerFrame + P.scrollFrames;
const yOf = t => t * P.rowH - P.scrollY;

function draw() {
  const t0 = performance.now();
  const W = P.w, Rh = P.h;
  ctx.fillStyle = '#0d1117'; ctx.fillRect(0, 0, W, Rh);

  // ---- visible frame window: cull to viewport (only touch what is on screen)
  const f0 = P.scrollFrames, f1 = P.scrollFrames + (W - P.headerW) / P.pxPerFrame;

  // ruler
  const rulerH = 22;
  ctx.fillStyle = '#161b22'; ctx.fillRect(0, 0, W, rulerH);
  const step = niceStep(P.pxPerFrame);
  ctx.strokeStyle = '#30363d'; ctx.fillStyle = '#8b949e'; ctx.font = '10px ui-monospace';
  ctx.beginPath();
  let f = Math.floor(f0 / step) * step;
  let labels = 0;
  for (; f < f1; f += step) {
    const x = Math.round(xOf(f)) + .5;
    ctx.moveTo(x, 0); ctx.lineTo(x, rulerH);
    if (labels++ < 200) ctx.fillText(String(Math.round(f)), x + 3, 14);
  }
  ctx.stroke();

  // tracks
  for (let t = 0; t < P.tracks; t++) {
    const y = yOf(t);
    if (y > Rh || y + P.rowH < rulerH) continue;
    ctx.fillStyle = t % 2 ? '#0f141b' : '#11161d';
    ctx.fillRect(0, y, W, P.rowH);
    ctx.strokeStyle = '#21262d';
    ctx.beginPath(); ctx.moveTo(0, Math.round(y + P.rowH) + .5); ctx.lineTo(W, Math.round(y + P.rowH) + .5); ctx.stroke();
  }

  // cues: binary search the sorted array, then cull by viewport
  ctx.font = '10px -apple-system';
  let lo = 0, hi = P.cues.length;
  while (lo < hi) { const m = (lo + hi) >> 1; if (P.cues[m].start + P.cues[m].len < f0) lo = m + 1; else hi = m; }
  let drawn = 0;
  for (let i = lo; i < P.cues.length; i++) {
    const c = P.cues[i];
    if (c.start > f1) break;
    const y = yOf(c.track);
    if (y > Rh || y + P.rowH < rulerH) continue;
    const x = xOf(c.start), w = Math.max(2, c.len * P.pxPerFrame);
    if (x + w < P.headerW || x > W) continue;
    ctx.fillStyle = P.selected.has(c.id) ? '#ffffff' : c.color;
    ctx.fillRect(x, y + 4, w, P.rowH - 9);
    if (P.selected.has(c.id)) { ctx.strokeStyle = '#58a6ff'; ctx.lineWidth = 2; ctx.strokeRect(x, y + 4, w, P.rowH - 9); ctx.lineWidth = 1; }
    drawn++;
  }

  // left track headers (overlay column)
  ctx.fillStyle = '#161b22'; ctx.fillRect(0, 0, P.headerW, Rh);
  ctx.strokeStyle = '#30363d';
  ctx.beginPath(); ctx.moveTo(P.headerW + .5, 0); ctx.lineTo(P.headerW + .5, Rh); ctx.stroke();
  ctx.fillStyle = '#8b949e';
  for (let t = 0; t < P.tracks; t++) {
    const y = yOf(t);
    if (y > Rh || y + P.rowH < 0) continue;
    ctx.fillText(t < 2 ? `V${2 - t}` : `A${t - 1}`, 8, y + P.rowH / 2 + 4);
  }

  // playhead
  const px = xOf(P.playhead);
  if (px > P.headerW && px < W) {
    ctx.strokeStyle = '#f85149'; ctx.beginPath(); ctx.moveTo(px + .5, 0); ctx.lineTo(px + .5, Rh); ctx.stroke();
  }

  // selection box
  if (P.box) {
    ctx.fillStyle = 'rgba(88,166,255,.18)'; ctx.strokeStyle = '#58a6ff';
    const x = Math.min(P.box.x0, P.box.x1), y = Math.min(P.box.y0, P.box.y1);
    const w = Math.abs(P.box.x1 - P.box.x0), h = Math.abs(P.box.y1 - P.box.y0);
    ctx.fillRect(x, y, w, h); ctx.strokeRect(x + .5, y + .5, w, h);
  }

  const dt = performance.now() - t0;
  P.lastDraw = dt; P.drawn = drawn;
  H('h_draw').textContent = dt.toFixed(2) + ' ms';
  H('h_zoom').textContent = P.pxPerFrame.toFixed(2) + ' px/f';
  H('h_sel').textContent = P.selected.size;
}

function niceStep(pxPerFrame) {
  const target = 90 / pxPerFrame;
  const pow = Math.pow(10, Math.floor(Math.log10(target)));
  for (const m of [1, 2, 5, 10]) if (pow * m >= target) return pow * m;
  return pow * 10;
}

// ---- input
let rafPending = false;
function invalidate() { if (rafPending) return; rafPending = true; requestAnimationFrame(() => { rafPending = false; draw(); }); }

cv.addEventListener('wheel', e => {
  e.preventDefault();
  if (e.metaKey || e.ctrlKey) {
    const fAt = fOf(e.offsetX);
    const k = Math.exp(-e.deltaY * 0.0035);
    P.pxPerFrame = Math.min(400, Math.max(0.05, P.pxPerFrame * k));
    P.scrollFrames = Math.max(0, fAt - (e.offsetX - P.headerW) / P.pxPerFrame);
  } else if (e.shiftKey) {
    P.scrollFrames = Math.max(0, P.scrollFrames + e.deltaY / P.pxPerFrame);
  } else {
    P.scrollFrames = Math.max(0, P.scrollFrames + (e.deltaX) / P.pxPerFrame);
    P.scrollY = Math.max(0, P.scrollY + e.deltaY);
  }
  invalidate();
}, { passive: false });

function hit(x, y) {
  if (x < P.headerW) return null;
  const f = fOf(x), t = Math.floor((y + P.scrollY) / P.rowH);
  for (let i = P.cues.length - 1; i >= 0; i--) {
    const c = P.cues[i];
    if (c.start > f) continue;
    if (c.track === t && f >= c.start && f <= c.start + c.len) return { c, edge: (xOf(c.start + c.len) - x) < 6 ? 'r' : null };
    if (c.start + c.len < f - 1000) break;
  }
  return null;
}

cv.addEventListener('pointerdown', e => {
  cv.setPointerCapture(e.pointerId);
  const x = e.offsetX, y = e.offsetY;
  const h = hit(x, y);
  if (e.shiftKey) { P.box = { x0: x, y0: y, x1: x, y1: y }; }
  else if (h) {
    if (h.edge) P.drag = { mode: 'resize', c: h.c, x0: x, len0: h.c.len };
    else {
      if (!P.selected.has(h.c.id)) { if (!e.metaKey) P.selected.clear(); P.selected.add(h.c.id); }
      P.drag = { mode: 'move', x0: x, f0: h.c.start, items: [...P.selected].map(id => P.cues.find(c => c.id === id)) };
    }
  } else { if (!e.metaKey) P.selected.clear(); P.drag = { mode: 'pan', x0: x, fs0: P.scrollFrames }; }
  invalidate();
});

cv.addEventListener('pointermove', e => {
  const x = e.offsetX, y = e.offsetY;
  if (!P.drag && !P.box) return;
  if (P.box) { P.box.x1 = x; P.box.y1 = y; }
  else if (P.drag.mode === 'move') {
    const d = Math.round((x - P.drag.x0) / P.pxPerFrame);
    for (const c of P.drag.items) c.start = Math.max(0, P.drag.f0 + d);
  } else if (P.drag.mode === 'resize') {
    P.drag.c.len = Math.max(1, Math.round(P.drag.len0 + (x - P.drag.x0) / P.pxPerFrame));
  } else if (P.drag.mode === 'pan') {
    P.scrollFrames = Math.max(0, P.drag.fs0 - (x - P.drag.x0) / P.pxPerFrame);
  }
  invalidate();
});

cv.addEventListener('pointerup', () => {
  if (P.box) {
    const f0 = fOf(Math.min(P.box.x0, P.box.x1)), f1 = fOf(Math.max(P.box.x0, P.box.x1));
    const t0 = Math.floor((Math.min(P.box.y0, P.box.y1) + P.scrollY) / P.rowH);
    const t1 = Math.floor((Math.max(P.box.y0, P.box.y1) + P.scrollY) / P.rowH);
    P.selected.clear();
    for (const c of P.cues) if (c.track >= t0 && c.track <= t1 && c.start + c.len >= f0 && c.start <= f1) P.selected.add(c.id);
    P.box = null;
  }
  P.drag = null; invalidate();
});

// ---- measurement harness (driven by automation)
window.__bench = {
  init(n) { P.cues = makeCues(n); P.n = n; H('h_cues').textContent = P.cues.length; draw(); return P.cues.length; },
  setZoom(px) { P.pxPerFrame = px; draw(); return P.pxPerFrame; },
  scrollTo(f) { P.scrollFrames = f; draw(); return f; },
  // time N independent full redraws
  redraw(n = 50) {
    const t0 = performance.now();
    for (let i = 0; i < n; i++) { P.scrollFrames += 1; draw(); }
    const total = performance.now() - t0;
    return { frames: n, totalMs: total, avgMs: total / n, drawn: P.drawn };
  },
  // simulate a drag: move selection by dpx over n steps, timing each
  dragBench(n = 100, dpx = 2) {
    P.selected.clear(); for (let i = 0; i < 20; i++) P.selected.add(P.cues[i].id);
    const items = [...P.selected].map(id => P.cues.find(c => c.id === id));
    const base = items.map(c => c.start);
    const lat = [];
    for (let i = 0; i < n; i++) {
      const t = performance.now();
      for (let k = 0; k < items.length; k++) items[k].start = Math.max(0, base[k] + i * dpx);
      draw();
      lat.push(performance.now() - t);
    }
    lat.sort((a, b) => a - b);
    return { n, p50: lat[n >> 1], p99: lat[Math.floor(n * .99)], max: lat[n - 1] };
  },
  // sustained rAF measurement for N seconds
  async rafBench(seconds = 3, movePerFrame = 3) {
    return new Promise(res => {
      const times = []; let last = performance.now(); const t0 = last;
      const tick = () => {
        const now = performance.now();
        times.push(now - last); last = now;
        P.scrollFrames += movePerFrame; draw();
        if (now - t0 < seconds * 1000) requestAnimationFrame(tick);
        else {
          times.sort((a, b) => a - b);
          const n = times.length;
          res({ n, avgFrameMs: (now - t0) / n, p50: times[n >> 1], p95: times[Math.floor(n * .95)], p99: times[Math.floor(n * .99)], max: times[n - 1], fps: 1000 / ((now - t0) / n) });
        }
      };
      requestAnimationFrame(tick);
    });
  },
  info() { return { cues: P.cues.length, pxPerFrame: P.pxPerFrame, drawn: P.drawn }; }
};

resize();
