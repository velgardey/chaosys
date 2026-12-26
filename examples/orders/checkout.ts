import { randomUUID } from 'node:crypto';
import { createServer } from 'node:http';
import { DatabaseSync } from 'node:sqlite';

const pricing = new URL('/price/book', process.env.PRICING_URL);
const reuseKey = process.env.DEDUPLICATE_RETRIES === 'on';
// The file lives only in this disposable checkout container.
const ledger = new DatabaseSync('/tmp/orders.sqlite');
ledger.exec(`
  CREATE TABLE IF NOT EXISTS orders (id TEXT PRIMARY KEY, request_key TEXT UNIQUE NOT NULL);
  CREATE TABLE IF NOT EXISTS charges (
    charge_key TEXT PRIMARY KEY, order_id TEXT NOT NULL REFERENCES orders(id), cents INTEGER NOT NULL
  );
`);
const find = ledger.prepare('SELECT id FROM orders WHERE request_key = ?');
const create = ledger.prepare('INSERT INTO orders VALUES (?, ?)');
const charge = ledger.prepare('INSERT INTO charges VALUES (?, ?, ?) ON CONFLICT(charge_key) DO NOTHING');
const read = ledger.prepare(`
  SELECT count(charges.charge_key) AS charges FROM orders
  LEFT JOIN charges ON orders.id = charges.order_id WHERE orders.id = ? GROUP BY orders.id
`);

function placeOrder(key: string, cents: number, fallback: boolean) {
  // Keep lookup and mutations together even when two requests finish pricing concurrently.
  ledger.exec('BEGIN IMMEDIATE');
  try {
    let id = find.get(key)?.id;
    if (!id) {
      id = 'receipt-' + randomUUID();
      create.run(id, key);
      charge.run(id, id, cents);
      // The cached-price branch retries billing. A fresh key charges the order twice.
      if (fallback) charge.run(reuseKey ? id : randomUUID(), id, cents);
    }
    ledger.exec('COMMIT');
    return id;
  } catch (error) {
    ledger.exec('ROLLBACK');
    throw error;
  }
}

createServer(async (req, res) => {
  function reply(status: number, body: unknown = { ok: false }) {
    res.writeHead(status, { 'content-type': 'application/json' });
    res.end(JSON.stringify(body));
  }
  try {
    const receipt = /^\/orders\/(receipt-[a-f0-9-]+)$/.exec(req.url ?? '')?.[1];
    if (req.method === 'GET' && receipt) {
      const row = read.get(receipt);
      return row ? reply(200, row) : reply(404);
    }
    if (req.method !== 'POST' || req.url !== '/orders') return reply(404);
    const key = req.headers['idempotency-key'];
    if (typeof key !== 'string' || !key || key.length > 256) return reply(400);
    if (req.headers['content-type']?.split(';')[0] !== 'application/json') return reply(415);
    let body = '';
    req.setEncoding('utf8');
    for await (const chunk of req) {
      body += chunk;
      if (body.length > 1024) return reply(413);
    }
    try {
      const order: unknown = JSON.parse(body);
      if (!order || typeof order !== 'object' || !('sku' in order) || order.sku !== 'book') {
        return reply(422);
      }
    } catch {
      return reply(400);
    }
    const trace = req.headers['x-chaosys-trace'];
    const price = await fetch(pricing, {
      headers: typeof trace === 'string' ? { 'x-chaosys-trace': trace } : {},
      signal: AbortSignal.timeout(1500),
      redirect: 'error',
    });
    const fallback = price.status === 503;
    if (!price.ok) await price.body?.cancel();
    if (!fallback && price.status !== 200) return reply(502);
    const quote = fallback ? { cents: 1200 } : await price.json();
    if (!quote || typeof quote !== 'object' || !('cents' in quote) ||
        typeof quote.cents !== 'number' || !Number.isSafeInteger(quote.cents) || quote.cents <= 0) {
      return reply(502);
    }
    reply(201, { ok: true, id: placeOrder(key, quote.cents, fallback) });
  } catch {
    reply(500);
  }
}).listen(48080, '127.0.0.1');
