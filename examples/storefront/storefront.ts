import { createServer } from 'node:http';

const sku = process.env.CHAOSYS_SEED ?? '0';
const routes = new Map([
  ['/stock', new URL('/items/' + sku, process.env.STOCK_URL)],
  ['/product', new URL('/price', process.env.PRICING_URL)],
]);

createServer(async (req, res) => {
  const upstream = routes.get(req.url ?? '');
  if (req.method !== 'GET' || !upstream) return res.writeHead(404).end();
  const trace = req.headers['x-chaosys-trace'];
  // Deliberate defect in the default mode. An outage leaves the price missing.
  const fallback = process.env.FALLBACK === 'on' && req.url === '/product';
  // Forward JSON unchanged so the client can detect a malformed business response.
  let body: unknown = fallback ? { price_cents: 10000 } : {};
  try {
    const response = await fetch(upstream, {
      headers: typeof trace === 'string' ? { 'x-chaosys-trace': trace } : {},
      signal: AbortSignal.timeout(1000),
      redirect: 'error',
    });
    if (response.ok) body = await response.json();
    else await response.body?.cancel();
  } catch {
    // Use the same fallback for connection failures and non-2xx responses.
  }
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
}).listen(48080, '127.0.0.1');
