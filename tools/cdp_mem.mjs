const [, , endpoint, targetMatch] = process.argv;
const list = await (await fetch(`${endpoint}/json/list`)).json();
const page = list.find(t => t.type === 'page' && t.url.includes(targetMatch));
const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0; const pending = new Map();
const send = (m, p = {}) => new Promise(r => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method: m, params: p })); });
ws.onmessage = e => { const m = JSON.parse(e.data); if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } };
await new Promise(r => ws.onopen = r);
const out = {};
for (const n of [1000, 5000, 10000, 50000]) {
  await send('Runtime.evaluate', { expression: `__bench.init(${n});` });
  await new Promise(r => setTimeout(r, 400));
  const m = await send('Performance.getMetrics');
  const g = k => +(m.result.metrics.find(x => x.name === k)?.value ?? 0);
  out[n] = { jsHeapMB: +(g('JSHeapUsedSize') / 1e6).toFixed(2), nodes: g('Nodes'), layoutMB: +(g('JSHeapTotalSize') / 1e6).toFixed(2) };
}
console.log(JSON.stringify(out, null, 1));
ws.close(); process.exit(0);
