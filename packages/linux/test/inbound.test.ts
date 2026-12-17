// Connections from outside the run to a server of the guest (include/armuser/linux.h, "Connections from outside"), through Session.connect.
// tests/e2e/linux/inbound.c is the server: with the test as its client it prints what it printed on a Linux kernel with a client on the kernel's loopback.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { ArmuserError, drive, restore, start, type Session } from '@armuser/linux';
import { moduleFingerprint as fingerprint } from '@armuser/linux/fingerprint';
import { nodeHost } from '@armuser/linux/host-node';
import { ending, type hostFactory } from '../../../tests/support/hosts.ts';
import { kernelOutput } from '../../../tests/support/linux_programs.ts';

const encoder = new TextEncoder();
const isRefusal = (code: string, message?: RegExp) => expect.objectContaining({ name: 'ArmuserError', code, ...(message && { message: expect.stringMatching(message) }) });
// A number of turns of the event loop: how long a test lets something that must not happen have to happen, without a timer.
const turns = async (count: number) => { for (let i = 0; i < count; i++) await new Promise<void>((resolve) => setImmediate(resolve)); };

// The client's end of a connection, read and written as text.
class Client {
  reader: ReadableStreamDefaultReader<Uint8Array>;
  writer: WritableStreamDefaultWriter<Uint8Array>;
  held = '';
  constructor({ readable, writable }: { readable: ReadableStream<Uint8Array>; writable: WritableStream<Uint8Array> }) {
    this.reader = readable.getReader();
    this.writer = writable.getWriter();
  }
  write(s: string) { return this.writer.write(encoder.encode(s)); }
  // Exactly n bytes, or fewer at the end of the stream.
  async read(n: number) {
    while (this.held.length < n) {
      const { value, done } = await this.reader.read();
      if (done) break;
      this.held += Buffer.from(value).toString('latin1');
    }
    const out = this.held.slice(0, n);
    this.held = this.held.slice(n);
    return out;
  }
  readToEnd() { return this.read(Infinity); }
}

// Connects once the guest listens: until then the connect is refused, as it is for a client of a server that has not started.
async function dial(session: Session, port: number): Promise<Client> {
  for (let attempt = 0; ; attempt++) {
    try {
      return new Client(await session.connect(port));
    } catch (e) {
      if ((e as ArmuserError).code !== 'ECONNREFUSED' || attempt > 10000) throw e;
      await turns(1);
    }
  }
}

const serverTest = base.extend('server', ({ program }) => program('inbound'));

// Starts the guest and steps it to its end in the background. `ended` resolves to what it printed and how it ended; the session is the test's to free,
// once it has read what its connections still hold.
async function serving(module: WebAssembly.Module, server: Uint8Array, makeHost: ReturnType<typeof hostFactory>, argv: string[], signal: AbortSignal) {
  const out: Buffer[] = [];
  const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
  const session = await start({ module, elf: server, argv, host: makeHost({ stdin: new Uint8Array(0), stdout: sink, stderr: sink }) });
  return { session, ended: drive(session, { signal }).then((r) => Buffer.concat(out).toString('latin1') + ending(r)) };
}

// The client of tests/e2e/linux/inbound.c, as its child plays it on a kernel. What the layer shows the server is what the recording holds, so the
// scenarios are one run: an exchange, the server that ends its writing first, a reset by each side, a queue of one connection and a listener that closes.
async function script(session: Session) {
  // 1: an exchange, then the end of the client's writing, and what the server still sends.
  let c = await dial(session, 7010);
  await c.write('ping');
  expect(await c.read(4)).toBe('pong');
  await c.writer.close();
  expect(await c.readToEnd()).toBe('bye');
  // 2: the server ends its writing first, and the client still sends.
  c = await dial(session, 7010);
  expect(await c.readToEnd()).toBe('first');
  await c.write('after');
  await c.writer.close();
  // 3: the client resets, once the server has answered its byte.
  c = await dial(session, 7010);
  await c.write('x');
  expect(await c.read(1)).toBe('k');
  await c.writer.abort();
  // 4: the server resets.
  c = await dial(session, 7010);
  await c.write('x');
  await expect(c.reader.read()).rejects.toMatchObject({ code: 'ECONNRESET' });
  // 5: the connection that stays, on which the client says when the server may go on.
  const control = await dial(session, 7010);
  await control.write('e');
  expect(await control.read(1)).toBe('k');
  // A queue for one connection: the second connect is not made until the server accepts the first.
  const a = await dial(session, 7011);
  await a.write('a');
  const second = session.connect(7011).then((connection) => new Client(connection));
  const pending = Symbol('pending');
  expect(await Promise.race([second, turns(20).then(() => pending)])).toBe(pending);
  await control.write('go');
  const b = await second;
  await b.write('b');
  expect(await control.read(1)).toBe('k');
  // A connection that is in the queue when the listener closes: a reset, and nobody listens at the port any more.
  const d = await dial(session, 7011);
  await control.write('end');
  await expect(d.reader.read()).rejects.toMatchObject({ code: 'ECONNRESET' });
  await expect(session.connect(7011)).rejects.toThrow(isRefusal('ECONNREFUSED'));
  await control.writer.close();
}

