import { createServer } from 'node:http';
import { randomUUID } from 'node:crypto';

// A synthetic USD provider. The order identifies the purchase, the token deduplicates attempts.
type Charge = { id: string; amount_cents: number };
const orders = new Map<string, Map<string, Charge>>();

createServer((req, res) => {
  const send = (status: number, body: unknown) => {
    res.writeHead(status, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify(body));
  };
  if (req.url === '/health') return send(200, { ready: true, service: 'chaosys-provider' });
  const match = /^\/charges\/([a-z0-9-]{1,64})$/.exec(req.url ?? '');
  if (!match) return send(404, {});
  const order = match[1];
  const charges = orders.get(order) ?? new Map<string, Charge>();
  if (req.method === 'GET') return send(200, [...charges.values()]);
  const token = req.headers['idempotency-key'];
  if (req.method !== 'POST' || typeof token !== 'string' || !token) return send(400, {});
  const charge = charges.get(token) ?? { id: randomUUID(), amount_cents: 10000 };
  charges.set(token, charge);
  orders.set(order, charges);
  send(200, charge);
}).listen(8081, process.env.HOST ?? '127.0.0.1');
