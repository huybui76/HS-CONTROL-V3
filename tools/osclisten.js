const dgram = require('dgram');
const port = Number(process.argv[2] || 7001);
const dur = Number(process.argv[3] || 10);
const s = dgram.createSocket({ type: 'udp4', reuseAddr: true });
const t0 = process.hrtime.bigint();
let n = 0;
s.on('message', (msg, rinfo) => {
  n++;
  const t = Number(process.hrtime.bigint() - t0) / 1e6;
  // OSC string: null-terminated, padded to 4
  let addr = '';
  for (let i = 0; i < msg.length; i++) { if (msg[i] === 0) break; addr += String.fromCharCode(msg[i]); }
  let j = Math.ceil((addr.length + 1) / 4) * 4;
  let tags = '';
  if (msg[j] === 0x2c) { for (let k = j; k < msg.length; k++) { if (msg[k] === 0) break; tags += String.fromCharCode(msg[k]); } }
  console.log(`${t.toFixed(2)}ms  ${rinfo.address}:${rinfo.port}  ${addr} ${tags}  len=${msg.length}  hex=${msg.toString('hex')}`);
});
s.bind(port, '0.0.0.0', () => console.log(`listening udp/${port} for ${dur}s`));
setTimeout(() => { console.log(`TOTAL=${n}`); s.close(); process.exit(0); }, dur * 1000);
