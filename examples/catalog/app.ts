// Both modes return HTTP 200. Only the JSON invariant distinguishes a lost
// catalog from a successful fallback when the pricing dependency is unavailable.
import { createServer } from 'node:http';

const fallback = process.env.FALLBACK === 'on';
createServer(async (req, res) => {
  if (req.url === '/health') return res.end('ready');
  if (req.url !== '/catalog') return res.writeHead(404).end();
  let live = false;
  try {
    const trace = req.headers['x-chaosys-trace'];
    const upstream = await fetch('http://127.0.0.1:47112/', {
      headers: typeof trace === 'string' ? { 'x-chaosys-trace': trace } : {},
      signal: AbortSignal.timeout(400), redirect: 'error',
    });
    live = upstream.ok && await upstream.text() === 'healthy';
    if (!upstream.ok) await upstream.body?.cancel();
  } catch {
    // A timeout must use the same fallback path as an unavailable dependency.
  }
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify({ price_cents: live || fallback ? 10000 : null }));
}).listen(48080, '127.0.0.1');
