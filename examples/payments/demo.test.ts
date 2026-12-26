import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn, type ChildProcess } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';

const base = 'http://127.0.0.1:8080';
const provider = 'http://127.0.0.1:8081';

async function start(file: string, port: number, env: NodeJS.ProcessEnv = {}) {
  const child = spawn(process.execPath, [new URL(file, import.meta.url).pathname], {
    env: { ...process.env, HOST: '127.0.0.1', ...env }, stdio: 'ignore',
  });
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null || child.signalCode !== null) throw new Error(`${file} exited before readiness`);
    try {
      const response = await fetch(`http://127.0.0.1:${port}/health`, { signal: AbortSignal.timeout(250) });
      if (response.ok) {
        await delay(100);
        if (child.exitCode !== null || child.signalCode !== null) throw new Error(`${file} exited before readiness`);
        return child;
      }
    } catch { /* retry until deadline */ }
    await delay(50);
  }
  child.kill();
  throw new Error(`${file} did not become ready`);
}

async function stop(child: ChildProcess | undefined) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  child.kill();
  await Promise.race([new Promise<void>(resolve => child.once('exit', () => resolve())), delay(2000)]);
  if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
}

const payment = (key?: string) => fetch(`${base}/payments`, {
  method: 'POST', headers: key === undefined ? {} : { 'Idempotency-Key': key },
});

function chargeId(record: unknown): string {
  assert.ok(record && typeof record === 'object');
  assert.ok('id' in record && typeof record.id === 'string' && record.id.length > 0);
  assert.ok('amount_cents' in record && record.amount_cents === 10000);
  return record.id;
}

test('payments and provider fixtures', async () => {
  let service: ChildProcess | undefined;
  let upstream: ChildProcess | undefined;
  try {
    upstream = await start('./provider.ts', 8081);
    for (const mode of ['faulty', 'corrected']) {
      service = await start('./payments.ts', 8080, { MODE: mode, PROVIDER: provider });
      assert.equal((await payment()).status, 400);
      assert.equal((await payment('INVALID')).status, 400);
      assert.equal((await fetch(`${base}/payments`)).status, 404);
      const first = await payment(mode);
      assert.equal(first.status, 504);
      assert.deepEqual(await first.json(), { status: 'unknown' });
      const second = await payment(mode);
      assert.equal(second.status, 200);
      const id = chargeId(await second.json());
      const ledger = await fetch(`${provider}/charges/${mode}`);
      assert.equal(ledger.status, 200);
      const records = await ledger.json();
      assert.ok(Array.isArray(records));
      assert.equal(records.length, mode === 'faulty' ? 2 : 1);
      const ids = new Set(records.map(chargeId));
      assert.equal(ids.size, records.length);
      assert.ok(ids.has(id));
      await stop(service);
      service = undefined;
    }
    await stop(upstream);
    upstream = undefined;
    service = await start('./payments.ts', 8080, { PROVIDER: provider });
    const unavailable = await payment('unreachable');
    assert.equal(unavailable.status, 502);
    assert.deepEqual(await unavailable.json(), { status: 'provider unavailable' });
  } finally {
    await stop(service);
    await stop(upstream);
  }
});
