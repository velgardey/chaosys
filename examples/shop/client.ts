// Executed inside the appropriate service container. Only fixed, synthetic
// order IDs cross the CLI boundary. Never emit response bodies on errors.
const [, , action, id] = process.argv;
if (!id || !['lock', 'recovery', 'stale', 'retry', 'final'].includes(id)) throw Error('Unknown order');
const ledger = action === 'ledger';
if (!ledger && action !== 'checkout') throw Error('Unknown observation');
const route = ledger ? 'charges' : 'orders';
const response = await fetch(`http://127.0.0.1:8080/${route}/${id}`, {
  method: ledger ? 'GET' : 'POST',
  signal: AbortSignal.timeout(6000),
  redirect: 'error',
});
const body = await response.json();
if (ledger) {
  if (response.status !== 200 || !Array.isArray(body)) throw Error('Invalid ledger');
  const counter = (header: string) => {
    const value = response.headers.get(header);
    if (value === null || !/^\d+$/.test(value)) throw Error('Missing provider counter');
    return Number(value);
  };
  console.log(JSON.stringify({
    charges: body,
    total_charges: counter('x-total-charges'),
    total_cents: counter('x-total-cents'),
    attempts: counter('x-attempts'),
    lost_acks: counter('x-lost-acks'),
  }));
} else {
  console.log(JSON.stringify({ status: response.status, body }));
}
