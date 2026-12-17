// A guest that waits for the host: a sleep returns the step with the time to wait, a read of standard input waits until the host has bytes, a poll with a
// deadline sees standard input not ready and then ready, a file that arrives later is supplied by the embedder, and a snapshot taken while a thread waits goes on
// in a new instance with a new host. The guests are assembled in step_guests.ts and run on the module the package ships.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { drive, restore, run, start } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { CAT, POLL_TWICE, READ_LATER, READY_THEN_CAT, sleeper, stepPastYields } from './step_guests.ts';

interface Io { stdin?: ReadableStream<Uint8Array>; stdout?: (chunk: Uint8Array) => void; stderr?: (chunk: Uint8Array) => void }
// A host with standard input that the test feeds while the guest runs: a ReadableStream, whose controller the test writes to.
function fedHost(makeHost: (io: Io) => ReturnType<typeof nodeHost> | ReturnType<typeof memoryHost>) {
  const out: Buffer[] = [];
  let controller!: ReadableStreamDefaultController<Uint8Array>;
  const stdin = new ReadableStream<Uint8Array>({ start(c) { controller = c; } });
  const sink = (b: Uint8Array) => { out.push(Buffer.from(b)); };
  return {
    host: makeHost({ stdin, stdout: sink, stderr: sink }),
    feed: (text: string) => controller.enqueue(new Uint8Array(Buffer.from(text))),
    end: () => controller.close(),
    text: () => Buffer.concat(out).toString('latin1'),
  };
}

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hostTest = test.extend('makeHost', ({ resources }) => (io: Io = {}) =>
    kind === 'memory' ? memoryHost({ sleep: false, ...io }) : resources.use(nodeHost(io)));
  describe('a guest that sleeps for an hour', () => {
    const sleepingTest = hostTest.extend('sleeping', ({ module, makeHost }) => () => start({ module, elf: sleeper(3600), argv: ['guest'], host: makeHost() }));

    sleepingTest('returns the step at once, with the time to wait', async ({ sleeping }) => {
      using session = await sleeping();
      const waiting = stepPastYields(session);
      expect(waiting).toMatchObject({ kind: 'wait' });
      const ns = (waiting as { timeoutNs: number }).timeoutNs;
      expect(ns).toBeGreaterThan(0);
      expect(ns).toBeLessThanOrEqual(3600e9);
    });

    sleepingTest('still waits when the step is asked again too early', async ({ sleeping }) => {
      using session = await sleeping();
      stepPastYields(session);
      expect(session.step(1 << 22)).toMatchObject({ kind: 'wait' });
    });
  });

  hostTest('a guest that sleeps and is stepped by hand goes on after Session.wait', async ({ module, makeHost }) => {
    const host = makeHost();
    const startTime = host.clock(1);
    let waiting = false;
    using session = await start({ module, elf: sleeper(0, 200), argv: ['guest'], host: {
      ...host, clock: id => kind === 'node' && !waiting && id === 1 ? startTime : host.clock(id),
      wait: (ns, signal) => { waiting = true; return host.wait(ns, signal); },
    } });
    expect(stepPastYields(session).kind).toBe('wait');
    await session.wait();
    let outcome = stepPastYields(session);
    while (outcome.kind === 'wait') {
      await session.wait();
      outcome = stepPastYields(session);
    }
    expect(outcome).toEqual({ kind: 'exit', code: 0 });
  });

  describe('a guest that reads standard input', () => {
    hostTest('waits with no deadline, for the host alone', async ({ module, makeHost }) => {
      const io = fedHost(makeHost);
      using session = await start({ module, elf: CAT, argv: ['guest'], host: io.host });
      expect(stepPastYields(session)).toEqual({ kind: 'wait', timeoutNs: null });
      expect(io.text()).toBe('');
    });

    // The host feeds the bytes when drive asks it to wait: they arrive while the run waits.
    hostTest('reads the bytes the host supplies while drive waits, and the end', async ({ module, makeHost }) => {
      const io = fedHost(makeHost);
      let fed = false;
      const host = { ...io.host, wait: async (ns: number | null, signal: AbortSignal) => {
        if (!fed) { fed = true; io.feed('hello\n'); io.feed('bye\n'); io.end(); }
        return io.host.wait(ns, signal);
      } };
      await expect(run({ module, elf: CAT, argv: ['guest'], host })).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(io.text()).toBe('hello\nbye\n');
    });
  });

  // The first poll runs out of time. The bytes for the second are fed when the host is asked to wait for it: a chunk of a ReadableStream reaches the host between
  // two steps, never inside one, so a host that sleeps inside the step would run the second wait out at once.
  hostTest('a poll with a deadline sees standard input not ready, and then ready', async ({ module, makeHost }) => {
    const io = fedHost(makeHost);
    let fed = false;
    const host = { ...io.host, wait: async (ns: number | null, signal: AbortSignal) => {
      if (!fed && io.text().includes('a')) {
        fed = true;
        io.feed('x\n');
        await new Promise((resolve) => setImmediate(resolve));
        return io.host.wait(null, signal);   // the bytes are there: the guest looks again before its deadline passes
      }
      return io.host.wait(ns, signal);
    } };
    // 2 * 0 (the first poll ran out of time) + 1 (the second found a byte)
    await expect(run({ module, elf: POLL_TWICE, argv: ['guest'], host })).resolves.toEqual({ kind: 'exit', code: 1 });
  });

  hostTest('a snapshot taken while a thread waits for the host restores, and the run goes on with the bytes of the new host', async ({ module, makeHost }) => {
    const first = fedHost(makeHost);
    using session = await start({ module, fingerprint: moduleFingerprint, elf: READY_THEN_CAT, argv: ['guest'], host: first.host });
    expect(stepPastYields(session).kind).toBe('wait');
    expect(first.text()).toBe('ready\n');
    const snapshot = session.snapshot();
    // The snapshot outlives the session that took it.
    session.free();
    // The host of the restored run was told nothing by the first one: the run asks it again, and it has the bytes.
    const second = fedHost(makeHost);
    second.feed('hello\n');
    second.end();
    using restored = await restore({ module, fingerprint: moduleFingerprint, host: second.host, snapshot });
    await expect(drive(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(second.text()).toBe('hello\n');
  });
});

