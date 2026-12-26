// Each probe has a private loopback relay. Only interrupt a response after
// receiving a valid upstream protocol reply, so DNS or startup errors cannot
// masquerade as a reproduced timeout or reset.
import net from 'node:net';
import { once } from 'node:events';

const parameters = Buffer.from('user\0chaosys\0database\0chaosys\0\0');
const startup = Buffer.alloc(8);
startup.writeUInt32BE(8 + parameters.length);
startup.writeUInt32BE(3 << 16, 4); // PostgreSQL protocol 3.0

const targets = [
  {
    host: 'pg', port: 5432, request: Buffer.concat([startup, parameters]),
    reply: Buffer.from('520000000800000000', 'hex'), // AuthenticationOk
  },
  {
    host: 'redis1', port: 6379, request: Buffer.from('*1\r\n$4\r\nPING\r\n'),
    reply: Buffer.from('+PONG\r\n'),
  },
];

type Target = typeof targets[number];
type Mode = 'healthy' | 'timeout' | 'reset';

async function probe(target: Target, mode: Mode) {
  let upstreamVerified = false;
  const relay = net.createServer(client => {
    const upstream = net.createConnection({ host: target.host, port: target.port });
    client.on('error', () => client.destroy());
    client.on('close', () => upstream.destroy());
    upstream.on('error', () => client.destroy());
    client.pipe(upstream);
    let prefix = Buffer.alloc(0);
    upstream.on('data', chunk => {
      prefix = Buffer.concat([prefix, chunk]);
      if (prefix.length < target.reply.length) return;
      upstream.destroy();
      if (!prefix.subarray(0, target.reply.length).equals(target.reply)) {
        client.destroy();
        return;
      }
      upstreamVerified = true;
      if (mode === 'healthy') client.end(prefix);
      if (mode === 'reset') client.resetAndDestroy();
      // Timeout mode deliberately withholds the reply until the client closes.
    });
  });
  relay.listen(0, '127.0.0.1');
  await once(relay, 'listening');
  const address = relay.address();
  if (!address || typeof address === 'string') {
    relay.close();
    throw Error('Relay did not bind a TCP port');
  }
  const socket = net.createConnection(address.port, '127.0.0.1');
  try {
    const observed = await new Promise<string>(resolve => {
      socket.setTimeout(1500, () => resolve('timeout'));
      socket.once('connect', () => socket.write(target.request));
      socket.on('error', error => {
        resolve('code' in error && error.code === 'ECONNRESET' ? 'reset' : String(error));
      });
      socket.once('end', () => resolve('unexpected EOF'));
      let data = Buffer.alloc(0);
      socket.on('data', chunk => {
        data = Buffer.concat([data, chunk]);
        if (data.length >= target.reply.length && data.subarray(0, target.reply.length).equals(target.reply)) {
          resolve('healthy');
        }
      });
    });
    if (!upstreamVerified || observed !== mode) {
      throw Error(`${target.host}: expected ${mode}, saw ${observed}, upstream verified=${upstreamVerified}`);
    }
    return observed === 'healthy';
  } finally {
    socket.destroy();
    await new Promise<void>(resolve => relay.close(() => resolve()));
  }
}

async function measure(mode: Mode) {
  return (await Promise.all(targets.map(target => probe(target, mode)))).filter(Boolean).length;
}

for (const mode of ['timeout', 'reset'] as const) {
  console.log(`network_${mode}`, await measure('healthy'), await measure(mode), await measure('healthy'));
}
