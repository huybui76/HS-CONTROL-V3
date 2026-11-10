// Minimal CDP driver: evaluate JS in a page target and print JSON result.
const [, , endpoint, targetMatch, exprPath] = process.argv;
import { readFileSync } from 'node:fs';
const list = await (await fetch(`${endpoint}/json/list`)).json();
const page = list.find(t => t.type === 'page' && t.url.includes(targetMatch));
if (!page) { console.error('no page for', targetMatch, list.filter(t=>t.type==='page').map(t=>t.url)); process.exit(1); }
const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0; const pending = new Map();
const send = (method, params = {}) => new Promise(res => { const i = ++id; pending.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });
ws.onmessage = ev => { const m = JSON.parse(ev.data); if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } };
await new Promise(r => ws.onopen = r);
const expr = readFileSync(exprPath, 'utf8');
const r = await send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true, timeout: 300000 });
if (r.result?.exceptionDetails) { console.error('EXC', JSON.stringify(r.result.exceptionDetails).slice(0, 800)); process.exit(2); }
console.log(JSON.stringify(r.result?.result?.value ?? r.result, null, 1));
ws.close(); process.exit(0);
