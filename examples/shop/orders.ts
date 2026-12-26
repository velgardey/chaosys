import { randomUUID } from "node:crypto";
import { createServer, type ServerResponse } from "node:http";
import pg from "pg";
import { createClient } from "redis";

const mode = process.env.MODE;
if (mode !== "faulty" && mode !== "fixed") {
  throw new Error("MODE must be faulty or fixed");
}

const pgPool = new pg.Pool({
  host: "pg",
  user: "chaosys",
  database: "chaosys",
  connectionTimeoutMillis: 1_000,
  statement_timeout: 2_000,
  query_timeout: 3_000,
});
pgPool.on("error", (error) => console.error("Idle Postgres connection failed", error));

const redis = createClient({
  url: "redis://redis:6379",
  disableOfflineQueue: true,
  socket: { connectTimeout: 1_000 },
});
redis.on("error", (error) => console.error("Redis connection failed", error.message));
void redis.connect().catch((error) => console.error("Redis startup failed", error));

function json(res: ServerResponse, status: number, body: object) {
  res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
}

async function charge(orderId: string, amount: number) {
  for (let attempt = 1; attempt <= 2; attempt++) {
    const response = await fetch(`http://provider:8080/charges/${orderId}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "idempotency-key": mode === "fixed" ? orderId : randomUUID(),
      },
      body: JSON.stringify({ amount_cents: amount }),
      signal: AbortSignal.timeout(1_000),
      redirect: "error",
    });
    await response.body?.cancel();
    if (response.ok) return attempt;
    if (response.status !== 504 || attempt === 2) break;
  }
  throw new Error("Provider did not acknowledge the charge");
}

class OutOfStock extends Error {}

const server = createServer({ requestTimeout: 8_000, headersTimeout: 2_000 }, async (req, res) => {
  if (req.method === "GET" && req.url === "/health") {
    res.writeHead(200).end("ok");
    return;
  }

  const orderId = req.url?.match(/^\/orders\/([a-z0-9-]{1,64})$/)?.[1];
  if (req.method !== "POST" || !orderId) {
    res.writeHead(404).end();
    return;
  }

  let db: pg.PoolClient | undefined;
  let discardConnection = false;
  try {
    db = await pgPool.connect();
    await db.query("BEGIN");
    await db.query("SET LOCAL lock_timeout = '350ms'");

    const cached = await redis.withCommandOptions({ abortSignal: AbortSignal.timeout(500) })
      .get("price:book");
    const cachedCents = cached === null ? null : Number(cached);
    let amount: number;
    let attempts: number;
    if (mode === "faulty") {
      const price = cached ?? (await db.query<{ price_cents: number }>(
        "SELECT price_cents FROM inventory WHERE sku = 'book'",
      )).rows[0]?.price_cents;
      amount = Number(price);
      if (!Number.isSafeInteger(amount) || amount <= 0) throw new Error("Invalid book price");
      attempts = await charge(orderId, amount);
    } else {
      // The fixed flow validates stock and price while holding the inventory lock.
      const { rows } = await db.query<{ stock: number; price_cents: number }>(
        "SELECT stock, price_cents FROM inventory WHERE sku = 'book' FOR UPDATE",
      );
      if (!rows[0] || rows[0].stock <= 0) throw new OutOfStock();
      amount = rows[0].price_cents;
      attempts = await charge(orderId, amount);
    }

    // The UPDATE acquires the inventory lock in the faulty flow.
    const updated = await db.query(
      "UPDATE inventory SET stock = stock - 1 WHERE sku = 'book' AND stock > 0",
    );
    if (updated.rowCount !== 1) throw new OutOfStock();
    await db.query("INSERT INTO orders (order_id, amount_cents) VALUES ($1, $2)", [orderId, amount]);
    await db.query("COMMIT");
    json(res, 201, { amount_cents: amount, attempts, cached_cents: cachedCents });
  } catch (error) {
    if (db) {
      try {
        await db.query("ROLLBACK");
      } catch {
        discardConnection = true;
      }
    }
    if (error instanceof pg.DatabaseError && error.code === "55P03") {
      json(res, 503, { error: "inventory_busy" });
    } else if (error instanceof OutOfStock) {
      json(res, 409, { error: "out_of_stock" });
    } else {
      console.error("Order failed", error);
      json(res, 502, { error: "order_failed" });
    }
  } finally {
    db?.release(discardConnection);
  }
});

server.setTimeout(8_000, (socket) => socket.destroy());
server.listen(8080, "0.0.0.0");
