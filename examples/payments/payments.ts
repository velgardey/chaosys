import { createServer } from 'node:http';
import { randomUUID } from 'node:crypto';

const mode = process.env.MODE ?? 'faulty';
if (!['faulty', 'corrected'].includes(mode)) throw Error('Invalid MODE');
const provider = process.env.PROVIDER ?? 'http://127.0.0.1:8081';
const attempted = new Set<string>();

createServer(async (req, res) => {
  const send = (status: number, body: unknown) => {
    res.writeHead(status, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify(body));
  };
  if (req.url === '/health') return send(200, { ready: true, service: 'chaosys-payments' });
  if (req.method !== 'POST' || req.url !== '/payments') return send(404, {});
  const order = req.headers['idempotency-key'];
  if (typeof order !== 'string' || !/^[a-z0-9-]{1,64}$/.test(order)) return send(400, {});

  // The defect is generating a new provider token for every retry of the same order.
  const token = mode === 'faulty' ? randomUUID() : order;
  try {
    const response = await fetch(provider + '/charges/' + order, {
      method: 'POST', headers: { 'Idempotency-Key': token },
      signal: AbortSignal.timeout(2000), redirect: 'error',
    });
    if (!response.ok) return send(502, {});
    const charge = await response.json();
    // Simulate lost confirmation only after a successful provider commit.
    if (!attempted.has(order)) {
      attempted.add(order);
      return send(504, { status: 'unknown' });
    }
    send(200, charge);
  } catch {
    send(502, { status: 'provider unavailable' });
  }
}).listen(8080, process.env.HOST ?? '127.0.0.1');
