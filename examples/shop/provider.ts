import { createServer } from "node:http";

type Charge = { id: string; amount_cents: number };
type OrderCharges = {
  charges: Map<string, Charge>;
  attempts: number;
  lostAcks: number;
};

const ledger = new Map<string, OrderCharges>();

const server = createServer({ requestTimeout: 3_000, headersTimeout: 2_000 }, async (req, res) => {
  if (req.method === "GET" && req.url === "/health") {
    res.writeHead(200).end("ok");
    return;
  }

  const orderId = req.url?.match(/^\/charges\/([a-z0-9-]{1,64})$/)?.[1];
  if (!orderId) {
    res.writeHead(404).end();
    return;
  }

  let entry = ledger.get(orderId);
  if (req.method === "GET") {
    const records = [...ledger.values()].flatMap(order => [...order.charges.values()]);
    res.setHeader("x-total-charges", records.length);
    res.setHeader("x-total-cents", records.reduce((sum, charge) => sum + charge.amount_cents, 0));
    res.setHeader("x-attempts", entry?.attempts ?? 0);
    res.setHeader("x-lost-acks", entry?.lostAcks ?? 0);
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify(entry ? [...entry.charges.values()] : []));
    return;
  }
  if (req.method !== "POST") {
    res.writeHead(405).end();
    return;
  }

  const token = req.headers["idempotency-key"];
  let amount: unknown;
  try {
    let body = "";
    for await (const chunk of req) {
      body += chunk;
      if (body.length > 1_024) {
        res.writeHead(413).end();
        return;
      }
    }
    const payload: unknown = JSON.parse(body);
    if (payload && typeof payload === "object" && "amount_cents" in payload) {
      amount = payload.amount_cents;
    }
  } catch {
    res.writeHead(400).end();
    return;
  }
  if (typeof token !== "string" || token.length > 100 || token.length === 0 ||
      typeof amount !== "number" || !Number.isSafeInteger(amount) || amount <= 0) {
    res.writeHead(400).end();
    return;
  }

  // Read or initialize the entry after consuming the body so concurrent requests
  // cannot replace a ledger entry while a request is awaiting input.
  entry = ledger.get(orderId);
  if (!entry) {
    entry = { charges: new Map(), attempts: 0, lostAcks: 0 };
    ledger.set(orderId, entry);
  }
  entry.attempts++;
  let charge = entry.charges.get(token);
  if (!charge) {
    charge = { id: `${orderId}-${entry.charges.size + 1}`, amount_cents: amount };
    entry.charges.set(token, charge);
  }

  // Simulate the provider recording the payment before losing its acknowledgment.
  if (orderId === "retry" && entry.attempts === 1) {
    entry.lostAcks++;
    res.writeHead(504).end();
    return;
  }
  res.writeHead(201, { "content-type": "application/json" }).end(JSON.stringify(charge));
});

server.setTimeout(3_000, (socket) => socket.destroy());
server.listen(8080, "0.0.0.0");