describe('on the memory host', () => {
  test('a guest that sleeps for an hour wakes when drive passes the virtual hour', async ({ module }) => {
    using session = await start({ module, elf: sleeper(3600), argv: ['guest'], host: memoryHost({ sleep: false }) });
    stepPastYields(session);
    await expect(drive(session)).resolves.toEqual({ kind: 'exit', code: 0 });
  });

  // A file that arrives later: the step returns a fetch outcome, the embedder brings the contents with Session.supply, and the step goes on.
  describe('a file added with `later`', () => {
    test('is fetched when the guest reads it, and the embedder supplies it between two steps', async ({ module }) => {
      const mem = new MemoryFs(), asked: string[] = [], out: Buffer[] = [];
      mem.add('/later', 'file', { later: 6 });
      const host = memoryHost({ fs: mem, stdout: (b) => out.push(Buffer.from(b)), fetchFile: async (file) => { asked.push(file); return new TextEncoder().encode('later\n'); } });
      using session = await start({ module, elf: READ_LATER, argv: ['guest'], host });
      expect(stepPastYields(session).kind).toBe('fetch');
      expect(session.fetchRequests().map((q) => q.kind)).toEqual(['file']);
      await session.supply();
      expect(stepPastYields(session)).toEqual({ kind: 'exit', code: 0 });
      expect(asked).toEqual(['/later']);
      expect(Buffer.concat(out).toString()).toBe('later\n');
    });
  });
});

describe('on the Node host', () => {
  // The clock is real: the signal ends the wait of the embedder, and the guest does not wake.
  test('a guest that sleeps for an hour is left by a signal that ends the wait of drive', async ({ module }) => {
    using host = nodeHost();
    using session = await start({ module, elf: sleeper(3600), argv: ['guest'], host });
    stepPastYields(session);
    await expect(drive(session, { signal: AbortSignal.timeout(50) })).rejects.toMatchObject({ name: 'TimeoutError' });
  });
});
