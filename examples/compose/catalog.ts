import { createServer } from 'node:http';

const fallback = process.env.FALLBACK === 'on';
const pricing = new URL('/price', process.env.PRICING_URL);

createServer(async (req, res) => {
  if (req.method !== 'GET' || req.url !== '/catalog') {
    return res.writeHead(404).end();
  }

  let price = fallback ? 10000 : null;
  try {
    const trace = process.env.FORWARD_TRACE === 'off' ? undefined : req.headers['x-chaosys-trace'];
    const upstream = await fetch(pricing, {
      headers: typeof trace === 'string' ? { 'x-chaosys-trace': trace } : {},
      signal: AbortSignal.timeout(400),
      redirect: 'error',
    });
    if (upstream.ok) {
      const body = await upstream.json();
      if (typeof body === 'object' && body !== null && 'price_cents' in body &&
          typeof body.price_cents === 'number' && Number.isInteger(body.price_cents)) {
        price = body.price_cents;
      }
    } else {
      await upstream.body?.cancel();
    }
  } catch {
    // An unavailable, invalid or slow response uses the configured fallback.
  }

  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify({ price_cents: price }));
}).listen(48080, '127.0.0.1');
