// A guest that waits for the host: a sleep returns the step with the time to wait, a read of standard input waits until the host has bytes, a poll with a
// deadline sees standard input not ready and then ready, a file that arrives later is supplied by the embedder, and a snapshot taken while a thread waits goes on
// in a new instance with a new host. The guests are assembled in step_guests.ts and run on the module the package ships.
import { afterEach, beforeAll, describe, expect, test } from 'vitest';
import { drive, restore, run, start, type Session } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { CAT, POLL_TWICE, READ_LATER, READY_THEN_CAT, sleeper, stepPastYields } from './step_guests.ts';
import { shippedModule } from './module.ts';

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

interface Io { stdin?: ReadableStream<Uint8Array>; stdout?: (chunk: Uint8Array) => void; stderr?: (chunk: Uint8Array) => void }
// A host of the kind. The memory host is told not to pass the time inside a step, as the Node host never does for a sleep that a timer can measure: its `wait` moves the clock.
const hostOf = (kind: 'node' | 'memory', io: Io = {}) => (kind === 'memory' ? memoryHost({ sleep: false, ...io }) : nodeHost(io));

// A host with standard input that the test feeds while the guest runs: a ReadableStream, whose controller the test writes to.
function fedHost(kind: 'node' | 'memory') {
  const out: Buffer[] = [];
  let controller!: ReadableStreamDefaultController<Uint8Array>;
  const stdin = new ReadableStream<Uint8Array>({ start(c) { controller = c; } });
  const sink = (b: Uint8Array) => { out.push(Buffer.from(b)); };
  return {
    host: hostOf(kind, { stdin, stdout: sink, stderr: sink }),
    feed: (text: string) => controller.enqueue(new Uint8Array(Buffer.from(text))),
    end: () => controller.close(),
    text: () => Buffer.concat(out).toString('latin1'),
  };
}

const sessions: Session[] = [];
const begin = async (...args: Parameters<typeof start>): Promise<Session> => { const s = await start(...args); sessions.push(s); return s; };
afterEach(() => { for (const s of sessions.splice(0)) s.free(); });

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  describe('a guest that sleeps for an hour', () => {
    const sleeping = () => begin({ module, elf: sleeper(3600), argv: ['guest'], host: hostOf(kind) });

    test('returns the step at once, with the time to wait', async () => {
      const waiting = stepPastYields(await sleeping());
      expect(waiting).toMatchObject({ kind: 'wait' });
      const ns = (waiting as { timeoutNs: number }).timeoutNs;
      expect(ns).toBeGreaterThan(3599e9);
      expect(ns).toBeLessThanOrEqual(3600e9);
    });

    test('still waits when the step is asked again too early', async () => {
      const session = await sleeping();
      stepPastYields(session);
      expect(session.step(1 << 22)).toMatchObject({ kind: 'wait' });
    });
  });

  test('a guest that sleeps and is stepped by hand goes on after Session.wait', async () => {
    const session = await begin({ module, elf: sleeper(0, 200), argv: ['guest'], host: hostOf(kind) });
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
    test('waits with no deadline, for the host alone', async () => {
      const io = fedHost(kind);
      const session = await begin({ module, elf: CAT, argv: ['guest'], host: io.host });
      expect(stepPastYields(session)).toEqual({ kind: 'wait', timeoutNs: null });
      expect(io.text()).toBe('');
    });

    // The host feeds the bytes when drive asks it to wait: they arrive while the run waits.
    test('reads the bytes the host supplies while drive waits, and the end', async () => {
      const io = fedHost(kind);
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
  test('a poll with a deadline sees standard input not ready, and then ready', async () => {
    const io = fedHost(kind);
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

  test('a snapshot taken while a thread waits for the host restores, and the run goes on with the bytes of the new host', async () => {
    const first = fedHost(kind);
    const session = await begin({ module, fingerprint: moduleFingerprint, elf: READY_THEN_CAT, argv: ['guest'], host: first.host });
    expect(stepPastYields(session).kind).toBe('wait');
    expect(first.text()).toBe('ready\n');
    const snapshot = session.snapshot();
    // The snapshot outlives the session that took it.
    session.free();
    // The host of the restored run was told nothing by the first one: the run asks it again, and it has the bytes.
    const second = fedHost(kind);
    second.feed('hello\n');
    second.end();
    const restored = await restore({ module, fingerprint: moduleFingerprint, host: second.host, snapshot });
    sessions.push(restored);
    await expect(drive(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(second.text()).toBe('hello\n');
  });
});

describe('on the memory host', () => {
  test('a guest that sleeps for an hour wakes when drive passes the virtual hour', async () => {
    const session = await begin({ module, elf: sleeper(3600), argv: ['guest'], host: memoryHost({ sleep: false }) });
    stepPastYields(session);
    await expect(drive(session)).resolves.toEqual({ kind: 'exit', code: 0 });
  });

  // A file that arrives later: the step returns a fetch outcome, the embedder brings the contents with Session.supply, and the step goes on.
  describe('a file added with `later`', () => {
    test('is fetched when the guest reads it, and the embedder supplies it between two steps', async () => {
      const mem = new MemoryFs(), asked: string[] = [], out: Buffer[] = [];
      mem.add('/later', 'file', { later: 6 });
      const host = memoryHost({ fs: mem, stdout: (b) => out.push(Buffer.from(b)), fetchFile: async (file) => { asked.push(file); return new TextEncoder().encode('later\n'); } });
      const session = await begin({ module, elf: READ_LATER, argv: ['guest'], host });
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
  test('a guest that sleeps for an hour is left by a signal that ends the wait of drive', async () => {
    const session = await begin({ module, elf: sleeper(3600), argv: ['guest'], host: nodeHost() });
    stepPastYields(session);
    await expect(drive(session, { signal: AbortSignal.timeout(50) })).rejects.toMatchObject({ name: 'TimeoutError' });
  });
});