describe.each([['Node', 'node'], ['memory', 'memory']] as const)('on the %s host', (_, kind) => {
  serverTest('a server sees of a client outside the run what Linux shows it of a client on the loopback', async ({ module, server, hostsFor, signal }) => {
    const guest = await serving(module, server, hostsFor(kind), ['/bin/inbound', 'outside'], signal);
    using session = guest.session;
    await script(session);
    await expect(guest.ended).resolves.toBe(kernelOutput('inbound'));
  });
});

describe('a connection to the server of a guest that echoes what it reads', () => {
  const test = serverTest.extend('guest', async ({ module, server, hostsFor }, { onCleanup }) => {
    const controller = new AbortController();
    const guest = await serving(module, server, hostsFor('node'), ['/bin/inbound', 'serve'], controller.signal);
    onCleanup(async () => {
      controller.abort();
      await guest.ended.catch(() => {});
      guest.session.free();
    });
    return guest;
  });

  // The guest sends back what it reads, 256 bytes at a time, and nobody reads here yet: each direction fills, and the write waits.
  test('waits for the guest in both directions', async ({ guest }) => {
    const c = await dial(guest.session, 7010);
    const much = 'm'.repeat(400000);
    let wrote = false;
    const writing = c.write(much).then(() => { wrote = true; });
    await turns(20);
    expect(wrote).toBe(false);
    expect(await c.read(much.length)).toBe(much);
    await writing;
    await c.writer.close();
    expect(await c.readToEnd()).toBe('');
  });

  // The run is still going when the session is freed: a connection that is open ends with an error that says so.
  test('that is open when the session is freed ends with an error that says so', async ({ guest }) => {
    const idle = await dial(guest.session, 7010);
    guest.session.free();
    await expect(idle.reader.read()).rejects.toThrow(isRefusal('ECONNRESET', /the session was freed/));
    await expect(idle.write('x')).rejects.toThrow(isRefusal('ECONNRESET', /the session was freed/));
    await expect(guest.ended).rejects.toThrow(/the session is freed/);
  });
});

serverTest('a listener is in a snapshot and a connection from outside is not: the restored guest reads a reset and accepts again', async ({ module, server }) => {
  const out: Buffer[] = [];
  const makeHost = () => nodeHost({ stdin: new Uint8Array(0), stdout: (b) => { out.push(Buffer.from(b)); }, stderr: () => {} });
  const steps = (session: Session) => {
    for (;;) {
      const { kind } = session.step(1 << 24);
      if (kind !== 'yield') return kind;
    }
  };
  using host = makeHost();
  using session = await start({ module, fingerprint, elf: server, argv: ['/bin/inbound', 'serve'], host });
  expect(steps(session)).toBe('wait');   // in accept
  const first = new Client(await session.connect(7010));
  await first.write('one');
  expect(steps(session)).toBe('wait');   // read "one", wrote it back, and reads again
  const snapshot = session.snapshot();
  // The run that was snapshotted keeps its connection.
  expect(await first.read(3)).toBe('one');
  session.free();

  using restoredHost = makeHost();
  using restored = await restore({ module, fingerprint, host: restoredHost, snapshot });
  expect(steps(restored)).toBe('wait');  // read the reset, closed, and accepts again
  const second = new Client(await restored.connect(7010));
  await second.write('quit');
  await second.writer.close();
  expect(steps(restored)).toBe('exit');
  expect(await second.readToEnd()).toBe('quit');
  expect(Buffer.concat(out).toString('latin1')).toBe('read = one\nread = ECONNRESET\nread = quit\nread = \n');
});
